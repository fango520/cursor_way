//! HTTP transports used by Grok Build's native RunInference protocol.

use std::convert::Infallible;

use axum::{
    body::{Body, Bytes},
    http::{header, HeaderValue, Request, Response, StatusCode},
};
use bytes::{Buf, BytesMut};
use futures_util::StreamExt;
use prost::Message;

use crate::{
    cursor::{
        inference::http1_session::{InferenceHttpSession, PollItem},
        protocol::events,
        protocol::{
            connect,
            proto::{
                agent::v1 as agent,
                aiserver::v1 as ai,
                run_inference::v1::{self as ri},
            },
        },
        transport::TransportRegistry,
    },
    Error, Result,
};

pub(crate) async fn run_inference(
    registry: &TransportRegistry,
    request: Request<Body>,
) -> Result<Response<Body>> {
    let request_id = request
        .headers()
        .get("x-request-id")
        .and_then(|value| value.to_str().ok())
        .filter(|value| !value.trim().is_empty())
        .map(str::to_owned)
        .unwrap_or_else(|| uuid::Uuid::new_v4().to_string());
    let request_id = valid_request_id(&request_id)?.to_owned();
    let session = registry
        .inference_sessions()
        .get(&request_id, true, Some(registry))
        .await?
        .ok_or_else(|| Error::RunNotFound(request_id.clone()))?;
    session.start().await;
    let lease = session.output().claim_sse()?;
    tokio::spawn(read_client_stream(request.into_body(), session.clone()));
    Ok(stream_response(
        lease,
        "http2_run_inference",
        StatusCode::OK,
    ))
}

pub(crate) async fn run_inference_sse(
    registry: &TransportRegistry,
    request: Request<Body>,
) -> Result<Response<Body>> {
    let (parts, body) = request.into_parts();
    let payload: ai::BidiRequestId = connect::decode_unary(
        &axum::body::to_bytes(body, usize::MAX)
            .await
            .map_err(|error| Error::Protocol(format!("读取 RunInferenceSSE 请求失败: {error}")))?,
    )?;
    let request_id = valid_request_id(&payload.request_id)?;
    let session = registry
        .inference_sessions()
        .get(request_id, true, Some(registry))
        .await?
        .ok_or_else(|| Error::RunNotFound(request_id.to_owned()))?;
    session.start().await;
    let lease = session.output().claim_sse()?;
    let mut response = stream_response(lease, "http1_sse", StatusCode::OK);
    copy_transport_headers(&parts.headers, response.headers_mut());
    Ok(response)
}

pub(crate) async fn run_inference_poll(
    registry: &TransportRegistry,
    request: Request<Body>,
) -> Result<Response<Body>> {
    let (parts, body) = request.into_parts();
    let payload: ai::BidiPollRequest = connect::decode_unary(
        &axum::body::to_bytes(body, usize::MAX)
            .await
            .map_err(|error| Error::Protocol(format!("读取 RunInferencePoll 请求失败: {error}")))?,
    )?;
    let request_id = payload
        .request_id
        .as_ref()
        .ok_or_else(|| Error::Protocol("推理 Poll 缺少 request_id。".into()))?;
    let request_id = valid_request_id(&request_id.request_id)?;
    let session = registry
        .inference_sessions()
        .get(request_id, true, Some(registry))
        .await?
        .ok_or_else(|| Error::RunNotFound(request_id.to_owned()))?;
    session.start().await;
    let mut poll = session
        .output()
        .poll(payload.start_request.unwrap_or(false))
        .await?;
    let body = Body::from_stream(async_stream::stream! {
        while let Some(item) = poll.next() {
            yield encode_poll_item(item);
        }
    });
    let mut response = Response::new(body);
    *response.status_mut() = StatusCode::OK;
    response.headers_mut().insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("application/connect+proto"),
    );
    response
        .headers_mut()
        .insert("connect-protocol-version", HeaderValue::from_static("1"));
    response.headers_mut().insert(
        "x-cursor-agent-transport-mode",
        HeaderValue::from_static("http1_poll"),
    );
    copy_transport_headers(&parts.headers, response.headers_mut());
    Ok(response)
}

