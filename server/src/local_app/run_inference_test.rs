use std::{
    collections::VecDeque,
    sync::{Arc, Mutex},
    time::Duration,
};

use futures_util::{stream, SinkExt, StreamExt};
use hudsucker::{
    rustls::{ClientConfig, RootCertStore},
    tokio_tungstenite::{
        client_async_tls_with_config,
        tungstenite::{client::IntoClientRequest, Message as WsMessage},
        Connector, MaybeTlsStream, WebSocketStream,
    },
};
use prost::Message;
use serde_json::json;
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::{TcpListener, TcpStream},
    time::timeout,
};

use super::*;
use crate::cursor::protocol::proto::run_inference::v1::{
    self as ri, agent_web_socket_client_frame::Frame as ClientFrame,
    agent_web_socket_server_frame::Frame as ServerFrame, inference_core_message::Content,
    inference_stream_response::Response as Reply, run_inference_client_message::Message as Client,
    run_inference_server_message::Message as Server,
};
use crate::{
    cursor::prompting::{PromptAssets, PromptCompiler},
    model::{ModelInvocation, ProjectedContent, Role},
    provider::{FinishReason, ModelEvent, Provider, ProviderStream},
    store::Store,
    Error,
};

const PROTOCOL: &str = "cursor-run-inference-preconnect-v1";
type Socket = WebSocketStream<MaybeTlsStream<TcpStream>>;

#[derive(Default)]
struct ScriptedProvider {
    responses: Mutex<VecDeque<Option<Vec<crate::Result<ModelEvent>>>>>,
    calls: Mutex<Vec<(ModelInvocation, CancellationToken)>>,
}

impl Provider for ScriptedProvider {
    fn stream(&self, invocation: ModelInvocation, token: CancellationToken) -> ProviderStream {
        self.calls.lock().unwrap().push((invocation, token));
        match self
            .responses
            .lock()
            .unwrap()
            .pop_front()
            .expect("scripted provider call")
        {
            Some(events) => Box::pin(stream::iter(events)),
            None => Box::pin(stream::pending()),
        }
    }
}

#[tokio::test]
async fn websocket_negotiates_the_run_inference_subprotocol() {
    let (mut proxy, socket, _, _) = start(Arc::new(ScriptedProvider::default())).await;
    drop(socket);
    proxy.stop().await;
}

#[tokio::test]
async fn websocket_decodes_compressed_requests_and_recovers_after_a_bad_payload() {
    use std::io::Write;
    let provider = Arc::new(ScriptedProvider::default());
    provider
        .responses
        .lock()
        .unwrap()
        .extend((0..2).map(|_| Some(vec![Ok(ModelEvent::Done(FinishReason::Stop))])));
    let (mut proxy, mut socket, model_id, _) = start(provider.clone()).await;
    open_run(&mut socket, "compressed", &model_id).await;
    let wire = invoke("plain", vec![core(ri::InferenceMessageRole::User, "hello")])
        .request
        .unwrap()
        .encode_to_vec();
    let mut encoder = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
    encoder.write_all(&wire).unwrap();
    let gzip = encoder.finish().unwrap();
    let zstd = zstd::encode_all(wire.as_slice(), 1).unwrap();
    let size = wire.len() as u32;
    for (seq, (encoding, decoded_size, data, valid)) in [
        (2, size, vec![1, 2, 3], false),
        (1, size + 1, zstd.clone(), false),
        (2, u32::MAX, gzip.clone(), false),
        (2, size, gzip, true),
        (1, size, zstd, true),
    ]
    .into_iter()
    .enumerate()
    {
        let id = format!("compressed-{seq}");
        let invoke = ri::RunInferenceInvokeModel {
            invocation_id: id.clone(),
            compressed_request: Some(ri::RunInferenceCompressedRequest {
                encoding,
                decoded_size,
                data,
            }),
            ..Default::default()
        };
        send_inner(
            &mut socket,
            "compressed",
            seq as u64 + 1,
            Client::InvokeModel(invoke),
        )
        .await;
        let (_, end) = invocation(&mut socket, "compressed", &id).await;
        assert_eq!(end.error.is_none(), valid, "{id}: {:?}", end.error);
    }
    {
        let calls = provider.calls.lock().unwrap();
        assert_eq!(calls.len(), 2);
        assert_eq!(calls[0].0.request.history, calls[1].0.request.history);
        assert_eq!(calls[0].0.request.prompt.tools.len(), 2);
    }
    drop(socket);
    proxy.stop().await;
}

