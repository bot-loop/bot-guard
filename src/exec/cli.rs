//! `bot-guard exec init`, `run`, `reconcile`, `cleanup`. 계약은 `docs/design/v0.1-executor.md`의 #25, #20 절.
//! 표준 출력에는 기록 줄만, 표준 오류에는 고정 코드와 설명만 쓴다.

use std::ffi::{OsStr, OsString};
use std::io::{self, Read, Write};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use jiff::Timestamp;
use rustix::fs::OFlags;

use super::blocklist::{self, FileBlocklist};
use super::{
    Allowlist, AttachmentSource, Executor, Notifier, Now, Record, Refusal, Row, RunError, State,
    StoreError, create_store, handlers,
};
use crate::actions::ActionTypes;
use crate::approval::{self, MAX_ATTACHMENT_BYTES, MAX_ENVELOPE_BYTES};
use crate::config::{ApprovalConfig, ConfigError, ExecConfig, GuardConfig};
use crate::sandbox;
use crate::token::Token;

const USAGE: &str = "bot-guard exec init --store <DB 경로> | \
     bot-guard exec run --config <파일> --store <DB 경로> --envelope <파일|-> [--attachment <이름>=<파일|->]... | \
     bot-guard exec reconcile --config <파일> --store <DB 경로> | \
     bot-guard exec cleanup --config <파일>";
const MAX_CONFIG_BYTES: u64 = 65_536;

const SUCCEEDED: u8 = 0;
const FAILED: u8 = 1;
const UNKNOWN: u8 = 3;
/// 실행은 끝났고 기록 줄을 쓰지 못함.
const NOT_RECORDED: u8 = 4;

/// `exec` 뒤의 인자를 받아 종료 코드를 돌려준다. Err이면 바깥 시스템을 바꾸지 않았다.
pub fn main(args: &[OsString]) -> Result<u8, sandbox::Refusal> {
    match Command::parse(args).ok_or_else(|| sandbox::Refusal::new("usage", USAGE))? {
        Command::Init { store } => {
            create_store(store, now()).map_err(store_refusal)?;
            Ok(SUCCEEDED)
        }
        Command::Run {
            config,
            store,
            envelope,
            attachments,
        } => run(config, store, envelope, attachments),
        Command::Reconcile { config, store } => reconcile(config, store),
        Command::Cleanup { config } => cleanup(config),
    }
}

/// 표준 오류 한 줄. 표준 오류가 닫혀도 실행과 종료 코드는 그대로여야 해서 쓰기 실패를 무시한다.
pub(super) fn log(line: &str) {
    let _ = sandbox::log(&format!("exec: {line}"));
}

fn now() -> i64 {
    Timestamp::now().as_second()
}

fn store_refusal(error: StoreError) -> sandbox::Refusal {
    sandbox::Refusal::new("store", error.to_string())
}

#[derive(Debug, PartialEq, Eq)]
enum Command<'a> {
    Init {
        store: &'a Path,
    },
    Run {
        config: &'a Path,
        store: &'a Path,
        envelope: &'a OsStr,
        attachments: Vec<(&'a str, &'a OsStr)>,
    },
    Reconcile {
        config: &'a Path,
        store: &'a Path,
    },
    Cleanup {
        config: &'a Path,
    },
}

impl Command<'_> {
    /// 옵션은 적은 순서만 받는다.
    fn parse(args: &[OsString]) -> Option<Command<'_>> {
        let (sub, options) = args.split_first()?;
        let (pairs, []) = options.as_chunks::<2>() else {
            return None;
        };
        match (sub.to_str()?, pairs) {
            ("init", [[s, store]]) if s == "--store" => Some(Command::Init {
                store: Path::new(store),
            }),
            ("reconcile", [[c, config], [s, store]]) if c == "--config" && s == "--store" => {
                Some(Command::Reconcile {
                    config: Path::new(config),
                    store: Path::new(store),
                })
            }
            ("cleanup", [[c, config]]) if c == "--config" => Some(Command::Cleanup {
                config: Path::new(config),
            }),
            ("run", [[c, config], [s, store], [e, envelope], rest @ ..])
                if c == "--config" && s == "--store" && e == "--envelope" =>
            {
                let attachments = rest
                    .iter()
                    .map(|[flag, value]| {
                        (flag == "--attachment").then(|| split_attachment(value))?
                    })
                    .collect::<Option<Vec<_>>>()?;
                // 표준 입력은 한 번만 읽을 수 있다
                let inputs = attachments.iter().map(|(_, input)| *input);
                if inputs
                    .chain([envelope.as_os_str()])
                    .filter(|i| *i == "-")
                    .count()
                    > 1
                {
                    return None;
                }
                Some(Command::Run {
                    config: Path::new(config),
                    store: Path::new(store),
                    envelope,
                    attachments,
                })
            }
            _ => None,
        }
    }
}

