//! Verifies captured Cursor Connect framing and protobuf compatibility.
#[path = "support/fake_cursor.rs"]
mod fake_cursor;
#[path = "support/fake_provider.rs"]
mod fake_provider;
#[path = "support/fixtures.rs"]
mod fixtures;

use std::{io::Write, sync::Arc};

use axum::{
    body::{to_bytes, Body},
    http::{header, Request, StatusCode},
};
use base64::{engine::general_purpose::STANDARD_NO_PAD, Engine};
use cursor_server::{
    api::cursor,
    cursor::prompting::{PromptAssets, PromptCompiler},
    cursor::protocol::{
        connect,
        proto::{
            agent::v1 as pb,
            aiserver::v1 as ai,
            run_inference::v1::{
                self as ri, inference_core_message::Content,
                run_inference_client_message::Message as Client,
                run_inference_server_message::Message as Server,
            },
        },
    },
    cursor::transport::TransportRegistry,
    model::{ModelConfigInput, ModelType, OPENAI_CHAT_ENDPOINT},
    network::NetworkClients,
    provider::{FinishReason, ModelEvent},
};
use flate2::{write::GzEncoder, Compression};
use prost::Message;
use tower::ServiceExt;

#[test]
fn connect_envelope_is_flag_plus_big_endian_length_plus_protobuf() {
    let message = pb::BidiRequestId {
        request_id: "abc".into(),
    };
    let frame = connect::encode_message(&message).unwrap();
    assert_eq!(&frame[..5], &[0, 0, 0, 0, 5]);
    let decoded: pb::BidiRequestId = fake_cursor::decode_single(&frame).unwrap();
    assert_eq!(decoded.request_id, "abc");
}

#[test]
fn end_stream_matches_captured_connect_shape() {
    assert_eq!(
        connect::encode_end_stream().as_ref(),
        &[2, 0, 0, 0, 2, b'{', b'}']
    );
}

#[test]
fn error_end_stream_is_flagged_json_not_protobuf() {
    let frame = connect::encode_error_end_stream(&connect::ConnectStreamError {
        code: connect::ConnectCode::Unavailable,
        message: "overloaded".into(),
        details: vec![connect::ConnectErrorDetail {
            type_name: "aiserver.v1.ErrorDetails".into(),
            value: "AQ".into(),
        }],
    })
    .unwrap();
    let (flags, payload) = connect::decode_frames(&frame).unwrap().pop().unwrap();
    assert_eq!(flags, connect::END_STREAM_FLAG);
    let json: serde_json::Value = serde_json::from_slice(&payload).unwrap();
    assert_eq!(json["error"]["code"], "unavailable");
    assert_eq!(json["error"]["message"], "overloaded");
    assert_eq!(
        json["error"]["details"][0]["type"],
        "aiserver.v1.ErrorDetails"
    );
}

#[test]
fn cursor_error_details_subset_decodes_captured_wire_value() {
    let captured = "CAISVQoUQXV0aGVudGljYXRpb24gZXJyb3ISMklmIHlvdSBhcmUgbG9nZ2VkIGluLCB0cnkgbG9nZ2luZyBvdXQgYW5kIGJhY2sgaW4uIABSBwoFbG9naW4YAQ";
    let bytes = STANDARD_NO_PAD.decode(captured).unwrap();
    let details = ai::ErrorDetails::decode(bytes.as_slice()).unwrap();
    assert_eq!(details.error, 2, "ERROR_NOT_LOGGED_IN");
    assert_eq!(details.is_expected, Some(true));
    let custom = details.details.unwrap();
    assert_eq!(custom.title, "Authentication error");
    assert_eq!(custom.is_retryable, Some(false));
}

#[test]
fn captured_kv_ack_hex_decodes_as_agent_client_message() {
    let bytes = hex::decode("1a0408011a00").unwrap();
    let message = pb::AgentClientMessage::decode(bytes.as_slice()).unwrap();
    let Some(pb::agent_client_message::Message::KvClientMessage(kv)) = message.message else {
        panic!("expected KV client message")
    };
    assert_eq!(kv.id, 1);
    assert!(matches!(
        kv.message,
        Some(pb::kv_client_message::Message::SetBlobResult(_))
    ));
}

