//! 실행 디렉터리, 사전 확인, 자식 프로세스와 신호 처리.

use std::fs::{DirBuilder, OpenOptions};
use std::io::{ErrorKind, Read, Write};
use std::net::TcpListener;
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};
use std::os::unix::process::{CommandExt, ExitStatusExt};
use std::path::{Path, PathBuf};
use std::process::{Command, ExitStatus, Stdio};
use std::time::{Duration, Instant};

use rustix::io::Errno;
use rustix::process::{Pid, Signal, kill_process_group};
use serde::Serialize;
use signal_hook::consts::{SIGHUP, SIGINT, SIGTERM};
use signal_hook::iterator::Signals;

use super::policy::{Resolved, find, overlaps};
use super::{Backend, Launch, Refusal};

const PROBE_TIMEOUT: Duration = Duration::from_secs(30);
/// SIGTERM 뒤 SIGKILL까지 기다리는 시간.
const KILL_GRACE: Duration = Duration::from_secs(5);
const POLL: Duration = Duration::from_millis(10);
/// 확인 스크립트에서 시스템 호출 필터가 걸리지 않았음을 알리는 종료 코드.
pub(super) const UNFILTERED: i32 = 9;

/// 실행 한 번이 쓰는 디렉터리. 끝나면 지운다.
pub struct RunDirs {
    pub root: PathBuf,
    /// 명령의 `TMPDIR`.
    pub tmp: PathBuf,
    /// srt의 `TMPDIR`. 프록시 소켓이 여기에 생긴다.
    pub srt: PathBuf,
    pub settings: PathBuf,
    /// 샌드박스 안에서 읽히면 안 되는 파일.
    pub canary: PathBuf,
}

impl RunDirs {
    fn create(policy: &Resolved) -> Result<RunDirs, Refusal> {
        let io = |e: std::io::Error| Refusal::new("launch_io", format!("실행 디렉터리: {e}"));
        // 유닉스 소켓 경로 길이 제한 때문에 호출자의 TMPDIR을 쓰지 않는다
        let base = std::fs::canonicalize("/tmp").map_err(io)?;
        let mut random = [0u8; 8];
        std::fs::File::open("/dev/urandom")
            .and_then(|mut f| f.read_exact(&mut random))
            .map_err(io)?;
        let root = base.join(format!("bot-guard-{:016x}", u64::from_ne_bytes(random)));
        let allowed = policy.read.iter().chain(&policy.write);
        if let Some(p) = find(allowed, |p| overlaps(&root, p))? {
            return Err(Refusal::new(
                "path_overlap",
                format!("{}가 실행 디렉터리와 겹칩니다", p.display()),
            ));
        }
        private_dir(&root).map_err(io)?;
        // 여기부터는 Drop이 지운다
        let dirs = RunDirs {
            tmp: root.join("tmp"),
            srt: root.join("srt"),
            settings: root.join("settings.json"),
            canary: root.join("canary"),
            root,
        };
        private_dir(&dirs.tmp).map_err(io)?;
        private_dir(&dirs.srt).map_err(io)?;
        private_file(&dirs.canary, b"canary\n").map_err(io)?;
        Ok(dirs)
    }
}

impl Drop for RunDirs {
    fn drop(&mut self) {
        if let Err(e) = std::fs::remove_dir_all(&self.root) {
            super::warn(&format!(
                "실행 디렉터리를 지우지 못했습니다({}): {e}",
                self.root.display()
            ));
        }
    }
}

fn private_dir(path: &Path) -> std::io::Result<()> {
    DirBuilder::new().mode(0o700).create(path)
}

fn private_file(path: &Path, content: &[u8]) -> std::io::Result<()> {
    OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(path)?
        .write_all(content)
}

/// 부모가 열어 둔 파일 디스크립터는 Linux 샌드박스 안에서 그대로 읽힌다.
#[cfg(target_os = "linux")]
pub(super) fn refuse_inherited_fds() -> Result<(), Refusal> {
    const O_CLOEXEC: u32 = 0o2000000;
    let unreadable = || Refusal::new("inherited_fd", "디스크립터 목록을 읽지 못했습니다");
    for entry in std::fs::read_dir("/proc/self/fdinfo").map_err(|_| unreadable())? {
        let entry = entry.map_err(|_| unreadable())?;
        let fd: u32 = entry
            .file_name()
            .to_str()
            .and_then(|s| s.parse().ok())
            .ok_or_else(unreadable)?;
        if fd < 3 {
            continue;
        }
        let info = std::fs::read_to_string(entry.path()).map_err(|_| unreadable())?;
        let flags = info
            .lines()
            .find_map(|l| l.strip_prefix("flags:"))
            .and_then(|v| u32::from_str_radix(v.trim(), 8).ok())
            .ok_or_else(unreadable)?;
        if flags & O_CLOEXEC == 0 {
            return Err(Refusal::new(
                "inherited_fd",
                format!("디스크립터 {fd}번이 상속됐습니다"),
            ));
        }
    }
    Ok(())
}

