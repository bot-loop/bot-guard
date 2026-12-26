//! 적대적 입력에서 패닉하지 않고 거부하는지 확인하는 무작위 테스트.

mod common;

use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD as B64;
use bot_guard::approval::{
    ActionDef, ActionDefs, Approval, ApprovalError, Attachment, MAX_ATTACHMENT_BYTES, MAX_SAFE_INT,
    ParamDef, ParamValue, card_canonical, verify,
};
use proptest::prelude::*;
use serde_json::Value;

const NOW: i64 = 1_800_000_010;

fn valid_payload() -> String {
    r#"{"proposal_id":"p-1","action":"create_issue","target":"t","reason":"","bound_sha":"","approvers":["alice"],"approved_at":1800000000,"expires_at":1800003600,"nonce":"00112233445566778899aabbccddeeff","traceparent":"","action_type_version":"0123456789abcdef","params":{},"attachments":[],"card_template":1,"card_sha256":"0000000000000000000000000000000000000000000000000000000000000000"}"#.to_string()
}

fn param_value() -> impl Strategy<Value = ParamValue> {
    prop_oneof![
        "\\PC{0,200}".prop_map(ParamValue::Text),
        (-MAX_SAFE_INT..=MAX_SAFE_INT).prop_map(ParamValue::Int),
        // 봉투 상한(16KiB)을 넘지 않는 크기. 집합이라 요소가 겹치지 않는다.
        proptest::collection::btree_set("[^\\p{C}]{1,8}", 1..=4)
            .prop_map(|s| ParamValue::List(s.into_iter().collect())),
    ]
}

/// 중첩을 포함한 임의 JSON 값.
fn any_json() -> impl Strategy<Value = Value> {
    let leaf = prop_oneof![
        Just(Value::Null),
        any::<bool>().prop_map(Value::from),
        any::<i64>().prop_map(Value::from),
        any::<u64>().prop_map(Value::from),
        any::<f64>().prop_map(Value::from),
        ".{0,40}".prop_map(Value::from),
    ];
    leaf.prop_recursive(3, 40, 8, |inner| {
        prop_oneof![
            proptest::collection::vec(inner.clone(), 0..8).prop_map(Value::from),
            proptest::collection::btree_map("[a-z_A-Z]{0,8}", inner, 0..8)
                .prop_map(|m| Value::Object(m.into_iter().collect())),
        ]
    })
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
            r#"{{"v":2,"key_id":"{}","payload":"{}","sig":"{}"}}"#,
            common::KEY_ID,
            B64.encode(&payload),
            B64.encode(valid_sig)
        );
        prop_assert_eq!(verify(env.as_bytes(), &common::cfg(1), NOW), Err(ApprovalError::BadSignature));
    }

    #[test]
    fn 봉투_필드에_임의_문자열(key_id in ".*", payload in ".*", sig in ".*") {
        let env = serde_json::json!({"v": 2, "key_id": key_id, "payload": payload, "sig": sig}).to_string();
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
        // 가장 짧은 유효 기간 1초를 절반 비율로 섞는다
        ttl in prop_oneof![Just(1i64), 1i64..=86400],
        nonce in "[0-9a-f]{32}",
        action_type_version in "[0-9a-f]{16}",
        params in proptest::collection::btree_map("[a-z][a-z0-9_]{0,63}", param_value(), 0..=32),
        attachments in proptest::collection::btree_map(
            "[A-Za-z0-9][A-Za-z0-9._-]{0,127}",
            ("[0-9a-f]{64}", 1..=MAX_ATTACHMENT_BYTES),
            0..=8,
        ),
        description in "[ -~]{1,200}",
    ) {
        let mut approval = Approval {
            proposal_id, action, target, reason, bound_sha: sha,
            approvers: approvers.into_iter().collect(),
            approved_at, expires_at: approved_at + ttl, nonce, traceparent: String::new(),
            action_type_version, params,
            attachments: attachments
                .into_iter()
                .map(|(name, (sha256, size))| Attachment { name, sha256, size })
                .collect(),
            card_template: 1,
            card_sha256: String::new(),
        };
        // 정의 순서는 payload 키 순서와 무관하므로 뒤집어 둔다.
        let def = ActionDef {
            action: approval.action.clone(),
            version: approval.action_type_version.clone(),
            description,
            risk: "low".into(),
            revert_kind: "none".into(),
            revert_action: String::new(),
            params: approval
                .params
                .keys()
                .rev()
                .map(|name| ParamDef { name: name.clone(), kind: "string".into() })
                .collect(),
        };
        approval.card_sha256 = common::card_sha256(&card_canonical(&approval, &def).unwrap());
        let mut cfg = common::cfg(1);
        cfg.actions = ActionDefs::new(vec![def]).unwrap();
        let params: serde_json::Map<String, Value> = approval
            .params
            .iter()
            .map(|(k, v)| {
                let v = match v {
                    ParamValue::Text(s) => Value::from(s.as_str()),
                    ParamValue::Int(n) => Value::from(*n),
                    ParamValue::List(items) => Value::from(items.clone()),
                };
                (k.clone(), v)
            })
            .collect();
        let attachments: Vec<Value> = approval
            .attachments
            .iter()
            .map(|a| serde_json::json!({"name": a.name, "sha256": a.sha256, "size": a.size}))
            .collect();
        let payload = serde_json::json!({
            "proposal_id": approval.proposal_id, "action": approval.action,
            "target": approval.target, "reason": approval.reason,
            "bound_sha": approval.bound_sha, "approvers": approval.approvers,
            "approved_at": approval.approved_at, "expires_at": approval.expires_at,
            "nonce": approval.nonce, "traceparent": approval.traceparent,
            "action_type_version": approval.action_type_version,
            "params": params, "attachments": attachments,
            "card_template": approval.card_template, "card_sha256": approval.card_sha256,
        }).to_string();
        // `ttl`이 1이면 `approved_at + 1`은 만료 시각이므로 승인 시각으로 검증한다
        let got = verify(&common::sign(payload.as_bytes()), &cfg, approved_at);
        prop_assert_eq!(got.map(|v| v.approval), Ok(approval));
    }

    #[test]
    fn 임의_params는_패닉_없이_판정(params in any_json()) {
        let mut payload: Value = serde_json::from_str(&valid_payload()).unwrap();
        payload["params"] = params;
        let got = verify(&common::sign(payload.to_string().as_bytes()), &common::cfg(1), NOW);
        prop_assert!(
            matches!(
                got,
                Err(ApprovalError::CardMismatch
                    | ApprovalError::MalformedPayload(_)
                        | ApprovalError::InvalidField { field: "params", .. }
                        | ApprovalError::TooLarge { .. })
            ),
            "{got:?}"
        );
    }
}