pub(crate) async fn agent_run_poll(
    registry: &TransportRegistry,
    request: Request<Body>,
) -> Result<Response<Body>> {
    let (parts, body) = request.into_parts();
    let payload: agent::BidiPollRequest = connect::decode_unary(
        &axum::body::to_bytes(body, usize::MAX)
            .await
            .map_err(|error| Error::Protocol(format!("读取 Agent Poll 请求失败: {error}")))?,
    )?;
    let request_id = payload
        .request_id
        .as_ref()
        .ok_or_else(|| Error::Protocol("Agent Poll 缺少 request_id。".into()))?;
    let request_id = valid_request_id(&request_id.request_id)?;
    let handle = registry.get_or_create(request_id).await?;
    let start = payload.start_request.unwrap_or(false);
    let poll = handle
        .poll_output(start)
        .await
        .ok_or_else(|| Error::Protocol("当前 Agent 会话已有下行连接。".into()))?;
    let body = async_stream::stream! {
        let mut seqno = poll.seqno;
        if poll.heartbeat {
            let response = agent::BidiPollResponse {
                seqno,
                data: hex::encode(events::heartbeat().encode_to_vec()),
                eof: None,
            };
            yield Ok::<Bytes, Error>(connect::encode_message(&response)?);
            return;
        }
        for frame in poll.frames {
            for (flags, payload) in connect::decode_frames(&frame)? {
                if flags & connect::END_STREAM_FLAG != 0 {
                    let response = agent::BidiPollResponse {
                        seqno,
                        data: String::new(),
                        eof: Some(true),
                    };
                    yield Ok::<Bytes, Error>(connect::encode_message(&response)?);
                    return;
                }
                let response = agent::BidiPollResponse {
                    seqno,
                    data: hex::encode(payload),
                    eof: None,
                };
                seqno = seqno.saturating_add(1);
                yield Ok::<Bytes, Error>(connect::encode_message(&response)?);
            }
        }
        if poll.eof {
            let response = agent::BidiPollResponse {
                seqno,
                data: String::new(),
                eof: Some(true),
            };
            yield Ok::<Bytes, Error>(connect::encode_message(&response)?);
        }
    };
    let mut response = Response::new(Body::from_stream(body));
    *response.status_mut() = StatusCode::OK;
    response.headers_mut().insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("application/proto"),
    );
    response
        .headers_mut()
        .insert("connect-protocol-version", HeaderValue::from_static("1"));
    response.headers_mut().insert(
        "x-cursor-agent-transport-mode",
        HeaderValue::from_static("http1_poll"),
    );
    copy_transport_headers(&parts.headers, response.headers_mut());
    Ok(response)
}

fn stream_response(
    mut lease: crate::cursor::inference::http1_session::InferenceSseLease,
    mode: &'static str,
    status: StatusCode,
) -> Response<Body> {
    let body = async_stream::stream! {
        while let Some(payload) = lease.next().await {
            yield Ok::<Bytes, Infallible>(connect::encode_message_bytes(&payload));
        }
        yield Ok::<Bytes, Infallible>(connect::encode_end_stream());
    };
    let mut response = Response::new(Body::from_stream(body));
    *response.status_mut() = status;
    response.headers_mut().insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static(if mode == "http1_sse" {
            "text/event-stream"
        } else {
            "application/connect+proto"
        }),
    );
    response
        .headers_mut()
        .insert("connect-protocol-version", HeaderValue::from_static("1"));
    response.headers_mut().insert(
        "x-cursor-agent-transport-mode",
        HeaderValue::from_static(mode),
    );
    response
}

fn encode_poll_item(item: PollItem) -> Result<Bytes> {
    let response = ai::BidiPollResponse {
        seqno: item.seqno,
        data: item.data.map(hex::encode).unwrap_or_default(),
        eof: item.eof.then_some(true),
    };
    connect::encode_message(&response)
}

fn valid_request_id(value: &str) -> Result<&str> {
    let value = value.trim();
    if value.is_empty() || value.len() > 256 || value.chars().any(char::is_control) {
        return Err(Error::Protocol("推理 request_id 无效。".into()));
    }
    Ok(value)
}

fn copy_transport_headers(source: &axum::http::HeaderMap, target: &mut axum::http::HeaderMap) {
    if let Some(value) = source.get("x-request-id") {
        target.insert("x-request-id", value.clone());
    }
}

async fn read_client_stream(body: Body, session: std::sync::Arc<InferenceHttpSession>) {
    let mut stream = body.into_data_stream();
    let mut buffer = BytesMut::new();
    while let Some(chunk) = stream.next().await {
        let Ok(chunk) = chunk else {
            session.cancel();
            return;
        };
        buffer.extend_from_slice(&chunk);
        loop {
            if buffer.len() < 5 {
                break;
            }
            let flags = buffer[0];
            let length = u32::from_be_bytes([buffer[1], buffer[2], buffer[3], buffer[4]]) as usize;
            if flags & !connect::END_STREAM_FLAG != 0
                || length > crate::cursor::inference::MAX_MESSAGE_BYTES
            {
                session.cancel();
                return;
            }
            if buffer.len() < 5 + length {
                break;
            }
            buffer.advance(5);
            let payload = buffer.split_to(length).freeze();
            if flags & connect::END_STREAM_FLAG != 0 {
                session.half_close().await;
                return;
            }
            let Ok(message) = ri::RunInferenceClientMessage::decode(payload) else {
                session.cancel();
                return;
            };
            let seqno = i64::try_from(message.append_seq).unwrap_or(i64::MAX);
            let Some(message) = message.message else {
                session.cancel();
                return;
            };
            if session.append(seqno, message).await.is_err() {
                session.cancel();
                return;
            }
        }
        if buffer.len() > crate::cursor::inference::MAX_MESSAGE_BYTES + 5 {
            session.cancel();
            return;
        }
    }
    if !buffer.is_empty() {
        session.cancel();
    } else {
        session.half_close().await;
    }
}