#[test]
fn bidi_append_decodes_binary_and_hex_payloads() {
    let message = pb::AgentClientMessage {
        message: Some(pb::agent_client_message::Message::ClientHeartbeat(
            Default::default(),
        )),
    };
    let payload = message.encode_to_vec();
    let mut request = ai::BidiAppendRequest {
        request_id: Some(ai::BidiRequestId {
            request_id: "wire-test".into(),
        }),
        append_seqno: 1,
        data_binary: payload.clone(),
        ..Default::default()
    };
    assert_eq!(cursor::bidi::decode(&request).unwrap().message, message);

    request.data_binary.clear();
    request.data = hex::encode(payload);
    assert_eq!(cursor::bidi::decode(&request).unwrap().message, message);
}

#[tokio::test]
async fn bidi_append_gzip_body_is_decompressed_before_protobuf_decode() {
    let (_directory, store) = fixtures::temp_store().await;
    let assets = PromptAssets::load(
        std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("prompt/cursor")
            .as_path(),
    )
    .unwrap();
    let clients = NetworkClients::new(store.clone());
    let registry = TransportRegistry::new(
        store,
        Arc::new(fake_provider::FakeProvider::default()),
        PromptCompiler::new(assets),
    );
    let wire = ai::BidiAppendRequest {
        request_id: Some(ai::BidiRequestId {
            request_id: "gzip-request".into(),
        }),
        ..Default::default()
    }
    .encode_to_vec();
    let mut encoder = GzEncoder::new(Vec::new(), Compression::default());
    encoder.write_all(&wire).unwrap();
    let compressed = encoder.finish().unwrap();

    let response = cursor::router(registry, clients, Default::default())
        .unwrap()
        .oneshot(
            Request::post("/aiserver.v1.BidiService/BidiAppend")
                .header(header::CONTENT_TYPE, "application/proto")
                .header(header::CONTENT_ENCODING, "gzip")
                .body(Body::from(compressed))
                .unwrap(),
        )
        .await
        .unwrap();

    assert_eq!(response.status(), StatusCode::BAD_REQUEST);
    let body = to_bytes(response.into_body(), 4096).await.unwrap();
    let text = std::str::from_utf8(&body).unwrap();
    assert!(text.contains("BidiAppend contains no AgentClientMessage"));
    assert!(!text.contains("protobuf decode error"));
}

