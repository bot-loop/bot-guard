//! 정책 파일 해석, 값 규칙, 호스트 검사. 기본값을 두지 않고 하나라도 어긋나면 거부한다.

use std::collections::BTreeSet;
use std::ffi::{OsStr, OsString};
use std::io::{ErrorKind, Read};
use std::os::unix::fs::MetadataExt;
use std::path::{Component, Path, PathBuf};

use serde::Deserialize;

use super::{Refusal, srt};
use crate::parse_error::{self, nth};

pub const MAX_POLICY_BYTES: usize = 65536;

/// 경로 하나를 따라가며 거치는 링크 수의 상한. Linux 커널의 상한과 같다.
const MAX_LINKS: usize = 40;

/// 정책과 관계없이 읽기를 허용하는 경로. 넓히는 변경은 샌드박스 기본값을 느슨하게 하는 변경이다.
#[cfg(target_os = "linux")]
const SYSTEM_READ_PATHS: &[&str] = &["/usr", "/bin", "/sbin", "/lib", "/lib64", "/etc"];
#[cfg(target_os = "macos")]
const SYSTEM_READ_PATHS: &[&str] = &[
    "/usr",
    "/bin",
    "/sbin",
    "/System",
    "/etc",
    "/private/etc/ssl",
    "/private/var/select",
    "/dev/null",
    "/dev/zero",
    "/dev/random",
    "/dev/urandom",
    "/dev/fd",
    "/dev/stdin",
    "/dev/stdout",
    "/dev/stderr",
    "/dev/tty",
];

/// 홈 디렉터리 기준 자격 증명 경로. 읽기·쓰기 허용 목록에 넣지 못한다.
const CREDENTIAL_PATHS: &[&str] = &[
    ".ssh",
    ".aws",
    ".azure",
    ".gnupg",
    ".kube",
    ".docker",
    ".netrc",
    ".npmrc",
    ".pypirc",
    ".git-credentials",
    ".config/gh",
    ".config/gcloud",
    ".config/git/credentials",
    ".cargo/credentials",
    ".cargo/credentials.toml",
    "Library/Keychains",
];

/// 샌드박스 밖의 srt와 bash가 먼저 읽는 환경 변수. 대문자로 바꿔 비교한다.
const RESERVED_ENV_NAMES: &[&str] = &[
    "PATH",
    "TMPDIR",
    "ENV",
    "SHELLOPTS",
    "BASHOPTS",
    "IFS",
    "PS4",
    "CDPATH",
    "CLAUDE_CODE_TMPDIR",
    "CLAUDE_TMPDIR",
    "JAVA_TOOL_OPTIONS",
    "SANDBOX_RUNTIME",
];
const RESERVED_ENV_PREFIXES: &[&str] = &[
    "NODE_",
    "LD_",
    "DYLD_",
    "BASH_",
    "SRT_",
    "GIT_CONFIG",
    "GIT_SSH",
];
const RESERVED_ENV_SUFFIX: &str = "_PROXY";

