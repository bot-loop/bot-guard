//! `@anthropic-ai/sandbox-runtime`(srt)을 감싸는 백엔드.
//! srt는 설정의 모르는 필드를 경고 없이 무시하므로 시험한 버전만 받는다.

use std::collections::BTreeSet;
use std::ffi::OsStr;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use super::policy::{Resolved, follow, system_read_paths};
use super::{Backend, Launch, Refusal, RunDirs};

/// 보안 하한. 내리지 않는다.
pub const MIN_VERSION: [u64; 3] = [0, 0, 84];
/// 탈출 시험과 런처 확인을 통과한 마지막 버전.
pub const MAX_VERSION: [u64; 3] = [0, 0, 84];

const PACKAGE_NAME: &str = "@anthropic-ai/sandbox-runtime";

/// srt가 Linux에서 명령에 거는 필터(유닉스 소켓용, 네임스페이스용). srt 버전을 올릴 때 다시 확인한다.
const SECCOMP_FILTERS: u32 = 2;

/// 루프백, 링크 로컬, 메타데이터 주소는 srt가 기본으로 막는다.
const DENIED_ADDRESSES: &[&str] = &[
    "10.0.0.0/8",
    "172.16.0.0/12",
    "192.168.0.0/16",
    "100.64.0.0/10",
    "fc00::/7",
];

pub(super) struct Srt {
    package_dir: PathBuf,
    node: PathBuf,
}

