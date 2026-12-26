//! 단위 테스트. 서명 키는 RFC 8032 7.1의 공개 시험 키이며 실제 키가 아니다.

use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD as B64;
use ed25519_dalek::{Signer, SigningKey};
use sha2::{Digest, Sha256};

use super::*;
use crate::config::GuardConfig;

// RFC 8032 7.1 TEST 1, TEST 2 비밀 키
const SK1: &str = "9d61b19deffd5a60ba844af492ec2cc44449c5697b326919703bac031cae7f60";
const SK2: &str = "4ccd089b28ff96da9db6c346ec114e0f5b8a319f35aba624da8cf6ed4fb8a6fb";
const KEY_ID: &str = "bot-approval-test";
const ALPHABET: &str = "ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";

const APPROVED_AT: i64 = 1_800_000_000;
const EXPIRES_AT: i64 = APPROVED_AT + 3600;
const NOW: i64 = APPROVED_AT + 10;
const VERSION: &str = "0123456789abcdef";
const SHA256: &str = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";

fn hex(s: &str) -> [u8; 32] {
    let mut out = [0u8; 32];
    for (i, b) in out.iter_mut().enumerate() {
        *b = u8::from_str_radix(&s[2 * i..2 * i + 2], 16).unwrap();
    }
    out
}

fn signing_key(sk_hex: &str) -> SigningKey {
    SigningKey::from_bytes(&hex(sk_hex))
}

fn cfg_with(min: usize) -> ApprovalConfig {
    let pk = B64.encode(signing_key(SK1).verifying_key().to_bytes());
    let toml = format!(
        "[approval]\nmin_approvers = {min}\nmax_ttl_secs = 86400\nclock_skew_secs = 60\n\n\
         [[approval.keys]]\nid = \"{KEY_ID}\"\npublic_key = \"{pk}\"\n"
    );
    let mut cfg = GuardConfig::from_toml_str(&toml).unwrap().approval;
    cfg.actions = ActionDefs::new(vec![test_def("create_issue", &[])]).unwrap();
    cfg
}

fn test_def(action: &str, params: &[&str]) -> ActionDef {
    ActionDef {
        action: action.into(),
        version: VERSION.into(),
        description: "시험 정의".into(),
        risk: "medium".into(),
        revert_kind: "action".into(),
        revert_action: "undo".into(),
        params: params
            .iter()
            .map(|name| ParamDef {
                name: (*name).into(),
                kind: "string".into(),
            })
            .collect(),
    }
}

/// payload의 액션, 버전, 파라미터 이름에 맞춘 정의.
fn def_for(a: &Approval) -> ActionDef {
    let names: Vec<&str> = a.params.keys().map(String::as_str).collect();
    ActionDef {
        version: a.action_type_version.clone(),
        ..test_def(&a.action, &names)
    }
}

fn parsed(payload: &str) -> Option<Approval> {
    json::parse(payload.as_bytes()).ok()
}

/// `card_sha256` 값을 이 정의로 만든 카드의 해시로 바꾼다.
fn seal_with(payload: &str, def: &ActionDef) -> String {
    let a = parsed(payload).unwrap();
    let mut h = Sha256::new();
    h.update(CARD_DOMAIN);
    h.update(card_canonical(&a, def).unwrap());
    let hash: String = h.finalize().iter().map(|b| format!("{b:02x}")).collect();
    payload.replace(&a.card_sha256, &hash)
}

/// 기본 payload의 해시를 그대로 둔 채 내용을 바꾼 경우에만 카드 해시를 다시 채운다.
/// 시험이 직접 넣은 `card_sha256` 값과 해석에 실패하는 payload는 건드리지 않는다.
fn reseal(payload: &str) -> String {
    let base = parsed(&payload_json()).unwrap().card_sha256;
    match parsed(payload) {
        Some(a) if a.card_sha256 == base && ActionDefs::new(vec![def_for(&a)]).is_ok() => {
            seal_with(payload, &def_for(&a))
        }
        _ => payload.to_string(),
    }
}

/// payload에 맞는 정의를 담은 설정. 정의를 만들 수 없는 payload는 8단계에서 거부된다.
fn cfg_for(payload: &str, min: usize) -> ApprovalConfig {
    let mut cfg = cfg_with(min);
    if let Some(defs) = parsed(payload).and_then(|a| ActionDefs::new(vec![def_for(&a)]).ok()) {
        cfg.actions = defs;
    }
    cfg
}

fn payload_json() -> String {
    let zero = "0".repeat(64);
    let raw = format!(
        r#"{{"proposal_id":"p-1","action":"create_issue","target":"bot-loop/bot-guard","reason":"test","bound_sha":"","approvers":["alice"],"approved_at":{APPROVED_AT},"expires_at":{EXPIRES_AT},"nonce":"00112233445566778899aabbccddeeff","traceparent":"","action_type_version":"{VERSION}","params":{{}},"attachments":[],"card_template":1,"card_sha256":"{zero}"}}"#
    );
    seal_with(&raw, &test_def("create_issue", &[]))
}

fn envelope_json(v: u64, key_id: &str, payload: &[u8], sig: &[u8]) -> String {
    format!(
        r#"{{"v":{v},"key_id":"{key_id}","payload":"{}","sig":"{}"}}"#,
        B64.encode(payload),
        B64.encode(sig)
    )
}