#[tokio::test]
async fn websocket_projects_integer_tool_constraints_and_keeps_fractional_values() {
    use prost_types::value::Kind;
    let provider = Arc::new(ScriptedProvider::default());
    provider
        .responses
        .lock()
        .unwrap()
        .push_back(Some(vec![Ok(ModelEvent::Done(FinishReason::Stop))]));
    let (mut proxy, mut socket, model_id, _) = start(provider.clone()).await;
    open_run(&mut socket, "numbers", &model_id).await;
    let mut request = invoke(
        "numbers-1",
        vec![core(ri::InferenceMessageRole::User, "test")],
    );
    let number = |value| prost_types::Value {
        kind: Some(Kind::NumberValue(value)),
    };
    request.request.as_mut().unwrap().tools[0].parameters = Some(prost_types::Struct {
        fields: [
            ("minItems".into(), number(2.0)),
            ("multipleOf".into(), number(0.5)),
        ]
        .into(),
    });
    send_inner(&mut socket, "numbers", 1, Client::InvokeModel(request)).await;
    assert!(invocation(&mut socket, "numbers", "numbers-1")
        .await
        .1
        .error
        .is_none());
    let params = provider.calls.lock().unwrap()[0].0.request.prompt.tools[0]
        .parameters
        .clone();
    assert_eq!(params["minItems"].as_u64(), Some(2));
    assert_eq!(params["multipleOf"], json!(0.5));
    drop(socket);
    proxy.stop().await;
}