/// `<이름>=<파일|->`. 첨부 이름에는 `=`가 없어 첫 `=`에서 나눈다.
fn split_attachment(value: &OsStr) -> Option<(&str, &OsStr)> {
    let bytes = value.as_bytes();
    let at = bytes.iter().position(|&b| b == b'=')?;
    let name = std::str::from_utf8(&bytes[..at]).ok()?;
    let input = OsStr::from_bytes(&bytes[at + 1..]);
    (!name.is_empty() && !input.is_empty()).then_some((name, input))
}

/// 일반 파일만 연다. FIFO를 열다 멈추지 않게 NONBLOCK으로 열고, 연 파일의 종류를 본다.
fn open_regular(path: &Path) -> io::Result<std::fs::File> {
    let file = std::fs::OpenOptions::new()
        .read(true)
        .custom_flags(OFlags::NONBLOCK.bits().cast_signed())
        .open(path)?;
    if !file.metadata()?.is_file() {
        return Err(io::Error::other("일반 파일이 아닙니다"));
    }
    Ok(file)
}

/// `max`를 넘었는지 알아볼 수 있게 한 바이트까지만 더 읽는다.
fn read_up_to(input: impl Read, max: u64) -> io::Result<Vec<u8>> {
    let mut bytes = Vec::new();
    input.take(max + 1).read_to_end(&mut bytes)?;
    Ok(bytes)
}

/// 설정에 있는 토큰 파일과 시작할 때의 값.
struct Tokens {
    files: Vec<PathBuf>,
    at_start: Vec<Token>,
}

impl Tokens {
    fn read(cfg: &ExecConfig) -> Result<Tokens, &'static str> {
        let github = cfg.github.as_ref().map(|g| &g.token_file);
        let alertmanager = cfg
            .alertmanager
            .as_ref()
            .and_then(|a| a.token_file.as_ref());
        let files: Vec<PathBuf> = github.into_iter().chain(alertmanager).cloned().collect();
        let at_start = read_tokens(&files)?;
        Ok(Tokens { files, at_start })
    }

    /// 실행하는 동안 교체됐을 수 있어 쓰기 직전에 다시 읽은 토큰도 찾는다.
    fn write_record(&self, record: &Record) -> Result<(), String> {
        let current = read_tokens(&self.files).map_err(|why| format!("토큰 파일: {why}"))?;
        let leaked = |bytes: &[u8]| {
            let mut tokens = self.at_start.iter().chain(&current);
            tokens.any(|token| token.appears_in(bytes))
        };
        print_record(record, &leaked)
    }

    /// 거부의 기록 줄을 쓰고 표준 오류에 적을 거부를 만든다. 기록에 실패해도 거부는 그대로다.
    fn refuse(&self, record: &Record, code: &'static str, detail: String) -> sandbox::Refusal {
        self.record_or_log(record);
        // 봉투를 해석하지 못한 이유에는 받은 글이 섞인다
        let leaked = self
            .at_start
            .iter()
            .any(|t| t.appears_in(detail.as_bytes()));
        let detail = if leaked {
            "설명에 비밀값이 있어 적지 않았습니다".into()
        } else {
            detail
        };
        sandbox::Refusal::new(code, detail)
    }

    fn record_or_log(&self, record: &Record) -> bool {
        written(self.write_record(record))
    }

    /// 저장소의 행으로 만든 기록 줄을 쓴다.
    fn record_stored(&self, executor: &Executor, nonce: &str) -> bool {
        match executor.record(nonce) {
            Ok(Some(record)) => self.record_or_log(&record),
            Ok(None) => {
                log(&format!("기록할 행이 없습니다(nonce {nonce})"));
                false
            }
            Err(e) => {
                log(&format!("기록 줄을 만들지 못했습니다(nonce {nonce}): {e}"));
                false
            }
        }
    }
}

