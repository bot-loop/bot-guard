//! 에이전트 프로세스를 정책에 적힌 경로, 도메인, 환경 변수 안에서 실행한다.
//! 해석 실패, 검사 실패, 샌드박스 미작동은 모두 명령을 띄우지 않는 거부다.

mod launch;
pub mod policy;
pub mod srt;

use std::ffi::OsString;
use std::io::Write;
use std::path::{Path, PathBuf};

pub use launch::RunDirs;
use policy::{BackendKind, Host, Policy, Resolved};

/// 표준 오류에 `bot-guard: ` 줄 하나를 쓴다. 제어 문자를 공백으로 바꿔 변수 이름 따위가 가짜 줄을 만들지 못한다.
pub fn log(line: &str) -> std::io::Result<()> {
    let line = line.replace(char::is_control, " ");
    std::io::stderr().write_all(format!("bot-guard: {line}\n").as_bytes())
}

pub(crate) fn warn(message: &str) {
    // 경고를 알릴 곳은 표준 오류뿐이라 쓰기 실패는 버린다
    let _ = log(&format!("warning: {message}"));
}

fn warn_secret_names(policy: &Resolved) {
    for (name, _) in &policy.env {
        if policy::looks_secret(name) {
            warn(&format!(
                "env.pass의 {name}은 비밀값 이름입니다. 샌드박스 안 명령이 값을 읽습니다"
            ));
        }
    }
}

/// 런처의 거부. 이 값이 나오면 명령은 실행되지 않았다.
#[derive(Debug, PartialEq, Eq)]
pub struct Refusal {
    pub code: &'static str,
    pub detail: String,
}

impl Refusal {
    pub fn new(code: &'static str, detail: impl Into<String>) -> Refusal {
        Refusal {
            code,
            detail: detail.into(),
        }
    }
}

impl std::fmt::Display for Refusal {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        // 거부 사유는 표준 오류의 마지막 한 줄이어야 해서 줄바꿈과 제어 문자를 지운다
        let detail = self.detail.replace(char::is_control, " ");
        write!(f, "{}: {detail}", self.code)
    }
}

impl std::error::Error for Refusal {}

/// 백엔드가 실행할 프로세스. 환경 변수는 백엔드가 직접 필요한 것만 적는다.
pub struct Launch {
    pub program: PathBuf,
    pub args: Vec<OsString>,
    pub env: Vec<(&'static str, OsString)>,
}

pub trait Backend {
    /// 설치 위치와 버전 확인. 프로세스를 띄우지 않는다.
    fn check(&self) -> Result<(), Refusal>;
    /// 백엔드 설정 파일의 내용.
    fn settings(&self, policy: &Resolved, dirs: &RunDirs) -> Result<Vec<u8>, Refusal>;
    /// `script`는 bash 문법의 명령 문자열.
    fn launch(&self, dirs: &RunDirs, script: &str) -> Launch;
    /// Linux에서 백엔드가 명령에 더하는 seccomp 필터 수. 사전 확인이 이만큼 늘었는지 본다.
    fn seccomp_filters(&self) -> u32;
}

/// 루트의 명령은 샌드박스 안에서도 `/etc/shadow` 같은 루트 전용 파일을 읽는다.
fn refuse_root() -> Result<(), Refusal> {
    if rustix::process::geteuid().is_root() {
        return Err(Refusal::new("root_user", "루트로 실행할 수 없습니다"));
    }
    Ok(())
}

/// Seatbelt 안의 명령은 같은 사용자 프로세스의 환경 변수를 읽는다. 런처도 그 가운데 하나다.
#[cfg(target_os = "macos")]
fn refuse_launcher_secrets(policy: &Resolved) -> Result<(), Refusal> {
    let mut names: Vec<String> = std::env::vars_os()
        .map(|(name, _)| name.to_string_lossy().into_owned())
        .filter(|n| policy::looks_secret(n) && policy.env.iter().all(|(k, _)| k != n))
        .collect();
    if names.is_empty() {
        return Ok(());
    }
    names.sort();
    Err(Refusal::new(
        "launcher_env",
        format!(
            "macOS에서는 샌드박스 안 명령이 런처의 환경 변수를 읽습니다. env -u로 지우고 부르십시오: {}",
            names.join(", ")
        ),
    ))
}

/// Linux는 PID 네임스페이스가 갈라져 있어 런처의 환경이 보이지 않는다. 늘 Ok.
#[cfg(not(target_os = "macos"))]
fn refuse_launcher_secrets(_: &Resolved) -> Result<(), Refusal> {
    Ok(())
}

/// 성공하면 종료 코드. Err이면 명령을 띄우지 않았다.
pub fn run(policy_file: &Path, command: &[String]) -> Result<u8, Refusal> {
    refuse_root()?;
    launch::refuse_inherited_fds()?;
    let policy = Policy::parse(&policy::read_file(policy_file)?)?;
    let launcher = std::env::current_exe()
        .map_err(|e| Refusal::new("launch_io", format!("실행 파일 경로: {e}")))?;
    let cwd = std::env::current_dir()
        .map_err(|e| Refusal::new("cwd_outside", format!("현재 디렉터리: {e}")))?;
    let home = std::env::home_dir();
    let resolved = policy.resolve(&Host {
        policy_file,
        launcher: &launcher,
        cwd: &cwd,
        home: home.as_deref(),
        env: &|name| std::env::var_os(name),
    })?;
    refuse_launcher_secrets(&resolved)?;
    warn_secret_names(&resolved);
    let backend: Box<dyn Backend> = match resolved.kind {
        BackendKind::Srt => Box::new(srt::Srt::new(&resolved)),
    };
    backend.check()?;
    launch::execute(backend.as_ref(), &resolved, command)
}