fn sign_with(sk: &SigningKey, msg: &[u8]) -> Vec<u8> {
    sk.sign(msg).to_bytes().to_vec()
}

fn domain_signed(sk: &SigningKey, payload: &[u8]) -> Vec<u8> {
    let mut m = DOMAIN.to_vec();
    m.extend_from_slice(payload);
    sign_with(sk, &m)
}

/// payload 바이트에 TEST 1 키로 서명한 봉투.
fn sign(payload: &[u8]) -> Vec<u8> {
    let sig = domain_signed(&signing_key(SK1), payload);
    envelope_json(2, KEY_ID, payload, &sig).into_bytes()
}

fn run(env: &[u8]) -> Result<Verified, ApprovalError> {
    verify(env, &cfg_with(1), NOW)
}

fn run_payload(payload: &str) -> Result<Verified, ApprovalError> {
    let payload = reseal(payload);
    verify(&sign(payload.as_bytes()), &cfg_for(&payload, 1), NOW)
}

fn field_err(payload: &str, field: &'static str, reason: &'static str) {
    assert_eq!(
        run_payload(payload),
        Err(ApprovalError::InvalidField { field, reason })
    );
}

#[test]
fn 정상() {
    let v = run_payload(&payload_json()).unwrap();
    assert_eq!(v.key_id, KEY_ID);
    assert_eq!(v.approval.proposal_id, "p-1");
    assert_eq!(v.approval.action, "create_issue");
    assert_eq!(v.approval.target, "bot-loop/bot-guard");
    assert_eq!(v.approval.approvers, vec!["alice".to_string()]);
    assert_eq!(v.approval.approved_at, APPROVED_AT);
    assert_eq!(v.approval.expires_at, EXPIRES_AT);
}

#[test]
fn 길이_초과() {
    let env = vec![b' '; MAX_ENVELOPE_BYTES + 1];
    assert_eq!(
        run(&env),
        Err(ApprovalError::TooLarge {
            len: MAX_ENVELOPE_BYTES + 1
        })
    );
}

