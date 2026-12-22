//! bot-approval#12와 공유하는 테스트 벡터. 같은 파일로 Go 쪽도 같은 봉투를 만들어야 한다.

mod common;

use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD as B64;
use bot_guard::approval::verify;
use serde::Deserialize;

#[derive(Deserialize)]
struct Vector {
    name: String,
    envelope: String,
    now: i64,
    min_approvers: usize,
    expect: String,
}

#[derive(Deserialize)]
struct Env {
    payload: String,
}

/// 벡터를 빼거나 더하면 이 목록도 함께 고쳐야 한다.
const NAMES: [&str; 31] = [
    "정상 1명",
    "정상 2명",
    "params 정의 순서",
    "params 정수 경계",
    "문자열 이스케이프",
    "정책 승인과 첨부",
    "필드 변조",
    "v1 접두사로 서명",
    "봉투 버전 1",
    "만료",
    "승인자 부족",
    "payload 모르는 필드",
    "payload 필드 누락",
    "attachments 모르는 필드",
    "params 중복 키",
    "params 소수",
    "params 지수",
    "params 음의 영",
    "params 불리언",
    "params null",
    "params 중첩",
    "params 정수 범위 밖",
    "params i64 밖",
    "action_type_version 형식",
    "정책 승인 버전 불일치",
    "정책 승인 금지 액션",
    "해석 불가 payload와 위조 서명",
    "봉투 모르는 필드",
    "봉투 배열",
    "payload 배열",
    "attachments 배열",
];

const VECTORS: &str = include_str!("../testdata/approval/v2/vectors.json");

#[test]
fn 벡터_이름_목록_고정() {
    let vectors: Vec<Vector> = serde_json::from_str(VECTORS).unwrap();
    let names: Vec<&str> = vectors.iter().map(|v| v.name.as_str()).collect();
    assert_eq!(names, NAMES);
}

#[test]
fn 벡터_파일() {
    let vectors: Vec<Vector> = serde_json::from_str(VECTORS).unwrap();
    for v in vectors {
        let got = match verify(v.envelope.as_bytes(), &common::cfg(v.min_approvers), v.now) {
            Ok(_) => "ok".to_string(),
            Err(e) => e.code().to_string(),
        };
        assert_eq!(got, v.expect, "벡터 {}", v.name);

        if v.expect == "ok" {
            // ed25519 서명은 결정적이므로 같은 payload를 다시 서명하면 같은 봉투가 나와야 한다.
            let env: Env = serde_json::from_str(&v.envelope).unwrap();
            let payload = B64.decode(&env.payload).unwrap();
            let resigned = String::from_utf8(common::sign(&payload)).unwrap();
            assert_eq!(resigned, v.envelope, "벡터 {}", v.name);
        }
    }
}