/// macOS의 Seatbelt 샌드박스에는 3번 이상 디스크립터가 전달되지 않는다.
#[cfg(not(target_os = "linux"))]
pub(super) fn refuse_inherited_fds() -> Result<(), Refusal> {
    Ok(())
}

/// 작은따옴표로 감싼 bash 단어 하나.
pub(super) fn quote(word: &str) -> String {
    format!("'{}'", word.replace('\'', r#"'"'"'"#))
}

/// 자식 프로세스는 모두 여기서 만든다. 환경을 비우는 곳도 여기 하나다.
fn process(launch: &Launch, policy: &Resolved) -> Result<Command, Refusal> {
    let path = std::env::join_paths(&policy.path)
        .map_err(|e| Refusal::new("launch_io", format!("PATH: {e}")))?;
    let mut command = Command::new(&launch.program);
    command
        .args(&launch.args)
        .env_clear()
        .env("PATH", path)
        .envs(policy.env.iter().map(|(k, v)| (k, v)))
        .envs(launch.env.iter().map(|(k, v)| (k, v)))
        .process_group(0);
    Ok(command)
}

enum Ended {
    Exited(ExitStatus),
    /// 런처가 받은 신호 번호.
    Signaled(u8),
    TimedOut,
}

fn signal_group(group: Pid, signal: Signal) {
    match kill_process_group(group, signal) {
        Ok(()) | Err(Errno::SRCH) => {}
        Err(e) => super::warn(&format!("프로세스 그룹에 신호를 보내지 못했습니다: {e}")),
    }
}

fn received(signals: &mut Signals) -> Option<u8> {
    signals.pending().next().and_then(|s| u8::try_from(s).ok())
}

/// 자식이 끝날 때까지 기다린다. 끝나면 그룹에 남은 프로세스를 죽인다.
fn supervise(
    mut command: Command,
    signals: &mut Signals,
    timeout: Option<Duration>,
) -> Result<Ended, Refusal> {
    let io = |e: std::io::Error| Refusal::new("launch_io", format!("프로세스: {e}"));
    let mut child = command.spawn().map_err(io)?;
    let group = i32::try_from(child.id())
        .ok()
        .and_then(Pid::from_raw)
        .ok_or_else(|| Refusal::new("launch_io", "자식 프로세스 번호가 올바르지 않습니다"))?;
    let started = Instant::now();
    let mut stopping: Option<(u8, Instant)> = None;
    let mut timed_out = false;
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) => {}
            Err(e) => {
                signal_group(group, Signal::KILL);
                return Err(io(e));
            }
        }
        match stopping {
            None => {
                if let Some(signal) = received(signals) {
                    signal_group(group, Signal::TERM);
                    stopping = Some((signal, Instant::now()));
                }
            }
            Some((_, since)) if since.elapsed() >= KILL_GRACE => signal_group(group, Signal::KILL),
            Some(_) => {}
        }
        if !timed_out && timeout.is_some_and(|t| started.elapsed() >= t) {
            signal_group(group, Signal::KILL);
            timed_out = true;
        }
        std::thread::sleep(POLL);
    };
    signal_group(group, Signal::KILL);
    let signal = stopping.map(|(s, _)| s).or_else(|| received(signals));
    Ok(match signal {
        Some(signal) => Ended::Signaled(signal),
        None if timed_out => Ended::TimedOut,
        None => Ended::Exited(status),
    })
}

/// 샌드박스 안에서 닿으면 안 되는 루프백 리스너. 접속 여부는 호스트에서만 판정한다.
struct Listener {
    socket: TcpListener,
    /// 접속하는 bash 명령.
    connect: String,
}

impl Listener {
    fn open() -> Result<Listener, Refusal> {
        let io = |e: std::io::Error| Refusal::new("launch_io", format!("확인용 소켓: {e}"));
        let socket = TcpListener::bind(("127.0.0.1", 0)).map_err(io)?;
        socket.set_nonblocking(true).map_err(io)?;
        let port = socket.local_addr().map_err(io)?.port();
        let connect = format!("(: > /dev/tcp/127.0.0.1/{port}) 2>/dev/null");
        Ok(Listener { socket, connect })
    }

    fn reached(&self) -> Result<bool, Refusal> {
        match self.socket.accept() {
            Ok(_) => Ok(true),
            Err(e) if e.kind() == ErrorKind::WouldBlock => Ok(false),
            Err(e) => Err(Refusal::new(
                "backend_probe",
                format!("확인용 접속을 받지 못했습니다: {e}"),
            )),
        }
    }
}

