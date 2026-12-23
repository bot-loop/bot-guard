//! 실행기가 만든 공통 기록을 고정한 bot-record 스키마와 견준다.

mod common;
mod exec_support;

use std::sync::atomic::Ordering;

use bot_guard::exec::handlers::{ExecuteError, Observation};
use bot_guard::exec::{Executor, Record, Refusal, RunError, State};
use exec_support::*;
use serde::Deserialize;
use serde_json::{Value, json};

const FAKE_TOKEN: &str = "ghs_FAKETOKENFAKETOKEN123";
const BOUND_SHA: &str = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";

/// `scripts/pins.sh`가 `testdata/bot-record/commit.txt`의 스키마에서 만든다.
#[derive(Deserialize)]
struct SpanKeys {
    required: Vec<String>,
    keys: Vec<String>,
}

fn span_keys() -> SpanKeys {
    serde_json::from_str(include_str!("../testdata/bot-record/span-keys.json")).unwrap()
}

fn setup() -> (TempDir, Fake) {
    let dir = TempDir::new();
    let fake = Fake::new(&dir.0);
    (dir, fake)
}

fn line(record: &Record) -> String {
    let line = record.line(&|_| false).unwrap();
    assert!(!line.contains('\n'));
    line
}

fn parsed(record: &Record) -> Value {
    serde_json::from_str(&line(record)).unwrap()
}

fn row_record(executor: &Executor, c: char) -> Value {
    parsed(&executor.record(&nonce(c)).unwrap().unwrap())
}

fn refuse(executor: &Executor, envelope: &[u8]) -> Refusal {
    match executor.run(envelope) {
        Err(RunError::Refused(why)) => why,
        other => panic!("거부되지 않음: {other:?}"),
    }
}

/// `bound_sha`와 `reason`까지 채운 봉투.
fn full_envelope(reason: &str) -> Vec<u8> {
    sealed(
        &common::vector_defs(),
        json!({
            "proposal_id": "p-1", "action": "create_issue", "target": "bot-loop/bot-guard",
            "reason": reason, "bound_sha": BOUND_SHA, "approvers": ["alice", "bob"],
            "approved_at": APPROVED_AT, "expires_at": EXPIRES_AT, "nonce": nonce('a'),
            "traceparent": "", "action_type_version": "0123456789abcdef", "params": {},
            "attachments": [], "card_template": 1,
        }),
    )
}

/// 성공, 실패, 미확인, 검증된 거부, 검증 안 된 거부. 넣을 수 있는 속성은 모두 채운다.
fn every_kind() -> Vec<(&'static str, Value)> {
    let observations = [
        ("성공", None),
        (
            "실패",
            Some(Observation::Mismatch {
                external_ref: "ref-1".into(),
                detail: "d".into(),
            }),
        ),
        ("미확인", Some(Observation::NoReader)),
    ];
    let env = full_envelope("p95 증가");
    let mut out = Vec::new();
    for (kind, observation) in observations {
        let (_dir, fake) = setup();
        fake.set(|s| s.observation = observation);
        let executor = fake.open();
        executor.run(&env).unwrap();
        out.push((kind, row_record(&executor, 'a')));
    }
    let (_dir, fake) = setup();
    fake.allow.store(false, Ordering::SeqCst);
    let executor = fake.open();
    let why = refuse(&executor, &env);
    let refused = executor.refusal_record(&env, &why, NOW);
    out.push(("검증된 거부", parsed(&refused)));
    let why = refuse(&executor, b"{}");
    let refused = executor.refusal_record(b"{}", &why, NOW);
    out.push(("검증 안 된 거부", parsed(&refused)));
    out
}

#[test]
fn required_keys_are_present() {
    let required = span_keys().required;
    assert_eq!(required.len(), 6);
    for (kind, run) in every_kind() {
        for key in &required {
            let value = run["attrs"][key].as_str();
            assert!(value.is_some_and(|v| !v.is_empty()), "{kind}: {key}");
        }
        for key in ["start", "end"] {
            assert!(run[key].is_string(), "{kind}: {key}");
        }
    }
}

