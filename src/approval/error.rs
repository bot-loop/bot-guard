use std::fmt;

/// 승인 문서 검증 실패. 모든 변형은 실행 거부로 처리한다.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ApprovalError {
    TooLarge {
        len: usize,
    },
    MalformedEnvelope(String),
    UnsupportedVersion(u64),
    UnknownKey(String),
    MalformedSignature,
    BadSignature,
    MalformedPayload(String),
    InvalidField {
        field: &'static str,
        reason: &'static str,
    },
    NotYetValid {
        approved_at: i64,
        now: i64,
    },
    Expired {
        expires_at: i64,
        now: i64,
    },
    TooFewApprovers {
        got: usize,
        need: usize,
    },
    UnknownActionType {
        action: String,
        version: String,
    },
    CardMismatch,
}

impl ApprovalError {
    /// 벡터 파일과 기록에 쓰는 고정 코드.
    pub fn code(&self) -> &'static str {
        match self {
            Self::TooLarge { .. } => "too_large",
            Self::MalformedEnvelope(_) => "malformed_envelope",
            Self::UnsupportedVersion(_) => "unsupported_version",
            Self::UnknownKey(_) => "unknown_key",
            Self::MalformedSignature => "malformed_signature",
            Self::BadSignature => "bad_signature",
            Self::MalformedPayload(_) => "malformed_payload",
            Self::InvalidField { .. } => "invalid_field",
            Self::NotYetValid { .. } => "not_yet_valid",
            Self::Expired { .. } => "expired",
            Self::TooFewApprovers { .. } => "too_few_approvers",
            Self::UnknownActionType { .. } => "unknown_action_type",
            Self::CardMismatch => "card_mismatch",
        }
    }
}

impl fmt::Display for ApprovalError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::TooLarge { len } => write!(f, "승인 문서가 너무 큽니다({len}바이트)"),
            Self::MalformedEnvelope(why) => {
                write!(f, "승인 문서 봉투를 해석하지 못했습니다: {why}")
            }
            Self::UnsupportedVersion(v) => write!(f, "지원하지 않는 승인 문서 버전입니다({v})"),
            Self::UnknownKey(id) => write!(f, "설정에 없는 서명 키입니다({id})"),
            Self::MalformedSignature => write!(f, "서명 형식이 올바르지 않습니다"),
            Self::BadSignature => write!(f, "서명이 맞지 않습니다"),
            Self::MalformedPayload(why) => write!(f, "승인 내용을 해석하지 못했습니다: {why}"),
            Self::InvalidField { field, reason } => {
                write!(f, "승인 내용의 {field} 값이 올바르지 않습니다({reason})")
            }
            Self::NotYetValid { approved_at, now } => {
                write!(
                    f,
                    "승인 시각이 아직 오지 않았습니다(승인 {approved_at}, 현재 {now})"
                )
            }
            Self::Expired { expires_at, now } => {
                write!(f, "승인이 만료되었습니다(만료 {expires_at}, 현재 {now})")
            }
            Self::TooFewApprovers { got, need } => {
                write!(f, "승인자가 부족합니다({got}명, 필요 {need}명)")
            }
            Self::UnknownActionType { action, version } => {
                write!(f, "고정한 액션 정의가 없습니다({action}@{version})")
            }
            Self::CardMismatch => write!(f, "승인자가 본 카드와 승인 내용이 다릅니다"),
        }
    }
}

impl std::error::Error for ApprovalError {}
