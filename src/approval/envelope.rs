use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use serde::Deserialize;

use super::error::ApprovalError;

/// 서명 확인 전에 해석하는 것은 이 봉투뿐이다. payload는 문자열로만 들고 있는다.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Envelope {
    pub v: u64,
    pub key_id: String,
    pub payload: String,
    pub sig: String,
}

pub(super) fn parse(bytes: &[u8]) -> Result<Envelope, ApprovalError> {
    super::json::parse(bytes).map_err(ApprovalError::MalformedEnvelope)
}

/// 무패딩 base64url만 받는다. 패딩과 비정규 꼬리 비트는 거부한다.
fn decode_strict(s: &str) -> Result<Vec<u8>, base64::DecodeError> {
    URL_SAFE_NO_PAD.decode(s)
}

pub(super) fn decode_payload(s: &str) -> Result<Vec<u8>, ApprovalError> {
    decode_strict(s).map_err(|e| ApprovalError::MalformedEnvelope(format!("payload base64: {e}")))
}

pub(super) fn decode_sig(s: &str) -> Result<[u8; 64], ApprovalError> {
    let raw = decode_strict(s).map_err(|_| ApprovalError::MalformedSignature)?;
    raw.try_into()
        .map_err(|_| ApprovalError::MalformedSignature)
}

/// 설정의 공개 키 해석에도 같은 규칙을 쓴다.
pub(crate) fn decode_key_bytes(s: &str) -> Option<Vec<u8>> {
    decode_strict(s).ok()
}