#[tokio::test]
async fn websocket_keeps_completed_tool_calls_when_client_replays_only_results() {
    use ModelEvent::*;
    let provider = Arc::new(ScriptedProvider::default());
    provider.responses.lock().unwrap().push_back(Some(vec![
        Ok(ToolCallStart {
            index: 0,
            call_id: "weather-id".into(),
            name: "weather".into(),
        }),
        Ok(ToolCallArgumentsDelta {
            index: 0,
            delta: r#"{"city":"Oslo"}"#.into(),
        }),
        Ok(ToolCallEnd { index: 0 }),
        Ok(Done(FinishReason::ToolUse)),
    ]));
    let (mut proxy, mut socket, model_id, _) = start(provider.clone()).await;
    open_run(&mut socket, "replay", &model_id).await;
    let user = core(ri::InferenceMessageRole::User, "Weather in Oslo");
    send_inner(
        &mut socket,
        "replay",
        1,
        Client::InvokeModel(invoke("a", vec![user.clone()])),
    )
    .await;
    assert!(invocation(&mut socket, "replay", "a")
        .await
        .1
        .error
        .is_none());
    for (offset, (name, args, raw, expected_name, expected_args)) in [
        ("weather", None, None, "weather", json!({"city":"Oslo"})),
        (
            "",
            Some(prost_types::Struct::default()),
            None,
            "weather",
            json!({}),
        ),
        (
            "",
            None,
            Some(r#"{"city":"Rome"}"#),
            "weather",
            json!({"city":"Rome"}),
        ),
        ("time", None, None, "time", json!({})),
    ]
    .into_iter()
    .enumerate()
    {
        provider
            .responses
            .lock()
            .unwrap()
            .push_back(Some(vec![Ok(Done(FinishReason::Stop))]));
        let id = format!("replay-{offset}");
        let echo = ri::InferenceCoreMessage {
            role: ri::InferenceMessageRole::Tool as i32,
            content: Some(Content::ToolContent(ri::InferenceToolResultContent {
                parts: vec![result("weather-id", expected_name, "Clear")],
            })),
            tool_calls: vec![ri::InferenceToolCall {
                tool_call_id: "weather-id".into(),
                tool_name: name.into(),
                args,
                raw_tool_call_args: raw.map(str::to_owned),
                ..Default::default()
            }],
            ..Default::default()
        };
        send_inner(
            &mut socket,
            "replay",
            2 + offset as u64,
            Client::InvokeModel(invoke(&id, vec![user.clone(), echo])),
        )
        .await;
        assert!(invocation(&mut socket, "replay", &id)
            .await
            .1
            .error
            .is_none());
        let calls = provider.calls.lock().unwrap();
        let history = &calls[offset + 1].0.request.history;
        assert_eq!(history.len(), 3);
        let ProjectedContent::Assistant { calls, .. } = &history[1].content else {
            panic!("missing assistant tool call");
        };
        assert_eq!(calls.len(), 1);
        assert_eq!(calls[0].name, expected_name);
        assert_eq!(calls[0].arguments, expected_args);
    }
    drop(socket);
    proxy.stop().await;
}

#[tokio::test]
async fn websocket_tool_round_preserves_history_and_routes_indexed_deltas() {
    use ModelEvent::*;
    let replay = crate::model::ProviderReplayState {
        provider_kind: "test".into(),
        value: json!({"opaque": "provider state"}),
    };
    let provider = Arc::new(ScriptedProvider::default());
    provider.responses.lock().unwrap().extend([
        Some(
            vec![
                ThinkingDelta("Checking tools".into()),
                ProviderReplayState(replay.clone()),
                ToolCallStart {
                    index: 3,
                    call_id: "call-a".into(),
                    name: "weather".into(),
                },
                ToolCallStart {
                    index: 8,
                    call_id: "call-b".into(),
                    name: "time".into(),
                },
                ToolCallArgumentsDelta {
                    index: 8,
                    delta: r#"{"city":"Oslo"}"#.into(),
                },
                ToolCallArgumentsDelta {
                    index: 3,
                    delta: r#"{"city":"Tokyo"}"#.into(),
                },
                ToolCallEnd { index: 3 },
                ToolCallEnd { index: 8 },
                Done(FinishReason::ToolUse),
            ]
            .into_iter()
            .map(Ok)
            .collect(),
        ),
        Some(vec![
            Ok(TextDelta("Both results are ready.".into())),
            Ok(Done(FinishReason::Stop)),
        ]),
    ]);
    let (mut proxy, mut socket, model_id, _) = start(provider.clone()).await;
    open_run(&mut socket, "tool-run", &model_id).await;
    let instructions = core(
        ri::InferenceMessageRole::System,
        "Answer using the results.",
    );
    let user = core(
        ri::InferenceMessageRole::User,
        "Check Tokyo weather and Oslo time.",
    );
    send_inner(
        &mut socket,
        "tool-run",
        1,
        Client::InvokeModel(invoke("first", vec![instructions.clone(), user.clone()])),
    )
    .await;
    let (replies, first_end) = invocation(&mut socket, "tool-run", "first").await;
    assert!(first_end.error.is_none());
    assert!(matches!(replies.first(), Some(Reply::InvocationId(_))));
    let redacted_data = replies
        .iter()
        .find_map(|reply| match reply {
            Reply::ThinkingPart(part) => part.redacted_data.clone(),
            _ => None,
        })
        .unwrap();
    let tools: Vec<_> = replies
        .iter()
        .filter_map(|reply| match reply {
            Reply::ToolCallPart(part) if part.is_complete => Some(part),
            _ => None,
        })
        .collect();
    assert_eq!(tools.len(), 2);
    assert_eq!(tools[0].tool_index, Some(3));
    assert_eq!(tools[0].tool_call_id, "call-a");
    assert_eq!(tools[0].args, r#"{"city":"Tokyo"}"#);
    assert_eq!(tools[1].tool_index, Some(8));
    assert_eq!(tools[1].tool_call_id, "call-b");
    assert_eq!(tools[1].args, r#"{"city":"Oslo"}"#);
    assert!(replies
        .iter()
        .any(|reply| matches!(reply, Reply::ToolCallPart(part)
        if part.tool_index == Some(8) && !part.is_complete && part.tool_name.is_empty()
            && part.args == r#"{"city":"Oslo"}"#)));

    let assistant = ri::InferenceCoreMessage {
        role: ri::InferenceMessageRole::Assistant as i32,
        reasoning_parts: vec![ri::InferenceReasoningPart {
            is_redacted: true,
            redacted_data: Some(redacted_data),
            ..Default::default()
        }],
        tool_calls: tools
            .iter()
            .map(|tool| ri::InferenceToolCall {
                tool_call_id: tool.tool_call_id.clone(),
                tool_name: tool.tool_name.clone(),
                raw_tool_call_args: Some(tool.args.clone()),
                ..Default::default()
            })
            .collect(),
        ..Default::default()
    };
    let weather = result("call-a", "weather", "Sunny");
    let results = ri::InferenceCoreMessage {
        role: ri::InferenceMessageRole::Tool as i32,
        content: Some(Content::ToolContent(ri::InferenceToolResultContent {
            parts: vec![weather.clone(), weather, result("call-b", "time", "Noon")],
        })),
        ..Default::default()
    };
    let second = Client::InvokeModel(invoke(
        "second",
        vec![instructions, user, assistant, results],
    ));
    // Repeated sequence or repeated invocation IDs must not call the provider again.
    send_inner(&mut socket, "tool-run", 2, second.clone()).await;
    send_inner(&mut socket, "tool-run", 2, second.clone()).await;
    send_inner(&mut socket, "tool-run", 3, second).await;
    send(
        &mut socket,
        ClientFrame::HalfClose(ri::AgentWebSocketRunControl {
            run_id: "tool-run".into(),
        }),
    )
    .await;
    let (replies, second_end) = invocation(&mut socket, "tool-run", "second").await;
    assert!(second_end.error.is_none());
    assert!(replies
        .iter()
        .any(|reply| matches!(reply, Reply::TextPart(part)
        if part.text == "Both results are ready.")));
    assert!(!replies.iter().any(|reply| matches!(reply, Reply::Error(_))));
    assert_run_end(&mut socket, "tool-run", "0").await;
    {
        let calls = provider.calls.lock().unwrap();
        assert_eq!(calls.len(), 2);
        let (first, second) = (&calls[0].0, &calls[1].0);
        assert!(first.use_conversation_cache_key && second.use_conversation_cache_key);
        assert_eq!(first.conversation_id, "conversation-tool-run");
        assert_eq!(first.conversation_id, second.conversation_id);
        assert_eq!(first.request.prompt, second.request.prompt);
        assert!(second.request.history.starts_with(&first.request.history));
        assert_eq!(second.request.history.len(), 4);
        let history = &second.request.history[1..];
        assert!(matches!(&history[0].content, ProjectedContent::Assistant {
            calls, replay_state: Some(state), ..
        } if calls.len() == 2 && state == &replay));
        assert!(
            matches!(&history[1].content, ProjectedContent::ToolResult(value)
            if value.call_id == "call-a" && value.content == "Sunny")
        );
        assert!(
            matches!(&history[2].content, ProjectedContent::ToolResult(value)
            if value.call_id == "call-b" && value.content == "Noon")
        );
        assert_eq!(history[1].role, Role::Tool);
    }
    drop(socket);
    proxy.stop().await;
}

#[tokio::test]
async fn websocket_conflicting_start_does_not_disconnect_active_runs() {
    let provider = Arc::new(ScriptedProvider::default());
    provider.responses.lock().unwrap().push_back(None);
    let (mut proxy, mut socket, model_id, _) = start(provider.clone()).await;
    open_run(&mut socket, "active", &model_id).await;
    send_inner(
        &mut socket,
        "active",
        1,
        Client::InvokeModel(invoke(
            "first",
            vec![core(ri::InferenceMessageRole::User, "still running")],
        )),
    )
    .await;
    assert!(matches!(
        next_inner(&mut socket, "active").await,
        Server::InvocationResponse(_)
    ));
    let token = provider.calls.lock().unwrap()[0].1.clone();
    open_run(&mut socket, "other", &model_id).await;
    let conflict = ri::AgentWebSocketRunIdentity {
        run_id: "other".into(),
        request_id: "conflicting-request".into(),
    };
    send(
        &mut socket,
        ClientFrame::RunStart(ri::AgentWebSocketRunStart {
            identity: Some(conflict.clone()),
        }),
    )
    .await;
    let Some(ServerFrame::RunEnd(rejection)) = recv(&mut socket).await.frame else {
        panic!("expected a rejection for the conflicting request");
    };
    assert_eq!(rejection.identity, Some(conflict));
    assert!(rejection
        .trailers
        .iter()
        .any(|h| h.name == "grpc-status" && h.value == "3"));
    for (run_id, sequence) in [("active", 2), ("other", 1)] {
        send_inner(
            &mut socket,
            run_id,
            sequence,
            Client::ClientHeartbeat(Default::default()),
        )
        .await;
        assert!(matches!(
            next_inner(&mut socket, run_id).await,
            Server::Heartbeat(_)
        ));
    }
    assert!(!token.is_cancelled());
    drop(socket);
    proxy.stop().await;
}

#[tokio::test]
async fn websocket_keeps_the_first_invocation_conversation_for_followups() {
    let provider = Arc::new(ScriptedProvider::default());
    for _ in 0..2 {
        provider
            .responses
            .lock()
            .unwrap()
            .push_back(Some(vec![Ok(ModelEvent::Done(FinishReason::Stop))]));
    }
    let (mut proxy, mut socket, model_id, _) = start(provider.clone()).await;
    open_run_with_conversation(&mut socket, "late", &model_id, String::new()).await;
    for sequence in 1..=2 {
        let id = format!("call-{sequence}");
        let mut request = invoke(&id, vec![core(ri::InferenceMessageRole::User, &id)]);
        if sequence == 1 {
            request.request.as_mut().unwrap().conversation_id = Some("first-conversation".into());
        }
        send_inner(&mut socket, "late", sequence, Client::InvokeModel(request)).await;
        assert!(invocation(&mut socket, "late", &id).await.1.error.is_none());
    }
    {
        let calls = provider.calls.lock().unwrap();
        assert_eq!(calls.len(), 2);
        assert!(calls.iter().all(|(call, _)| call.use_conversation_cache_key
            && call.conversation_id == "first-conversation"));
    }
    drop(socket);
    proxy.stop().await;
}

#[tokio::test]
async fn websocket_cancels_one_invocation_and_disconnect_cancels_the_others() {
    let provider = Arc::new(ScriptedProvider::default());
    provider.responses.lock().unwrap().extend([None, None]);
    let (mut proxy, mut socket, model_id, _) = start(provider.clone()).await;
    for run_id in ["one", "two"] {
        open_run(&mut socket, run_id, &model_id).await;
        send_inner(
            &mut socket,
            run_id,
            1,
            Client::InvokeModel(invoke(
                run_id,
                vec![core(ri::InferenceMessageRole::User, run_id)],
            )),
        )
        .await;
        assert!(matches!(
            next_inner(&mut socket, run_id).await,
            Server::InvocationResponse(_)
        ));
    }
    let (one, two) = {
        let calls = provider.calls.lock().unwrap();
        (calls[0].1.clone(), calls[1].1.clone())
    };
    send_inner(
        &mut socket,
        "one",
        2,
        Client::CancelInvocation(ri::RunInferenceCancelInvocation {
            invocation_id: "one".into(),
        }),
    )
    .await;
    let (_, cancelled) = invocation(&mut socket, "one", "one").await;
    assert_eq!(cancelled.error.unwrap().code, 1);
    assert!(one.is_cancelled());
    assert!(!two.is_cancelled());
    send_inner(
        &mut socket,
        "two",
        2,
        Client::ClientHeartbeat(ri::RunInferenceClientHeartbeat {
            ..Default::default()
        }),
    )
    .await;
    assert!(matches!(
        next_inner(&mut socket, "two").await,
        Server::Heartbeat(_)
    ));
    drop(socket);
    timeout(Duration::from_secs(4), two.cancelled())
        .await
        .unwrap();
    proxy.stop().await;
}

#[tokio::test]
async fn websocket_reports_context_and_upstream_size_errors_in_chinese() {
    let provider = Arc::new(ScriptedProvider::default());
    provider.responses.lock().unwrap().extend([
        Some(vec![Err(Error::Provider("context_length_exceeded".into()))]),
        Some(vec![Err(crate::provider::request_too_large_error(
            "provider",
        ))]),
    ]);
    let (mut proxy, mut socket, model_id, capture) = start(provider).await;
    open_run(&mut socket, "errors", &model_id).await;
    for (i, expected) in ["新建对话", "减少截图数量"].into_iter().enumerate() {
        let id = format!("error-{i}");
        send_inner(
            &mut socket,
            "errors",
            i as u64 + 1,
            Client::InvokeModel(invoke(
                &id,
                vec![core(ri::InferenceMessageRole::User, "A long request")],
            )),
        )
        .await;
        let (replies, end) = invocation(&mut socket, "errors", &id).await;
        assert!(replies
            .iter()
            .any(|reply| matches!(reply, Reply::Error(error)
            if error.message.contains(expected)
                && error.is_input_token_limit_error == (i == 0)
                && error.code == ["context_length_exceeded", "upstream_request_too_large"][i])));
        assert!(end.error.unwrap().message.contains(expected));
    }
    send_inner(
        &mut socket,
        "errors",
        3,
        Client::FinishRun(ri::RunInferenceFinishRun {
            aborted: false,
            ..Default::default()
        }),
    )
    .await;
    assert_run_end(&mut socket, "errors", "0").await;
    let trace = capture.snapshot();
    let results = trace
        .events
        .iter()
        .filter(|event| event.stage == CursorCaptureStage::WebSocketInvocationCompleted)
        .collect::<Vec<_>>();
    assert_eq!(results.len(), 2);
    assert!(results
        .iter()
        .all(|event| event.detail.as_deref() == Some("failed")));
    drop(socket);
    proxy.stop().await;
}

#[tokio::test]
async fn websocket_compacts_once_then_preserves_the_shortened_prefix() {
    use ri::InferenceMessageRole::{Assistant, User};

    let provider = Arc::new(ScriptedProvider::default());
    provider.responses.lock().unwrap().extend([
        Some(vec![Err(crate::provider::request_too_large_error(
            "provider",
        ))]),
        Some(vec![
            Ok(ModelEvent::TextDelta("Continued.".into())),
            Ok(ModelEvent::Done(FinishReason::Stop)),
        ]),
        Some(vec![
            Ok(ModelEvent::TextDelta("Next answer.".into())),
            Ok(ModelEvent::Done(FinishReason::Stop)),
        ]),
    ]);
    let (mut proxy, mut socket, model_id, _) = start(provider.clone()).await;
    open_run(&mut socket, "compact", &model_id).await;
    let mut history = vec![
        core(User, &"earlier text ".repeat(800)),
        core(Assistant, "earlier answer"),
        core(User, "Keep this file context verbatim."),
        core(User, "Preserve this task."),
    ];
    send_inner(
        &mut socket,
        "compact",
        1,
        Client::InvokeModel(invoke("first", history.clone())),
    )
    .await;
    let (frames, end) = invocation(&mut socket, "compact", "first").await;
    assert!(end.error.is_none());
    assert!(!frames.iter().any(|frame| matches!(frame, Reply::Error(_))));
    history.extend([core(Assistant, "Continued."), core(User, "Continue.")]);
    send_inner(
        &mut socket,
        "compact",
        2,
        Client::InvokeModel(invoke("next", history)),
    )
    .await;
    assert!(invocation(&mut socket, "compact", "next")
        .await
        .1
        .error
        .is_none());

    {
        let calls = provider.calls.lock().unwrap();
        assert_eq!(calls.len(), 3);
        let original = &calls[0].0.request;
        let retried = &calls[1].0.request;
        assert_eq!(retried.prompt, original.prompt);
        assert_eq!(retried.history[1..], original.history[2..]);
        assert!(
            matches!(&retried.history[0].content, ProjectedContent::Parts(parts)
            if matches!(parts.as_slice(), [crate::model::ContentPart::Text { text }]
                if text.contains("conversation_summary") && text.contains("earlier answer")))
        );
        assert!(calls[2].0.request.history.starts_with(&retried.history));
    }
    drop(socket);
    proxy.stop().await;
}

#[tokio::test]
async fn websocket_returns_a_size_error_after_output_without_replaying() {
    use ri::InferenceMessageRole::{Assistant, User};

    let provider = Arc::new(ScriptedProvider::default());
    provider.responses.lock().unwrap().push_back(Some(vec![
        Ok(ModelEvent::TextDelta("Partial answer.".into())),
        Err(crate::provider::request_too_large_error("provider")),
    ]));
    let (mut proxy, mut socket, model_id, _) = start(provider.clone()).await;
    open_run(&mut socket, "partial", &model_id).await;
    send_inner(
        &mut socket,
        "partial",
        1,
        Client::InvokeModel(invoke(
            "first",
            vec![
                core(User, "Earlier task."),
                core(Assistant, "Earlier answer."),
                core(User, "Continue."),
            ],
        )),
    )
    .await;
    let (frames, end) = invocation(&mut socket, "partial", "first").await;
    assert!(frames
        .iter()
        .any(|frame| matches!(frame, Reply::TextPart(_))));
    assert!(end
        .error
        .unwrap()
        .message
        .contains("upstream_request_too_large"));
    assert_eq!(provider.calls.lock().unwrap().len(), 1);
    drop(socket);
    proxy.stop().await;
}

async fn start(
    provider: Arc<ScriptedProvider>,
) -> (ProxyRuntime, Socket, String, CursorCaptureDiagnostics) {
    let mut proxy = ProxyRuntime::default();
    let backend = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let store = Store::connect("sqlite::memory:").await.unwrap();
    let model = serde_json::from_value(json!({
        "display_name": "RunInference test",
        "type": "openai",
        "base_url": "http://127.0.0.1:1",
        "api_key": "test",
        "tooltip_data": "Local test model",
        "model_id": "test-model"
    }))
    .unwrap();
    let model_id = store.create_model(&model).await.unwrap().model_hash;
    let registry = TransportRegistry::new(
        store,
        provider,
        PromptCompiler::new(PromptAssets::embedded().unwrap()),
    );
    let (ca, client_tls) = test_ca();
    let capture = CursorCaptureDiagnostics::default();
    let (_, proxy_port) = proxy
        .start(
            backend.local_addr().unwrap(),
            ca,
            0,
            Arc::new(RwLock::new(TabMode::default())),
            capture.clone(),
            registry,
        )
        .await
        .unwrap();
    let mut socket = connect_socket(proxy_port, client_tls).await;
    send(
        &mut socket,
        ClientFrame::Hello(ri::AgentWebSocketHello {
            protocol_version: 1,
        }),
    )
    .await;
    let Some(ServerFrame::Hello(hello)) = recv(&mut socket).await.frame else {
        panic!("expected server hello");
    };
    assert_eq!(hello.protocol_version, 1);
    let trace = capture.snapshot();
    let request = trace
        .events
        .iter()
        .find(|event| event.stage == CursorCaptureStage::DecryptedRequest)
        .expect("recorded WebSocket request");
    assert!(request.request_id.is_some());
    assert!(trace.events.iter().any(|event| {
        event.stage == CursorCaptureStage::ProxyResponse
            && event.request_id == request.request_id
            && event.status == Some(101)
    }));
    (proxy, socket, model_id, capture)
}

fn test_ca() -> (LoadedCa, Arc<ClientConfig>) {
    let mut params = rcgen::CertificateParams::new(Vec::<String>::new()).unwrap();
    params.is_ca = rcgen::IsCa::Ca(rcgen::BasicConstraints::Unconstrained);
    let key = rcgen::KeyPair::generate().unwrap();
    let mut roots = RootCertStore::empty();
    roots
        .add(params.self_signed(&key).unwrap().der().clone())
        .unwrap();
    let tls = ClientConfig::builder_with_provider(Arc::new(aws_lc_rs::default_provider()))
        .with_safe_default_protocol_versions()
        .unwrap()
        .with_root_certificates(roots)
        .with_no_client_auth();
    (
        LoadedCa {
            issuer: rcgen::Issuer::new(params, key),
        },
        Arc::new(tls),
    )
}

async fn connect_socket(proxy_port: u16, tls: Arc<ClientConfig>) -> Socket {
    let mut tcp = TcpStream::connect(("127.0.0.1", proxy_port)).await.unwrap();
    tcp.write_all(b"CONNECT api2.cursor.sh:443 HTTP/1.1\r\nHost: api2.cursor.sh:443\r\n\r\n")
        .await
        .unwrap();
    let mut headers = Vec::new();
    timeout(Duration::from_secs(4), async {
        while !headers.ends_with(b"\r\n\r\n") {
            headers.push(tcp.read_u8().await.unwrap());
        }
    })
    .await
    .unwrap();
    assert!(headers.starts_with(b"HTTP/1.1 200"));

    let mut request = "wss://api2.cursor.sh/agent/v1/run"
        .into_client_request()
        .unwrap();
    request.headers_mut().insert(
        "sec-websocket-protocol",
        format!("unrelated, {PROTOCOL}").parse().unwrap(),
    );
    let (socket, response) = timeout(
        Duration::from_secs(4),
        client_async_tls_with_config(request, tcp, None, Some(Connector::Rustls(tls))),
    )
    .await
    .unwrap()
    .expect("expected the local proxy to negotiate RunInference");
    assert_eq!(response.headers()["sec-websocket-protocol"], PROTOCOL);
    socket
}

async fn send(socket: &mut Socket, frame: ClientFrame) {
    socket
        .send(WsMessage::Binary(
            ri::AgentWebSocketClientFrame { frame: Some(frame) }
                .encode_to_vec()
                .into(),
        ))
        .await
        .unwrap();
}

async fn recv(socket: &mut Socket) -> ri::AgentWebSocketServerFrame {
    let message = timeout(Duration::from_secs(4), socket.next())
        .await
        .unwrap()
        .expect("socket ended")
        .unwrap();
    let WsMessage::Binary(data) = message else {
        panic!("expected binary server frame");
    };
    ri::AgentWebSocketServerFrame::decode(data).unwrap()
}

async fn open_run(socket: &mut Socket, id: &str, model_id: &str) {
    open_run_with_conversation(socket, id, model_id, format!("conversation-{id}")).await;
}

async fn open_run_with_conversation(
    socket: &mut Socket,
    id: &str,
    model_id: &str,
    conversation_id: String,
) {
    let identity = ri::AgentWebSocketRunIdentity {
        run_id: id.into(),
        request_id: format!("request-{id}"),
    };
    send(
        socket,
        ClientFrame::RunStart(ri::AgentWebSocketRunStart {
            identity: Some(identity.clone()),
        }),
    )
    .await;
    match recv(socket).await.frame.unwrap() {
        ServerFrame::RunAccepted(ready) => assert_eq!(ready.identity, Some(identity)),
        frame => panic!("expected run accepted; received {frame:?}"),
    }
    send_inner(
        socket,
        id,
        0,
        Client::RunRequest(ri::RunInferenceRunRequest {
            conversation_id,
            requested_model: Some(ri::InferenceRequestedModel {
                model_id: model_id.into(),
                ..Default::default()
            }),
            ..Default::default()
        }),
    )
    .await;
    let (sequence, Server::RunReady(ready)) = next_message(socket, id).await else {
        panic!("expected RunReady");
    };
    assert_eq!(sequence, 0);
    assert_eq!(ready.resolved_model.unwrap().model_id, model_id);
}

async fn send_inner(socket: &mut Socket, run_id: &str, sequence: u64, message: Client) {
    send(
        socket,
        ClientFrame::ClientMessage(ri::AgentWebSocketClientMessage {
            run_id: run_id.into(),
            sequence,
            message: ri::RunInferenceClientMessage {
                message: Some(message),
                append_seq: 0,
            }
            .encode_to_vec(),
        }),
    )
    .await;
}

async fn next_message(socket: &mut Socket, run_id: &str) -> (u64, Server) {
    let ServerFrame::ServerMessage(message) = recv(socket).await.frame.unwrap() else {
        panic!("expected RunInference server message");
    };
    assert_eq!(message.run_id, run_id);
    let inner = ri::RunInferenceServerMessage::decode(message.message.as_slice()).unwrap();
    (message.sequence, inner.message.unwrap())
}

async fn next_inner(socket: &mut Socket, run_id: &str) -> Server {
    next_message(socket, run_id).await.1
}

async fn invocation(
    socket: &mut Socket,
    run_id: &str,
    id: &str,
) -> (Vec<Reply>, ri::RunInferenceInvocationEnd) {
    let mut replies = Vec::new();
    let mut sequence = None;
    loop {
        let (next, message) = next_message(socket, run_id).await;
        if let Some(previous) = sequence {
            assert_eq!(next, previous + 1);
        }
        sequence = Some(next);
        match message {
            Server::InvocationResponse(reply) => {
                assert_eq!(reply.invocation_id, id);
                replies.push(reply.response.unwrap().response.unwrap());
            }
            Server::InvocationEnd(end) => {
                assert_eq!(end.invocation_id, id);
                return (replies, end);
            }
            other => panic!("unexpected frame {other:?}"),
        }
    }
}

async fn assert_run_end(socket: &mut Socket, id: &str, status: &str) {
    let ServerFrame::RunEnd(end) = recv(socket).await.frame.unwrap() else {
        panic!("expected RunEnd");
    };
    assert_eq!(end.identity.unwrap().run_id, id);
    assert_eq!(
        end.trailers
            .iter()
            .find(|header| header.name == "grpc-status")
            .unwrap()
            .value,
        status
    );
}

fn invoke(id: &str, messages: Vec<ri::InferenceCoreMessage>) -> ri::RunInferenceInvokeModel {
    ri::RunInferenceInvokeModel {
        invocation_id: id.into(),
        request: Some(ri::InferenceStreamRequest {
            messages,
            tools: ["weather", "time"]
                .into_iter()
                .map(|name| ri::InferenceAgentTool {
                    name: name.into(),
                    description: format!("Look up {name}"),
                    ..Default::default()
                })
                .collect(),
            ..Default::default()
        }),
        ..Default::default()
    }
}

fn core(role: ri::InferenceMessageRole, text: &str) -> ri::InferenceCoreMessage {
    ri::InferenceCoreMessage {
        role: role as i32,
        content: Some(Content::Text(text.into())),
        ..Default::default()
    }
}

fn result(id: &str, name: &str, value: &str) -> ri::InferenceToolResultPart {
    ri::InferenceToolResultPart {
        tool_call_id: id.into(),
        tool_name: name.into(),
        result: Some(prost_types::Value {
            kind: Some(prost_types::value::Kind::StringValue(value.into())),
        }),
        ..Default::default()
    }
}