#[test]
fn 봉투_모르는_필드() {
    let env = String::from_utf8(sign(payload_json().as_bytes())).unwrap();
    let env = env.replacen('{', r#"{"alg":"none","#, 1);
    assert!(matches!(
        run(env.as_bytes()),
        Err(ApprovalError::MalformedEnvelope(_))
    ));
}

#[test]
fn 봉투_중복_키() {
    let payload = payload_json();
    let good = domain_signed(&signing_key(SK1), payload.as_bytes());
    let bad = domain_signed(&signing_key(SK2), payload.as_bytes());
    // 첫 sig는 위조, 두 번째가 유효 서명
    let env = format!(
        r#"{{"v":2,"key_id":"{KEY_ID}","payload":"{}","sig":"{}","sig":"{}"}}"#,
        B64.encode(&payload),
        B64.encode(bad),
        B64.encode(good)
    );
    assert!(matches!(
        run(env.as_bytes()),
        Err(ApprovalError::MalformedEnvelope(_))
    ));
}

#[test]
fn 봉투_뒤_바이트() {
    let mut env = sign(payload_json().as_bytes());
    env.push(b'x');
    assert!(matches!(
        run(&env),
        Err(ApprovalError::MalformedEnvelope(_))
    ));
}

#[test]
fn 봉투_payload_base64_깨짐() {
    let env = String::from_utf8(sign(payload_json().as_bytes())).unwrap();
    let env = env.replacen(r#""payload":""#, r#""payload":"!"#, 1);
    assert!(matches!(
        run(env.as_bytes()),
        Err(ApprovalError::MalformedEnvelope(_))
    ));
}

#[test]
fn 버전_1과_3_거부() {
    let payload = payload_json();
    let sig = domain_signed(&signing_key(SK1), payload.as_bytes());
    for v in [1, 3] {
        let env = envelope_json(v, KEY_ID, payload.as_bytes(), &sig);
        assert_eq!(
            run(env.as_bytes()),
            Err(ApprovalError::UnsupportedVersion(v))
        );
    }
}

#[test]
fn 모르는_키() {
    let payload = payload_json();
    let sig = domain_signed(&signing_key(SK1), payload.as_bytes());
    let env = envelope_json(2, "other", payload.as_bytes(), &sig);
    assert_eq!(
        run(env.as_bytes()),
        Err(ApprovalError::UnknownKey("other".into()))
    );
}

fn sig_str(env: &[u8]) -> String {
    let v: serde_json::Value = serde_json::from_slice(env).unwrap();
    v["sig"].as_str().unwrap().to_string()
}

fn with_sig(env: &[u8], sig: &str) -> Vec<u8> {
    let old = sig_str(env);
    String::from_utf8(env.to_vec())
        .unwrap()
        .replace(&old, sig)
        .into_bytes()
}

#[test]
fn 패딩_있는_sig() {
    let env = sign(payload_json().as_bytes());
    let padded = format!("{}==", sig_str(&env));
    assert_eq!(
        run(&with_sig(&env, &padded)),
        Err(ApprovalError::MalformedSignature)
    );
}

#[test]
fn 비정규_base64_sig() {
    let env = sign(payload_json().as_bytes());
    let sig = sig_str(&env);
    // 64바이트는 86자이고 마지막 문자의 하위 4비트는 쓰이지 않는다. 그 비트만 바꾼다.
    let last = sig.chars().last().unwrap();
    let idx = ALPHABET.find(last).unwrap();
    let alt = ALPHABET.chars().nth(idx ^ 1).unwrap();
    let forged = format!("{}{alt}", &sig[..sig.len() - 1]);
    assert_ne!(forged, sig);
    // 느슨한 해석기라면 같은 64바이트가 나오는 문자열이다. 그래도 거부해야 한다.
    let lenient = base64::engine::GeneralPurpose::new(
        &base64::alphabet::URL_SAFE,
        base64::engine::GeneralPurposeConfig::new()
            .with_encode_padding(false)
            .with_decode_padding_mode(base64::engine::DecodePaddingMode::RequireNone)
            .with_decode_allow_trailing_bits(true),
    );
    assert_eq!(
        lenient.decode(&forged).unwrap(),
        lenient.decode(&sig).unwrap()
    );
    assert_eq!(
        run(&with_sig(&env, &forged)),
        Err(ApprovalError::MalformedSignature)
    );
}

#[test]
fn sig_63바이트() {
    let payload = payload_json();
    let mut sig = domain_signed(&signing_key(SK1), payload.as_bytes());
    sig.pop();
    let env = envelope_json(2, KEY_ID, payload.as_bytes(), &sig);
    assert_eq!(run(env.as_bytes()), Err(ApprovalError::MalformedSignature));
}

#[test]
fn 서명_위조() {
    let payload = payload_json();
    let sig = domain_signed(&signing_key(SK2), payload.as_bytes());
    let env = envelope_json(2, KEY_ID, payload.as_bytes(), &sig);
    assert_eq!(run(env.as_bytes()), Err(ApprovalError::BadSignature));
}

#[test]
fn 필드_변조() {
    let payload = payload_json();
    let sig = domain_signed(&signing_key(SK1), payload.as_bytes());
    let tampered = payload.replace("bot-guard", "bot-guarD");
    let env = envelope_json(2, KEY_ID, tampered.as_bytes(), &sig);
    assert_eq!(run(env.as_bytes()), Err(ApprovalError::BadSignature));
}

#[test]
fn 도메인_없이_서명() {
    let payload = payload_json();
    let sig = sign_with(&signing_key(SK1), payload.as_bytes());
    let env = envelope_json(2, KEY_ID, payload.as_bytes(), &sig);
    assert_eq!(run(env.as_bytes()), Err(ApprovalError::BadSignature));
}

#[test]
fn 서명_전에는_payload를_해석하지_않는다() {
    // 해석이 불가능한 payload에 서명이 틀리면 MalformedPayload가 아니라 BadSignature여야 한다.
    let sig = domain_signed(&signing_key(SK2), b"not json");
    let env = envelope_json(2, KEY_ID, b"not json", &sig);
    assert_eq!(run(env.as_bytes()), Err(ApprovalError::BadSignature));
    // 서명이 맞으면 그때서야 해석 실패가 나온다.
    assert!(matches!(
        run(&sign(b"not json")),
        Err(ApprovalError::MalformedPayload(_))
    ));
}

#[test]
fn payload_모르는_필드() {
    let p = payload_json().replacen('{', r#"{"extra":1,"#, 1);
    assert!(matches!(
        run_payload(&p),
        Err(ApprovalError::MalformedPayload(_))
    ));
}

#[test]
fn payload_필드_누락() {
    let p = payload_json().replace(r#","traceparent":"""#, "");
    assert!(matches!(
        run_payload(&p),
        Err(ApprovalError::MalformedPayload(_))
    ));
}

#[test]
fn payload_중복_키() {
    let p = payload_json().replacen('{', r#"{"target":"x","#, 1);
    assert!(matches!(
        run_payload(&p),
        Err(ApprovalError::MalformedPayload(_))
    ));
}

#[test]
fn payload_뒤_바이트() {
    let p = format!("{}x", payload_json());
    assert!(matches!(
        run_payload(&p),
        Err(ApprovalError::MalformedPayload(_))
    ));
}

#[test]
fn payload_정수가_아닌_시각() {
    let p = payload_json().replace(
        &format!("\"approved_at\":{APPROVED_AT}"),
        "\"approved_at\":1.5",
    );
    assert!(matches!(
        run_payload(&p),
        Err(ApprovalError::MalformedPayload(_))
    ));
}

#[test]
fn action_형식() {
    let p = payload_json().replace("create_issue", "Create Issue");
    field_err(&p, "action", "format");
}

#[test]
fn bound_sha_형식() {
    let upper = "A".repeat(40);
    let p = payload_json().replace(r#""bound_sha":"""#, &format!(r#""bound_sha":"{upper}""#));
    field_err(&p, "bound_sha", "format");
    let lower = "a".repeat(40);
    let ok = payload_json().replace(r#""bound_sha":"""#, &format!(r#""bound_sha":"{lower}""#));
    assert!(run_payload(&ok).is_ok());
}

#[test]
fn nonce_형식() {
    let p = payload_json().replace(
        "00112233445566778899aabbccddeeff",
        "00112233445566778899aabbccddeef",
    );
    field_err(&p, "nonce", "format");
}

#[test]
fn target_제어_문자() {
    let p = payload_json().replace("bot-loop/bot-guard", r"bot\nguard");
    field_err(&p, "target", "length_or_control");
}

#[test]
fn traceparent_형식() {
    let p = payload_json().replace(r#""traceparent":"""#, r#""traceparent":"00-abc""#);
    field_err(&p, "traceparent", "format");
    let tp = "00-0af7651916cd43dd8448eb211c80319c-b7ad6b7169203331-01";
    let ok = payload_json().replace(r#""traceparent":"""#, &format!(r#""traceparent":"{tp}""#));
    assert!(run_payload(&ok).is_ok());
}

#[test]
fn 승인자_빈_배열() {
    let p = payload_json().replace(r#"["alice"]"#, "[]");
    field_err(&p, "approvers", "count");
}

#[test]
fn 승인자_이름의_쉼표() {
    for names in [r#"["alice,bob"]"#, r#"["alice","bob,"]"#, r#"[","]"#] {
        let p = payload_json().replace(r#"["alice"]"#, names);
        field_err(&p, "approvers", "comma");
    }
    let two = payload_json().replace(r#"["alice"]"#, r#"["alice","bob"]"#);
    assert!(run_payload(&two).is_ok());
}

#[test]
fn 중복_승인자는_승인자_부족이_아니다() {
    let p = payload_json().replace(r#"["alice"]"#, r#"["a","a"]"#);
    let env = sign(p.as_bytes());
    assert_eq!(
        verify(&env, &cfg_with(2), NOW),
        Err(ApprovalError::InvalidField {
            field: "approvers",
            reason: "duplicate"
        })
    );
}

#[test]
fn 만료_앞섬() {
    let p = payload_json().replace(
        &format!("\"expires_at\":{EXPIRES_AT}"),
        &format!("\"expires_at\":{APPROVED_AT}"),
    );
    field_err(&p, "expires_at", "not_after_approved_at");
}

#[test]
fn 너무_긴_유효_기간() {
    let p = payload_json().replace(
        &format!("\"expires_at\":{EXPIRES_AT}"),
        &format!("\"expires_at\":{}", APPROVED_AT + 86400 + 1),
    );
    field_err(&p, "expires_at", "exceeds_max_ttl");
    let ok = payload_json().replace(
        &format!("\"expires_at\":{EXPIRES_AT}"),
        &format!("\"expires_at\":{}", APPROVED_AT + 86400),
    );
    assert!(verify(&sign(ok.as_bytes()), &cfg_with(1), APPROVED_AT + 10).is_ok());
}

#[test]
fn 미래_승인() {
    let env = sign(payload_json().as_bytes());
    let now = APPROVED_AT - 61;
    assert_eq!(
        verify(&env, &cfg_with(1), now),
        Err(ApprovalError::NotYetValid {
            approved_at: APPROVED_AT,
            now
        })
    );
}

#[test]
fn 시계_오차_안() {
    let env = sign(payload_json().as_bytes());
    assert!(verify(&env, &cfg_with(1), APPROVED_AT - 60).is_ok());
}

#[test]
fn 만료() {
    let env = sign(payload_json().as_bytes());
    assert_eq!(
        verify(&env, &cfg_with(1), EXPIRES_AT),
        Err(ApprovalError::Expired {
            expires_at: EXPIRES_AT,
            now: EXPIRES_AT
        })
    );
}

#[test]
fn 만료_뒤() {
    let env = sign(payload_json().as_bytes());
    assert_eq!(
        verify(&env, &cfg_with(1), EXPIRES_AT + 1),
        Err(ApprovalError::Expired {
            expires_at: EXPIRES_AT,
            now: EXPIRES_AT + 1
        })
    );
}

#[test]
fn 만료_직전() {
    let env = sign(payload_json().as_bytes());
    assert!(verify(&env, &cfg_with(1), EXPIRES_AT - 1).is_ok());
}

#[test]
fn 승인자_부족() {
    let env = sign(payload_json().as_bytes());
    assert_eq!(
        verify(&env, &cfg_with(2), NOW),
        Err(ApprovalError::TooFewApprovers { got: 1, need: 2 })
    );
}

#[test]
fn 승인자_둘이면_통과() {
    let p = payload_json().replace(r#"["alice"]"#, r#"["alice","bob"]"#);
    assert!(verify(&sign(p.as_bytes()), &cfg_with(2), NOW).is_ok());
}

#[test]
fn 오류_코드() {
    let cases = [
        (ApprovalError::TooLarge { len: 1 }, "too_large"),
        (
            ApprovalError::MalformedEnvelope(String::new()),
            "malformed_envelope",
        ),
        (ApprovalError::UnsupportedVersion(1), "unsupported_version"),
        (ApprovalError::UnknownKey(String::new()), "unknown_key"),
        (ApprovalError::MalformedSignature, "malformed_signature"),
        (ApprovalError::BadSignature, "bad_signature"),
        (
            ApprovalError::MalformedPayload(String::new()),
            "malformed_payload",
        ),
        (
            ApprovalError::InvalidField {
                field: "a",
                reason: "b",
            },
            "invalid_field",
        ),
        (
            ApprovalError::NotYetValid {
                approved_at: 1,
                now: 0,
            },
            "not_yet_valid",
        ),
        (
            ApprovalError::Expired {
                expires_at: 1,
                now: 2,
            },
            "expired",
        ),
        (
            ApprovalError::TooFewApprovers { got: 1, need: 2 },
            "too_few_approvers",
        ),
        (
            ApprovalError::UnknownActionType {
                action: String::new(),
                version: String::new(),
            },
            "unknown_action_type",
        ),
        (ApprovalError::CardMismatch, "card_mismatch"),
    ];
    for (err, code) in cases {
        assert_eq!(err.code(), code);
        assert!(!err.to_string().is_empty());
    }
}

fn malformed_payload(payload: &str) {
    let got = run_payload(payload);
    assert!(
        matches!(got, Err(ApprovalError::MalformedPayload(_))),
        "{payload}: {got:?}"
    );
}

fn with_params(params: &str) -> String {
    payload_json().replace(r#""params":{}"#, &format!(r#""params":{params}"#))
}

fn with_attachments(attachments: &str) -> String {
    payload_json().replace(
        r#""attachments":[]"#,
        &format!(r#""attachments":{attachments}"#),
    )
}

fn attachment(name: &str, sha256: &str, size: i64) -> String {
    format!(r#"{{"name":"{name}","sha256":"{sha256}","size":{size}}}"#)
}

/// `post_review_comment`에 승인자 배열을 넣은 payload.
fn policy_payload(action: &str, approvers: &str) -> String {
    payload_json()
        .replace("create_issue", action)
        .replace(r#"["alice"]"#, approvers)
}

#[test]
fn v1_접두사로_서명한_v2_봉투_거부() {
    // payload는 v2로 유효하다. 접두사만 옛 것이다.
    let payload = payload_json();
    let mut msg = concat!("bot-loop/approval/", "v1\0").as_bytes().to_vec();
    msg.extend_from_slice(payload.as_bytes());
    let sig = sign_with(&signing_key(SK1), &msg);
    let env = envelope_json(2, KEY_ID, payload.as_bytes(), &sig);
    assert_eq!(run(env.as_bytes()), Err(ApprovalError::BadSignature));
}

#[test]
fn 봉투_배열_거부() {
    let payload = payload_json();
    let sig = domain_signed(&signing_key(SK1), payload.as_bytes());
    let env = format!(
        r#"[2,"{KEY_ID}","{}","{}"]"#,
        B64.encode(&payload),
        B64.encode(sig)
    );
    assert!(matches!(
        run(env.as_bytes()),
        Err(ApprovalError::MalformedEnvelope(_))
    ));
}

#[test]
fn payload_배열_거부() {
    malformed_payload(&format!(
        r#"["p-1","create_issue","t","","",["alice"],{APPROVED_AT},{EXPIRES_AT},"00112233445566778899aabbccddeeff","","{VERSION}",{{}},[],1,"{}"]"#,
        "0".repeat(64)
    ));
}

#[test]
fn 첨부_요소_배열_거부() {
    malformed_payload(&with_attachments(&format!(r#"[["body.md","{SHA256}",3]]"#)));
}

#[test]
fn 첨부_모르는_필드() {
    let item = attachment("body.md", SHA256, 3).replacen('{', r#"{"path":"/x","#, 1);
    malformed_payload(&with_attachments(&format!("[{item}]")));
}

#[test]
fn 첨부_필드_누락과_중복_키() {
    malformed_payload(&with_attachments(&format!(
        r#"[{{"name":"body.md","sha256":"{SHA256}"}}]"#
    )));
    let item = attachment("body.md", SHA256, 3).replacen('{', r#"{"size":1,"#, 1);
    malformed_payload(&with_attachments(&format!("[{item}]")));
}

#[test]
fn payload_15개_필드_하나씩_누락() {
    let full: serde_json::Map<String, serde_json::Value> =
        serde_json::from_str(&payload_json()).unwrap();
    assert_eq!(full.len(), 15);
    for field in full.keys() {
        let mut p = full.clone();
        p.remove(field);
        malformed_payload(&serde_json::Value::Object(p).to_string());
    }
}

#[test]
fn 봉투_길이_경계() {
    let mut env = sign(payload_json().as_bytes());
    env.resize(MAX_ENVELOPE_BYTES, b' ');
    assert!(run(&env).is_ok());
    env.push(b' ');
    assert_eq!(
        run(&env),
        Err(ApprovalError::TooLarge {
            len: MAX_ENVELOPE_BYTES + 1
        })
    );
}

#[test]
fn action_type_version_형식() {
    for bad in [
        "0123456789abcde",
        "0123456789abcdef0",
        "0123456789ABCDEF",
        "",
    ] {
        let p = payload_json().replace(VERSION, bad);
        field_err(&p, "action_type_version", "format");
    }
}

#[test]
fn params_값_종류() {
    let v = run_payload(&with_params(r#"{"title":"t","count":-3}"#)).unwrap();
    assert_eq!(v.approval.params["title"], ParamValue::Text("t".into()));
    assert_eq!(v.approval.params["count"], ParamValue::Int(-3));
    let v = run_payload(&with_params(r#"{"labels":["b","a"]}"#)).unwrap();
    assert_eq!(
        v.approval.params["labels"],
        ParamValue::List(vec!["b".into(), "a".into()])
    );
    for bad in ["null", "true", r#"{"b":1}"#] {
        malformed_payload(&with_params(&format!(r#"{{"a":{bad}}}"#)));
    }
    for bad in ["null", "[]", r#""a""#] {
        malformed_payload(&with_params(bad));
    }
}

#[test]
fn params_정수_범위() {
    for n in ["9007199254740991", "-9007199254740991"] {
        let v = run_payload(&with_params(&format!(r#"{{"n":{n}}}"#))).unwrap();
        assert_eq!(v.approval.params["n"], ParamValue::Int(n.parse().unwrap()));
    }
    for n in ["9007199254740992", "-9007199254740992"] {
        field_err(
            &with_params(&format!(r#"{{"n":{n}}}"#)),
            "params",
            "int_range",
        );
    }
    for n in ["1.0", "1e3", "-0", "9223372036854775808"] {
        malformed_payload(&with_params(&format!(r#"{{"n":{n}}}"#)));
    }
}

#[test]
fn params_중복_키() {
    malformed_payload(&with_params(r#"{"a":1,"a":2}"#));
}

#[test]
fn params_이름과_개수() {
    let many = |n: usize| {
        let body: Vec<String> = (0..n).map(|i| format!(r#""k{i}":1"#)).collect();
        with_params(&format!("{{{}}}", body.join(",")))
    };
    assert!(run_payload(&many(32)).is_ok());
    field_err(&many(33), "params", "count");
    for name in ["", "A", "1a", "a-b"] {
        field_err(
            &with_params(&format!(r#"{{"{name}":1}}"#)),
            "params",
            "name",
        );
    }
    let long = "a".repeat(65);
    field_err(
        &with_params(&format!(r#"{{"{long}":1}}"#)),
        "params",
        "name",
    );
}

#[test]
fn params_문자열_경계() {
    let text = |s: &str| with_params(&format!(r#"{{"s":"{s}"}}"#));
    assert!(run_payload(&text(&"a".repeat(8192))).is_ok());
    field_err(&text(&"a".repeat(8193)), "params", "length");
    let v = run_payload(&text(r"\n\u0001")).unwrap();
    assert_eq!(v.approval.params["s"], ParamValue::Text("\n\u{1}".into()));
}

#[test]
fn 첨부_규칙() {
    let one = |name: &str, sha: &str, size: i64| {
        with_attachments(&format!("[{}]", attachment(name, sha, size)))
    };
    let many = |n: usize| {
        let items: Vec<String> = (0..n)
            .map(|i| attachment(&format!("f{i}"), SHA256, 1))
            .collect();
        with_attachments(&format!("[{}]", items.join(",")))
    };
    for size in [1, MAX_ATTACHMENT_BYTES] {
        let v = run_payload(&one("body.md", SHA256, size)).unwrap();
        assert_eq!(
            v.approval.attachments,
            vec![Attachment {
                name: "body.md".into(),
                sha256: SHA256.into(),
                size
            }]
        );
    }
    assert!(run_payload(&many(8)).is_ok());
    field_err(&many(9), "attachments", "count");
    assert!(run_payload(&one(&"a".repeat(128), SHA256, 1)).is_ok());
    for name in ["", "../a", ".a", "a/b", "-a", &"a".repeat(129)] {
        field_err(&one(name, SHA256, 1), "attachments", "name");
    }
    let dup = attachment("a", SHA256, 1);
    field_err(
        &with_attachments(&format!("[{dup},{dup}]")),
        "attachments",
        "duplicate",
    );
    for sha in [&SHA256[1..], &SHA256.to_uppercase()] {
        field_err(&one("a", sha, 1), "attachments", "sha256");
    }
    for size in [0, -1, MAX_ATTACHMENT_BYTES + 1] {
        field_err(&one("a", SHA256, size), "attachments", "size");
    }
}

#[test]
fn 정책_승인_규칙() {
    let good = format!(r#""policy:post_review_comment@{VERSION}""#);
    let p = policy_payload("post_review_comment", &format!("[{good}]"));
    assert!(run_payload(&p).is_ok());
    assert_eq!(
        verify(&sign(p.as_bytes()), &cfg_with(2), NOW),
        Err(ApprovalError::TooFewApprovers { got: 1, need: 2 })
    );
    for approvers in [
        r#"["policy:post_review_comment@fedcba9876543210"]"#.to_string(),
        format!(r#"[{good},"alice"]"#),
        format!(r#"["alice",{good}]"#),
        r#"["policy:"]"#.to_string(),
        r#"["policy:post_review_comment"]"#.to_string(),
    ] {
        field_err(
            &policy_payload("post_review_comment", &approvers),
            "approvers",
            "policy",
        );
    }
}

#[test]
fn 정책_승인_금지_액션() {
    let approvers = format!(r#"["policy:create_issue@{VERSION}"]"#);
    field_err(
        &policy_payload("create_issue", &approvers),
        "approvers",
        "policy",
    );
}

/// 카드에 들어가는 값이 모두 있는 payload와 그 정의.
fn card_case() -> (String, ActionDef) {
    let def = test_def("create_issue", &["title", "labels"]);
    let payload = with_attachments(&format!("[{}]", attachment("body.md", SHA256, 3)))
        .replace(
            r#""params":{}"#,
            r#""params":{"title":"t","labels":["p1","bug"]}"#,
        )
        .replace(
            r#""bound_sha":"""#,
            &format!(r#""bound_sha":"{}""#, "a".repeat(40)),
        );
    (seal_with(&payload, &def), def)
}

fn run_def(payload: &str, def: &ActionDef) -> Result<Verified, ApprovalError> {
    let mut cfg = cfg_with(1);
    cfg.actions = ActionDefs::new(vec![def.clone()]).unwrap();
    verify(&sign(payload.as_bytes()), &cfg, NOW)
}

/// 서명은 다시 하고 카드 해시는 그대로 둔 채 값 하나를 바꾼다.
fn changed(payload: &str, old: &str, new: &str) -> String {
    let out = payload.replacen(old, new, 1);
    assert_ne!(out, payload, "{old}");
    out
}

#[test]
fn 카드_해시_불일치_거부() {
    let (payload, def) = card_case();
    assert!(run_def(&payload, &def).is_ok());
    let other_sha256 = SHA256.replacen("0123", "9999", 1);
    for (old, new) in [
        (r#""title":"t""#, r#""title":"u""#),
        (r#"["p1","bug"]"#, r#"["bug","p1"]"#),
        ("bot-loop/bot-guard", "bot-loop/ontology"),
        (&"a".repeat(40), &"b".repeat(40)),
        (SHA256, &other_sha256),
        (r#""reason":"test""#, r#""reason":"other""#),
    ] {
        assert_eq!(
            run_def(&changed(&payload, old, new), &def),
            Err(ApprovalError::CardMismatch),
            "{old} -> {new}"
        );
    }
}

#[test]
fn 정책_승인도_카드_대조() {
    let def = test_def("post_review_comment", &[]);
    let payload = policy_payload(
        "post_review_comment",
        &format!(r#"["policy:post_review_comment@{VERSION}"]"#),
    )
    .replace(
        r#""bound_sha":"""#,
        &format!(r#""bound_sha":"{}""#, "a".repeat(40)),
    )
    .replace(
        r#""attachments":[]"#,
        &format!(
            r#""attachments":[{}]"#,
            attachment("comments.json", SHA256, 2)
        ),
    );
    let payload = seal_with(&payload, &def);
    assert!(run_def(&payload, &def).is_ok());
    for (old, new) in [
        ("a".repeat(40), "f".repeat(40)),
        (SHA256.to_string(), SHA256.replacen("0123", "9999", 1)),
    ] {
        assert_eq!(
            run_def(&changed(&payload, &old, &new), &def),
            Err(ApprovalError::CardMismatch),
            "{old} -> {new}"
        );
    }
}

#[test]
fn 정의에_없는_파라미터_거부() {
    // 해시는 파라미터가 없는 카드의 것이다. 모르는 파라미터를 빼고 만들면 일치해 버린다.
    let payload = changed(
        &payload_json(),
        r#""params":{}"#,
        r#""params":{"force":"yes"}"#,
    );
    let def = test_def("create_issue", &[]);
    assert_eq!(card_canonical(&parsed(&payload).unwrap(), &def), None);
    assert_eq!(run_def(&payload, &def), Err(ApprovalError::CardMismatch));
}

#[test]
fn 정의가_다르면_카드_불일치() {
    let (payload, def) = card_case();
    let mut variants = vec![def.clone(); 6];
    variants[0].description = "다른 설명".into();
    variants[1].risk = "low".into();
    variants[2].revert_kind = "action_and_expiry".into();
    variants[3].revert_action = "other".into();
    variants[4].params.swap(0, 1);
    variants[5].params[0].kind = "markdown".into();
    for other in variants {
        assert_eq!(
            run_def(&payload, &other),
            Err(ApprovalError::CardMismatch),
            "{other:?}"
        );
    }
}

#[test]
fn 모르는_정의_버전_거부() {
    let unknown = Err(ApprovalError::UnknownActionType {
        action: "create_issue".into(),
        version: VERSION.into(),
    });
    let env = sign(payload_json().as_bytes());
    let mut cfg = cfg_with(1);
    cfg.actions = ActionDefs::default();
    assert_eq!(verify(&env, &cfg, NOW), unknown);
    let mut other = test_def("create_issue", &[]);
    other.version = "fedcba9876543210".into();
    assert_eq!(run_def(&payload_json(), &other), unknown);
}

#[test]
fn 액션_정의_규칙() {
    let base = test_def("create_issue", &["a"]);
    let check = |edit: &dyn Fn(&mut ActionDef)| {
        let mut d = base.clone();
        edit(&mut d);
        ActionDefs::new(vec![d]).map(|_| ()).map_err(|e| e.field)
    };
    let params = |n: usize| -> Vec<ParamDef> {
        (0..n)
            .map(|i| ParamDef {
                name: format!("p{i}"),
                kind: "string".into(),
            })
            .collect()
    };

    assert_eq!(check(&|_| {}), Ok(()));
    assert_eq!(check(&|d| d.action = "a".repeat(64)), Ok(()));
    assert_eq!(check(&|d| d.action = "a".repeat(65)), Err("action"));
    for bad in ["0123456789abcde", "0123456789abcdef0", "0123456789ABCDEF"] {
        assert_eq!(check(&|d| d.version = bad.into()), Err("version"));
    }
    assert_eq!(check(&|d| d.description = "a".repeat(512)), Ok(()));
    for bad in [String::new(), "a".repeat(513), "a\nb".into()] {
        assert_eq!(check(&|d| d.description = bad.clone()), Err("description"));
    }
    for risk in ["low", "medium", "high"] {
        assert_eq!(check(&|d| d.risk = risk.into()), Ok(()));
    }
    assert_eq!(check(&|d| d.risk = "critical".into()), Err("risk"));
    for (kind, action, want) in [
        ("action", "undo", Ok(())),
        ("action_and_expiry", "undo", Ok(())),
        ("none", "", Ok(())),
        ("expiry", "", Ok(())),
        ("manual", "", Err("revert_kind")),
        ("action", "", Err("revert_action")),
        ("action_and_expiry", "Undo", Err("revert_action")),
        ("none", "undo", Err("revert_action")),
        ("expiry", "undo", Err("revert_action")),
    ] {
        assert_eq!(
            check(&|d| {
                d.revert_kind = kind.into();
                d.revert_action = action.into();
            }),
            want,
            "{kind} {action}"
        );
    }
    assert_eq!(check(&|d| d.params = params(32)), Ok(()));
    assert_eq!(check(&|d| d.params = params(33)), Err("params"));
    assert_eq!(check(&|d| d.params[0].name = "A".into()), Err("params"));
    assert_eq!(check(&|d| d.params[0].kind = String::new()), Err("params"));
    assert_eq!(
        check(&|d| d.params.push(d.params[0].clone())),
        Err("params")
    );

    let mut other = base.clone();
    other.version = "fedcba9876543210".into();
    let defs = ActionDefs::new(vec![base.clone(), other]).unwrap();
    assert_eq!(defs.get("create_issue", VERSION), Some(&base));
    let err = ActionDefs::new(vec![base.clone(), base]).unwrap_err();
    assert_eq!(
        (err.action.as_str(), err.field),
        ("create_issue", "duplicate")
    );
    assert!(!err.to_string().is_empty());
}

#[test]
fn params_배열_규칙() {
    let list = |items: &[String]| {
        with_params(&format!(
            r#"{{"l":{}}}"#,
            serde_json::to_string(items).unwrap()
        ))
    };
    let numbered = |n: usize| -> Vec<String> { (0..n).map(|i| format!("v{i}")).collect() };
    for ok in [numbered(1), numbered(32), vec!["a".repeat(1024)]] {
        let v = run_payload(&list(&ok)).unwrap();
        assert_eq!(v.approval.params["l"], ParamValue::List(ok));
    }
    for n in [0, 33] {
        field_err(&list(&numbered(n)), "params", "list_count");
    }
    for bad in ["", &"a".repeat(1025), "p1\nbug", "\u{7f}"] {
        field_err(&list(&["p1".into(), bad.into()]), "params", "list_item");
    }
    field_err(
        &list(&["p1".into(), "p1".into()]),
        "params",
        "list_duplicate",
    );
    for bad in [r#"["p1",1]"#, r#"["p1",null]"#, r#"["p1",["bug"]]"#, "[{}]"] {
        malformed_payload(&with_params(&format!(r#"{{"l":{bad}}}"#)));
    }
}

#[test]
fn 카드_필드_형식() {
    for n in [0, 2] {
        let p = changed(
            &payload_json(),
            r#""card_template":1"#,
            &format!(r#""card_template":{n}"#),
        );
        field_err(&p, "card_template", "unsupported");
    }
    malformed_payload(&changed(
        &payload_json(),
        r#""card_template":1"#,
        r#""card_template":"1""#,
    ));
    let hash = parsed(&payload_json()).unwrap().card_sha256;
    for bad in [
        hash[1..].to_string(),
        format!("{hash}0"),
        hash.to_uppercase(),
        String::new(),
    ] {
        field_err(
            &changed(&payload_json(), &hash, &bad),
            "card_sha256",
            "format",
        );
    }
}

#[test]
fn reason은_동작_영역을_바꾸지_않는다() {
    let (payload, def) = card_case();
    let card =
        |p: &str| String::from_utf8(card_canonical(&parsed(p).unwrap(), &def).unwrap()).unwrap();
    let action_part = |c: &str| {
        let start = c.find(r#""action":"#).unwrap();
        let end = c.find(r#","untrusted":"#).unwrap();
        c[start..end].to_string()
    };
    let a = card(&payload);
    let b = card(&changed(
        &payload,
        r#""reason":"test""#,
        r#""reason":"\"},\"action\":{""#,
    ));
    assert_ne!(a, b);
    assert_eq!(action_part(&a), action_part(&b));
}