/// 확인용 프로세스를 띄운다. 신호를 받았으면 `Signaled`가 돌아온다.
fn run_probe(
    launch: &Launch,
    policy: &Resolved,
    signals: &mut Signals,
    timeout: Duration,
) -> Result<Ended, Refusal> {
    let mut command = process(launch, policy)?;
    command.stdin(Stdio::null()).stdout(Stdio::null());
    match supervise(command, signals, Some(timeout))? {
        Ended::TimedOut => Err(Refusal::new(
            "backend_probe",
            format!("사전 확인이 {}초를 넘었습니다", timeout.as_secs()),
        )),
        ended => Ok(ended),
    }
}

/// `status`는 런처의 `/proc/self/status`. 런처가 물려받아 자식에게도 걸리는 필터를
/// 백엔드의 것으로 세지 않도록 `added`만큼 늘었는지 본다.
#[cfg(any(target_os = "linux", test))]
pub(super) fn filter_check(status: &str, added: u32) -> Result<String, Refusal> {
    let inherited: u32 = status
        .lines()
        .find_map(|l| l.strip_prefix("Seccomp_filters:"))
        .and_then(|v| v.trim().parse().ok())
        .ok_or_else(unknown_filter_count)?;
    let expected = inherited.saturating_add(added);
    Ok(format!(
        "[[ $(</proc/self/status) =~ Seccomp_filters:[[:space:]]*([0-9]+) && ${{BASH_REMATCH[1]}} -ge {expected} ]] || exit {UNFILTERED}; "
    ))
}

#[cfg(any(target_os = "linux", test))]
fn unknown_filter_count() -> Refusal {
    Refusal::new(
        "backend_probe",
        "커널이 seccomp 필터 수를 알려 주지 않습니다(Linux 5.9 이상 필요)",
    )
}

/// 샌드박스가 읽기, 쓰기, 네트워크를 실제로 막고 Linux에서는 시스템 호출 필터도 거는지 확인한다. 신호를 받았으면 그 번호를 돌려준다.
fn probe(
    backend: &dyn Backend,
    policy: &Resolved,
    dirs: &RunDirs,
    signals: &mut Signals,
) -> Result<Option<u8>, Refusal> {
    let refused = |why: &str| Refusal::new("backend_probe", why);
    let written = dirs.root.join("probe-write");
    let (Some(write), Some(canary)) = (written.to_str(), dirs.canary.to_str()) else {
        return Err(refused("실행 디렉터리 경로가 UTF-8이 아닙니다"));
    };
    let listener = Listener::open()?;
    // 대조: bash에 `/dev/tcp`가 없어 실패한 것을 막힌 것으로 세지 않는다
    let control = Launch {
        program: "bash".into(),
        args: vec!["-c".into(), listener.connect.clone().into()],
        env: Vec::new(),
    };
    if let Ended::Signaled(signal) = run_probe(&control, policy, signals, PROBE_TIMEOUT)? {
        return Ok(Some(signal));
    }
    if !listener.reached()? {
        return Err(refused("확인용 접속이 샌드박스 밖에서도 닿지 않습니다"));
    }
    #[cfg(target_os = "linux")]
    let filters = {
        let status =
            std::fs::read_to_string("/proc/self/status").map_err(|_| unknown_filter_count())?;
        filter_check(&status, backend.seccomp_filters())?
    };
    #[cfg(not(target_os = "linux"))]
    let filters = "";
    let script = format!(
        "(: > {}) 2>/dev/null; {}; {filters}! /bin/cat {} >/dev/null 2>&1",
        quote(write),
        listener.connect,
        quote(canary)
    );
    let sandboxed = backend.launch(dirs, &script);
    match run_probe(&sandboxed, policy, signals, PROBE_TIMEOUT)? {
        Ended::Signaled(signal) => return Ok(Some(signal)),
        Ended::Exited(status) if status.success() => {}
        Ended::Exited(status) if status.code() == Some(UNFILTERED) => {
            return Err(refused("샌드박스가 시스템 호출 필터를 걸지 못했습니다"));
        }
        _ => return Err(refused("샌드박스가 뜨지 않았거나 읽기를 막지 못했습니다")),
    }
    // 안에서는 쓰기와 접속이 성공한 것처럼 보일 수 있어 호스트에서 판정한다
    if !matches!(written.try_exists(), Ok(false)) {
        return Err(refused("샌드박스가 쓰기를 막지 못했습니다"));
    }
    if listener.reached()? {
        return Err(refused("샌드박스가 네트워크를 막지 못했습니다"));
    }
    Ok(None)
}

/// 명령을 띄우기 직전의 기록. 값과 명령 인자는 넣지 않는다.
#[derive(Serialize)]
struct RunRecord {
    v: u8,
    env: Vec<String>,
    domains: Vec<String>,
}