fn print_record(record: &Record, leaked: &dyn Fn(&[u8]) -> bool) -> Result<(), String> {
    let line = record.line(leaked).map_err(|e| e.to_string())?;
    let mut stdout = io::stdout().lock();
    stdout
        .write_all(format!("{line}\n").as_bytes())
        .and_then(|()| stdout.flush())
        .map_err(|e| e.to_string())
}

/// 기록 줄을 썼는지. 쓰지 못한 이유는 표준 오류에 남긴다.
fn written(outcome: Result<(), String>) -> bool {
    outcome
        .inspect_err(|why| log(&format!("기록 줄을 쓰지 못했습니다: {why}")))
        .is_ok()
}

fn read_tokens(files: &[PathBuf]) -> Result<Vec<Token>, &'static str> {
    files.iter().map(|f| Token::read(f)).collect()
}

/// 알림을 보낼 곳이 정해질 때까지 실패로 답해 `notified_at`을 비워 둔다.
struct NoNotifier;

impl Notifier for NoNotifier {
    fn unresolved(&self, _: &Row) -> Result<(), String> {
        Err("알림을 보낼 곳이 정해지지 않았습니다".into())
    }
}

/// 설정에서 만든 것. 저장소를 열기 전에 모두 확인한다.
struct Startup {
    approval: ApprovalConfig,
    allowlist: Allowlist,
    tokens: Tokens,
}

fn malformed(why: String) -> sandbox::Refusal {
    sandbox::Refusal::new("config_malformed", why)
}

fn read_config(config: &Path) -> Result<GuardConfig, sandbox::Refusal> {
    let bytes = open_regular(config)
        .and_then(|file| read_up_to(file, MAX_CONFIG_BYTES))
        .map_err(|e| {
            sandbox::Refusal::new("config_unreadable", format!("{}: {e}", config.display()))
        })?;
    if bytes.len() as u64 > MAX_CONFIG_BYTES {
        return Err(malformed(format!("{MAX_CONFIG_BYTES}바이트를 넘습니다")));
    }
    let text = std::str::from_utf8(&bytes).map_err(|_| malformed("UTF-8이 아닙니다".into()))?;
    GuardConfig::from_toml_str(text).map_err(|e| malformed(describe(&e)))
}

impl Startup {
    fn read(config: &Path) -> Result<Startup, sandbox::Refusal> {
        let cfg = read_config(config)?;
        let exec = cfg.exec.ok_or_else(|| {
            sandbox::Refusal::new("exec_config_missing", "설정에 [exec] 절이 없습니다")
        })?;
        let clock: Now = Arc::new(now);
        let handlers = handlers::build(&exec, &clock);
        let allowlist = ActionTypes::pinned()
            .map_err(|e| malformed(e.to_string()))
            .and_then(|types| {
                Allowlist::new(types, &exec, handlers, clock).map_err(|e| malformed(describe(&e)))
            })?;
        let tokens =
            Tokens::read(&exec).map_err(|why| sandbox::Refusal::new("token_unavailable", why))?;
        Ok(Startup {
            approval: cfg.approval,
            allowlist,
            tokens,
        })
    }
}

/// `toml`의 오류는 원문 줄을 함께 찍으므로 위치와 메시지만 옮긴다.
fn describe(error: &ConfigError) -> String {
    match error {
        ConfigError::Parse(why) => {
            let mut lines = why.lines();
            let first = lines.next().unwrap_or_default();
            lines
                .next_back()
                .map_or(first.to_owned(), |message| format!("{first}: {message}"))
        }
        other => other.to_string(),
    }
}

fn open(
    store: &Path,
    approval: ApprovalConfig,
    allowlist: Allowlist,
) -> Result<Executor, StoreError> {
    Executor::open(
        store,
        approval,
        Box::new(allowlist),
        Box::new(NoNotifier),
        Box::new(now),
    )
}

/// 표준 입력으로 받은 첨부는 미리 읽어 두고, 파일은 확인할 때 연다.
enum Input<'a> {
    File(&'a Path),
    Stdin(io::Result<Vec<u8>>),
}

struct Inputs<'a>(Vec<(&'a str, Input<'a>)>);

