//! 읽기 전용 도구 프록시. 도구 이름과 인자를 설정에 적힌 GET 요청 하나로 바꿔 실행한다.
//! 읽기 토큰은 이 프로세스만 읽는다. 계약은 `docs/design/tasks/bg-16.md`와
//! `docs/design/v0.3-proxy.md`.

mod allow;
mod call;
pub mod config;
mod http;
mod limit;
mod record;

use std::ffi::OsStr;
use std::net::{Ipv4Addr, TcpListener};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::FileTypeExt;
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use rustix::fs::Mode;
use rustix::process::umask;
use signal_hook::consts::{SIGINT, SIGTERM};
use signal_hook::iterator::Signals;

use crate::sandbox::{self, Refusal};
use crate::token::Token;
use call::{Proxy, Timeouts};
use config::Config;
use http::{Conn, Failure, Inbound};

const MAX_CONNECTIONS: usize = 16;
const REQUEST_DEADLINE: Duration = Duration::from_secs(10);
const ACCEPT_BACKOFF: Duration = Duration::from_millis(100);
const TIMEOUTS: Timeouts = Timeouts {
    connect: Duration::from_secs(5),
    total: Duration::from_secs(20),
};

#[derive(Debug, PartialEq, Eq)]
pub enum Listen {
    Unix(PathBuf),
    Tcp(u16),
}

impl Listen {
    /// `/`로 시작하는 유닉스 소켓 경로 또는 `127.0.0.1:<포트>`만 받는다.
    pub fn parse(value: &OsStr) -> Option<Listen> {
        if value.as_bytes().starts_with(b"/") {
            return Some(Listen::Unix(PathBuf::from(value)));
        }
        let port = value.to_str()?.strip_prefix("127.0.0.1:")?;
        if !port.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
        port.parse().ok().map(Listen::Tcp)
    }
}

/// 신호를 받을 때까지 돈다. Ok이면 종료 코드(143, 130). Err이면 듣기 시작하지 않았다.
pub fn serve(config_file: &Path, listen: &Listen) -> Result<u8, Refusal> {
    let config = Config::parse(&config::read_file(config_file)?)?;
    for (name, path) in config.token_files() {
        Token::read(path).map_err(|why| {
            Refusal::new(
                "token_unavailable",
                format!("상류 {name}의 토큰 파일: {why}"),
            )
        })?;
    }
    let mut signals = Signals::new([SIGTERM, SIGINT])
        .map_err(|e| Refusal::new("listen_io", format!("신호 처리: {e}")))?;
    let proxy = Arc::new(Proxy::new(config, TIMEOUTS));

    match listen {
        Listen::Unix(path) => {
            let listener = bind_unix(path)?;
            log(&format!("listening {}", path.display()));
            std::thread::spawn(move || {
                accept(|| listener.accept().map(|(s, _)| s), &proxy, None);
            });
        }
        Listen::Tcp(port) => {
            let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, *port)).map_err(bind_refusal)?;
            let port = listener.local_addr().map_err(bind_refusal)?.port();
            let host = format!("127.0.0.1:{port}");
            log(&format!("listening {host}"));
            std::thread::spawn(move || {
                accept(|| listener.accept().map(|(s, _)| s), &proxy, Some(host));
            });
        }
    }

    // 처리 중인 호출은 모두 읽기라 기다리지 않고 버린다
    let signal = signals.forever().next();
    if let Listen::Unix(path) = listen
        && let Err(e) = std::fs::remove_file(path)
    {
        log(&format!("소켓 파일을 지우지 못했습니다: {e}"));
    }
    let signal = signal.and_then(|s| u8::try_from(s).ok()).unwrap_or(0);
    Ok(128 + signal)
}

fn bind_refusal(error: std::io::Error) -> Refusal {
    let code = match error.kind() {
        std::io::ErrorKind::AddrInUse => "listen_in_use",
        _ => "listen_io",
    };
    Refusal::new(code, error.to_string())
}