/// 직접 접속을 받지 않는 도메인. 하위 도메인도 포함한다. GitHub 조회는 도구 프록시를 거친다.
const PROXY_ONLY_DOMAINS: &[&str] = &["github.com", "githubusercontent.com"];

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawPolicy {
    version: i64,
    filesystem: RawFilesystem,
    network: RawNetwork,
    env: RawEnv,
    backend: RawBackend,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawFilesystem {
    read: Vec<String>,
    write: Vec<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawNetwork {
    domains: Vec<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawEnv {
    path: Vec<String>,
    pass: Vec<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawBackend {
    kind: BackendKind,
    package_dir: String,
    node: String,
}

#[derive(Debug, Clone, Copy, Deserialize, PartialEq, Eq)]
pub enum BackendKind {
    #[serde(rename = "srt")]
    Srt,
}

/// 값 규칙까지 통과한 정책.
#[derive(Debug)]
pub struct Policy {
    read: Vec<String>,
    write: Vec<String>,
    domains: Vec<(String, u16)>,
    path: Vec<String>,
    pass: Vec<String>,
    kind: BackendKind,
    package_dir: String,
    node: String,
}

/// 호스트 검사까지 통과한 정책. 경로는 모두 정규 경로다. `resolve`만 만들 수 있다.
pub struct Resolved {
    pub(super) read: Vec<PathBuf>,
    pub(super) write: Vec<PathBuf>,
    pub(super) domains: Vec<(String, u16)>,
    pub(super) path: Vec<PathBuf>,
    pub(super) env: Vec<(String, String)>,
    pub(super) kind: BackendKind,
    pub(super) package_dir: PathBuf,
    pub(super) node: PathBuf,
    pub(super) home: PathBuf,
}

impl std::fmt::Debug for Resolved {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let env: Vec<(&str, &str)> = self
            .env
            .iter()
            .map(|(name, _)| (name.as_str(), "<가림>"))
            .collect();
        f.debug_struct("Resolved")
            .field("read", &self.read)
            .field("write", &self.write)
            .field("domains", &self.domains)
            .field("path", &self.path)
            .field("env", &env)
            .field("kind", &self.kind)
            .field("package_dir", &self.package_dir)
            .field("node", &self.node)
            .field("home", &self.home)
            .finish()
    }
}

impl Resolved {
    /// 허용한 `호스트:포트`. srt 설정과 실행 기록이 함께 쓴다.
    pub(super) fn allowed_domains(&self) -> Vec<String> {
        self.domains
            .iter()
            .map(|(host, port)| format!("{host}:{port}"))
            .collect()
    }
}

/// 검사에 쓰는 호스트 상태. 테스트가 임시 디렉터리로 바꿔 넣는다.
pub struct Host<'a> {
    pub policy_file: &'a Path,
    pub launcher: &'a Path,
    pub cwd: &'a Path,
    pub home: Option<&'a Path>,
    pub env: &'a dyn Fn(&str) -> Option<OsString>,
}

/// 정책 파일을 읽는다. 일반 파일만 받고 상한보다 한 바이트까지만 읽는다.
pub(super) fn read_file(path: &Path) -> Result<Vec<u8>, Refusal> {
    let unreadable =
        |why: String| Refusal::new("policy_unreadable", format!("{}: {why}", path.display()));
    // FIFO는 여는 것만으로 멈추므로 열기 전에 종류를 본다
    let meta = std::fs::metadata(path).map_err(|e| unreadable(e.to_string()))?;
    if !meta.is_file() {
        return Err(unreadable("일반 파일이 아닙니다".into()));
    }
    let mut bytes = Vec::new();
    std::fs::File::open(path)
        .and_then(|f| f.take(MAX_POLICY_BYTES as u64 + 1).read_to_end(&mut bytes))
        .map_err(|e| unreadable(e.to_string()))?;
    Ok(bytes)
}

fn malformed(source: &str, error: &toml::de::Error) -> Refusal {
    Refusal::new(
        "policy_malformed",
        parse_error::describe("정책 파일", source, error),
    )
}

impl Policy {
    pub fn parse(bytes: &[u8]) -> Result<Policy, Refusal> {
        if bytes.len() > MAX_POLICY_BYTES {
            return Err(Refusal::new(
                "policy_too_large",
                format!("{MAX_POLICY_BYTES}바이트를 넘습니다"),
            ));
        }
        let source = std::str::from_utf8(bytes)
            .map_err(|_| Refusal::new("policy_malformed", "UTF-8이 아닙니다"))?;
        let raw: RawPolicy = toml::from_str(source).map_err(|e| malformed(source, &e))?;
        // serde는 필드 순서대로 담은 배열도 구조체로 해석해 필드 이름 검사를 건너뛴다
        let table: toml::Table = toml::from_str(source).map_err(|e| malformed(source, &e))?;
        for name in ["filesystem", "network", "env", "backend"] {
            if !table.get(name).is_some_and(toml::Value::is_table) {
                return Err(Refusal::new(
                    "policy_malformed",
                    format!("{name}은 테이블이어야 합니다"),
                ));
            }
        }
        if raw.version != 1 {
            return Err(Refusal::new("policy_version", "version은 1만 받습니다"));
        }

        check_paths("filesystem.read", &raw.filesystem.read)?;
        check_paths("filesystem.write", &raw.filesystem.write)?;
        check_paths("env.path", &raw.env.path)?;
        check_path("backend.package_dir", &raw.backend.package_dir)?;
        check_path("backend.node", &raw.backend.node)?;
        let domains = parse_domains(&raw.network.domains)?;
        check_env_names(&raw.env.pass)?;

        Ok(Policy {
            read: raw.filesystem.read,
            write: raw.filesystem.write,
            domains,
            path: raw.env.path,
            pass: raw.env.pass,
            kind: raw.backend.kind,
            package_dir: raw.backend.package_dir,
            node: raw.backend.node,
        })
    }

    pub fn resolve(self, host: &Host) -> Result<Resolved, Refusal> {
        let read = canonical_all(&self.read)?;
        let write = canonical_all(&self.write)?;
        let path = canonical_all(&self.path)?;
        let package_dir = canonical(&self.package_dir)?;
        let node = canonical(&self.node)?;

        if let Some(p) = write.iter().chain(&path).find(|p| !p.is_dir()) {
            return Err(Refusal::new(
                "path_missing",
                format!("디렉터리가 아닙니다: {}", p.display()),
            ));
        }
        // 정규 경로에 `:`가 있으면 PATH를 이을 때 검사하지 않은 항목이 생긴다
        if let Some(p) = path
            .iter()
            .find(|p| p.as_os_str().as_encoded_bytes().contains(&b':'))
        {
            return Err(Refusal::new(
                "policy_path",
                format!("env.path에 `:`가 있습니다: {}", p.display()),
            ));
        }
        if !node.is_file() {
            return Err(Refusal::new("path_missing", "node가 일반 파일이 아닙니다"));
        }

        let system = system_paths();
        let cwd = std::fs::canonicalize(host.cwd)
            .map_err(|e| Refusal::new("cwd_outside", e.to_string()))?;
        let policy_file = std::fs::canonicalize(cwd.join(host.policy_file))
            .map_err(|e| Refusal::new("policy_unreadable", e.to_string()))?;
        let launcher = std::fs::canonicalize(host.launcher)
            .map_err(|e| Refusal::new("launch_io", format!("실행 파일 경로: {e}")))?;
        let mut package_passed = passed_by(&self.package_dir)?;
        let dependencies = match self.kind {
            BackendKind::Srt => srt::dependency_paths(&package_dir, &mut package_passed)?,
        };
        let mut passages = vec![
            ("패키지".to_owned(), package_passed),
            ("정책 파일".to_owned(), policy_passed(host, &cwd, &write)?),
            ("backend.node".to_owned(), passed_by(&self.node)?),
        ];
        for (field, paths) in [("env.path", &self.path), ("filesystem.read", &self.read)] {
            for (i, p) in paths.iter().enumerate() {
                passages.push((nth(field, i), passed_by(p)?));
            }
        }
        for (i, (p, w)) in self.write.iter().zip(&write).enumerate() {
            let mut passed = passed_by(p)?;
            // 쓰기 경로는 자기 자신과 겹친다. 다른 쓰기 경로 안에 있으면 그 경로가 상위로 남아 걸린다
            passed.remove(w);
            passages.push((nth("filesystem.write", i), passed));
        }
        let protected: Vec<&Path> = [&policy_file, &launcher, &package_dir, &node]
            .into_iter()
            .chain(&dependencies)
            .chain(&path)
            .chain(&system)
            .map(PathBuf::as_path)
            .collect();
        for r in &read {
            if let Some(w) = find(&write, |w| within(r, w))? {
                return Err(Refusal::new(
                    "path_overlap",
                    format!(
                        "읽기 경로 {}가 쓰기 경로 {} 안에 있습니다",
                        r.display(),
                        w.display()
                    ),
                ));
            }
        }
        for w in &write {
            if let Some(p) = find(protected.iter().copied(), |p| overlaps(w, p))? {
                return Err(Refusal::new(
                    "path_overlap",
                    format!("쓰기 경로 {}가 {}와 겹칩니다", w.display(), p.display()),
                ));
            }
            // 거치는 자리의 상위는 `/`까지 모두 들어 있으므로 쓰기 경로 안에 있는지만 본다
            // 쓰기 경로 자신보다 그 안의 링크가 뒤에 오므로 뒤에서부터 찾아 메시지에 링크를 적는다
            for (label, passed) in &passages {
                if let Some(p) = find(passed.iter().rev(), |p| within(p, w))? {
                    return Err(Refusal::new(
                        "path_overlap",
                        format!(
                            "{label} 경로가 쓰기 경로 {} 안의 {}를 거칩니다",
                            w.display(),
                            p.display()
                        ),
                    ));
                }
            }
        }

        let home = host
            .home
            .filter(|h| h.is_absolute())
            .ok_or_else(|| Refusal::new("path_credential", "홈 디렉터리를 알 수 없습니다"))?;
        let credentials = credential_paths(home);
        for p in read.iter().chain(&write) {
            if let Some(c) = find(&credentials, |c| overlaps(p, c))? {
                return Err(Refusal::new(
                    "path_credential",
                    format!(
                        "{}가 자격 증명 경로 {}와 겹칩니다",
                        p.display(),
                        c.display()
                    ),
                ));
            }
        }

        if let Some(p) = path
            .iter()
            .find(|p| !system.iter().chain(&read).any(|r| p.starts_with(r)))
        {
            return Err(Refusal::new(
                "path_not_readable",
                format!("env.path의 {}를 읽을 수 없습니다", p.display()),
            ));
        }

        if !read.iter().chain(&write).any(|p| cwd.starts_with(p)) {
            return Err(Refusal::new(
                "cwd_outside",
                format!("현재 디렉터리 {}가 허용 경로 밖입니다", cwd.display()),
            ));
        }

        let env = self
            .pass
            .into_iter()
            .enumerate()
            .map(
                |(i, name)| match (host.env)(&name).map(OsString::into_string) {
                    Some(Ok(value)) => Ok((name, value)),
                    _ => Err(Refusal::new(
                        "env_missing",
                        format!("{} 변수가 없거나 UTF-8이 아닙니다", nth("env.pass", i)),
                    )),
                },
            )
            .collect::<Result<Vec<_>, _>>()?;

        Ok(Resolved {
            read,
            write,
            domains: self.domains,
            path,
            env,
            kind: self.kind,
            package_dir,
            node,
            home: home.to_path_buf(),
        })
    }
}

/// 호스트에 있는 시스템 읽기 경로. 링크 자체를 허용해야 해서 적힌 그대로 쓴다.
pub(super) fn system_read_paths() -> impl Iterator<Item = &'static str> {
    SYSTEM_READ_PATHS
        .iter()
        .copied()
        .filter(|p| present(Path::new(p)))
}

/// 링크는 따라가지 않는다. macOS에서 `/dev/stdin`이 가리키는 `/dev/fd/0`은 다른 프로세스가
/// 함께 조회하면 열려 있어도 가끔 EBADF가 되어, 따라가면 허용 목록이 실행마다 달라진다.
fn present(path: &Path) -> bool {
    path.symlink_metadata().is_ok()
}

/// 겹침과 포함 검사에 쓰는 시스템 읽기 경로. 적힌 경로와 정규 경로를 모두 담는다.
fn system_paths() -> Vec<PathBuf> {
    system_read_paths()
        .flat_map(|p| {
            [Some(PathBuf::from(p)), std::fs::canonicalize(p).ok()]
                .into_iter()
                .flatten()
        })
        .collect()
}

/// 아직 없는 경로도 문자열로 비교하고, 있으면 정규 경로도 비교한다.
fn credential_paths(home: &Path) -> Vec<PathBuf> {
    let homes = [Some(home.to_path_buf()), std::fs::canonicalize(home).ok()];
    let mut out = Vec::new();
    for base in homes.into_iter().flatten() {
        for name in CREDENTIAL_PATHS {
            let literal = base.join(name);
            out.extend(std::fs::canonicalize(&literal).ok());
            out.push(literal);
        }
    }
    out
}

pub(super) fn overlaps(a: &Path, b: &Path) -> Result<bool, Refusal> {
    Ok(within(a, b)? || within(b, a)?)
}

/// `path`가 `dir`이거나 그 아래인지. macOS의 `/System/Volumes/Data` 표기나 바인드 마운트는
/// `canonicalize`해도 하나로 모이지 않으므로, 글자가 달라도 `path`와 그 상위 가운데 `dir`과
/// 장치 번호, inode 번호가 같은 자리가 있으면 그 아래로 본다.
fn within(path: &Path, dir: &Path) -> Result<bool, Refusal> {
    if path.starts_with(dir) {
        return Ok(true);
    }
    let Some(dir) = identity(dir)? else {
        return Ok(false);
    };
    for here in path.ancestors() {
        if identity(here)? == Some(dir) {
            return Ok(true);
        }
    }
    Ok(false)
}

/// 장치 번호와 inode 번호. 마지막 자리가 링크면 링크 자신의 번호다. 자리가 없으면 None.
fn identity(path: &Path) -> Result<Option<(u64, u64)>, Refusal> {
    match path.symlink_metadata() {
        Ok(meta) => Ok(Some((meta.dev(), meta.ino()))),
        Err(e) if matches!(e.kind(), ErrorKind::NotFound | ErrorKind::NotADirectory) => Ok(None),
        // macOS의 `/dev/fd/N`은 열려 있어도 가끔 EBADF가 된다. 상위 폴더는 계속 비교한다
        Err(e) if e.raw_os_error() == Some(rustix::io::Errno::BADF.raw_os_error()) => Ok(None),
        Err(e) => Err(Refusal::new(
            "path_overlap",
            format!("겹침을 확인하지 못했습니다: {}: {e}", path.display()),
        )),
    }
}

/// 검사가 처음으로 참인 경로. 검사에 실패하면 거기서 멈춘다.
pub(super) fn find<'a, P: AsRef<Path> + 'a + ?Sized>(
    paths: impl IntoIterator<Item = &'a P>,
    hit: impl Fn(&Path) -> Result<bool, Refusal>,
) -> Result<Option<&'a Path>, Refusal> {
    for path in paths {
        if hit(path.as_ref())? {
            return Ok(Some(path.as_ref()));
        }
    }
    Ok(None)
}

