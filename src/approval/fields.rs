use super::error::ApprovalError;
use super::{Approval, CARD_TEMPLATE, MAX_ATTACHMENT_BYTES, MAX_SAFE_INT, ParamValue};

pub(crate) const POLICY_PREFIX: &str = "policy:";
/// 정책 승인을 받는 유일한 액션. 설정으로 늘리지 않는다.
const POLICY_ACTION: &str = "post_review_comment";

fn bad(field: &'static str, reason: &'static str) -> ApprovalError {
    ApprovalError::InvalidField { field, reason }
}

pub(crate) fn has_control(s: &str) -> bool {
    s.chars().any(char::is_control)
}

pub(crate) fn is_lower_hex(s: &str) -> bool {
    s.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

/// `action`과 `params` 키의 이름 규칙.
pub(super) fn valid_name(s: &str) -> bool {
    let b = s.as_bytes();
    !b.is_empty()
        && b.len() <= 64
        && b[0].is_ascii_lowercase()
        && b.iter()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || *c == b'_')
}

fn valid_traceparent(s: &str) -> bool {
    let parts: Vec<&str> = s.split('-').collect();
    matches!(parts.as_slice(), ["00", trace, span, flags]
        if trace.len() == 32 && is_lower_hex(trace)
            && span.len() == 16 && is_lower_hex(span)
            && flags.len() == 2 && is_lower_hex(flags))
}

/// payload 필드 규칙(README 「승인 문서 형식 v2」 표). 시각 비교(현재 시각)는 여기서 하지 않는다.
pub(super) fn check(a: &Approval, max_ttl_secs: i64) -> Result<(), ApprovalError> {
    if a.proposal_id.is_empty() || a.proposal_id.len() > 128 || has_control(&a.proposal_id) {
        return Err(bad("proposal_id", "length_or_control"));
    }
    if !valid_name(&a.action) {
        return Err(bad("action", "format"));
    }
    if a.target.is_empty() || a.target.len() > 1024 || has_control(&a.target) {
        return Err(bad("target", "length_or_control"));
    }
    if a.reason.len() > 4096 {
        return Err(bad("reason", "length"));
    }
    if !(a.bound_sha.is_empty()
        || (matches!(a.bound_sha.len(), 40 | 64) && is_lower_hex(&a.bound_sha)))
    {
        return Err(bad("bound_sha", "format"));
    }
    if a.approvers.is_empty() || a.approvers.len() > 16 {
        return Err(bad("approvers", "count"));
    }
    for who in &a.approvers {
        if who.is_empty() || who.len() > 128 || has_control(who) {
            return Err(bad("approvers", "length_or_control"));
        }
        // 실행 기록의 `bot.approved_by`가 이름을 쉼표로 이어 적는다
        if who.contains(',') {
            return Err(bad("approvers", "comma"));
        }
    }
    let mut seen: Vec<&str> = a.approvers.iter().map(String::as_str).collect();
    seen.sort_unstable();
    if seen.windows(2).any(|w| w[0] == w[1]) {
        return Err(bad("approvers", "duplicate"));
    }
    if a.approved_at <= 0 {
        return Err(bad("approved_at", "not_positive"));
    }
    if a.expires_at <= a.approved_at {
        return Err(bad("expires_at", "not_after_approved_at"));
    }
    match a.approved_at.checked_add(max_ttl_secs) {
        Some(limit) if a.expires_at <= limit => {}
        _ => return Err(bad("expires_at", "exceeds_max_ttl")),
    }
    if a.nonce.len() != 32 || !is_lower_hex(&a.nonce) {
        return Err(bad("nonce", "format"));
    }
    if !(a.traceparent.is_empty() || valid_traceparent(&a.traceparent)) {
        return Err(bad("traceparent", "format"));
    }
    if a.action_type_version.len() != 16 || !is_lower_hex(&a.action_type_version) {
        return Err(bad("action_type_version", "format"));
    }
    check_params(a)?;
    check_attachments(a)?;
    if a.card_template != CARD_TEMPLATE {
        return Err(bad("card_template", "unsupported"));
    }
    if a.card_sha256.len() != 64 || !is_lower_hex(&a.card_sha256) {
        return Err(bad("card_sha256", "format"));
    }
    check_policy(a)
}

fn check_params(a: &Approval) -> Result<(), ApprovalError> {
    if a.params.len() > 32 {
        return Err(bad("params", "count"));
    }
    for (name, value) in &a.params {
        if !valid_name(name) {
            return Err(bad("params", "name"));
        }
        match value {
            ParamValue::Text(s) if s.len() > 8192 => return Err(bad("params", "length")),
            ParamValue::Int(n) if !(-MAX_SAFE_INT..=MAX_SAFE_INT).contains(n) => {
                return Err(bad("params", "int_range"));
            }
            ParamValue::List(items) => check_list(items)?,
            _ => {}
        }
    }
    Ok(())
}

fn check_list(items: &[String]) -> Result<(), ApprovalError> {
    if !(1..=32).contains(&items.len()) {
        return Err(bad("params", "list_count"));
    }
    for (i, item) in items.iter().enumerate() {
        if item.is_empty() || item.len() > 1024 || has_control(item) {
            return Err(bad("params", "list_item"));
        }
        if items[..i].contains(item) {
            return Err(bad("params", "list_duplicate"));
        }
    }
    Ok(())
}

/// 경로 구분자를 쓸 수 없고 점으로 시작할 수 없다.
fn valid_attachment_name(s: &str) -> bool {
    let b = s.as_bytes();
    !b.is_empty()
        && b.len() <= 128
        && b[0].is_ascii_alphanumeric()
        && b.iter()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'.' | b'_' | b'-'))
}

fn check_attachments(a: &Approval) -> Result<(), ApprovalError> {
    if a.attachments.len() > 8 {
        return Err(bad("attachments", "count"));
    }
    for (i, item) in a.attachments.iter().enumerate() {
        if !valid_attachment_name(&item.name) {
            return Err(bad("attachments", "name"));
        }
        if a.attachments[..i].iter().any(|prev| prev.name == item.name) {
            return Err(bad("attachments", "duplicate"));
        }
        if item.sha256.len() != 64 || !is_lower_hex(&item.sha256) {
            return Err(bad("attachments", "sha256"));
        }
        if !(1..=MAX_ATTACHMENT_BYTES).contains(&item.size) {
            return Err(bad("attachments", "size"));
        }
    }
    Ok(())
}

/// `policy:` 승인자는 혼자여야 하고, 허용 액션의 `policy:<action>@<version>`과 같아야 한다.
fn check_policy(a: &Approval) -> Result<(), ApprovalError> {
    if !a.approvers.iter().any(|w| w.starts_with(POLICY_PREFIX)) {
        return Ok(());
    }
    let expected = format!("{POLICY_PREFIX}{}@{}", a.action, a.action_type_version);
    if a.approvers.len() != 1 || a.action != POLICY_ACTION || a.approvers[0] != expected {
        return Err(bad("approvers", "policy"));
    }
    Ok(())
}