#[test]
fn keys_are_in_schema() {
    let known = span_keys().keys;
    for (kind, run) in every_kind() {
        let steps = run["steps"].as_array().into_iter().flatten();
        let step_attrs = steps.map(|step| &step["attrs"]);
        for attrs in std::iter::once(&run["attrs"]).chain(step_attrs) {
            for key in attrs.as_object().unwrap().keys() {
                assert!(
                    known.contains(key) || key == "bot.external_ref",
                    "{kind}: {key}"
                );
            }
        }
    }
}

/// 기대값은 설계 문서 #6 절의 형식을 글자로 옮긴 것이다.
#[test]
fn executed_record_has_contract_shape() {
    let (_dir, fake) = setup();
    let now = fake.now.clone();
    fake.set(|s| {
        s.in_check = Some(Box::new({
            let now = now.clone();
            move || now.store(NOW + 1, Ordering::SeqCst)
        }));
        s.in_execute = Some(Box::new(move || now.store(NOW + 5, Ordering::SeqCst)));
    });
    let executor = fake.open();
    executor
        .run(&full_envelope("p95 \"증가\"\n둘째 줄"))
        .unwrap();
    // 끝난 건의 시각은 저장한 값이다. 나중에 만들어도 같다.
    fake.now.store(NOW + 1000, Ordering::SeqCst);

    let mut run = row_record(&executor, 'a');
    let action = run["attrs"]["bot.proposed_action"].take();
    assert_eq!(
        serde_json::from_str::<Value>(action.as_str().unwrap()).unwrap(),
        json!({"action": "create_issue", "target": "bot-loop/bot-guard", "reason": "p95 \"증가\"\n둘째 줄"})
    );
    assert_eq!(
        run,
        json!({
            "attrs": {
                "bot.id": "bot-guard",
                "bot.version": env!("CARGO_PKG_VERSION"),
                "bot.trigger": "human",
                "bot.task_key": "p-1",
                "bot.execution_status": "success",
                "bot.data_scope": "internal",
                "bot.category": "readback_ok",
                "bot.proposed_action": null,
                "bot.approval_status": "approved",
                "bot.approved_by": "alice,bob",
                "bot.approval_bound_sha": BOUND_SHA,
                "bot.approval_expires_at": "2027-01-15T09:01:40Z",
                "bot.proposal_id": "p-1",
                "bot.action_type_version": "0123456789abcdef",
                "bot.external_ref": "ref-p-1",
            },
            "start": "2027-01-15T08:01:50Z",
            "end": "2027-01-15T08:01:55Z",
            "steps": [{
                "name": "readback",
                "start": "2027-01-15T08:01:51Z",
                "end": "2027-01-15T08:01:55Z",
                "attrs": {
                    "bot.tool.name": "readback",
                    "bot.tool.readonly": true,
                    "bot.tool.result_status": "ok",
                },
            }],
        })
    );
}

#[test]
fn empty_values_are_left_out() {
    let (_dir, fake) = setup();
    fake.set(|s| s.check_error = Some("title_too_long".into()));
    let executor = fake.open();
    let env = sealed(
        &common::vector_defs(),
        json!({
            "proposal_id": "p-1", "action": "create_issue", "target": "bot-loop/bot-guard",
            "reason": "", "bound_sha": "", "approvers": ["alice"],
            "approved_at": APPROVED_AT, "expires_at": EXPIRES_AT, "nonce": nonce('a'),
            "traceparent": "", "action_type_version": "0123456789abcdef", "params": {},
            "attachments": [], "card_template": 1,
        }),
    );
    executor.run(&env).unwrap();
    let run = row_record(&executor, 'a');
    assert_eq!(run["attrs"]["bot.execution_status"], "failure");
    assert_eq!(run["attrs"]["bot.category"], "check_failed");
    for key in ["bot.approval_bound_sha", "bot.external_ref"] {
        assert_eq!(run["attrs"].get(key), None, "{key}");
    }
    assert_eq!(run.get("steps"), None);
    // bot-record는 reason이 빈 bot.proposed_action을 거부한다
    let action = run["attrs"]["bot.proposed_action"].as_str().unwrap();
    let action: Value = serde_json::from_str(action).unwrap();
    assert_eq!(action["reason"], "(이유 없음)");
}