impl<'a> Inputs<'a> {
    fn read(attachments: Vec<(&'a str, &'a OsStr)>) -> Inputs<'a> {
        let read = |(name, input): (&'a str, &'a OsStr)| {
            let input = if input == "-" {
                Input::Stdin(read_up_to(
                    io::stdin(),
                    MAX_ATTACHMENT_BYTES.cast_unsigned(),
                ))
            } else {
                Input::File(Path::new(input))
            };
            (name, input)
        };
        Inputs(attachments.into_iter().map(read).collect())
    }
}

impl AttachmentSource for Inputs<'_> {
    fn names(&self) -> Vec<String> {
        self.0.iter().map(|(name, _)| (*name).to_owned()).collect()
    }

    fn open(&self, name: &str) -> io::Result<Box<dyn Read + '_>> {
        let found = self.0.iter().find(|(n, _)| *n == name);
        match found.map(|(_, input)| input) {
            Some(Input::File(path)) => Ok(Box::new(open_regular(path)?)),
            Some(Input::Stdin(Ok(bytes))) => Ok(Box::new(bytes.as_slice())),
            Some(Input::Stdin(Err(e))) => Err(e.kind().into()),
            None => Err(io::ErrorKind::NotFound.into()),
        }
    }
}

fn run(
    config: &Path,
    store: &Path,
    envelope: &OsStr,
    attachments: Vec<(&str, &OsStr)>,
) -> Result<u8, sandbox::Refusal> {
    let Startup {
        approval: cfg,
        allowlist,
        tokens,
    } = Startup::read(config)?;
    let max = MAX_ENVELOPE_BYTES as u64;
    let envelope = if envelope == "-" {
        read_up_to(io::stdin(), max)
    } else {
        open_regular(Path::new(envelope)).and_then(|file| read_up_to(file, max))
    }
    .map_err(|e| sandbox::Refusal::new("envelope_unreadable", e.to_string()))?;
    let source = Inputs::read(attachments);

    let at = now();
    // 실행기도 다시 검증한다. 여기서는 저장소를 열지 못한 거부의 기록과 결과 줄의 nonce에 쓴다.
    let approval = match approval::verify(&envelope, &cfg, at) {
        Ok(verified) => verified.approval,
        Err(e) => {
            let why = Refusal::Approval(e.clone());
            let record = Record::refused(&why, Err(&e), at);
            return Err(tokens.refuse(&record, why.code(), why.to_string()));
        }
    };
    let store_refused = |error: StoreError| {
        // `bot.refusal`에 적을 코드만 빌린다. 저장소 오류는 실행기의 거부 종류에 없다.
        let why = Refusal::NotAllowed("store".into());
        let record = Record::refused(&why, Ok(&approval), at);
        tokens.refuse(&record, "store", error.to_string())
    };
    let executor = open(store, cfg, allowlist).map_err(store_refused)?;
    let nonce = approval.nonce.as_str();
    let verdict = match executor.run_with(&envelope, &source) {
        Ok(verdict) => verdict,
        Err(RunError::Refused(why)) => {
            let record = executor.refusal_record(&envelope, &why, at);
            return Err(tokens.refuse(&record, why.code(), why.to_string()));
        }
        Err(RunError::Store {
            error,
            called: false,
        }) => return Err(store_refused(error)),
        Err(e @ RunError::Store { called: true, .. }) => {
            log(&format!("nonce={nonce} {e}"));
            return Ok(UNKNOWN);
        }
    };
    log(&format!(
        "nonce={nonce} state={} reason={}",
        verdict.state.as_str(),
        verdict.reason
    ));
    let recorded = tokens.record_stored(&executor, nonce);
    Ok(match verdict.state {
        State::Succeeded if recorded => SUCCEEDED,
        State::Succeeded => NOT_RECORDED,
        State::Failed => FAILED,
        State::Started | State::Unknown => UNKNOWN,
    })
}

fn reconcile(config: &Path, store: &Path) -> Result<u8, sandbox::Refusal> {
    let Startup {
        approval,
        allowlist,
        tokens,
    } = Startup::read(config)?;
    let executor = open(store, approval, allowlist).map_err(store_refusal)?;
    let before = executor.unresolved().map_err(store_refusal)?;
    let outcome = executor.reconcile();
    // 도중에 실패해도 그 앞에서 확정된 건은 다시 확정되지 않으므로 기록을 먼저 쓴다
    let mut recorded = true;
    for Row { nonce, .. } in &before {
        let row = executor.find(nonce).map_err(store_refusal)?;
        if row.is_some_and(|r| matches!(r.state, State::Succeeded | State::Failed)) {
            recorded &= tokens.record_stored(&executor, nonce);
        }
    }
    let left = outcome.map_err(store_refusal)?;
    for row in &left {
        log(&format!(
            "nonce={} action={} reason={}",
            row.nonce, row.action, row.reason
        ));
    }
    Ok(if !left.is_empty() {
        UNKNOWN
    } else if recorded {
        SUCCEEDED
    } else {
        NOT_RECORDED
    })
}