#[tokio::test]
async fn grok_bidi_followup_agent_event_uses_outer_sequence_and_completes_sse() {
    let (_directory, store) = fixtures::temp_store().await;
    let model = store
        .create_model(&ModelConfigInput {
            sort_order: 1,
            display_name: "Protocol test".into(),
            group_name: None,
            model_type: ModelType::OpenAi,
            base_url: "https://example.com/v1".into(),
            use_full_url: false,
            api_key: "test-key".into(),
            tooltip_data: "Protocol test model".into(),
            model_id: "protocol-test".into(),
            reasoning_effort: None,
            openai_endpoint: OPENAI_CHAT_ENDPOINT.into(),
            openai_extra_params_enabled: false,
            openai_extra_params: serde_json::json!({}),
            custom_headers_enabled: false,
            custom_headers: serde_json::json!({}),
            anthropic_extra_params_enabled: false,
            anthropic_extra_params: serde_json::json!({}),
            context_window_tokens: None,
            max_request_bytes: None,
            max_completion_tokens: None,
            anthropic_max_tokens: None,
            anthropic_thinking_effort: None,
            thinking_budget_tokens: None,
        })
        .await
        .unwrap();
    let provider = fake_provider::FakeProvider::default();
    provider.push(vec![
        ModelEvent::TextStart,
        ModelEvent::TextDelta("protocol-ok".into()),
        ModelEvent::TextEnd,
        ModelEvent::Done(FinishReason::Stop),
    ]);
    let assets = PromptAssets::load(
        std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("prompt/cursor")
            .as_path(),
    )
    .unwrap();
    let registry = TransportRegistry::new(store, Arc::new(provider), PromptCompiler::new(assets));
    let router = cursor::router(
        registry,
        NetworkClients::new(fixtures::temp_store().await.1),
        Default::default(),
    )
    .unwrap();
    let request_id = "grok-3364-protocol";

    let post_append = |router: axum::Router, seqno: i64, message: ri::RunInferenceClientMessage| {
        let request = ai::BidiAppendRequest {
            request_id: Some(ai::BidiRequestId {
                request_id: request_id.into(),
            }),
            append_seqno: seqno,
            data_binary: message.encode_to_vec(),
            ..Default::default()
        };
        async move {
            router
                .oneshot(
                    Request::post("/aiserver.v1.BidiService/BidiAppend")
                        .header(header::CONTENT_TYPE, "application/proto")
                        .body(Body::from(request.encode_to_vec()))
                        .unwrap(),
                )
                .await
                .unwrap()
        }
    };

    let handshake = ri::RunInferenceClientMessage {
        message: Some(Client::RunRequest(ri::RunInferenceRunRequest {
            conversation_id: "conversation-protocol".into(),
            requested_model: Some(ri::InferenceRequestedModel {
                model_id: model.model_hash.clone(),
                ..Default::default()
            }),
            ..Default::default()
        })),
        ..Default::default()
    };
    assert_eq!(
        post_append(router.clone(), 0, handshake).await.status(),
        StatusCode::OK
    );

    // This is the frame that Cursor 3.36.4 sends with append_seq omitted.
    let agent_event = ri::RunInferenceClientMessage {
        message: Some(Client::AgentEvent(ri::RunInferenceAgentEvent {
            method_name: "cursor.agent.event".into(),
            ..Default::default()
        })),
        append_seq: 0,
    };
    assert_eq!(
        post_append(router.clone(), 1, agent_event).await.status(),
        StatusCode::OK
    );

    let sse_router = router.clone();
    let sse = tokio::spawn(async move {
        sse_router
            .oneshot(
                Request::post("/aiserver.v1.InferenceService/RunInferenceSSE")
                    .header(header::CONTENT_TYPE, "application/proto")
                    .body(Body::from(
                        connect::encode_message(&ai::BidiRequestId {
                            request_id: request_id.into(),
                        })
                        .unwrap(),
                    ))
                    .unwrap(),
            )
            .await
            .unwrap()
    });
    tokio::task::yield_now().await;

    let invoke = ri::RunInferenceClientMessage {
        append_seq: 0,
        message: Some(Client::InvokeModel(ri::RunInferenceInvokeModel {
            invocation_id: "invocation-protocol".into(),
            request: Some(ri::InferenceStreamRequest {
                messages: vec![ri::InferenceCoreMessage {
                    role: ri::InferenceMessageRole::User as i32,
                    content: Some(Content::Text("hello".into())),
                    ..Default::default()
                }],
                ..Default::default()
            }),
            ..Default::default()
        })),
    };
    assert_eq!(
        post_append(router.clone(), 2, invoke).await.status(),
        StatusCode::OK
    );
    tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    let finish = ri::RunInferenceClientMessage {
        message: Some(Client::FinishRun(ri::RunInferenceFinishRun::default())),
        ..Default::default()
    };
    assert_eq!(
        post_append(router, 3, finish).await.status(),
        StatusCode::OK
    );

    let response = sse.await.unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let body = to_bytes(response.into_body(), 256 * 1024).await.unwrap();
    let frames = connect::decode_frames(&body).unwrap();
    let messages = frames
        .into_iter()
        .filter_map(|(flags, payload)| {
            (flags & connect::END_STREAM_FLAG == 0)
                .then(|| ri::RunInferenceServerMessage::decode(payload).unwrap())
        })
        .filter_map(|message| message.message)
        .collect::<Vec<_>>();
    assert!(messages
        .iter()
        .any(|message| matches!(message, Server::RunReady(_))));
    assert!(messages.iter().any(|message| {
        matches!(
            message,
            Server::InvocationResponse(reply)
                if reply.invocation_id == "invocation-protocol"
        )
    }));
    assert!(
        messages.iter().any(|message| {
            matches!(
                message,
                Server::InvocationEnd(end)
                    if end.invocation_id == "invocation-protocol" && end.error.is_none()
            )
        }),
        "{messages:?}"
    );
}
