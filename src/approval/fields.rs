use super::Approval;
use super::error::ApprovalError;

fn bad(field: &'static str, reason: &'static str) -> ApprovalError {
    ApprovalError::InvalidField { field, reason }
}

fn has_control(s: &str) -> bool {
    s.chars().any(char::is_control)
}

fn is_lower_hex(s: &str) -> bool {
    s.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

fn valid_action(s: &str) -> bool {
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

/// payload 필드 규칙(설계 「승인 문서 형식 v1」 표). 시각 비교(현재 시각)는 여기서 하지 않는다.
pub(super) fn check(a: &Approval, max_ttl_secs: i64) -> Result<(), ApprovalError> {
    if a.proposal_id.is_empty() || a.proposal_id.len() > 128 || has_control(&a.proposal_id) {
        return Err(bad("proposal_id", "length_or_control"));
    }
    if !valid_action(&a.action) {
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
    Ok(())
}