#[test]
fn handler_text_is_not_recorded() {
    let text = || format!("401 Authorization: Bearer {FAKE_TOKEN}");
    let scripts = [
        Script {
            check_error: Some(text()),
            ..Script::default()
        },
        Script {
            execute_error: Some(ExecuteError::NotApplied(text())),
            ..Script::default()
        },
        Script {
            execute_error: Some(ExecuteError::Unclear(text())),
            ..Script::default()
        },
        Script {
            observation: Some(Observation::Undetermined(text())),
            ..Script::default()
        },
        Script {
            observation: Some(Observation::Mismatch {
                external_ref: String::new(),
                detail: text(),
            }),
            ..Script::default()
        },
    ];
    for (i, script) in scripts.into_iter().enumerate() {
        let (_dir, fake) = setup();
        fake.set(|s| *s = script);
        let executor = fake.open();
        executor.run(&envelope("p-1", 'a')).unwrap();
        let row = executor.find(&nonce('a')).unwrap().unwrap();
        assert!(row.detail.contains(FAKE_TOKEN), "{i}");
        let line = line(&executor.record(&nonce('a')).unwrap().unwrap());
        assert!(!line.contains(FAKE_TOKEN), "{i}: {line}");
    }

    // 사람이 적은 메모
    let (_dir, fake) = setup();
    fake.set(|s| s.observation = Some(Observation::NoReader));
    let executor = fake.open();
    executor.run(&envelope("p-1", 'a')).unwrap();
    executor
        .resolve_by_human(&nonce('a'), true, "carol", FAKE_TOKEN)
        .unwrap();
    let record = executor.record(&nonce('a')).unwrap().unwrap();
    assert!(!line(&record).contains(FAKE_TOKEN));
    let run = parsed(&record);
    assert_eq!(run["attrs"]["bot.category"], "human");
    assert_eq!(run["attrs"]["bot.execution_status"], "success");
}

#[test]
fn unknown_is_undecidable() {
    let (_dir, fake) = setup();
    fake.set(|s| s.observation = Some(Observation::Undetermined("timeout".into())));
    let executor = fake.open();
    let verdict = executor.run(&envelope("p-1", 'a')).unwrap();
    assert_eq!(verdict.state, State::Unknown);
    fake.now.store(NOW + 60, Ordering::SeqCst);
    let run = row_record(&executor, 'a');
    assert_eq!(run["attrs"]["bot.execution_status"], "undecidable");
    assert_eq!(run["attrs"]["bot.category"], "readback_undetermined");
    // 끝나지 않은 건의 끝은 기록을 만든 시각이다
    assert_eq!(run["end"], "2027-01-15T08:02:50Z");
}

#[test]
fn refusal_code_keeps_validation_id() {
    let (_dir, fake) = setup();
    let executor = fake.open();
    let why = Refusal::NotAllowed("validation:public_only".into());
    let env = envelope("p-1", 'a');
    let run = parsed(&executor.refusal_record(&env, &why, NOW));
    assert_eq!(run["attrs"]["bot.refusal"], "validation:public_only");
}

