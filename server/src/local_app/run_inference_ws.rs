//! Negotiates and multiplexes RunInference on the existing local proxy.
use std::{collections::HashMap, time::Duration};

use futures_util::{SinkExt, StreamExt};
use hudsucker::{
    hyper::{
        header::{HeaderValue, SEC_WEBSOCKET_PROTOCOL},
        Method, Request, Response, StatusCode,
    },
    hyper_util::rt::TokioIo,
    tokio_tungstenite::{
        tungstenite::{protocol::WebSocketConfig, Message as WsMessage},
        WebSocketStream,
    },
    Body,
};
use prost::Message as _;
use tokio::{sync::mpsc, task::JoinSet, time::timeout};
use tokio_util::sync::CancellationToken;

use super::{CursorCaptureDiagnostics, CursorCaptureFields, CursorCaptureStage};
use crate::cursor::{
    inference::{serve_run, RunEvent, RunInput, MAX_MESSAGE_BYTES},
    protocol::{
        connect,
        proto::run_inference::v1::{
            self as ri, agent_web_socket_client_frame::Frame as ClientFrame,
            agent_web_socket_server_frame::Frame as ServerFrame,
            run_inference_server_message::Message as ServerMessage,
        },
    },
    TransportRegistry,
};

pub(super) const PATH: &str = "/agent/v1/run";
const PROTOCOL: &str = "cursor-run-inference-preconnect-v1";
const MAX_RUNS: usize = 16;

type Socket = WebSocketStream<TokioIo<hudsucker::hyper::upgrade::Upgraded>>;

pub(super) fn matches(request: &Request<Body>) -> bool {
    request.method() == Method::GET
        && request.uri().path() == PATH
        && hyper_tungstenite::is_upgrade_request(request)
        && request
            .headers()
            .get_all(SEC_WEBSOCKET_PROTOCOL)
            .iter()
            .any(|value| {
                value
                    .to_str()
                    .is_ok_and(|value| value.split(',').any(|name| name.trim() == PROTOCOL))
            })
}

pub(super) fn upgrade(
    request: &mut Request<Body>,
    registry: TransportRegistry,
    shutdown: CancellationToken,
    capture: CursorCaptureDiagnostics,
    connection_id: String,
) -> Response<Body> {
    let config = WebSocketConfig::default()
        .max_message_size(Some(MAX_MESSAGE_BYTES))
        .max_frame_size(Some(MAX_MESSAGE_BYTES));
    let (mut response, socket) = match hyper_tungstenite::upgrade(request, Some(config)) {
        Ok(upgrade) => upgrade,
        Err(error) => {
            tracing::debug!(%error, "invalid RunInference WebSocket handshake");
            let mut response = Response::new(Body::empty());
            *response.status_mut() = StatusCode::BAD_REQUEST;
            return response;
        }
    };
    response
        .headers_mut()
        .insert(SEC_WEBSOCKET_PROTOCOL, HeaderValue::from_static(PROTOCOL));
    tokio::spawn(async move {
        if let Ok(Ok(socket)) = timeout(Duration::from_secs(10), socket).await {
            serve_socket(socket, registry, shutdown, capture, connection_id).await;
        }
    });
    response.map(Body::from)
}

struct RunHandle {
    identity: ri::AgentWebSocketRunIdentity,
    input: Option<mpsc::Sender<RunInput>>,
    cancellation: CancellationToken,
    last_inbound: Option<u64>,
    next_outbound: u64,
}

impl RunHandle {
    fn enqueue(&mut self, frame: ri::AgentWebSocketClientMessage) -> Result<(), ()> {
        let Some(input) = &self.input else {
            return Ok(());
        };
        match self.last_inbound {
            Some(last) if frame.sequence <= last => return Ok(()),
            Some(last) if frame.sequence != last + 1 => return Err(()),
            None if frame.sequence > 1 => return Err(()),
            _ => {}
        }
        self.last_inbound = Some(frame.sequence);
        let message = decode::<ri::RunInferenceClientMessage>(&frame.message)?;
        if let Some(message) = message.message {
            match input.try_send(RunInput {
                seq: frame.sequence,
                message,
            }) {
                Ok(()) | Err(mpsc::error::TrySendError::Closed(_)) => {}
                Err(mpsc::error::TrySendError::Full(_)) => return Err(()),
            }
        }
        Ok(())
    }
}