/// 게이트웨이마다 만료된 차단을 지우고 기록 줄을 쓴다. 한 곳이 실패해도 나머지를 계속한다.
/// 저장소와 토큰을 쓰지 않으므로 읽지 않는다. 그 파일이 틀려도 만료된 차단은 풀려야 한다.
fn cleanup(config: &Path) -> Result<u8, sandbox::Refusal> {
    let block_ip = read_config(config)?
        .exec
        .and_then(|exec| exec.block_ip)
        .ok_or_else(|| {
            sandbox::Refusal::new(
                "exec_config_missing",
                "설정에 [exec.block_ip] 절이 없습니다",
            )
        })?;
    let (mut cleaned, mut recorded) = (true, true);
    for gateway in &block_ip.gateways {
        let name = &gateway.name;
        let start = now();
        let outcome = blocklist::clean(&FileBlocklist::new(&gateway.file), start);
        match outcome {
            Ok(removed) => log(&format!("gateway={name} removed={removed}")),
            Err(code) => log(&format!("gateway={name} reason={code}")),
        }
        cleaned &= outcome.is_ok();
        let record = Record::cleanup(name, outcome.is_ok(), start, now());
        // 읽은 토큰이 없고 기록에는 설정의 게이트웨이 이름과 고정 문자열뿐이다
        recorded &= written(print_record(&record, &|_| false));
    }
    Ok(if !cleaned {
        FAILED
    } else if recorded {
        SUCCEEDED
    } else {
        NOT_RECORDED
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(line: &str) -> Vec<OsString> {
        line.split_whitespace().map(OsString::from).collect()
    }

    #[test]
    fn option_order_is_fixed() {
        for bad in [
            "",
            "init",
            "init --store",
            "init --store a b",
            "init --config a",
            "cleanup",
            "cleanup --store a",
            "cleanup --config a --store b",
            "reconcile --store b --config a",
            "reconcile --config a",
            "run --config a --store b",
            "run --config a --envelope c --store b",
            "run --config a --store b --envelope c --attachment",
            "run --config a --store b --envelope c --attachment x",
            "run --config a --store b --envelope c --attachment =x",
            "run --config a --store b --envelope c --attachment x=",
            "run --config a --store b --envelope c --token x",
            "run --config a --store b --envelope - --attachment x=-",
            "run --config a --store b --envelope c --attachment x=- --attachment y=-",
        ] {
            assert_eq!(Command::parse(&args(bad)), None, "{bad}");
        }
        let cleanup = args("cleanup --config a");
        let want = Command::Cleanup {
            config: Path::new("a"),
        };
        assert_eq!(Command::parse(&cleanup), Some(want));
        let line = "run --config a --store b --envelope - --attachment x=c=d --attachment y=./-";
        let args = args(line);
        let want = Command::Run {
            config: Path::new("a"),
            store: Path::new("b"),
            envelope: OsStr::new("-"),
            attachments: vec![("x", OsStr::new("c=d")), ("y", OsStr::new("./-"))],
        };
        assert_eq!(Command::parse(&args), Some(want));
    }

    #[test]
    fn reading_stops_after_one_extra_byte() {
        for (given, want) in [(9, 9), (10, 10), (11, 11), (5000, 11)] {
            let input = io::repeat(b'x').take(given);
            assert_eq!(read_up_to(input, 10).unwrap().len(), want);
        }
    }

    #[test]
    fn config_error_omits_source_line() {
        let source = "[approval]\nmin_approvers = 1\ntoken = \"ghs_FAKEFAKEFAKEFAKE\"\n";
        let error = GuardConfig::from_toml_str(source).unwrap_err();
        assert!(error.to_string().contains("ghs_FAKE"));
        let text = describe(&error);
        assert!(!text.contains("ghs_FAKE"), "{text}");
        assert!(text.contains("line 3"), "{text}");
        assert!(text.contains("unknown field `token`"), "{text}");
    }
}