/// 소켓 권한이 처음부터 0660이 되게 `umask`를 바꾸고 연다. 스레드를 만들기 전에 부른다.
fn bind_unix(path: &Path) -> Result<UnixListener, Refusal> {
    let refuse = |code, why: &str| Refusal::new(code, format!("{}: {why}", path.display()));
    match std::fs::symlink_metadata(path) {
        Ok(meta) if !meta.file_type().is_socket() => {
            return Err(refuse("listen_io", "소켓이 아닌 파일이 있습니다"));
        }
        Ok(_) => match UnixStream::connect(path) {
            Ok(_) => return Err(refuse("listen_in_use", "응답하는 프로세스가 있습니다")),
            // 죽은 프로세스가 남긴 소켓
            Err(e) if e.kind() == std::io::ErrorKind::ConnectionRefused => {
                std::fs::remove_file(path).map_err(|e| refuse("listen_io", &e.to_string()))?;
            }
            Err(e) => return Err(refuse("listen_io", &e.to_string())),
        },
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        Err(e) => return Err(refuse("listen_io", &e.to_string())),
    }
    let previous = umask(Mode::from_raw_mode(0o117));
    let listener = UnixListener::bind(path);
    umask(previous);
    listener.map_err(bind_refusal)
}

/// 동시에 처리하는 연결 수. 반납은 `Drop`이라 스레드가 패닉해도 돌아온다.
struct Slot(Arc<AtomicUsize>);

impl Slot {
    fn take(used: &Arc<AtomicUsize>) -> Option<Slot> {
        used.try_update(Ordering::SeqCst, Ordering::SeqCst, |n| {
            (n < MAX_CONNECTIONS).then_some(n + 1)
        })
        .ok()
        .map(|_| Slot(used.clone()))
    }
}

impl Drop for Slot {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::SeqCst);
    }
}

fn accept<S: Conn + Send + 'static>(
    next: impl Fn() -> std::io::Result<S>,
    proxy: &Arc<Proxy>,
    host: Option<String>,
) {
    let serving = Arc::new(AtomicUsize::new(0));
    // 503을 쓰는 동안 accept가 멈추지 않게 따로 띄우고, 그 수도 같은 상한으로 묶는다
    let refusing = Arc::new(AtomicUsize::new(0));
    loop {
        let mut stream = match next() {
            Ok(stream) => stream,
            Err(e) => {
                log(&format!("연결을 받지 못했습니다: {e}"));
                std::thread::sleep(ACCEPT_BACKOFF);
                continue;
            }
        };
        let (slot, busy) = match Slot::take(&serving) {
            Some(slot) => (slot, false),
            None => match Slot::take(&refusing) {
                Some(slot) => (slot, true),
                None => continue,
            },
        };
        let proxy = proxy.clone();
        let host = host.clone();
        let spawned = std::thread::Builder::new().spawn(move || {
            let _slot = slot;
            let reply = if busy {
                Failure::Busy.reply()
            } else {
                let deadline = Instant::now() + REQUEST_DEADLINE;
                match http::read_request(&mut stream, host.as_deref(), deadline) {
                    Ok(Inbound::Call(body)) => proxy.call(&body),
                    Ok(Inbound::Tools) => proxy.tools(),
                    Err(failure) => failure.reply(),
                }
            };
            http::respond(&mut stream, &reply);
        });
        if let Err(e) = spawned {
            log(&format!("스레드를 만들지 못했습니다: {e}"));
        }
    }
}

/// 표준 오류 한 줄. 표준 오류가 닫혀도 호출 처리는 이어 가야 해서 쓰기 실패를 무시한다.
fn log(line: &str) {
    let _ = sandbox::log(&format!("proxy: {line}"));
}

#[cfg(test)]
pub(crate) fn test_dir(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("bg-proxy-{}-{name}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    dir
}
