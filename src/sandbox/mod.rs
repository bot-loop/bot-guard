//! 에이전트 프로세스를 정책에 적힌 경로, 도메인, 환경 변수 안에서 실행한다.
//! 해석 실패, 검사 실패, 샌드박스 미작동은 모두 명령을 띄우지 않는 거부다.

mod launch;
pub mod policy;
pub mod srt;

use std::ffi::OsString;
use std::path::{Path, PathBuf};

pub use launch::RunDirs;
use policy::{BackendKind, Host, Policy, Resolved};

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
}

/// 성공하면 종료 코드. Err이면 명령을 띄우지 않았다.
pub fn run(policy_file: &Path, command: &[String]) -> Result<u8, Refusal> {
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
    let backend: Box<dyn Backend> = match resolved.kind {
        BackendKind::Srt => Box::new(srt::Srt::new(&resolved)),
    };
    backend.check()?;
    launch::execute(backend.as_ref(), &resolved, command)
}
