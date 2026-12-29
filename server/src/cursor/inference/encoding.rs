//! Decodes complete RunInference requests before they enter the shared projection.
use std::io::Read;

use prost::Message;

use super::MAX_MESSAGE_BYTES;
use crate::{
    cursor::protocol::proto::run_inference::v1::{
        InferenceStreamRequest, RunInferenceCompressedRequest, RunInferenceRequestEncoding,
    },
    Error, Result,
};

pub(super) async fn decompress(
    compressed: RunInferenceCompressedRequest,
) -> Result<InferenceStreamRequest> {
    tokio::task::spawn_blocking(move || decode(compressed))
        .await
        .map_err(|_| invalid())?
}

fn invalid() -> Error {
    Error::Protocol("压缩的模型请求损坏或长度不符，请重试。".into())
}

fn decode(compressed: RunInferenceCompressedRequest) -> Result<InferenceStreamRequest> {
    let expected = compressed.decoded_size as usize;
    if expected > MAX_MESSAGE_BYTES {
        return Err(invalid());
    }
    // A missing size is zero on the wire. Bound actual output independently
    // and read one extra byte to detect truncated or understated payloads.
    let limit = if expected == 0 {
        MAX_MESSAGE_BYTES
    } else {
        expected
    };
    let bytes = compressed.data.as_slice();
    let reader: Box<dyn Read + '_> = match compressed.encoding() {
        RunInferenceRequestEncoding::Gzip => Box::new(flate2::read::MultiGzDecoder::new(bytes)),
        RunInferenceRequestEncoding::Zstd => {
            let mut decoder =
                zstd::stream::read::Decoder::with_buffer(bytes).map_err(|_| invalid())?;
            decoder
                .window_log_max(MAX_MESSAGE_BYTES.ilog2())
                .map_err(|_| invalid())?;
            Box::new(decoder)
        }
        RunInferenceRequestEncoding::Unspecified => {
            return Err(Error::Protocol("不支持此推理请求的压缩格式。".into()));
        }
    };
    let mut decoded = Vec::new();
    reader
        .take(limit as u64 + 1)
        .read_to_end(&mut decoded)
        .map_err(|_| invalid())?;
    if decoded.is_empty() || decoded.len() > limit || (expected != 0 && decoded.len() != expected) {
        return Err(invalid());
    }
    InferenceStreamRequest::decode(decoded.as_slice()).map_err(|_| invalid())
}