/// 정규 경로 `base`에서 `path`를 한 칸씩 따라가 정규 경로를 돌려주고 거친 자리를 `passed`에 더한다.
/// 쓰기 경로 안에 그런 자리가 있으면 명령이 링크를 바꿔 다음 실행이 다른 곳을 읽게 할 수 있다.
/// 링크 대상의 `..` 앞에 나온 디렉터리도 링크로 바꿀 수 있어 링크가 아닌 자리도 담는다.
pub(super) fn follow(
    base: &Path,
    path: &OsStr,
    passed: &mut BTreeSet<PathBuf>,
) -> std::io::Result<PathBuf> {
    let mut at = base.to_path_buf();
    let mut rest = PathBuf::from(path);
    let mut links = 0;
    loop {
        let mut parts = rest.components();
        let Some(part) = parts.next() else {
            return Ok(at);
        };
        let mut next = parts.as_path().to_path_buf();
        match part {
            Component::Normal(name) => {
                let here = at.join(name);
                if here.symlink_metadata()?.is_symlink() {
                    links += 1;
                    if links > MAX_LINKS {
                        return Err(std::io::Error::other("링크를 너무 많이 거칩니다"));
                    }
                    next = std::fs::read_link(&here)?.join(next);
                    passed.insert(here);
                } else {
                    // 대소문자를 가리지 않는 파일 시스템에서 실제 이름을 얻는다
                    at = std::fs::canonicalize(here)?;
                    passed.insert(at.clone());
                }
            }
            Component::ParentDir => {
                at.pop();
            }
            Component::RootDir => at = PathBuf::from("/"),
            Component::CurDir | Component::Prefix(_) => {}
        }
        rest = next;
    }
}

/// 정책에 적은 절대 경로를 찾아가며 거치는 자리.
fn passed_by(path: &str) -> Result<BTreeSet<PathBuf>, Refusal> {
    let mut passed = BTreeSet::new();
    follow(Path::new("/"), OsStr::new(path), &mut passed)
        .map_err(|e| Refusal::new("path_missing", format!("{path}: {e}")))?;
    Ok(passed)
}

/// 정책 파일을 찾아가며 거치는 자리. 상대 경로는 정규 경로 `cwd`에서 시작한다.
fn policy_passed(host: &Host, cwd: &Path, write: &[PathBuf]) -> Result<BTreeSet<PathBuf>, Refusal> {
    let mut passed = BTreeSet::new();
    follow(cwd, host.policy_file.as_os_str(), &mut passed)
        .map_err(|e| Refusal::new("policy_unreadable", e.to_string()))?;
    // 명령은 쓰기 경로 안의 폴더를 링크로 바꿔 다음 실행의 현재 디렉터리를 옮길 수 있다
    // 쓰기 경로 자신은 상위 폴더가 쓰기 영역 밖이라 바꾸지 못한다
    if host.policy_file.is_relative() && !write.iter().any(|w| w == cwd) {
        passed.insert(cwd.to_path_buf());
    }
    Ok(passed)
}

fn canonical(path: &str) -> Result<PathBuf, Refusal> {
    let resolved = std::fs::canonicalize(path)
        .map_err(|e| Refusal::new("path_missing", format!("{path}: {e}")))?;
    match resolved.to_str() {
        Some(s) if s != "/" && !s.contains(char::is_control) => Ok(resolved),
        _ => Err(Refusal::new(
            "path_missing",
            format!("{path}의 정규 경로를 쓸 수 없습니다"),
        )),
    }
}

fn canonical_all(paths: &[String]) -> Result<Vec<PathBuf>, Refusal> {
    paths.iter().map(|p| canonical(p)).collect()
}

/// 토큰을 잘못 적은 자리일 수 있어 값 대신 자리를 적는다. 아래 값 규칙도 같다.
fn check_path(field: &str, path: &str) -> Result<(), Refusal> {
    let ok = !path.contains(char::is_control)
        && path
            .strip_prefix('/')
            .is_some_and(|rest| rest.split('/').all(|part| !matches!(part, "" | "." | "..")));
    if ok {
        Ok(())
    } else {
        Err(Refusal::new(
            "policy_path",
            format!("{field}의 경로가 올바르지 않습니다"),
        ))
    }
}

fn check_paths(field: &str, paths: &[String]) -> Result<(), Refusal> {
    let mut seen = BTreeSet::new();
    for (i, path) in paths.iter().enumerate() {
        let at = nth(field, i);
        check_path(&at, path)?;
        // PATH는 `:`로 잇는다. 한 항목에 `:`가 있으면 검사하지 않은 디렉터리가 더해진다
        if field == "env.path" && path.contains(':') {
            return Err(Refusal::new(
                "policy_path",
                format!("{at}에 `:`가 있습니다"),
            ));
        }
        if !seen.insert(path) {
            return Err(Refusal::new(
                "policy_path",
                format!("{at}와 같은 경로가 앞에 있습니다"),
            ));
        }
    }
    Ok(())
}

fn parse_domain(entry: &str) -> Option<(String, u16)> {
    let (host, port) = match entry.split_once(':') {
        Some((host, port)) => {
            if port.starts_with('0') || !port.bytes().all(|b| b.is_ascii_digit()) {
                return None;
            }
            (host, port.parse().ok()?)
        }
        None => (entry, 443),
    };
    // 도구 프록시 하나를 여는 자리. 포트를 생략하면 443으로 풀지 않고 거부한다
    if host == "127.0.0.1" {
        return entry.contains(':').then(|| (host.to_owned(), port));
    }
    let labels: Vec<&str> = host.split('.').collect();
    let label_ok = |label: &&str| {
        (1..=63).contains(&label.len())
            && label
                .bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
            && !label.starts_with('-')
            && !label.ends_with('-')
    };
    // 마지막 라벨이 영문자로 시작해야 IP 리터럴과 축약 IP가 걸린다
    let last = labels.last()?;
    let ok = host.len() <= 253
        && labels.len() >= 2
        && labels.iter().all(label_ok)
        && last.starts_with(|c: char| c.is_ascii_lowercase())
        && *last != "localhost";
    ok.then(|| (host.to_owned(), port))
}

fn parse_domains(entries: &[String]) -> Result<Vec<(String, u16)>, Refusal> {
    let mut out = Vec::new();
    for (i, entry) in entries.iter().enumerate() {
        let at = nth("network.domains", i);
        let domain = parse_domain(entry)
            .filter(|d| !out.contains(d))
            .ok_or_else(|| {
                Refusal::new(
                    "policy_domain",
                    format!("{at}의 값이 올바르지 않거나 겹칩니다"),
                )
            })?;
        let proxy_only = PROXY_ONLY_DOMAINS.iter().any(|d| {
            domain
                .0
                .strip_suffix(d)
                .is_some_and(|sub| sub.is_empty() || sub.ends_with('.'))
        });
        if proxy_only {
            return Err(Refusal::new(
                "policy_domain",
                format!("{at}는 직접 접속할 수 없습니다. GitHub 조회는 도구 프록시를 거칩니다"),
            ));
        }
        out.push(domain);
    }
    Ok(out)
}

/// 이름만 보고 비밀값으로 여긴다. 경고와 macOS의 런처 환경 거부에 쓴다.
pub(super) fn looks_secret(name: &str) -> bool {
    let upper = name.to_ascii_uppercase();
    ["TOKEN", "KEY", "SECRET"]
        .iter()
        .any(|word| upper.contains(word))
}

fn env_name_allowed(name: &str) -> bool {
    let mut bytes = name.bytes();
    let well_formed = bytes
        .next()
        .is_some_and(|b| b.is_ascii_alphabetic() || b == b'_')
        && bytes.all(|b| b.is_ascii_alphanumeric() || b == b'_');
    let upper = name.to_ascii_uppercase();
    well_formed
        && !RESERVED_ENV_NAMES.contains(&upper.as_str())
        && !RESERVED_ENV_PREFIXES.iter().any(|p| upper.starts_with(p))
        && !upper.ends_with(RESERVED_ENV_SUFFIX)
}