#[derive(Deserialize)]
struct PackageJson {
    name: String,
    version: String,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Settings {
    network: Network,
    filesystem: Filesystem,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Network {
    allowed_domains: Vec<String>,
    denied_domains: Vec<String>,
    strict_allowlist: bool,
    denied_resolved_addresses: &'static [&'static str],
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Filesystem {
    deny_read: Vec<Literal>,
    allow_read: Vec<Literal>,
    allow_write: Vec<Literal>,
    deny_write: Vec<Literal>,
}

/// 문자열로 쓰면 `*`나 `[`가 패턴이 되므로 늘 글자 그대로의 경로로 적는다.
#[derive(Serialize)]
struct Literal {
    path: PathBuf,
    literal: bool,
}

fn literal(path: impl Into<PathBuf>) -> Literal {
    Literal {
        path: path.into(),
        literal: true,
    }
}

fn parse_version(text: &str) -> Option<[u64; 3]> {
    let mut parts = text.split('.');
    let mut version = [0; 3];
    for slot in &mut version {
        let part = parts.next()?;
        let digits = part.bytes().all(|b| b.is_ascii_digit());
        if !digits || (part.len() > 1 && part.starts_with('0')) {
            return None;
        }
        *slot = part.parse().ok()?;
    }
    parts.next().is_none().then_some(version)
}

fn check_version(text: &str) -> Result<(), Refusal> {
    let version = parse_version(text).ok_or_else(|| {
        Refusal::new(
            "backend_version",
            format!("srt 버전 형식이 아닙니다: {text}"),
        )
    })?;
    if version < MIN_VERSION {
        return Err(Refusal::new(
            "backend_too_old",
            format!("srt {text}은 하한보다 낮습니다"),
        ));
    }
    if version > MAX_VERSION {
        return Err(Refusal::new(
            "backend_untested",
            format!("srt {text}은 시험하지 않은 버전입니다"),
        ));
    }
    Ok(())
}

/// srt가 import하는 패키지가 놓일 수 있는 정규 경로. Node는 파일의 정규 경로에서 위로 올라가며
/// `node_modules`를 찾고, 링크로 걸린 패키지의 의존 패키지는 링크가 가리키는 곳에서 다시 찾는다.
/// 그 경로들을 찾아가며 거친 자리는 `passed`에 더한다.
pub(super) fn dependency_paths(
    package_dir: &Path,
    passed: &mut BTreeSet<PathBuf>,
) -> Result<BTreeSet<PathBuf>, Refusal> {
    let mut packages = BTreeSet::from([package_dir.to_path_buf()]);
    let mut searched = BTreeSet::new();
    let mut pending = vec![package_dir.to_path_buf()];
    while let Some(package) = pending.pop() {
        for dir in package.ancestors() {
            let modules = dir.join("node_modules");
            let unusable = |e: std::io::Error| {
                Refusal::new(
                    "backend_missing",
                    format!("의존 패키지 확인: {}: {e}", modules.display()),
                )
            };
            // 끊어진 링크는 샌드박스 안 명령이 가리키는 곳을 만들 수 있으므로 없는 것으로 세지 않는다
            match modules.symlink_metadata() {
                Ok(_) => {}
                Err(e) if matches!(e.kind(), ErrorKind::NotFound | ErrorKind::NotADirectory) => {
                    continue;
                }
                Err(e) => return Err(unusable(e)),
            }
            let real = follow(dir, OsStr::new("node_modules"), passed).map_err(unusable)?;
            if !searched.insert(real.clone()) {
                continue;
            }
            for found in installed(&real, passed).map_err(unusable)? {
                if packages.insert(found.clone()) {
                    pending.push(found);
                }
            }
        }
    }
    packages.append(&mut searched);
    Ok(packages)
}

/// `node_modules` 바로 아래와 스코프(`@이름`) 아래 항목의 정규 경로.
fn installed(modules: &Path, passed: &mut BTreeSet<PathBuf>) -> std::io::Result<Vec<PathBuf>> {
    let mut out = Vec::new();
    for entry in std::fs::read_dir(modules)? {
        let name = entry?.file_name();
        let path = follow(modules, &name, passed)?;
        if name.as_encoded_bytes().starts_with(b"@") {
            for scoped in std::fs::read_dir(&path)? {
                out.push(follow(&path, &scoped?.file_name(), passed)?);
            }
        }
        out.push(path);
    }
    Ok(out)
}

impl Srt {
    pub(super) fn new(policy: &Resolved) -> Srt {
        Srt {
            package_dir: policy.package_dir.clone(),
            node: policy.node.clone(),
        }
    }

    fn cli(&self) -> PathBuf {
        self.package_dir.join("dist/cli.js")
    }
}

impl Backend for Srt {
    fn seccomp_filters(&self) -> u32 {
        SECCOMP_FILTERS
    }

    fn check(&self) -> Result<(), Refusal> {
        let missing = |why: String| Refusal::new("backend_missing", why);
        let bytes = std::fs::read(self.package_dir.join("package.json"))
            .map_err(|e| missing(format!("package.json: {e}")))?;
        let package: PackageJson =
            serde_json::from_slice(&bytes).map_err(|e| missing(format!("package.json: {e}")))?;
        if package.name != PACKAGE_NAME {
            return Err(missing(format!("srt 패키지가 아닙니다: {}", package.name)));
        }
        if !self.cli().is_file() {
            return Err(missing("dist/cli.js가 없습니다".into()));
        }
        check_version(&package.version)
    }

    fn settings(&self, policy: &Resolved, dirs: &RunDirs) -> Result<Vec<u8>, Refusal> {
        let allow_read = system_read_paths()
            .map(literal)
            .chain(policy.read.iter().chain(&policy.write).map(literal))
            .chain([
                literal(self.package_dir.join("vendor")),
                literal(&dirs.tmp),
                literal(&dirs.srt),
            ])
            .collect();
        // 설정에 없어도 쓸 수 있는 경로를 닫는다. 정책이 쓰기를 허용한 곳은 뺀다
        let deny_write = [
            PathBuf::from("/tmp/claude"),
            PathBuf::from("/private/tmp/claude"),
            policy.home.join(".npm/_logs"),
            policy.home.join(".claude/debug"),
        ]
        .into_iter()
        .filter(|p| {
            let real = std::fs::canonicalize(p).unwrap_or_else(|_| p.clone());
            !policy.write.iter().any(|w| real.starts_with(w))
        })
        .map(literal)
        .collect();
        let settings = Settings {
            network: Network {
                allowed_domains: policy.allowed_domains(),
                denied_domains: Vec::new(),
                strict_allowlist: true,
                denied_resolved_addresses: DENIED_ADDRESSES,
            },
            filesystem: Filesystem {
                deny_read: vec![literal(Path::new("/"))],
                allow_read,
                allow_write: policy
                    .write
                    .iter()
                    .map(literal)
                    .chain([literal(&dirs.tmp)])
                    .collect(),
                deny_write,
            },
        };
        serde_json::to_vec(&settings)
            .map_err(|e| Refusal::new("launch_io", format!("설정 파일 변환: {e}")))
    }

    /// 명령은 늘 `-c`로 넘긴다. 인자로 넘기면 `proxy` 같은 이름이 srt의 하위 명령이 된다.
    fn launch(&self, dirs: &RunDirs, script: &str) -> Launch {
        Launch {
            program: self.node.clone(),
            args: vec![
                self.cli().into(),
                "-s".into(),
                dirs.settings.clone().into(),
                "-c".into(),
                script.into(),
            ],
            env: vec![
                ("TMPDIR", dirs.srt.clone().into()),
                ("CLAUDE_CODE_TMPDIR", dirs.tmp.clone().into()),
            ],
        }
    }
}

#[cfg(test)]
mod tests {
    use std::mem::ManuallyDrop;

    use serde_json::{Value, json};

    use super::*;
    use crate::sandbox::launch::{UNFILTERED, filter_check};
    use crate::sandbox::policy::BackendKind;

    fn resolved(domains: &[(&str, u16)], write: &[&str]) -> Resolved {
        Resolved {
            read: vec!["/r".into()],
            write: write.iter().map(PathBuf::from).collect(),
            domains: domains.iter().map(|(h, p)| ((*h).to_owned(), *p)).collect(),
            path: Vec::new(),
            env: Vec::new(),
            kind: BackendKind::Srt,
            package_dir: "/pkg".into(),
            node: "/node".into(),
            home: "/home/agent".into(),
        }
    }

    fn settings(policy: &Resolved) -> Value {
        // Drop이 호스트의 `/run`을 지우지 않게 한다
        let dirs = ManuallyDrop::new(RunDirs {
            root: "/run".into(),
            tmp: "/run/tmp".into(),
            srt: "/run/srt".into(),
            settings: "/run/settings.json".into(),
            canary: "/run/canary".into(),
        });
        serde_json::from_slice(&Srt::new(policy).settings(policy, &dirs).unwrap()).unwrap()
    }

    fn paths(items: &[&str]) -> Vec<Value> {
        items
            .iter()
            .map(|p| json!({"path": p, "literal": true}))
            .collect()
    }

    #[test]
    fn settings_match_policy() {
        let system: Vec<&str> = system_read_paths().collect();
        assert!(system.contains(&"/usr"));
        let allow_read = [
            system.as_slice(),
            &["/r", "/w/*[1]", "/pkg/vendor", "/run/tmp", "/run/srt"],
        ]
        .concat();
        assert_eq!(
            settings(&resolved(&[("a.com", 443), ("b.com", 80)], &["/w/*[1]"])),
            json!({
                "network": {
                    "allowedDomains": ["a.com:443", "b.com:80"],
                    "deniedDomains": [],
                    "strictAllowlist": true,
                    "deniedResolvedAddresses": [
                        "10.0.0.0/8", "172.16.0.0/12", "192.168.0.0/16", "100.64.0.0/10", "fc00::/7"
                    ],
                },
                "filesystem": {
                    "denyRead": paths(&["/"]),
                    "allowRead": paths(&allow_read),
                    "allowWrite": paths(&["/w/*[1]", "/run/tmp"]),
                    "denyWrite": paths(&[
                        "/tmp/claude",
                        "/private/tmp/claude",
                        "/home/agent/.npm/_logs",
                        "/home/agent/.claude/debug",
                    ]),
                },
            })
        );
        let empty = settings(&resolved(&[], &[]));
        assert_eq!(empty["network"]["allowedDomains"], json!([]));
        assert_eq!(empty["network"]["strictAllowlist"], json!(true));
        // 정책이 쓰기를 허용한 곳과 그 아래는 denyWrite에서 뺀다
        let granted = settings(&resolved(&[], &["/home/agent/.npm"]));
        let denied = granted["filesystem"]["denyWrite"].to_string();
        assert!(!denied.contains(".npm/_logs"), "{denied}");
        assert!(denied.contains(".claude/debug"), "{denied}");
    }

    #[test]
    fn version_order() {
        let code = |v: &str| check_version(v).map_err(|r| r.code);
        assert_eq!(code("0.0.84"), Ok(()));
        for old in ["0.0.9", "0.0.83"] {
            assert_eq!(code(old), Err("backend_too_old"), "{old}");
        }
        for new in ["0.0.85", "0.0.100", "0.1.0", "1.0.0"] {
            assert_eq!(code(new), Err("backend_untested"), "{new}");
        }
        for bad in [
            "0.0.84-beta.1",
            "0.0",
            "0.0.84.1",
            "v0.0.84",
            "0.0.084",
            "0.0.+84",
            "0..84",
            "",
        ] {
            assert_eq!(code(bad), Err("backend_version"), "{bad}");
        }
    }

    /// 커널이 알려 주는 필터 수만 바꿔 넣고 확인 명령을 bash로 실행한다.
    /// srt 0.0.84가 거는 필터는 둘이라 하나만 늘어도 거부해야 한다.
    #[test]
    fn one_missing_seccomp_filter_is_refused() {
        let backend = Srt::new(&resolved(&[], &[]));
        let status = |filters: u32| format!("Seccomp:\t2\nSeccomp_filters:\t{filters}\n");
        for inherited in [0, 4] {
            let check = filter_check(&status(inherited), backend.seccomp_filters()).unwrap();
            let read = "$(</proc/self/status)";
            assert!(check.contains(read), "{check}");
            let script = check.replace(read, "$STATUS");
            for (added, code) in [(0, UNFILTERED), (1, UNFILTERED), (2, 0)] {
                let exit = std::process::Command::new("/bin/bash")
                    .args(["-c", &script])
                    .env("STATUS", status(inherited + added))
                    .status()
                    .unwrap();
                assert_eq!(exit.code(), Some(code), "{inherited}+{added}: {script}");
            }
        }
    }

    #[test]
    fn workflow_pins_max_version() {
        let workflow = include_str!("../../.github/workflows/sandbox-escape.yml");
        let pinned = workflow
            .lines()
            .find_map(|l| l.trim().strip_prefix("SRT_VERSION: "))
            .unwrap();
        assert_eq!(parse_version(pinned), Some(MAX_VERSION));
    }

    #[test]
    fn quote_round_trips() {
        let words = [
            "a b", "it's", "'", "''", "$HOME", "`id`", "!", "a\nb", "", "한글", "a\\b", "; exit 1",
        ];
        let quoted: Vec<String> = words
            .iter()
            .map(|w| crate::sandbox::launch::quote(w))
            .collect();
        let output = std::process::Command::new("/bin/bash")
            .arg("-c")
            .arg(format!("printf '%s\\0' {}", quoted.join(" ")))
            .output()
            .unwrap();
        assert!(output.status.success());
        let expected: String = words.iter().map(|w| format!("{w}\0")).collect();
        assert_eq!(String::from_utf8(output.stdout).unwrap(), expected);
    }
}