async fn serve_socket(
    mut socket: Socket,
    registry: TransportRegistry,
    shutdown: CancellationToken,
    capture: CursorCaptureDiagnostics,
    connection_id: String,
) {
    let mut runs = HashMap::<String, RunHandle>::new();
    let mut workers = JoinSet::new();
    let (output, mut events) = mpsc::channel(32);
    let mut hello = false;
    loop {
        let mut completed_invocation = None;
        let frame = tokio::select! {
            () = shutdown.cancelled() => break,
            Some(result) = workers.join_next(), if !workers.is_empty() => {
                if let Err(error) = result {
                    tracing::warn!(%error, "RunInference worker stopped unexpectedly");
                    break;
                }
                continue;
            }
            Some(event) = events.recv() => {
                match event {
                    RunEvent::Message(run_id, mut message) => {
                        let Some(run) = runs.get_mut(&run_id) else { continue };
                        let sequence = run.next_outbound;
                        run.next_outbound += 1;
                        message.seq = sequence;
                        if let Some(ServerMessage::InvocationEnd(end)) = &message.message {
                            completed_invocation = Some(end.error.is_none());
                        }
                        ServerFrame::ServerMessage(ri::AgentWebSocketServerMessage {
                            run_id,
                            sequence,
                            message: message.encode_to_vec(),
                        })
                    }
                    RunEvent::End(run_id, status) => {
                        let Some(run) = runs.remove(&run_id) else { continue };
                        end(run.identity, status.code, status.message)
                    }
                }
            }
            message = socket.next() => {
                let Some(Ok(message)) = message else { break };
                let data = match message {
                    WsMessage::Binary(data) => data,
                    WsMessage::Close(_) | WsMessage::Text(_) => break,
                    _ => continue,
                };
                let Ok(frame) = decode::<ri::AgentWebSocketClientFrame>(&data) else { break };
                match frame.frame {
                    Some(ClientFrame::Hello(hi)) if !hello && hi.protocol_version == 1 => {
                        hello = true;
                        ServerFrame::Hello(hi)
                    }
                    Some(ClientFrame::Hello(_)) => break,
                    _ if !hello => break,
                    Some(ClientFrame::RunStart(start)) => {
                        let Some(identity) = start.identity else { break };
                        if !valid_id(&identity.run_id) || !valid_id(&identity.request_id) {
                            break;
                        }
                        if runs.get(&identity.run_id).is_some_and(|run| run.identity == identity) {
                            continue;
                        }
                        // A conflicting start belongs to the rejected request, not
                        // the other in-flight invocations sharing this socket.
                        if runs.contains_key(&identity.run_id)
                            || runs.values().any(|run| run.identity.request_id == identity.request_id)
                        {
                            end(identity, 3, "请求标识已在使用，请重试。")
                        } else if runs.len() >= MAX_RUNS {
                            end(identity, 8, "同时运行的对话过多，请等待当前对话完成。")
                        } else {
                            let cancellation = shutdown.child_token();
                            let (input, receiver) = mpsc::channel(4);
                            workers.spawn(serve_run(
                                registry.clone(),
                                identity.clone(),
                                receiver,
                                output.clone(),
                                cancellation.clone(),
                            ));
                            runs.insert(identity.run_id.clone(), RunHandle {
                                identity: identity.clone(),
                                input: Some(input),
                                cancellation,
                                last_inbound: None,
                                next_outbound: 0,
                            });
                            ServerFrame::RunAccepted(ri::AgentWebSocketRunAccepted {
                                identity: Some(identity),
                            })
                        }
                    }
                    Some(ClientFrame::ClientMessage(message)) => {
                        if let Some(run) = runs.get_mut(&message.run_id) {
                            if run.enqueue(message).is_err() {
                                run.input.take();
                                run.cancellation.cancel();
                            }
                        }
                        continue;
                    }
                    Some(ClientFrame::HalfClose(close)) => {
                        if let Some(run) = runs.get_mut(&close.run_id) {
                            run.input.take();
                        }
                        continue;
                    }
                    Some(ClientFrame::CancelRun(cancel)) => {
                        if let Some(run) = runs.get_mut(&cancel.run_id) {
                            run.cancellation.cancel();
                        }
                        continue;
                    }
                    None => continue,
                }
            }
        };
        let bytes = ri::AgentWebSocketServerFrame { frame: Some(frame) }.encode_to_vec();
        tokio::select! {
            () = shutdown.cancelled() => break,
            result = timeout(Duration::from_secs(10), socket.send(WsMessage::Binary(bytes.into()))) => {
                if !matches!(result, Ok(Ok(()))) {
                    break;
                }
            }
        }
        if let Some(success) = completed_invocation {
            capture.record(
                CursorCaptureStage::WebSocketInvocationCompleted,
                CursorCaptureFields {
                    request_id: Some(&connection_id),
                    path: Some(PATH),
                    route: Some("local_run_inference"),
                    detail: Some(if success { "completed" } else { "failed" }),
                    ..Default::default()
                },
            );
        }
    }
    workers.shutdown().await;
}

fn valid_id(value: &str) -> bool {
    !value.is_empty() && value.len() <= 256 && !value.chars().any(char::is_control)
}

fn end(identity: ri::AgentWebSocketRunIdentity, code: i32, message: &str) -> ServerFrame {
    let mut trailers = vec![ri::AgentWebSocketHeader {
        name: "grpc-status".into(),
        value: code.to_string(),
    }];
    if !message.is_empty() {
        let encoded: String = url::form_urlencoded::byte_serialize(message.as_bytes()).collect();
        trailers.push(ri::AgentWebSocketHeader {
            name: "grpc-message".into(),
            value: encoded.replace('+', "%20"),
        });
    }
    ServerFrame::RunEnd(ri::AgentWebSocketRunEnd {
        identity: Some(identity),
        trailers,
    })
}

fn decode<T: prost::Message + Default>(data: &[u8]) -> Result<T, ()> {
    // A bare protobuf cannot begin with tag zero. Some clients wrap their
    // protobuf in a single uncompressed Connect envelope instead.
    if data.first() == Some(&0) {
        let frames = connect::decode_frames(data).map_err(|_| ())?;
        let [(0, payload)] = frames.as_slice() else {
            return Err(());
        };
        T::decode(payload.as_ref()).map_err(|_| ())
    } else {
        T::decode(data).map_err(|_| ())
    }
}
