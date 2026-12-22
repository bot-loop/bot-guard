//! 첨부를 확인한 뒤에만 실행한다. 거부하면 핸들러도 저장소도 건드리지 않는다.

mod common;
mod exec_support;

use bot_guard::exec::{AttachmentError, AttachmentSource, Executor, Refusal, RunError, State};
use exec_support::*;

const BODY: &[u8] = b"p95 rose";
/// `BODY`와 길이가 같다.
const OTHER: &[u8] = b"p95 fell";

fn setup() -> (TempDir, Fake) {
    let dir = TempDir::new();
    let fake = Fake::new(&dir.0);
    (dir, fake)
}

fn body(contents: &[&'static [u8]]) -> Files {
    Files::new(&[("body.md", contents)])
}

fn assert_untouched(fake: &Fake, executor: &Executor) {
    assert_eq!(fake.bodies.lock().unwrap().len(), 0);
    assert_eq!(calls(&fake.dir), 0);
    assert_eq!(readbacks(&fake.dir), 0);
    assert_eq!(executor.find(&nonce('a')).unwrap(), None);
}

/// 거부했고 승인이 소모되지 않았는지 본다.
fn assert_refused(source: &dyn AttachmentSource, want: AttachmentError) {
    let (_dir, fake) = setup();
    let executor = fake.open();
    let envelope = envelope_with(&[("body.md", BODY)]);
    let result = executor.run_with(&envelope, source);
    assert_eq!(result, Err(RunError::Refused(Refusal::Attachment(want))));
    assert_untouched(&fake, &executor);
}

#[test]
fn missing_attachment_is_refused() {
    assert_refused(&Files::default(), AttachmentError::Missing);

    // 첨부를 받지 않는 `run`도 같다. 첨부가 없는 승인은 그대로 실행한다
    let (_dir, fake) = setup();
    let executor = fake.open();
    let missing = RunError::Refused(Refusal::Attachment(AttachmentError::Missing));
    let result = executor.run(&envelope_with(&[("body.md", BODY)]));
    assert_eq!(result, Err(missing));
    assert_untouched(&fake, &executor);
    let verdict = executor.run(&envelope_with(&[])).unwrap();
    assert_eq!(verdict.state, State::Succeeded);
}

#[test]
fn hash_mismatch_is_refused() {
    assert_eq!(BODY.len(), OTHER.len());
    assert_refused(&body(&[OTHER]), AttachmentError::Hash);
}

#[test]
fn size_mismatch_is_refused() {
    assert_refused(&body(&[b"p95 ros"]), AttachmentError::Size);
    assert_refused(&body(&[b"p95 rose."]), AttachmentError::Size);
}

#[test]
fn undeclared_attachment_is_refused() {
    let extra = Files::new(&[("body.md", &[BODY]), ("extra.md", &[BODY])]);
    assert_refused(&extra, AttachmentError::Unexpected);
    assert_eq!(*extra.opened.lock().unwrap(), [""; 0]);
}

#[test]
fn refused_attachment_does_not_consume_approval() {
    let (_dir, fake) = setup();
    let executor = fake.open();
    let envelope = envelope_with(&[("body.md", BODY)]);
    let wrong = executor.run_with(&envelope, &body(&[OTHER]));
    let hash = Refusal::Attachment(AttachmentError::Hash);
    assert_eq!(wrong, Err(RunError::Refused(hash)));
    assert_untouched(&fake, &executor);
    let verdict = executor.run_with(&envelope, &body(&[BODY])).unwrap();
    assert_eq!(verdict.state, State::Succeeded);
    assert_eq!(calls(&fake.dir), 1);
}

/// 두 번째로 열면 다른 바이트가 나온다.
#[test]
fn handler_sees_verified_bytes() {
    let (_dir, fake) = setup();
    let source = body(&[BODY, OTHER]);
    let verdict = fake
        .open()
        .run_with(&envelope_with(&[("body.md", BODY)]), &source)
        .unwrap();
    assert_eq!(verdict.state, State::Succeeded);
    let seen = Some(BODY.to_vec());
    assert_eq!(*fake.bodies.lock().unwrap(), [seen.clone(), seen]);
    assert_eq!(*source.opened.lock().unwrap(), ["body.md"]);
}

#[test]
fn attachments_are_opened_after_allowlist() {
    let (_dir, fake) = setup();
    fake.allow.store(false, std::sync::atomic::Ordering::SeqCst);
    let source = body(&[OTHER]);
    let result = fake
        .open()
        .run_with(&envelope_with(&[("body.md", BODY)]), &source);
    let refused = Refusal::NotAllowed("not_listed".into());
    assert_eq!(result, Err(RunError::Refused(refused)));
    assert_eq!(*source.opened.lock().unwrap(), [""; 0]);
}

#[test]
fn refusal_record_has_attachment_code() {
    let (_dir, fake) = setup();
    let executor = fake.open();
    let envelope = envelope_with(&[("body.md", BODY)]);
    for (error, code) in [
        (AttachmentError::Missing, "attachment_missing"),
        (AttachmentError::Unexpected, "attachment_unexpected"),
        (AttachmentError::Size, "attachment_size"),
        (AttachmentError::Hash, "attachment_hash"),
        (AttachmentError::Io, "attachment_io"),
    ] {
        let record = executor.refusal_record(&envelope, &Refusal::Attachment(error), NOW);
        let line = record.line(&|_| false).unwrap();
        let run: serde_json::Value = serde_json::from_str(&line).unwrap();
        assert_eq!(run["attrs"]["bot.refusal"], code);
        assert_eq!(run["attrs"]["bot.proposal_id"], "p-1");
    }
}