#[test]
fn refusal_record_follows_verification() {
    let (_dir, fake) = setup();
    let executor = fake.open();
    let env = full_envelope("test");
    executor.run(&env).unwrap();

    let used = refuse(&executor, &env);
    let run = parsed(&executor.refusal_record(&env, &used, NOW + 3));
    let action = r#"{"action":"create_issue","reason":"test","target":"bot-loop/bot-guard"}"#;
    assert_eq!(
        run,
        json!({
            "attrs": {
                "bot.id": "bot-guard",
                "bot.version": env!("CARGO_PKG_VERSION"),
                "bot.trigger": "human",
                "bot.task_key": "p-1",
                "bot.execution_status": "failure",
                "bot.data_scope": "internal",
                "bot.refusal": "already_used",
                "bot.approval_status": "approved",
                "bot.proposed_action": action,
                "bot.approved_by": "alice,bob",
                "bot.approval_bound_sha": BOUND_SHA,
                "bot.approval_expires_at": "2027-01-15T09:01:40Z",
                "bot.proposal_id": "p-1",
                "bot.action_type_version": "0123456789abcdef",
            },
            "start": "2027-01-15T08:01:53Z",
            "end": "2027-01-15T08:01:53Z",
        })
    );

    let unverified = |status: &str, code: &str| {
        json!({
            "bot.id": "bot-guard",
            "bot.version": env!("CARGO_PKG_VERSION"),
            "bot.trigger": "human",
            "bot.task_key": "unverified",
            "bot.execution_status": "failure",
            "bot.data_scope": "internal",
            "bot.refusal": code,
            "bot.approval_status": status,
        })
    };
    // 서명이 틀린 봉투의 값은 기록에 옮기지 않는다
    let mut envelope: Value = serde_json::from_slice(&env).unwrap();
    envelope["sig"] = json!("A".repeat(86));
    let forged = envelope.to_string().into_bytes();
    let why = refuse(&executor, &forged);
    let run = parsed(&executor.refusal_record(&forged, &why, NOW));
    assert_eq!(run["attrs"], unverified("none", "bad_signature"));

    // 요청을 받은 뒤 잠금을 기다리는 사이 만료된 건
    fake.now.store(EXPIRES_AT, Ordering::SeqCst);
    let why = refuse(&executor, &env);
    let run = parsed(&executor.refusal_record(&env, &why, EXPIRES_AT - 1));
    assert_eq!(run["attrs"], unverified("expired", "expired"));
}

#[test]
fn revoked_key_leaves_row_values_only() {
    let (_dir, fake) = setup();
    fake.open().run(&full_envelope("test")).unwrap();
    let run = row_record(&fake.open_with(revoked_cfg()), 'a');
    let action =
        r#"{"action":"create_issue","reason":"(이유 없음)","target":"bot-loop/bot-guard"}"#;
    assert_eq!(
        run["attrs"],
        json!({
            "bot.id": "bot-guard",
            "bot.version": env!("CARGO_PKG_VERSION"),
            "bot.trigger": "human",
            "bot.task_key": "p-1",
            "bot.execution_status": "success",
            "bot.data_scope": "internal",
            "bot.category": "readback_ok",
            "bot.approval_status": "approved",
            "bot.proposed_action": action,
            "bot.proposal_id": "p-1",
            "bot.external_ref": "ref-p-1",
        })
    );
}

/// 저장한 봉투는 선점한 시각으로 검증한다. 만료된 뒤에 만들어도 승인 값이 남는다.
#[test]
fn record_survives_expiry() {
    let (_dir, fake) = setup();
    let executor = fake.open();
    executor.run(&envelope("p-1", 'a')).unwrap();
    let before = row_record(&executor, 'a');
    fake.now.store(EXPIRES_AT + 1, Ordering::SeqCst);
    assert_eq!(row_record(&executor, 'a'), before);
    assert_eq!(before["attrs"]["bot.approved_by"], "alice");
}

/// 기대값은 설계 문서 #20 절의 「만료 정리」를 글자로 옮긴 것이다.
#[test]
fn cleanup_record_has_contract_shape() {
    let keys = span_keys();
    for (ok, status) in [(true, "success"), (false, "failure")] {
        let run = parsed(&Record::cleanup("edge-1", ok, NOW, NOW + 2));
        let want = json!({
            "attrs": {
                "bot.id": "bot-guard",
                "bot.version": env!("CARGO_PKG_VERSION"),
                "bot.trigger": "schedule",
                "bot.task_key": "cleanup:edge-1",
                "bot.execution_status": status,
                "bot.data_scope": "internal",
                "bot.category": "cleanup",
                "bot.approval_status": "none",
            },
            "start": "2027-01-15T08:01:50Z",
            "end": "2027-01-15T08:01:52Z",
        });
        assert_eq!(run, want);
        let attrs = run["attrs"].as_object().unwrap();
        assert!(keys.required.iter().all(|key| attrs.contains_key(key)));
        assert!(attrs.keys().all(|key| keys.keys.contains(key)));
    }
    // 시계가 뒤로 가도 끝이 시작보다 이르지 않다
    let run = parsed(&Record::cleanup("edge-1", true, NOW, NOW - 5));
    assert_eq!(run["end"], run["start"]);
}

#[test]
fn missing_row_has_no_record() {
    let (_dir, fake) = setup();
    assert!(fake.open().record(&nonce('a')).unwrap().is_none());
}