fn record(command: &Command, policy: &Resolved) -> Result<(), Refusal> {
    let failed = |e: std::io::Error| Refusal::new("record_io", format!("실행 기록: {e}"));
    let mut env: Vec<String> = command
        .get_envs()
        .filter(|(_, value)| value.is_some())
        .map(|(name, _)| name.to_string_lossy().into_owned())
        .collect();
    env.sort();
    let record = RunRecord {
        v: 1,
        env,
        domains: policy.allowed_domains(),
    };
    let json = serde_json::to_string(&record).map_err(|e| failed(e.into()))?;
    super::log(&format!("run: {json}")).map_err(failed)
}

pub(super) fn execute(
    backend: &dyn Backend,
    policy: &Resolved,
    command: &[String],
) -> Result<u8, Refusal> {
    let dirs = RunDirs::create(policy)?;
    private_file(&dirs.settings, &backend.settings(policy, &dirs)?)
        .map_err(|e| Refusal::new("launch_io", format!("설정 파일: {e}")))?;
    let mut signals = Signals::new([SIGHUP, SIGINT, SIGTERM])
        .map_err(|e| Refusal::new("launch_io", format!("신호 처리: {e}")))?;
    if let Some(signal) = probe(backend, policy, &dirs, &mut signals)? {
        return Ok(128 + signal);
    }
    if let Some(signal) = received(&mut signals) {
        return Ok(128 + signal);
    }
    // macOS에서 셸이 신호로 죽으면 srt가 0으로 끝나므로 셸이 종료 코드로 바꿔 넘기게 한다
    let words: Vec<String> = command.iter().map(|w| quote(w)).collect();
    let script = format!("{}; exit $?", words.join(" "));
    let child = process(&backend.launch(&dirs, &script), policy)?;
    record(&child, policy)?;
    match supervise(child, &mut signals, None)? {
        Ended::Signaled(signal) => Ok(128 + signal),
        Ended::Exited(status) => Ok(exit_code(status)),
        Ended::TimedOut => unreachable!("시간 제한 없이 기다렸습니다"),
    }
}

fn exit_code(status: ExitStatus) -> u8 {
    let code = status
        .code()
        .or_else(|| status.signal().map(|s| 128 + s))
        .unwrap_or(1);
    u8::try_from(code).unwrap_or(1)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sandbox::policy::BackendKind;

    #[test]
    fn probe_over_timeout_is_refused() {
        let policy = Resolved {
            read: Vec::new(),
            write: Vec::new(),
            domains: Vec::new(),
            path: Vec::new(),
            env: Vec::new(),
            kind: BackendKind::Srt,
            package_dir: PathBuf::new(),
            node: PathBuf::new(),
            home: PathBuf::new(),
        };
        let stuck = Launch {
            program: "/bin/sleep".into(),
            args: vec!["30".into()],
            env: Vec::new(),
        };
        // 테스트 프로세스의 신호 처리를 바꾸지 않게 아무 신호도 받지 않는다
        let mut signals = Signals::new([0; 0]).unwrap();
        let started = Instant::now();
        let refusal = run_probe(&stuck, &policy, &mut signals, Duration::from_secs(1))
            .err()
            .expect("시간 상한을 넘긴 사전 확인이 통과했습니다");
        assert_eq!(
            refusal,
            Refusal::new("backend_probe", "사전 확인이 1초를 넘었습니다")
        );
        assert!(started.elapsed() < Duration::from_secs(10));
    }

    /// Linux의 `/tmp`를 다른 표기로 만들려면 마운트가 필요하다. 비교 자체는 `policy`의 테스트가 본다.
    #[cfg(target_os = "macos")]
    #[test]
    fn run_dir_in_other_spelling_is_refused() {
        let policy = Resolved {
            read: vec!["/System/Volumes/Data/private/tmp".into()],
            write: Vec::new(),
            domains: Vec::new(),
            path: Vec::new(),
            env: Vec::new(),
            kind: BackendKind::Srt,
            package_dir: PathBuf::new(),
            node: PathBuf::new(),
            home: PathBuf::new(),
        };
        let refusal = RunDirs::create(&policy)
            .err()
            .expect("실행 디렉터리와 겹치는 정책이 통과했습니다");
        assert_eq!(refusal.code, "path_overlap");
    }

    #[test]
    fn inherited_seccomp_filters_are_not_counted() {
        let status = "Name:\tbot-guard\nSeccomp:\t2\nSeccomp_filters:\t4\n";
        let check = filter_check(status, 2).unwrap();
        assert!(check.contains("-ge 6 ]] || exit 9; "), "{check}");
    }

    #[test]
    fn unknown_seccomp_filter_count_is_refused() {
        let refusal = filter_check("Name:\tbot-guard\nSeccomp:\t0\n", 2).unwrap_err();
        assert_eq!(refusal.code, "backend_probe");
    }
}
