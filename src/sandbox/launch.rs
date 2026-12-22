//! 실행 디렉터리, 사전 확인, 자식 프로세스와 신호 처리.

use std::fs::{DirBuilder, OpenOptions};
use std::io::{Read, Write};
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};
use std::os::unix::process::{CommandExt, ExitStatusExt};
use std::path::{Path, PathBuf};
use std::process::{Command, ExitStatus, Stdio};
use std::time::{Duration, Instant};

use rustix::io::Errno;
use rustix::process::{Pid, Signal, kill_process_group};
use signal_hook::consts::{SIGHUP, SIGINT, SIGTERM};
use signal_hook::iterator::Signals;

use super::policy::Resolved;
use super::{Backend, Launch, Refusal};

const PROBE_TIMEOUT: Duration = Duration::from_secs(30);
/// SIGTERM 뒤 SIGKILL까지 기다리는 시간.
const KILL_GRACE: Duration = Duration::from_secs(5);
const POLL: Duration = Duration::from_millis(10);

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
        if let Some(p) = policy
            .read
            .iter()
            .chain(&policy.write)
            .find(|p| root.starts_with(p) || p.starts_with(&root))
        {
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
            eprintln!(
                "bot-guard: warning: 실행 디렉터리를 지우지 못했습니다({}): {e}",
                self.root.display()
            );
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
        Err(e) => eprintln!("bot-guard: warning: 프로세스 그룹에 신호를 보내지 못했습니다: {e}"),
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

/// 샌드박스가 읽기와 쓰기를 실제로 막는지 확인한다. 신호를 받았으면 그 번호를 돌려준다.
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
    let script = format!(
        "(: > {}) 2>/dev/null; ! /bin/cat {} >/dev/null 2>&1",
        quote(write),
        quote(canary)
    );
    let mut command = process(&backend.launch(dirs, &script), policy)?;
    command.stdin(Stdio::null()).stdout(Stdio::null());
    match supervise(command, signals, Some(PROBE_TIMEOUT))? {
        Ended::Signaled(signal) => Ok(Some(signal)),
        Ended::TimedOut => Err(refused("사전 확인이 30초를 넘었습니다")),
        Ended::Exited(status) if !status.success() => {
            Err(refused("샌드박스가 뜨지 않았거나 읽기를 막지 못했습니다"))
        }
        // 안에서는 쓰기가 성공한 것처럼 보일 수 있어 호스트에서 판정한다
        Ended::Exited(_) => match written.try_exists() {
            Ok(false) => Ok(None),
            _ => Err(refused("샌드박스가 쓰기를 막지 못했습니다")),
        },
    }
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