fn check_env_names(names: &[String]) -> Result<(), Refusal> {
    let mut seen = BTreeSet::new();
    for (i, name) in names.iter().enumerate() {
        if !env_name_allowed(name) || !seen.insert(name) {
            return Err(Refusal::new(
                "policy_env",
                format!("{}는 쓸 수 없거나 겹치는 이름입니다", nth("env.pass", i)),
            ));
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::os::unix::fs::symlink;

    use super::*;

    const EXAMPLE: &str = include_str!("../../testdata/sandbox/policy.toml");

    fn code(source: &str) -> &'static str {
        Policy::parse(source.as_bytes()).unwrap_err().code
    }

    #[test]
    fn example_file_parses() {
        let policy = Policy::parse(EXAMPLE.as_bytes()).unwrap();
        assert_eq!(policy.domains, [("api.example.com".to_owned(), 443)]);
        assert_eq!(policy.pass, ["LANG", "MODEL_API_KEY"]);
        assert_eq!(policy.kind, BackendKind::Srt);
    }

    #[test]
    fn unknown_field_is_rejected_in_every_table() {
        let cases = [
            format!("extra = 1\n{EXAMPLE}"),
            EXAMPLE.replace("[filesystem]\n", "[filesystem]\nextra = 1\n"),
            EXAMPLE.replace("[network]\n", "[network]\nextra = 1\n"),
            EXAMPLE.replace("[env]\n", "[env]\nextra = 1\n"),
            EXAMPLE.replace("[backend]\n", "[backend]\nextra = 1\n"),
            format!("{EXAMPLE}\n[extra]\nvalue = 1\n"),
        ];
        for source in cases {
            assert_ne!(source, EXAMPLE);
            let refusal = Policy::parse(source.as_bytes()).unwrap_err();
            assert_eq!(refusal.code, "policy_malformed", "{source}");
            assert!(
                refusal.detail.ends_with("행: 모르는 키입니다"),
                "{}",
                refusal.detail
            );
        }
    }

    #[test]
    fn positional_array_is_rejected() {
        let tables = [
            ("filesystem", r#"[["/opt/node"], ["/srv/agent/work"]]"#),
            ("network", r#"[["api.example.com"]]"#),
            ("env", r#"[["/usr/bin"], []]"#),
            ("backend", r#"["srt", "/opt/srt", "/opt/node/bin/node"]"#),
        ];
        for (name, array) in tables {
            // 그 절을 지우고 최상위 배열로 다시 적는다
            let start = EXAMPLE.find(&format!("[{name}]")).unwrap();
            let end = EXAMPLE[start + 1..]
                .find("\n[")
                .map_or(EXAMPLE.len(), |i| start + 1 + i);
            let rest = format!("{}{}", &EXAMPLE[..start], &EXAMPLE[end..]);
            let source = rest.replacen(
                "version = 1\n",
                &format!("version = 1\n{name} = {array}\n"),
                1,
            );
            let refusal = Policy::parse(source.as_bytes()).unwrap_err();
            assert_eq!(refusal.code, "policy_malformed", "{source}");
            assert_eq!(refusal.detail, format!("{name}은 테이블이어야 합니다"));
        }
    }

    #[test]
    fn missing_field_is_rejected() {
        let lines = [
            "version = ",
            "read = ",
            "write = ",
            "domains = ",
            "path = ",
            "pass = ",
            "kind = ",
            "package_dir = ",
            "node = ",
        ];
        for prefix in lines {
            let source: String = EXAMPLE
                .lines()
                .filter(|l| !l.starts_with(prefix))
                .map(|l| format!("{l}\n"))
                .collect();
            assert_eq!(source.lines().count(), EXAMPLE.lines().count() - 1);
            assert_eq!(code(&source), "policy_malformed", "{prefix}");
        }
        assert_eq!(code(""), "policy_malformed");
    }

    #[test]
    fn malformed_policy_is_rejected() {
        let duplicate = EXAMPLE.replace("[env]\n", "[env]\npass = []\n");
        assert_eq!(code(&duplicate), "policy_malformed");
        let wrong_type = EXAMPLE.replace("version = 1", "version = \"1\"");
        assert_eq!(code(&wrong_type), "policy_malformed");
        let unknown_kind = EXAMPLE.replace("kind = \"srt\"", "kind = \"bwrap\"");
        assert_eq!(code(&unknown_kind), "policy_malformed");
        assert_eq!(
            Policy::parse(&[0xff, 0xfe]).unwrap_err().code,
            "policy_malformed"
        );
        let padded = format!("{EXAMPLE}#{}", "a".repeat(MAX_POLICY_BYTES - EXAMPLE.len()));
        assert_eq!(padded.len(), MAX_POLICY_BYTES + 1);
        assert_eq!(code(&padded), "policy_too_large");
        assert!(Policy::parse(&padded.as_bytes()[..MAX_POLICY_BYTES]).is_ok());
        let version = EXAMPLE.replace("version = 1", "version = 2");
        assert_eq!(code(&version), "policy_version");
    }

    const TOKEN: &str = "ghs_FAKEVALUE0123";

    #[test]
    fn parse_error_has_line_and_no_input() {
        for (from, to, kind) in [
            ("[env]\n", "[env]\nTOKEN = 1\n", "모르는 키입니다"),
            ("[env]\n", "[env]\ntoken = \"TOKEN\"\n", "모르는 키입니다"),
            (
                "version = 1\n",
                "version = \"TOKEN\"\n",
                "값의 타입이 다릅니다",
            ),
            (
                "kind = \"srt\"",
                "kind = \"TOKEN\"",
                "허용하지 않는 값입니다",
            ),
            (
                "[env]\n",
                "[env]\nAPI_TOKEN=TOKEN\n",
                "문법이나 값이 올바르지 않습니다",
            ),
            (
                "[env]\n",
                "[env]\nAPI_TOKEN = \"TOKEN\n",
                "문법이나 값이 올바르지 않습니다",
            ),
        ] {
            assert!(EXAMPLE.contains(from), "{from}");
            let source = EXAMPLE.replacen(from, &to.replace("TOKEN", TOKEN), 1);
            let line = 1 + source.lines().position(|l| l.contains(TOKEN)).unwrap();
            let refusal = Policy::parse(source.as_bytes()).unwrap_err();
            assert_eq!(refusal.code, "policy_malformed");
            assert_eq!(
                refusal.detail,
                format!("정책 파일 {line}행: {kind}"),
                "{to}"
            );
        }
        // 목록 자리에 문자열
        let source = EXAMPLE.replacen("pass = ", &format!("pass = \"{TOKEN}\" #"), 1);
        let line = 1 + source.lines().position(|l| l.contains(TOKEN)).unwrap();
        let refusal = Policy::parse(source.as_bytes()).unwrap_err();
        assert_eq!(
            refusal.detail,
            format!("정책 파일 {line}행: 값의 타입이 다릅니다")
        );
    }

    #[test]
    fn value_error_has_position_and_no_input() {
        let list = |items: &[&str]| items.iter().map(|s| (*s).to_owned()).collect::<Vec<_>>();
        let path = format!("/{TOKEN}");
        let colon = format!("/{TOKEN}:/b");
        let host = format!("{}.github.com", TOKEN.to_lowercase().replace('_', "-"));
        for (result, want) in [
            (
                check_paths("filesystem.read", &list(&["/a", TOKEN])),
                "filesystem.read 2번째",
            ),
            (
                check_paths("filesystem.read", &list(&[&path, &path])),
                "filesystem.read 2번째",
            ),
            (check_paths("env.path", &list(&[&colon])), "env.path 1번째"),
            (
                parse_domains(&list(&["a.example.com", TOKEN])).map(drop),
                "network.domains 2번째",
            ),
            (
                parse_domains(&list(&[&host])).map(drop),
                "network.domains 1번째",
            ),
            (
                check_env_names(&list(&["LANG", TOKEN, TOKEN])),
                "env.pass 3번째",
            ),
        ] {
            let text = result.unwrap_err().to_string();
            assert!(text.contains(want), "{text}");
            assert!(!text.to_lowercase().contains("ghs"), "{text}");
        }
        let source = EXAMPLE.replacen("node = \"", &format!("node = \"{TOKEN}"), 1);
        let text = Policy::parse(source.as_bytes()).unwrap_err().to_string();
        assert_eq!(text, "policy_path: backend.node의 경로가 올바르지 않습니다");
    }

    #[test]
    fn path_rules() {
        for good in ["/a", "/a/b c", "/a/*?[x]", "/a/..b"] {
            assert!(check_path("f", good).is_ok(), "{good}");
        }
        for bad in [
            "", "a", "./a", "~", "~/a", "/", "/a/..", "/../a", "/a/./b", "/a//b", "//a", "/a/",
            "/a\nb", "/a\0b",
        ] {
            assert_eq!(
                check_path("f", bad).unwrap_err().code,
                "policy_path",
                "{bad:?}"
            );
        }
        let twice = EXAMPLE.replace(r#"read = ["/opt/node"]"#, r#"read = ["/a", "/a"]"#);
        assert_eq!(code(&twice), "policy_path");
        let colon = EXAMPLE.replace(r#""/usr/bin""#, r#""/usr/bin:/tmp""#);
        assert_eq!(code(&colon), "policy_path");
        for field in [
            (r#"write = ["/srv/agent/work"]"#, r#"write = ["work"]"#),
            (r#"node = "/opt/node/bin/node""#, r#"node = "node""#),
            ("package_dir = \"/opt", "package_dir = \"opt"),
        ] {
            assert_eq!(code(&EXAMPLE.replace(field.0, field.1)), "policy_path");
        }
    }

    #[test]
    fn domain_rules() {
        assert_eq!(parse_domain("a.com"), Some(("a.com".into(), 443)));
        assert_eq!(parse_domain("a.com:80"), Some(("a.com".into(), 80)));
        assert_eq!(
            parse_domain("xn--3e0b707e.a-1.com:65535"),
            Some(("xn--3e0b707e.a-1.com".into(), 65535))
        );
        assert_eq!(
            parse_domain("127.0.0.1:20950"),
            Some(("127.0.0.1".into(), 20950))
        );
        let long_label = format!("{}.com", "a".repeat(64));
        let long_host = format!("{}com", "abcdefg.".repeat(32));
        for bad in [
            "",
            "com",
            "localhost",
            "a.localhost",
            "127.0.0.1",
            "127.0.0.2:80",
            "127.0.0.1:0",
            "127.1:80",
            "127.1",
            "0x7f.1",
            "2130706433",
            "[::1]",
            "::1",
            "fe80::1%en0",
            "*.example.com",
            "*",
            "A.com",
            "a.com.",
            ".a.com",
            "-a.com",
            "a-.com",
            "a.com:",
            "a.com:0",
            "a.com:080",
            "a.com:65536",
            "a.com:+1",
            "a.com\0",
            "a.com\r\n",
            "evil.com:443.allowed.com",
            long_label.as_str(),
            long_host.as_str(),
        ] {
            assert_eq!(parse_domain(bad), None, "{bad:?}");
        }
        let same = vec!["a.com".to_owned(), "a.com:443".to_owned()];
        assert_eq!(parse_domains(&same).unwrap_err().code, "policy_domain");
    }

    #[test]
    fn github_domains_are_refused() {
        for bad in [
            "github.com",
            "github.com:22",
            "api.github.com",
            "gist.github.com",
            "raw.githubusercontent.com",
        ] {
            let refusal = parse_domains(&[bad.to_owned()]).unwrap_err();
            assert_eq!(refusal.code, "policy_domain", "{bad}");
            assert!(refusal.detail.contains("도구 프록시"), "{}", refusal.detail);
        }
        for good in ["notgithub.com", "github.com.example.com"] {
            assert!(parse_domains(&[good.to_owned()]).is_ok(), "{good}");
        }
    }

    #[test]
    fn secret_like_names() {
        for name in ["GH_TOKEN", "model_api_key", "Client_Secret"] {
            assert!(looks_secret(name), "{name}");
        }
        for name in ["LANG", "PATH"] {
            assert!(!looks_secret(name), "{name}");
        }
    }

    #[test]
    fn reserved_env_names() {
        for good in ["LANG", "MODEL_API_KEY", "_X", "HOME", "NODE", "PROXY_URL"] {
            assert!(env_name_allowed(good), "{good}");
        }
        let exact = RESERVED_ENV_NAMES.iter().map(|n| (*n).to_owned());
        let prefixed = RESERVED_ENV_PREFIXES.iter().map(|p| format!("{p}X"));
        let others = [
            "HTTPS_PROXY",
            "https_proxy",
            "NO_PROXY",
            "node_options",
            "",
            "1A",
            "A-B",
            "A=B",
            "A B",
            "가",
        ]
        .map(str::to_owned);
        for bad in exact.chain(prefixed).chain(others) {
            assert!(!env_name_allowed(&bad), "{bad:?}");
        }
        // 해석 단계가 이 검사를 실제로 부르는지 확인한다
        for pass in [
            r#""LANG", "NODE_OPTIONS""#,
            r#""https_proxy""#,
            r#""LANG", "LANG""#,
        ] {
            let source = EXAMPLE.replace(r#""LANG", "MODEL_API_KEY""#, pass);
            assert_eq!(code(&source), "policy_env", "{pass}");
        }
    }

    /// 호스트 검사에 쓰는 임시 디렉터리 배치.
    struct Fixture {
        root: PathBuf,
    }

    impl Fixture {
        fn new(name: &str) -> Fixture {
            let base =
                std::env::temp_dir().join(format!("bot-guard-unit-{}-{name}", std::process::id()));
            std::fs::create_dir_all(&base).unwrap();
            let root = std::fs::canonicalize(base).unwrap();
            for dir in [
                "home/.ssh",
                "home/.config",
                "home/work",
                "ws/sub",
                "ro/bin",
                "pkg/inner",
                "bin",
                "tools",
                "conf",
                "other",
            ] {
                std::fs::create_dir_all(root.join(dir)).unwrap();
            }
            for file in ["tools/node", "conf/policy.toml", "bin/launcher"] {
                std::fs::write(root.join(file), "").unwrap();
            }
            Fixture { root }
        }

        fn at(&self, name: &str) -> String {
            self.root.join(name).to_str().unwrap().to_owned()
        }

        fn policy(&self, read: &[&str], write: &[&str], path: &[&str]) -> Policy {
            let list = |items: &[&str]| {
                items
                    .iter()
                    .map(|i| match i.strip_prefix('/') {
                        Some(_) => (*i).to_owned(),
                        None => self.at(i),
                    })
                    .collect()
            };
            Policy {
                read: list(read),
                write: list(write),
                domains: Vec::new(),
                path: list(path),
                pass: vec!["SECRET_VALUE".to_owned()],
                kind: BackendKind::Srt,
                package_dir: self.at("pkg"),
                node: self.at("tools/node"),
            }
        }

        fn resolve_with(
            &self,
            policy: Policy,
            cwd: &str,
            home: Option<&str>,
            env: Option<&str>,
        ) -> Result<Resolved, Refusal> {
            let home = home.map(|h| self.root.join(h));
            let env = env.map(OsString::from);
            policy.resolve(&Host {
                policy_file: &self.root.join("conf/policy.toml"),
                launcher: &self.root.join("bin/launcher"),
                cwd: &self.root.join(cwd),
                home: home.as_deref(),
                env: &|_| env.clone(),
            })
        }

        fn resolve(&self, read: &[&str], write: &[&str]) -> Result<Resolved, Refusal> {
            let policy = self.policy(read, write, &["/usr/bin"]);
            let cwd = write.first().or(read.first()).unwrap_or(&"other");
            self.resolve_with(policy, cwd, Some("home"), Some("v"))
        }
    }

    impl Drop for Fixture {
        fn drop(&mut self) {
            std::fs::remove_dir_all(&self.root).unwrap();
        }
    }

    #[test]
    fn present_does_not_follow_links() {
        let f = Fixture::new("present");
        symlink(f.at("absent"), f.at("link")).unwrap();
        assert!(present(Path::new(&f.at("link"))));
        assert!(!present(Path::new(&f.at("absent"))));
    }

    fn refused(result: Result<Resolved, Refusal>) -> &'static str {
        result.unwrap_err().code
    }

    #[test]
    fn write_cannot_cover_launcher_parts() {
        let f = Fixture::new("overlap");
        f.resolve(&["ro"], &["ws"]).unwrap();
        // 상위, 동일, 하위
        for write in [
            "conf",
            "bin",
            "tools",
            "pkg",
            "pkg/inner",
            "/usr",
            "/usr/lib",
        ] {
            assert_eq!(refused(f.resolve(&[], &[write])), "path_overlap", "{write}");
        }
        // 정책 파일, 실행 파일, node를 가리키는 쓰기 항목은 디렉터리가 아니라서 걸린다
        for write in ["conf/policy.toml", "bin/launcher", "tools/node"] {
            assert_eq!(refused(f.resolve(&[], &[write])), "path_missing", "{write}");
        }
        // 모든 대상의 상위
        assert_eq!(
            refused(f.resolve(&[], &[f.root.to_str().unwrap()])),
            "path_overlap"
        );
        for write in ["ro", "ro/bin"] {
            let policy = f.policy(&["ro"], &[write], &["ro/bin"]);
            let result = f.resolve_with(policy, write, Some("home"), Some("v"));
            assert_eq!(refused(result), "path_overlap", "env.path: {write}");
        }
        // env.path의 하위에 쓰기
        std::fs::create_dir_all(f.root.join("ro/bin/sub")).unwrap();
        let policy = f.policy(&["ro"], &["ro/bin/sub"], &["ro/bin"]);
        let result = f.resolve_with(policy, "ro", Some("home"), Some("v"));
        assert_eq!(refused(result), "path_overlap");
        // 링크를 따라간 결과로 비교한다
        symlink(f.root.join("conf"), f.root.join("conf-link")).unwrap();
        assert_eq!(refused(f.resolve(&[], &["conf-link"])), "path_overlap");
    }

    /// `srt/node_modules`에 srt를 설치하고 그 옆과 위에 의존 패키지를 둔 배치.
    fn installed(name: &str) -> Fixture {
        let f = Fixture::new(name);
        for dir in [
            "app/srt/node_modules/@anthropic-ai/sandbox-runtime/dist",
            "app/srt/node_modules/zod/v3",
            "app/srt/node_modules/@pondwader/socks5-server",
            "app/srt/work",
            "app/node_modules/commander",
        ] {
            std::fs::create_dir_all(f.root.join(dir)).unwrap();
        }
        f
    }

    fn resolve_installed(f: &Fixture, write: &str) -> Result<Resolved, Refusal> {
        let mut policy = f.policy(&[], &[write], &["/usr/bin"]);
        policy.package_dir = f.at("app/srt/node_modules/@anthropic-ai/sandbox-runtime");
        f.resolve_with(policy, write, Some("home"), Some("v"))
    }

    #[test]
    fn write_cannot_cover_hoisted_dependencies() {
        let f = installed("hoisted");
        resolve_installed(&f, "app/srt/work").unwrap();
        for write in [
            "app/srt/node_modules",
            "app/srt/node_modules/zod",
            "app/srt/node_modules/zod/v3",
            "app/srt/node_modules/@pondwader",
            "app/srt/node_modules/@pondwader/socks5-server",
            "app/node_modules",
            "app/node_modules/commander",
        ] {
            assert_eq!(
                refused(resolve_installed(&f, write)),
                "path_overlap",
                "{write}"
            );
        }
    }

    #[test]
    fn write_cannot_cover_linked_dependencies() {
        let f = installed("linked");
        for dir in [
            "store/a/node_modules/forge",
            "store/a/node_modules/plain",
            "store/b/util",
            "store/c/scoped",
            "store/d/scope/pkg",
            "store/e/modules",
            "store/unused",
        ] {
            std::fs::create_dir_all(f.root.join(dir)).unwrap();
        }
        let modules = "app/srt/node_modules";
        for (target, link) in [
            ("store/a/node_modules/forge", format!("{modules}/forge")),
            // 링크가 가리키는 패키지의 의존 패키지도 링크다
            ("store/b/util", "store/a/node_modules/util".into()),
            ("store/c/scoped", format!("{modules}/@pondwader/scoped")),
            ("store/d/scope", format!("{modules}/@linked")),
            // node_modules 자체가 링크다
            (
                "store/e/modules",
                format!("{modules}/@anthropic-ai/sandbox-runtime/node_modules"),
            ),
            // 서로 가리켜도 끝난다
            ("store/a/node_modules", "store/b/util/node_modules".into()),
        ] {
            symlink(f.root.join(target), f.root.join(link)).unwrap();
        }
        resolve_installed(&f, "store/unused").unwrap();
        for write in [
            "store/a",
            "store/a/node_modules/forge",
            "store/a/node_modules/plain",
            "store/b",
            "store/b/util",
            "store/c",
            "store/d/scope",
            "store/e",
        ] {
            assert_eq!(
                refused(resolve_installed(&f, write)),
                "path_overlap",
                "{write}"
            );
        }
    }

    #[test]
    fn package_dir_through_write_is_refused() {
        let f = installed("package-link");
        let package = "app/srt/node_modules/@anthropic-ai/sandbox-runtime";
        for (target, link) in [
            // 마지막 자리, 중간 디렉터리, 다른 링크를 거친 링크
            (f.at(package), "ws/direct"),
            (f.at("app/srt"), "ws/parent"),
            (f.at("ws/direct"), "chained"),
            // 상대 경로 링크. `ws/sub`를 링크로 바꾸면 `..`가 다른 곳이 된다
            (format!("ws/sub/../../{package}"), "dotdot"),
            // 쓰기 경로 밖의 링크
            (f.at(package), "outside"),
        ] {
            symlink(target, f.root.join(link)).unwrap();
        }
        let resolve = |package_dir: &str, write: &str| {
            let mut policy = f.policy(&[], &[write], &["/usr/bin"]);
            policy.package_dir = f.at(package_dir);
            f.resolve_with(policy, write, Some("home"), Some("v"))
        };
        for package_dir in [
            "ws/direct",
            "ws/parent/node_modules/@anthropic-ai/sandbox-runtime",
            "chained",
            "dotdot",
        ] {
            let refusal = resolve(package_dir, "ws").unwrap_err();
            assert_eq!(refusal.code, "path_overlap", "{package_dir}");
            assert!(refusal.detail.contains("거칩니다"), "{}", refusal.detail);
            // 링크가 있어도 쓰기 경로 밖이면 받는다
            let resolved = resolve(package_dir, "other").unwrap();
            assert_eq!(resolved.package_dir, f.root.join(package));
        }
        resolve("outside", "ws").unwrap();
    }

    /// 항목마다 쓰기 영역 안의 링크를 거치는 배치. `ws`는 쓰기 영역이고 최종 위치는 모두 그 밖이다.
    /// `(적은 경로, 상세 문구에 나올 거친 자리)`
    fn links_through_write(f: &Fixture, target: &str) -> Vec<(String, &'static str)> {
        let (parent, name) = target.rsplit_once('/').unwrap();
        for (to, link) in [
            // 마지막 자리, 폴더 링크, 쓰기 영역 밖에서 시작해 이어진 링크
            (f.at(target), "ws/direct"),
            (f.at(parent), "ws/parent"),
            (f.at("ws/direct"), "chained"),
            // `ws/sub`를 링크로 바꾸면 `..`가 다른 곳이 된다
            (format!("ws/sub/../../{target}"), "dotdot"),
        ] {
            symlink(to, f.root.join(link)).unwrap();
        }
        vec![
            (f.at("ws/direct"), "ws/direct"),
            (f.at(&format!("ws/parent/{name}")), "ws/parent"),
            (f.at("chained"), "ws/direct"),
            (f.at("dotdot"), "ws/sub"),
        ]
    }

    /// 거치는 자리 때문에 거부됐는지 본다. 최종 위치의 겹침도 같은 코드라 상세 문구로 가른다.
    fn assert_passes_write(result: Result<Resolved, Refusal>, label: &str, place: &Path) {
        let refusal = result.unwrap_err();
        assert_eq!(refusal.code, "path_overlap", "{refusal}");
        let want = format!("{label} 경로가 쓰기 경로 ");
        assert!(refusal.detail.starts_with(&want), "{refusal}");
        let want = format!(" 안의 {}를 거칩니다", place.display());
        assert!(refusal.detail.ends_with(&want), "{refusal}");
    }

    #[test]
    fn node_through_write_is_refused() {
        let f = Fixture::new("node-link");
        for (node, place) in links_through_write(&f, "tools/node") {
            let resolve = |write: &str| {
                let mut policy = f.policy(&[], &[write], &["/usr/bin"]);
                policy.node.clone_from(&node);
                f.resolve_with(policy, write, Some("home"), Some("v"))
            };
            assert_passes_write(resolve("ws"), "backend.node", &f.root.join(place));
            // 같은 링크라도 쓰기 영역 밖이면 받는다
            assert_eq!(resolve("other").unwrap().node, f.root.join("tools/node"));
        }
    }

    #[test]
    fn env_path_through_write_is_refused() {
        let f = Fixture::new("path-link");
        for (dir, place) in links_through_write(&f, "ro/bin") {
            let resolve = |write: &str| {
                let policy = f.policy(&["ro"], &[write], &["/usr/bin", &dir]);
                f.resolve_with(policy, write, Some("home"), Some("v"))
            };
            assert_passes_write(resolve("ws"), "env.path 2번째", &f.root.join(place));
            assert_eq!(resolve("other").unwrap().path[1], f.root.join("ro/bin"));
        }
    }

    #[test]
    fn read_through_write_is_refused() {
        let f = Fixture::new("read-link");
        for (dir, place) in links_through_write(&f, "ro/bin") {
            let resolve = |write: &str| f.resolve(&["tools", &dir], &[write]);
            assert_passes_write(resolve("ws"), "filesystem.read 2번째", &f.root.join(place));
            assert_eq!(resolve("other").unwrap().read[1], f.root.join("ro/bin"));
        }
    }

    #[test]
    fn write_through_write_is_refused() {
        let f = Fixture::new("write-link");
        for (dir, place) in links_through_write(&f, "ro/bin") {
            let place = f.root.join(place);
            // 적은 순서와 관계없이 거부한다
            assert_passes_write(
                f.resolve(&[], &["ws", &dir]),
                "filesystem.write 2번째",
                &place,
            );
            assert_passes_write(
                f.resolve(&[], &[&dir, "ws"]),
                "filesystem.write 1번째",
                &place,
            );
            let resolved = f.resolve(&[], &["other", &dir]).unwrap();
            assert_eq!(resolved.write[1], f.root.join("ro/bin"));
        }
        // 쓰기 영역 자신으로 돌아오는 링크가 그 영역 안에 있다
        symlink(f.root.join("ws"), f.root.join("ws/self")).unwrap();
        assert_passes_write(
            f.resolve(&[], &["ws/self"]),
            "filesystem.write 1번째",
            &f.root.join("ws/self"),
        );
        // 명령이 `ws/sub`를 링크로 바꿀 수 있다
        assert_passes_write(
            f.resolve(&[], &["ws", "ws/sub"]),
            "filesystem.write 2번째",
            &f.root.join("ws"),
        );
    }

    #[test]
    fn write_does_not_overlap_itself() {
        let f = Fixture::new("write-self");
        symlink(f.root.join("ws"), f.root.join("ws-link")).unwrap();
        for write in [
            &["ws"][..],
            &["ws", "other"],
            &["ws-link"],
            &["ws", "ws-link"],
        ] {
            let resolved = f.resolve(&["ro"], write).unwrap();
            assert_eq!(resolved.write[0], f.root.join("ws"), "{write:?}");
        }
    }

    #[test]
    fn policy_file_through_write_is_refused() {
        let f = Fixture::new("policy-link");
        std::fs::write(f.root.join("ws/plain"), "").unwrap();
        let resolve = |file: &str, write: &str, cwd: &str| {
            let policy = f.policy(&["tools"], &[write], &["/usr/bin"]);
            policy.resolve(&Host {
                policy_file: Path::new(file),
                launcher: &f.root.join("bin/launcher"),
                cwd: &f.root.join(cwd),
                home: Some(&f.root.join("home")),
                env: &|_| Some("v".into()),
            })
        };
        for (file, place) in links_through_write(&f, "conf/policy.toml") {
            let place = f.root.join(place);
            assert_passes_write(resolve(&file, "ws", "ws"), "정책 파일", &place);
            resolve(&file, "other", "other").unwrap();
        }
        // 상대 경로는 현재 디렉터리에서 찾는다
        resolve("../conf/policy.toml", "ws", "ws").unwrap();
        resolve("../conf/policy.toml", "ws", "tools").unwrap();
        for (file, cwd, place) in [
            ("direct", "ws", "ws/direct"),
            ("../ws/parent/policy.toml", "tools", "ws/parent"),
            // 명령이 `ws/sub`를 링크로 바꾸면 다음 실행의 `..`가 다른 곳이 된다
            ("../../conf/policy.toml", "ws/sub", "ws/sub"),
        ] {
            assert_passes_write(resolve(file, "ws", cwd), "정책 파일", &f.root.join(place));
        }
        assert_eq!(refused(resolve("nowhere", "ws", "ws")), "policy_unreadable");
    }

    /// macOS의 기본 파일 시스템은 대소문자를 가리지 않는다.
    #[cfg(target_os = "macos")]
    #[test]
    fn package_dir_through_write_in_other_case_is_refused() {
        let f = installed("package-case");
        symlink(f.root.join("pkg"), f.root.join("ws/direct")).unwrap();
        let mut policy = f.policy(&[], &["ws"], &["/usr/bin"]);
        policy.package_dir = f.at("WS/direct");
        let result = f.resolve_with(policy, "ws", Some("home"), Some("v"));
        assert_eq!(refused(result), "path_overlap");
    }

    #[test]
    fn dependencies_through_write_are_refused() {
        let modules = "app/srt/node_modules";
        for (name, link) in [
            ("package", format!("{modules}/util")),
            ("scoped", format!("{modules}/@pondwader/util")),
            ("scope", format!("{modules}/@linked")),
            ("modules", format!("{modules}/zod/node_modules")),
        ] {
            let f = installed(&format!("through-{name}"));
            std::fs::create_dir_all(f.root.join("store/util")).unwrap();
            // 의존 패키지 링크 -> ws/hop -> store. 최종 위치는 쓰기 경로 밖이다
            symlink(f.root.join("store"), f.root.join("ws/hop")).unwrap();
            symlink(f.root.join("ws/hop"), f.root.join(&link)).unwrap();
            resolve_installed(&f, "other").unwrap();
            let refusal = resolve_installed(&f, "ws").unwrap_err();
            assert_eq!(refusal.code, "path_overlap", "{link}");
            assert!(refusal.detail.contains("ws/hop"), "{}", refusal.detail);
        }
    }

    /// 배치를 만들고, 그 루트를 가리키는 다른 표기와 함께 `check`에 넘긴다.
    /// macOS는 데이터 볼륨 표기를 쓴다.
    #[cfg(target_os = "macos")]
    fn with_alias(test: &str, check: impl FnOnce(&Fixture, &str)) {
        let f = Fixture::new(test);
        let alias = format!("/System/Volumes/Data{}", f.root.display());
        check_alias(&f, &alias);
        check(&f, &alias);
    }

    /// Linux는 사용자·마운트 네임스페이스에서 루트를 `<루트>/mnt`에 바인드 마운트하고
    /// 같은 테스트를 다시 돌린다. 네임스페이스를 만들 수 없으면 실패한다.
    #[cfg(target_os = "linux")]
    fn with_alias(test: &str, check: impl FnOnce(&Fixture, &str)) {
        const ROOT: &str = "BOT_GUARD_ALIAS_ROOT";
        if let Some(root) = std::env::var_os(ROOT) {
            // 배치는 바깥 프로세스가 지운다
            let f = std::mem::ManuallyDrop::new(Fixture { root: root.into() });
            let alias = f.at("mnt");
            check_alias(&f, &alias);
            check(&f, &alias);
            return;
        }
        let f = Fixture::new(test);
        std::fs::create_dir(f.root.join("mnt")).unwrap();
        let output = std::process::Command::new("unshare")
            .args(["--user", "--map-root-user", "--mount", "sh", "-c"])
            .arg(r#"mount --bind "$1" "$1/mnt" && exec "$2" "$3" --exact --nocapture"#)
            .arg("sh")
            .arg(&f.root)
            .arg(std::env::current_exe().unwrap())
            .arg(format!("sandbox::policy::tests::{test}"))
            .env(ROOT, &f.root)
            .output()
            .unwrap();
        let stdout = String::from_utf8_lossy(&output.stdout);
        let stderr = String::from_utf8_lossy(&output.stderr);
        // 이름이 어긋나면 테스트 0개로 성공하므로 실행한 수도 본다
        assert!(
            output.status.success() && stdout.contains("test result: ok. 1 passed"),
            "{stdout}{stderr}"
        );
    }

    /// 두 표기가 `canonicalize`로 모이지 않으면서 같은 폴더인지 본다. 아니면 아래 검사가 뜻이 없다.
    fn check_alias(f: &Fixture, alias: &str) {
        let other = Path::new(alias).join("ws");
        assert_ne!(std::fs::canonicalize(&other).unwrap(), f.root.join("ws"));
        assert_eq!(
            identity(&other).unwrap(),
            identity(&f.root.join("ws")).unwrap()
        );
    }

    fn assert_refusal(result: Result<Resolved, Refusal>, code: &str, part: &str) {
        let refusal = result.unwrap_err();
        assert_eq!(refusal.code, code, "{refusal}");
        assert!(refusal.detail.contains(part), "{part}: {refusal}");
    }

    #[test]
    fn protected_path_in_other_spelling_overlaps_write() {
        with_alias(
            "protected_path_in_other_spelling_overlaps_write",
            |f, alias| {
                let other = |name: &str| format!("{alias}/{name}");
                for dir in ["ws/bin", "ws/pkg"] {
                    std::fs::create_dir(f.root.join(dir)).unwrap();
                }
                for file in ["ws/node", "ws/policy.toml", "ws/launcher"] {
                    std::fs::write(f.root.join(file), "").unwrap();
                }
                let resolve = |edit: &dyn Fn(&mut Policy), write: &str| {
                    let mut policy = f.policy(&["ro"], &[write], &["/usr/bin"]);
                    edit(&mut policy);
                    f.resolve_with(policy, write, Some("home"), Some("v"))
                };
                // 보호 경로를 다른 표기로 적어 쓰기 경로 안에 둔다
                assert_refusal(
                    resolve(&|p| p.node = other("ws/node"), "ws"),
                    "path_overlap",
                    &other("ws/node"),
                );
                assert_refusal(
                    resolve(&|p| p.package_dir = other("ws/pkg"), "ws"),
                    "path_overlap",
                    &other("ws/pkg"),
                );
                assert_refusal(
                    resolve(&|p| p.path = vec![other("ws/bin")], "ws"),
                    "path_overlap",
                    &other("ws/bin"),
                );
                for (policy_file, launcher, part) in [
                    (
                        other("ws/policy.toml"),
                        f.at("bin/launcher"),
                        "ws/policy.toml",
                    ),
                    (
                        f.at("conf/policy.toml"),
                        other("ws/launcher"),
                        "ws/launcher",
                    ),
                ] {
                    let result = f.policy(&["ro"], &["ws"], &["/usr/bin"]).resolve(&Host {
                        policy_file: Path::new(&policy_file),
                        launcher: Path::new(&launcher),
                        cwd: &f.root.join("ws"),
                        home: Some(&f.root.join("home")),
                        env: &|_| Some("v".into()),
                    });
                    assert_refusal(result, "path_overlap", &other(part));
                }
                // 쓰기 경로를 다른 표기로 적는다. 보호 경로가 안에 있거나 보호 경로 안에 있다
                let write = other("ws");
                assert_refusal(
                    resolve(&|p| p.node = f.at("ws/node"), &write),
                    "path_overlap",
                    &f.at("ws/node"),
                );
                std::fs::create_dir(f.root.join("ro/bin/sub")).unwrap();
                assert_refusal(
                    resolve(&|p| p.path = vec![other("ro/bin")], "ro/bin/sub"),
                    "path_overlap",
                    &other("ro/bin"),
                );
                // 서로 다른 폴더는 다른 표기로 적어도 받는다
                let resolved = resolve(
                    &|p| {
                        p.node = other("tools/node");
                        p.package_dir = other("pkg");
                        p.read = vec![other("ro"), other("home/work")];
                        p.path = vec![other("ro/bin")];
                    },
                    "ws",
                )
                .unwrap();
                assert_eq!(resolved.write, [f.root.join("ws")]);
            },
        );
    }

    #[test]
    fn read_path_in_other_spelling_inside_write_is_refused() {
        with_alias(
            "read_path_in_other_spelling_inside_write_is_refused",
            |f, alias| {
                let other = |name: &str| format!("{alias}/{name}");
                for (read, write) in [
                    (other("ws"), "ws".to_owned()),
                    (other("ws/sub"), "ws".to_owned()),
                    ("ws/sub".to_owned(), other("ws")),
                ] {
                    assert_refusal(f.resolve(&[&read], &[&write]), "path_overlap", "읽기 경로");
                }
                // 쓰기 경로가 읽기 경로 안에 있는 것은 허용한다
                f.resolve(&[&other("ro")], &["ws"]).unwrap();
            },
        );
    }

    #[test]
    fn link_through_write_in_other_spelling_is_refused() {
        with_alias(
            "link_through_write_in_other_spelling_is_refused",
            |f, alias| {
                // `chained` -> 다른 표기의 `ws/hop` -> `tools`. 최종 위치는 쓰기 경로 밖이다
                let hop = format!("{alias}/ws/hop");
                symlink(f.root.join("tools"), f.root.join("ws/hop")).unwrap();
                symlink(&hop, f.root.join("chained")).unwrap();
                let resolve = |write: &str| {
                    let mut policy = f.policy(&[], &[write], &["/usr/bin"]);
                    policy.node = f.at("chained/node");
                    f.resolve_with(policy, write, Some("home"), Some("v"))
                };
                assert_passes_write(resolve("ws"), "backend.node", Path::new(&hop));
                resolve("other").unwrap();
            },
        );
    }

    #[test]
    fn credential_path_in_other_spelling_is_refused() {
        with_alias(
            "credential_path_in_other_spelling_is_refused",
            |f, alias| {
                let other = |name: &str| format!("{alias}/{name}");
                std::fs::create_dir(f.root.join("home/.ssh/sub")).unwrap();
                // 자격 증명 경로 자신, 그 아래, 그 위. `.config/gh`는 아직 없다
                for read in ["home/.ssh", "home/.ssh/sub", "home", "home/.config"] {
                    assert_refusal(
                        f.resolve(&[&other(read)], &["ws"]),
                        "path_credential",
                        &other(read),
                    );
                }
                // 홈 디렉터리를 다른 표기로 받은 경우
                let home = other("home");
                let policy = f.policy(&["home/.ssh"], &["ws"], &["/usr/bin"]);
                assert_refusal(
                    f.resolve_with(policy, "ws", Some(&home), Some("v")),
                    "path_credential",
                    &f.at("home/.ssh"),
                );
                f.resolve(&[&other("home/work")], &["ws"]).unwrap();
            },
        );
    }

    /// macOS의 데이터 볼륨 표기 쓰기 경로는 시스템 읽기 경로 `/System`과 겹쳐 먼저 거부된다.
    #[cfg(target_os = "linux")]
    #[test]
    fn write_path_in_other_spelling_over_credentials_is_refused() {
        with_alias(
            "write_path_in_other_spelling_over_credentials_is_refused",
            |f, alias| {
                let write = format!("{alias}/home");
                assert_refusal(f.resolve(&[], &[&write]), "path_credential", &write);
            },
        );
    }

    #[test]
    fn unknown_identity_is_refused() {
        use std::os::unix::fs::PermissionsExt;

        let f = Fixture::new("identity");
        let config = f.root.join("home/.config");
        let mode = |mode| {
            std::fs::set_permissions(&config, std::fs::Permissions::from_mode(mode)).unwrap();
        };
        mode(0o000);
        let result = f.resolve(&["ro"], &["ws"]);
        mode(0o700);
        assert_refusal(result, "path_overlap", "겹침을 확인하지 못했습니다");
    }

    /// inode 번호는 파일 시스템마다 따로 매기므로 다른 장치의 다른 폴더가 같은 번호를 가질 수 있다.
    /// 마운트를 만들지 않고 OS에 있는 폴더 둘을 쓴다. 전제가 어긋나면 실패한다.
    #[test]
    fn same_inode_on_other_device_does_not_overlap() {
        #[cfg(target_os = "linux")]
        let (a, b) = (Path::new("/proc"), Path::new("/sys"));
        #[cfg(target_os = "macos")]
        let (a, b) = (
            Path::new("/System/Volumes/Preboot"),
            Path::new("/System/Volumes/VM"),
        );
        let (a_dev, a_ino) = identity(a).unwrap().unwrap();
        let (b_dev, b_ino) = identity(b).unwrap().unwrap();
        assert_ne!(a_dev, b_dev);
        assert_eq!(a_ino, b_ino);
        assert!(!overlaps(a, b).unwrap());
    }

    #[test]
    fn follow_stops_at_link_loop() {
        let f = Fixture::new("loop");
        symlink("b", f.root.join("a")).unwrap();
        symlink("a", f.root.join("b")).unwrap();
        follow(&f.root, OsStr::new("a"), &mut BTreeSet::new()).unwrap_err();
    }

    #[test]
    fn unreadable_dependencies_are_refused() {
        use std::os::unix::fs::PermissionsExt;

        let f = installed("dangling");
        for link in [
            "app/srt/node_modules/dangling",
            "app/srt/node_modules/@pondwader/dangling",
            "app/srt/node_modules/zod/node_modules",
        ] {
            symlink(f.root.join("app/srt/work/later"), f.root.join(link)).unwrap();
            assert_eq!(
                refused(resolve_installed(&f, "app/srt/work")),
                "backend_missing",
                "{link}"
            );
            std::fs::remove_file(f.root.join(link)).unwrap();
        }
        resolve_installed(&f, "app/srt/work").unwrap();

        // 목록을 읽지 못하는 node_modules, 안을 볼 수 없는 패키지
        for (dir, mode) in [("app/node_modules", 0o300), ("app/srt/node_modules/zod", 0)] {
            let dir = f.root.join(dir);
            let chmod = |mode| {
                std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(mode)).unwrap();
            };
            chmod(mode);
            let result = resolve_installed(&f, "app/srt/work");
            chmod(0o700);
            assert_eq!(refused(result), "backend_missing", "{}", dir.display());
        }
    }

    #[test]
    fn credential_paths_are_refused() {
        let f = Fixture::new("credential");
        f.resolve(&["home/work"], &[]).unwrap();
        symlink(f.root.join("home/.ssh"), f.root.join("ssh-link")).unwrap();
        for path in ["home", "home/.ssh", "home/.config", "ssh-link"] {
            assert_eq!(
                refused(f.resolve(&[path], &[])),
                "path_credential",
                "{path}"
            );
            assert_eq!(
                refused(f.resolve(&[], &[path])),
                "path_credential",
                "{path}"
            );
        }
        // 자격 증명 경로가 링크면 가리키는 곳도 막는다
        symlink(f.root.join("other"), f.root.join("home/.aws")).unwrap();
        assert_eq!(refused(f.resolve(&["other"], &[])), "path_credential");
        // 홈이 링크여도 정규 경로로 비교한다
        symlink(f.root.join("home"), f.root.join("home-link")).unwrap();
        let policy = f.policy(&["home/.ssh"], &[], &["/usr/bin"]);
        let result = f.resolve_with(policy, "home/.ssh", Some("home-link"), Some("v"));
        assert_eq!(refused(result), "path_credential");
        for home in [None, Some("")] {
            let policy = f.policy(&["ro"], &[], &["/usr/bin"]);
            let relative = home.map(Path::new);
            let result = policy.resolve(&Host {
                policy_file: &f.root.join("conf/policy.toml"),
                launcher: &f.root.join("bin/launcher"),
                cwd: &f.root.join("ro"),
                home: relative,
                env: &|_| Some("v".into()),
            });
            assert_eq!(refused(result), "path_credential", "{home:?}");
        }
    }

    #[test]
    fn keychain_directory_is_refused() {
        let f = Fixture::new("keychain");
        std::fs::create_dir_all(f.root.join("home/Library/Keychains/id")).unwrap();
        for path in [
            "home/Library",
            "home/Library/Keychains",
            "home/Library/Keychains/id",
        ] {
            assert_eq!(
                refused(f.resolve(&[path], &[])),
                "path_credential",
                "{path}"
            );
        }
    }

    #[test]
    fn host_checks() {
        use std::os::unix::ffi::OsStringExt;

        let f = Fixture::new("host");
        let ok = f.resolve(&["ro"], &["ws"]).unwrap();
        assert_eq!(ok.write, [f.root.join("ws")]);
        // write가 read 아래에 있는 것은 허용
        f.resolve(&[f.root.join("ws").to_str().unwrap()], &["ws/sub"])
            .unwrap();
        assert_eq!(refused(f.resolve(&["ws/sub"], &["ws"])), "path_overlap");
        assert_eq!(refused(f.resolve(&["ws"], &["ws"])), "path_overlap");

        assert_eq!(refused(f.resolve(&["nowhere"], &[])), "path_missing");
        assert_eq!(refused(f.resolve(&[], &["nowhere"])), "path_missing");
        assert!(!f.root.join("nowhere").exists());
        let mut policy = f.policy(&["ro"], &[], &["/usr/bin"]);
        policy.node = f.at("tools");
        let result = f.resolve_with(policy, "ro", Some("home"), Some("v"));
        assert_eq!(refused(result), "path_missing");

        let policy = f.policy(&["ro"], &[], &["other"]);
        let result = f.resolve_with(policy, "ro", Some("home"), Some("v"));
        assert_eq!(refused(result), "path_not_readable");
        let policy = f.policy(&["ro"], &[], &["ro/bin"]);
        f.resolve_with(policy, "ro", Some("home"), Some("v"))
            .unwrap();

        std::fs::create_dir(f.root.join("a:b")).unwrap();
        symlink(f.root.join("a:b"), f.root.join("colon-link")).unwrap();
        let policy = f.policy(&["a:b"], &[], &["colon-link"]);
        let result = f.resolve_with(policy, "a:b", Some("home"), Some("v"));
        assert_eq!(refused(result), "policy_path");

        let policy = f.policy(&["ro"], &["ws"], &["/usr/bin"]);
        let result = f.resolve_with(policy, "other", Some("home"), Some("v"));
        assert_eq!(refused(result), "cwd_outside");

        let policy = f.policy(&["ro"], &[], &["/usr/bin"]);
        let result = f.resolve_with(policy, "ro", Some("home"), None);
        assert_eq!(refused(result), "env_missing");
        // 토큰은 변수 이름 규칙을 통과한다
        let mut policy = f.policy(&["ro"], &[], &["/usr/bin"]);
        policy.pass = vec![TOKEN.into()];
        let refusal = f
            .resolve_with(policy, "ro", Some("home"), None)
            .unwrap_err();
        assert_eq!(
            refusal.to_string(),
            "env_missing: env.pass 1번째 변수가 없거나 UTF-8이 아닙니다"
        );
        let policy = f.policy(&["ro"], &[], &["/usr/bin"]);
        let result = policy.resolve(&Host {
            policy_file: &f.root.join("conf/policy.toml"),
            launcher: &f.root.join("bin/launcher"),
            cwd: &f.root.join("ro"),
            home: Some(&f.root.join("home")),
            env: &|_| Some(OsString::from_vec(vec![0xff])),
        });
        assert_eq!(refused(result), "env_missing");
    }

    #[test]
    fn debug_hides_env_values() {
        let f = Fixture::new("debug");
        let policy = f.policy(&["ro"], &[], &["/usr/bin"]);
        let resolved = f
            .resolve_with(policy, "ro", Some("home"), Some("hunter2"))
            .unwrap();
        let text = format!("{resolved:?}");
        assert!(text.contains("SECRET_VALUE"), "{text}");
        assert!(!text.contains("hunter2"), "{text}");
    }
}
