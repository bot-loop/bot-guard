//! bot-approval#7과 공유하는 테스트 벡터. 같은 파일로 Go 쪽도 같은 봉투를 만들어야 한다.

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
    sig: String,
}

#[test]
fn 벡터_파일() {
    let raw = include_str!("../testdata/approval/v1/vectors.json");
    let vectors: Vec<Vector> = serde_json::from_str(raw).unwrap();
    assert!(!vectors.is_empty());
    for v in vectors {
        let got = match verify(v.envelope.as_bytes(), &common::cfg(v.min_approvers), v.now) {
            Ok(_) => "ok".to_string(),
            Err(e) => e.code().to_string(),
        };
        assert_eq!(got, v.expect, "벡터 {}", v.name);

        if v.expect == "ok" {
            // ed25519 서명은 결정적이므로 같은 payload를 다시 서명하면 같은 sig가 나와야 한다.
            let env: Env = serde_json::from_str(&v.envelope).unwrap();
            let payload = B64.decode(&env.payload).unwrap();
            let resigned = common::sign(&payload);
            let resigned: Env = serde_json::from_slice(&resigned).unwrap();
            assert_eq!(
                resigned.sig,
                env.sig,
                "벡터 {}: 다시 서명한 봉투\n{}",
                v.name,
                String::from_utf8_lossy(&common::sign(&payload))
            );
        }
    }
}
