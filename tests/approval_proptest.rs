//! 적대적 입력에서 패닉하지 않고 거부하는지 확인하는 무작위 테스트.

mod common;

use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD as B64;
use bot_guard::approval::{Approval, ApprovalError, verify};
use proptest::prelude::*;

const NOW: i64 = 1_800_000_010;

fn valid_payload() -> String {
    r#"{"proposal_id":"p-1","action":"create_issue","target":"t","reason":"","bound_sha":"","approvers":["alice"],"approved_at":1800000000,"expires_at":1800003600,"nonce":"00112233445566778899aabbccddeeff","traceparent":""}"#.to_string()
}

proptest! {
    #[test]
    fn 임의_바이트는_패닉_없이_거부(bytes in proptest::collection::vec(any::<u8>(), 0..20 * 1024)) {
        prop_assert!(verify(&bytes, &common::cfg(1), NOW).is_err());
    }

    #[test]
    fn payload_한_바이트를_바꾸면_서명_오류(pos in any::<prop::sample::Index>(), delta in 1u8..=255) {
        let mut payload = valid_payload().into_bytes();
        let valid_sig = common::sign_bytes(&payload);
        let i = pos.index(payload.len());
        payload[i] ^= delta;
        let env = format!(
            r#"{{"v":1,"key_id":"{}","payload":"{}","sig":"{}"}}"#,
            common::KEY_ID,
            B64.encode(&payload),
            B64.encode(valid_sig)
        );
        prop_assert_eq!(verify(env.as_bytes(), &common::cfg(1), NOW), Err(ApprovalError::BadSignature));
    }

    #[test]
    fn 봉투_필드에_임의_문자열(key_id in ".*", payload in ".*", sig in ".*") {
        let env = serde_json::json!({"v": 1, "key_id": key_id, "payload": payload, "sig": sig}).to_string();
        prop_assert!(verify(env.as_bytes(), &common::cfg(1), NOW).is_err());
    }

    #[test]
    fn 유효_범위_왕복(
        proposal_id in "[a-zA-Z0-9_-]{1,128}",
        action in "[a-z][a-z0-9_]{0,63}",
        target in "[ -~]{1,200}",
        reason in "[ -~]{0,200}",
        sha in prop_oneof![Just(String::new()), "[0-9a-f]{40}", "[0-9a-f]{64}"],
        approvers in proptest::collection::btree_set("[a-z]{1,20}", 1..=16),
        approved_at in 1i64..2_000_000_000,
        ttl in 1i64..=86400,
        nonce in "[0-9a-f]{32}",
    ) {
        let approval = Approval {
            proposal_id, action, target, reason, bound_sha: sha,
            approvers: approvers.into_iter().collect(),
            approved_at, expires_at: approved_at + ttl, nonce, traceparent: String::new(),
        };
        let payload = serde_json::json!({
            "proposal_id": approval.proposal_id, "action": approval.action,
            "target": approval.target, "reason": approval.reason,
            "bound_sha": approval.bound_sha, "approvers": approval.approvers,
            "approved_at": approval.approved_at, "expires_at": approval.expires_at,
            "nonce": approval.nonce, "traceparent": approval.traceparent,
        }).to_string();
        let got = verify(&common::sign(payload.as_bytes()), &common::cfg(1), approved_at + 1);
        prop_assert_eq!(got.map(|v| v.approval), Ok(approval));
    }
}
