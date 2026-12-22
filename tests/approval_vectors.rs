//! bot-approval#12와 공유하는 테스트 벡터. 같은 파일로 Go 쪽도 같은 봉투를 만들어야 한다.

mod common;

use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD as B64;
use bot_guard::approval::{card_canonical, verify};
use serde::Deserialize;

#[derive(Deserialize)]
struct Vector {
    name: String,
    envelope: String,
    now: i64,
    min_approvers: usize,
    expect: String,
    card: String,
}

#[derive(Deserialize)]
struct VectorFile {
    vectors: Vec<Vector>,
}

fn vectors() -> Vec<Vector> {
    serde_json::from_str::<VectorFile>(common::VECTORS)
        .unwrap()
        .vectors
}

#[derive(Deserialize)]
struct Env {
    payload: String,
}

/// 벡터를 빼거나 더하면 이 목록도 함께 고쳐야 한다.
const NAMES: [&str; 59] = [
    "정상 1명",
    "정상 2명",
    "params 정의 순서",
    "params 정수 경계",
    "문자열 이스케이프",
    "정책 승인과 첨부",
    "params 문자열 배열",
    "params 순서 뒤바뀜",
    "필드 변조",
    "card_sha256 변조",
    "card_template 변조",
    "action_type_version 변조",
    "v1 접두사로 서명",
    "봉투 버전 1",
    "만료",
    "승인자 부족",
    "payload 모르는 필드",
    "payload 필드 누락",
    "card_sha256 누락",
    "card_template 누락",
    "action_type_version 누락",
    "보강 전 13개 필드",
    "attachments 모르는 필드",
    "params 중복 키",
    "params 소수",
    "params 지수",
    "params 음의 영",
    "params 불리언",
    "params null",
    "params 중첩",
    "params 배열 숫자 섞임",
    "params 배열 null",
    "params 배열 중첩",
    "params 정수 범위 밖",
    "params i64 밖",
    "params 빈 배열",
    "params 배열 빈 요소",
    "params 배열 중복 요소",
    "params 배열 줄바꿈 요소",
    "action_type_version 형식",
    "card_template 2",
    "card_sha256 대문자",
    "정책 승인 버전 불일치",
    "정책 승인 금지 액션",
    "모르는 정의 버전",
    "카드 뒤 params 변경",
    "카드 뒤 배열 순서 변경",
    "카드 뒤 target 변경",
    "카드 뒤 bound_sha 변경",
    "카드 뒤 첨부 변경",
    "카드 뒤 reason 변경",
    "카드의 되돌리기 표시 불일치",
    "카드의 위험도 표시 불일치",
    "정의에 없는 파라미터",
    "해석 불가 payload와 위조 서명",
    "봉투 모르는 필드",
    "봉투 배열",
    "payload 배열",
    "attachments 배열",
];

#[test]
fn 벡터_이름_목록_고정() {
    let vectors = vectors();
    let names: Vec<&str> = vectors.iter().map(|v| v.name.as_str()).collect();
    assert_eq!(names, NAMES);
}

#[test]
fn 벡터_파일() {
    for v in vectors() {
        let cfg = common::cfg(v.min_approvers);
        let result = verify(v.envelope.as_bytes(), &cfg, v.now);
        let got = match &result {
            Ok(_) => "ok".to_string(),
            Err(e) => e.code().to_string(),
        };
        assert_eq!(got, v.expect, "벡터 {}", v.name);
        let card = match result {
            Ok(ok) => {
                let a = ok.approval;
                let def = cfg.actions.get(&a.action, &a.action_type_version).unwrap();
                String::from_utf8(card_canonical(&a, def).unwrap()).unwrap()
            }
            Err(_) => String::new(),
        };
        assert_eq!(card, v.card, "벡터 {}", v.name);

        if v.expect == "ok" {
            // ed25519 서명은 결정적이므로 같은 payload를 다시 서명하면 같은 봉투가 나와야 한다.
            let env: Env = serde_json::from_str(&v.envelope).unwrap();
            let payload = B64.decode(&env.payload).unwrap();
            let resigned = String::from_utf8(common::sign(&payload)).unwrap();
            assert_eq!(resigned, v.envelope, "벡터 {}", v.name);
        }
    }
}
