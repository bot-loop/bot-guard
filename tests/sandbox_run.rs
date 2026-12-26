//! `bot-guard run` 바이너리 테스트. 가짜 srt를 쓰므로 격리 자체는 `scripts/sandbox-launcher.sh`가 확인한다.

use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::time::{Duration, Instant};

use rustix::process::{Pid, Signal, kill_process, test_kill_process};

const BIN: &str = env!("CARGO_BIN_EXE_bot-guard");
const FAKE_NODE: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/testdata/sandbox/fake-node.sh");

struct Sandbox {
    root: PathBuf,
}

impl Sandbox {
    fn new(name: &str) -> Sandbox {
        let base = Path::new(env!("CARGO_TARGET_TMPDIR"))
            .join(format!("run-{}-{name}", std::process::id()));
        std::fs::create_dir_all(base.join("pkg/dist")).unwrap();
        for dir in ["ws", "home"] {
            std::fs::create_dir_all(base.join(dir)).unwrap();
        }
        let sandbox = Sandbox {
            root: std::fs::canonicalize(base).unwrap(),
        };
        std::fs::write(sandbox.path("pkg/dist/cli.js"), "").unwrap();
        sandbox.srt_version("0.0.84");
        sandbox.write_policy(&sandbox.policy());
        sandbox
    }

    fn path(&self, name: &str) -> PathBuf {
        self.root.join(name)
    }

    fn read(&self, name: &str) -> String {
        std::fs::read_to_string(self.path(name)).unwrap()
    }

    fn srt_version(&self, version: &str) {
        let json = format!(r#"{{"name":"@anthropic-ai/sandbox-runtime","version":"{version}"}}"#);
        std::fs::write(self.path("pkg/package.json"), json).unwrap();
    }

    fn policy(&self) -> String {
        format!(
            "version = 1\n\
             [filesystem]\nread = []\nwrite = [\"{ws}\"]\n\
             [network]\ndomains = []\n\
             [env]\npath = [\"/usr/bin\", \"/bin\"]\npass = [\"LANG\"]\n\
             [backend]\nkind = \"srt\"\npackage_dir = \"{pkg}\"\nnode = \"{FAKE_NODE}\"\n",
            ws = self.path("ws").display(),
            pkg = self.path("pkg").display(),
        )
    }

    fn write_policy(&self, policy: &str) {
        std::fs::write(self.path("policy.toml"), policy).unwrap();
    }

    /// `make`가 만든 프로그램 하나만 정책의 `PATH`에 `bash`로 둔다.
    fn use_bash(&self, make: impl FnOnce(&Path)) {
        let bin = self.path("bin");
        std::fs::create_dir(&bin).unwrap();
        make(&bin.join("bash"));
        let bin = bin.to_str().unwrap();
        self.write_policy(
            &self
                .policy()
                .replace("read = []", &format!("read = [\"{bin}\"]"))
                .replace(
                    r#"path = ["/usr/bin", "/bin"]"#,
                    &format!("path = [\"{bin}\"]"),
                ),
        );
    }

    fn launcher(&self, program: &str) -> Command {
        let mut command = without_inherited_fds(program);
        command
            .current_dir(self.path("ws"))
            // 테스트를 띄운 셸의 비밀 이름이 결과를 바꾸지 않게 한다
            .env_clear()
            .env("PATH", "/usr/bin:/bin")
            .env("HOME", self.path("home"))
            .env("LANG", "C")
            .env("DEMO_VALUE", "fake-value")
            .stdin(Stdio::null());
        command
    }

    fn command(&self, words: &[&str]) -> Command {
        let mut command = self.launcher(BIN);
        command
            .args(["run", "--policy"])
            .arg(self.path("policy.toml"))
            .arg("--")
            .args(words);
        command
    }

    fn run(&self, words: &[&str]) -> Output {
        self.command(words).output().unwrap()
    }

    fn calls(&self) -> usize {
        std::fs::read_to_string(self.path("pkg/calls")).map_or(0, |calls| calls.lines().count())
    }

    fn assert_refused(&self, output: &Output, code: &str, calls: usize) {
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert_eq!(output.status.code(), Some(125), "{stderr}");
        let last = stderr.lines().last().unwrap_or_default();
        assert!(
            last.starts_with(&format!("bot-guard: refused: {code}: ")),
            "{stderr}"
        );
        assert_eq!(self.calls(), calls, "{stderr}");
        assert!(!self.path("pkg/env").exists(), "명령이 실행됐습니다");
    }
}

/// GitHub Actions 러너처럼 테스트를 띄운 쪽이 디스크립터를 물려주면 런처가 모두 거부한다.
/// Linux에서는 3번 이상을 닫고 띄운다. bash는 `exec`로 바뀌므로 프로세스 번호가 그대로다.
fn without_inherited_fds(program: &str) -> Command {
    if !cfg!(target_os = "linux") {
        return Command::new(program);
    }
    let close = r#"for f in /proc/$$/fd/*; do n=${f##*/}; [ "$n" -gt 2 ] && eval "exec $n>&-"; done; exec "$@""#;
    let mut command = Command::new("/bin/bash");
    command.args(["-c", close, "bash", program]);
    command
}

impl Drop for Sandbox {
    fn drop(&mut self) {
        std::fs::remove_dir_all(&self.root).unwrap();
    }
}

fn wait_for(what: &str, mut done: impl FnMut() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(10);
    while !done() {
        assert!(Instant::now() < deadline, "시간 초과: {what}");
        std::thread::sleep(Duration::from_millis(10));
    }
}

fn pid_in(path: &Path) -> Pid {
    let mut pid = None;
    wait_for("pid 파일", || {
        pid = std::fs::read_to_string(path)
            .ok()
            .filter(|s| s.ends_with('\n'))
            .and_then(|s| Pid::from_raw(s.trim().parse().ok()?));
        pid.is_some()
    });
    pid.unwrap()
}

fn wait_gone(pid: Pid) {
    wait_for("프로세스 종료", || test_kill_process(pid).is_err());
}

#[test]
fn run_without_policy_is_refused() {
    let s = Sandbox::new("no-policy");
    for args in [&["run"][..], &["run", "--", "true"]] {
        let output = s.launcher(BIN).args(args).output().unwrap();
        s.assert_refused(&output, "policy_required", 0);
    }
}

#[test]
fn missing_or_empty_policy_is_refused() {
    let s = Sandbox::new("empty-policy");
    std::fs::remove_file(s.path("policy.toml")).unwrap();
    s.assert_refused(&s.run(&["true"]), "policy_unreadable", 0);
    std::fs::create_dir(s.path("policy.toml")).unwrap();
    s.assert_refused(&s.run(&["true"]), "policy_unreadable", 0);
    std::fs::remove_dir(s.path("policy.toml")).unwrap();
    s.write_policy("");
    s.assert_refused(&s.run(&["true"]), "policy_malformed", 0);
}

#[test]
fn fifo_policy_is_refused_without_blocking() {
    let s = Sandbox::new("fifo-policy");
    std::fs::remove_file(s.path("policy.toml")).unwrap();
    let made = Command::new("mkfifo")
        .arg(s.path("policy.toml"))
        .status()
        .unwrap();
    assert!(made.success());
    let mut child = s.command(&["true"]).stderr(Stdio::piped()).spawn().unwrap();
    // 쓰는 쪽이 없는 FIFO를 열면 끝나지 않으므로 시간을 재고 직접 죽인다
    let deadline = Instant::now() + Duration::from_secs(10);
    while child.try_wait().unwrap().is_none() {
        if Instant::now() >= deadline {
            child.kill().unwrap();
            child.wait().unwrap();
            panic!("런처가 FIFO 정책 파일에서 멈췄습니다");
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    let output = child.wait_with_output().unwrap();
    s.assert_refused(&output, "policy_unreadable", 0);
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("일반 파일이 아닙니다"), "{stderr}");
}

#[test]
fn unknown_field_never_starts_backend() {
    let s = Sandbox::new("unknown-field");
    s.write_policy(
        &s.policy()
            .replace("[network]\n", "[network]\nallow_all = true\n"),
    );
    s.assert_refused(&s.run(&["true"]), "policy_malformed", 0);
}

#[test]
fn node_link_in_write_never_starts_backend() {
    let s = Sandbox::new("node-link");
    let policy = |link: &str| {
        let link = s.path(link);
        std::os::unix::fs::symlink(FAKE_NODE, &link).unwrap();
        s.policy().replace(FAKE_NODE, link.to_str().unwrap())
    };
    s.write_policy(&policy("node"));
    assert_eq!(s.run(&["true"]).status.code(), Some(0));
    let calls = s.calls();
    std::fs::remove_file(s.path("pkg/env")).unwrap();
    s.write_policy(&policy("ws/node"));
    s.assert_refused(&s.run(&["true"]), "path_overlap", calls);
}

#[test]
fn relative_policy_is_found_from_cwd() {
    let s = Sandbox::new("relative");
    let run = |policy: &str| {
        s.launcher(BIN)
            .args(["run", "--policy", policy, "--", "true"])
            .output()
            .unwrap()
    };
    assert_eq!(run("../policy.toml").status.code(), Some(0));
    let calls = s.calls();
    std::fs::remove_file(s.path("pkg/env")).unwrap();
    std::os::unix::fs::symlink("../policy.toml", s.path("ws/link.toml")).unwrap();
    s.assert_refused(&run("link.toml"), "path_overlap", calls);
}

#[test]
fn srt_below_minimum_is_refused() {
    let s = Sandbox::new("old-srt");
    for version in ["0.0.83", "0.0.9"] {
        s.srt_version(version);
        s.assert_refused(&s.run(&["true"]), "backend_too_old", 0);
    }
}

#[test]
fn untested_srt_is_refused() {
    let s = Sandbox::new("new-srt");
    s.srt_version("0.0.85");
    s.assert_refused(&s.run(&["true"]), "backend_untested", 0);
}

#[test]
fn broken_backend_is_refused() {
    let s = Sandbox::new("broken-srt");
    std::fs::write(
        s.path("pkg/package.json"),
        r#"{"name":"srt","version":"0.0.84"}"#,
    )
    .unwrap();
    s.assert_refused(&s.run(&["true"]), "backend_missing", 0);
    s.srt_version("0.0.84");
    std::fs::remove_file(s.path("pkg/dist/cli.js")).unwrap();
    s.assert_refused(&s.run(&["true"]), "backend_missing", 0);
}

#[test]
fn only_listed_env_reaches_backend() {
    let s = Sandbox::new("env");
    let output = s.run(&["true"]);
    assert_eq!(output.status.code(), Some(0), "{output:?}");
    let env = s.read("pkg/env");
    let names: Vec<&str> = env.lines().filter_map(|l| l.split('=').next()).collect();
    for name in ["PATH", "LANG", "TMPDIR", "CLAUDE_CODE_TMPDIR"] {
        assert!(names.contains(&name), "{env}");
    }
    // 뒤의 넷은 셸이 스스로 만든다
    let allowed = [
        "PATH",
        "LANG",
        "TMPDIR",
        "CLAUDE_CODE_TMPDIR",
        "PWD",
        "OLDPWD",
        "SHLVL",
        "_",
    ];
    assert!(names.iter().all(|n| allowed.contains(n)), "{env}");
    // PATH는 정책의 env.path를 정규 경로로 이은 값이다. Linux의 /bin은 /usr/bin의 링크다
    let path = ["/usr/bin", "/bin"].map(|p| std::fs::canonicalize(p).unwrap());
    let path = std::env::join_paths(path).unwrap();
    let line = format!("PATH={}\n", path.to_str().unwrap());
    assert!(env.contains(&line), "{env}");
}

#[test]
fn unenforced_sandbox_is_refused() {
    for mode in ["unsandboxed", "writable", "readable", "networked"] {
        let s = Sandbox::new(mode);
        std::fs::write(s.path("pkg").join(mode), "").unwrap();
        s.assert_refused(&s.run(&["true"]), "backend_probe", 1);
    }
}

#[cfg(target_os = "linux")]
#[test]
fn missing_seccomp_filter_is_refused() {
    let s = Sandbox::new("unfiltered");
    std::fs::write(s.path("pkg/unfiltered"), "").unwrap();
    let output = s.run(&["true"]);
    s.assert_refused(&output, "backend_probe", 1);
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("시스템 호출 필터"), "{stderr}");
}

#[cfg(target_os = "linux")]
#[test]
fn inherited_fd_is_refused() {
    let s = Sandbox::new("fd");
    let output = s
        .launcher("/bin/sh")
        .args(["-c", r#"exec 9</dev/null; exec "$@""#, "sh", BIN])
        .args(["run", "--policy"])
        .arg(s.path("policy.toml"))
        .args(["--", "true"])
        .output()
        .unwrap();
    s.assert_refused(&output, "inherited_fd", 0);
}

#[test]
fn exit_code_passes_through() {
    let s = Sandbox::new("exit");
    let cases: [(&[&str], i32); 5] = [
        (&["true"], 0),
        (&["/bin/sh", "-c", "exit 7"], 7),
        (&["/bin/sh", "-c", "exit 125"], 125),
        (&["no-such-command"], 127),
        (&["/bin/sh", "-c", "kill -TERM $$"], 143),
    ];
    for (words, expected) in cases {
        let output = s.run(words);
        assert_eq!(output.status.code(), Some(expected), "{words:?} {output:?}");
        assert!(
            !String::from_utf8_lossy(&output.stderr).contains("refused"),
            "{output:?}"
        );
    }
}

#[test]
fn arguments_reach_command_unchanged() {
    let s = Sandbox::new("args");
    let output = s.run(&["printf", "[%s]", "a b", "it's", "$HOME", ""]);
    assert_eq!(output.status.code(), Some(0), "{output:?}");
    assert_eq!(output.stdout, b"[a b][it's][$HOME][]");
    // macOS의 srt는 셸이 신호로 죽으면 0으로 끝나므로 셸이 종료 코드를 직접 내야 한다
    let script = s.read("pkg/script");
    assert!(script.ends_with("; exit $?"), "{script}");
}

#[test]
fn command_named_proxy_uses_dash_c() {
    let s = Sandbox::new("proxy");
    // 가짜 srt는 4번째 인자가 -c가 아니면 99로 끝난다
    assert_eq!(s.run(&["proxy", "--help"]).status.code(), Some(127));
    assert_eq!(s.calls(), 2);
}

fn signal_launcher(s: &Sandbox, words: &[&str], signal: Signal) -> (Option<i32>, Duration) {
    let mut child = s.command(words).spawn().unwrap();
    pid_in(&s.path("ws/ready"));
    let started = Instant::now();
    kill_process(Pid::from_child(&child), signal).unwrap();
    let status = child.wait().unwrap();
    (status.code(), started.elapsed())
}

#[test]
fn signal_to_launcher_is_not_success() {
    for (signal, expected) in [(Signal::HUP, 129), (Signal::INT, 130), (Signal::TERM, 143)] {
        let s = Sandbox::new(&format!("signal-{expected}"));
        let script = "sleep 30 & echo $! > bg; echo $$ > ready; wait";
        let (code, _) = signal_launcher(&s, &["/bin/sh", "-c", script], signal);
        assert_eq!(code, Some(expected));
        wait_gone(pid_in(&s.path("ws/ready")));
        wait_gone(pid_in(&s.path("ws/bg")));
    }
}

#[test]
fn command_ignoring_sigterm_is_killed() {
    let s = Sandbox::new("ignore-term");
    // eval은 srt가 띄운 셸 자신이 실행하므로 그 셸이 SIGTERM을 무시한다
    let script = "trap '' TERM; echo $$ > ready; sleep 30; sleep 30";
    let (code, elapsed) = signal_launcher(&s, &["eval", script], Signal::TERM);
    assert_eq!(code, Some(143));
    assert!(elapsed >= Duration::from_secs(5), "{elapsed:?}");
    assert!(elapsed < Duration::from_secs(20), "{elapsed:?}");
    wait_gone(pid_in(&s.path("ws/ready")));
}

#[test]
fn background_process_is_killed_after_exit() {
    let s = Sandbox::new("background");
    let output = s.run(&["/bin/sh", "-c", "sleep 30 >/dev/null 2>&1 & echo $! > bg"]);
    assert_eq!(output.status.code(), Some(0), "{output:?}");
    wait_gone(pid_in(&s.path("ws/bg")));
}

#[test]
fn signal_during_probe_never_starts_command() {
    let s = Sandbox::new("probe-signal");
    std::fs::write(s.path("pkg/stuck"), "").unwrap();
    let mut child = s.command(&["true"]).spawn().unwrap();
    wait_for("사전 확인 시작", || s.path("pkg/probing").exists());
    kill_process(Pid::from_child(&child), Signal::TERM).unwrap();
    assert_eq!(child.wait().unwrap().code(), Some(143));
    assert_eq!(s.calls(), 1);
    assert!(!s.path("pkg/env").exists());
    assert!(!run_dir(&s).exists());
}

/// 문구의 초는 `run_probe`가 받은 상한에서 나온다. 30초를 실제로 기다린다.
fn assert_probe_timeout(s: &Sandbox, calls: usize) {
    let output = s.run(&["true"]);
    s.assert_refused(&output, "backend_probe", calls);
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("사전 확인이 30초를 넘었습니다"), "{stderr}");
}

#[test]
fn stuck_backend_probe_is_refused_after_30_seconds() {
    let s = Sandbox::new("probe-timeout");
    std::fs::write(s.path("pkg/stuck"), "").unwrap();
    assert_probe_timeout(&s, 1);
}

#[test]
fn stuck_control_probe_is_refused_after_30_seconds() {
    let s = Sandbox::new("control-timeout");
    s.use_bash(|bash| {
        std::fs::write(bash, "#!/bin/sh\nexec /bin/sleep 60\n").unwrap();
        std::fs::set_permissions(bash, std::fs::Permissions::from_mode(0o755)).unwrap();
    });
    assert_probe_timeout(&s, 0);
}

#[test]
fn policy_covering_run_dir_is_refused() {
    let s = Sandbox::new("run-dir-overlap");
    s.write_policy(&s.policy().replace("read = []", "read = [\"/tmp\"]"));
    // 빌드 디렉터리가 `/tmp` 아래이면 홈의 자격 증명 경로와 먼저 겹치므로 홈을 밖에 둔다
    let output = s
        .command(&["true"])
        .env("HOME", "/nonexistent")
        .output()
        .unwrap();
    s.assert_refused(&output, "path_overlap", 0);
}

/// 사전 확인 스크립트의 canary 경로에서 실행 디렉터리를 얻는다.
fn run_dir(s: &Sandbox) -> PathBuf {
    let probe = s.read("pkg/probe");
    let canary = probe
        .split('\'')
        .find(|part| part.ends_with("/canary"))
        .unwrap();
    Path::new(canary).parent().unwrap().to_owned()
}

#[test]
fn run_dir_is_removed() {
    let s = Sandbox::new("run-dir");
    assert_eq!(s.run(&["true"]).status.code(), Some(0));
    let dir = run_dir(&s);
    assert!(s.read("pkg/settings.json").contains(dir.to_str().unwrap()));
    assert!(!dir.exists(), "{}", dir.display());

    std::fs::write(s.path("pkg/unsandboxed"), "").unwrap();
    assert_eq!(s.run(&["true"]).status.code(), Some(125));
    let refused = run_dir(&s);
    assert_ne!(refused, dir);
    assert!(!refused.exists(), "{}", refused.display());
}

#[test]
fn usage_errors() {
    let s = Sandbox::new("usage");
    let policy = s.path("policy.toml");
    let policy = policy.to_str().unwrap();
    let joined = format!("--policy={policy}");
    let cases: [&[&str]; 8] = [
        &[],
        &["exec", "--policy", policy, "--", "true"],
        &["run", "--policy", policy, "true"],
        &["run", "--policy", policy, "--"],
        &["run", "--policy", policy, "--policy", policy, "--", "true"],
        &["run", "--verbose", "--policy", policy, "--", "true"],
        &["run", &joined, "--", "true"],
        &["run", "--policy"],
    ];
    for args in cases {
        let output = s.launcher(BIN).args(args).output().unwrap();
        s.assert_refused(&output, "usage", 0);
    }
    let output = s
        .command(&[])
        .arg(<std::ffi::OsStr as std::os::unix::ffi::OsStrExt>::from_bytes(b"\xff"))
        .output()
        .unwrap();
    s.assert_refused(&output, "usage", 0);
}

#[test]
fn network_probe_needs_a_control() {
    let s = Sandbox::new("no-control");
    // `/dev/tcp`를 못 쓰는 bash 대신 아무것도 하지 않고 성공하는 프로그램을 둔다
    s.use_bash(|bash| std::os::unix::fs::symlink("/usr/bin/true", bash).unwrap());
    s.assert_refused(&s.run(&["true"]), "backend_probe", 0);
}

#[test]
fn run_record_lists_names_only() {
    let s = Sandbox::new("record");
    s.write_policy(
        &s.policy()
            .replace("domains = []", r#"domains = ["api.example.com"]"#),
    );
    let output = s
        .command(&["true"])
        .env("LANG", "lang-value")
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(0), "{output:?}");
    let stderr = String::from_utf8(output.stderr).unwrap();
    let records: Vec<&str> = stderr
        .lines()
        .filter(|l| l.starts_with("bot-guard: run: "))
        .collect();
    assert_eq!(
        records,
        [concat!(
            "bot-guard: run: {\"v\":1,",
            "\"env\":[\"CLAUDE_CODE_TMPDIR\",\"LANG\",\"PATH\",\"TMPDIR\"],",
            "\"domains\":[\"api.example.com:443\"]}"
        )],
        "{stderr}"
    );
    for absent in ["lang-value", "DEMO_VALUE"] {
        assert!(!records[0].contains(absent), "{stderr}");
    }
}

#[test]
fn secret_names_are_warned() {
    let s = Sandbox::new("secret-names");
    s.write_policy(
        &s.policy()
            .replace(r#"pass = ["LANG"]"#, r#"pass = ["LANG", "DEMO_TOKEN"]"#),
    );
    let output = s
        .command(&["true"])
        .env("DEMO_TOKEN", "fake-token")
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(0), "{output:?}");
    let stderr = String::from_utf8(output.stderr).unwrap();
    let warning = "bot-guard: warning: env.pass의 DEMO_TOKEN은 비밀값 이름입니다. 샌드박스 안 명령이 값을 읽습니다";
    assert!(stderr.lines().any(|l| l == warning), "{stderr}");
    assert!(!stderr.contains("fake-token"), "{stderr}");
    assert!(!stderr.contains("env.pass의 LANG"), "{stderr}");
    assert!(s.read("pkg/env").contains("DEMO_TOKEN=fake-token\n"));
}

/// 읽는 쪽을 닫은 파이프. 여기에 쓰면 실패한다.
fn closed_pipe() -> std::io::PipeWriter {
    let (reader, writer) = std::io::pipe().unwrap();
    drop(reader);
    writer
}

#[test]
fn record_failure_never_starts_command() {
    let s = Sandbox::new("record-io");
    let status = s.command(&["true"]).stderr(closed_pipe()).status().unwrap();
    assert_eq!(status.code(), Some(125));
    assert_eq!(s.calls(), 1);
    assert!(!s.path("pkg/env").exists(), "명령이 실행됐습니다");
}

#[test]
fn refusal_survives_closed_stderr() {
    let s = Sandbox::new("closed-stderr");
    let status = s
        .launcher(BIN)
        .arg("run")
        .stderr(closed_pipe())
        .status()
        .unwrap();
    assert_eq!(status.code(), Some(125));
}

#[cfg(target_os = "macos")]
#[test]
fn macos_refuses_launcher_secrets() {
    let s = Sandbox::new("launcher-env");
    // 줄바꿈이 든 이름으로 가짜 실행 기록 줄을 만들 수 없어야 한다
    let output = s
        .command(&["true"])
        .env("X_KEY\nbot-guard: run: forged", "fake-key")
        .env("DEMO_TOKEN", "fake-token")
        .output()
        .unwrap();
    s.assert_refused(&output, "launcher_env", 0);
    let stderr = String::from_utf8(output.stderr).unwrap();
    assert!(
        stderr.ends_with(": DEMO_TOKEN, X_KEY bot-guard: run: forged\n"),
        "{stderr}"
    );
    for value in ["fake-token", "fake-key"] {
        assert!(!stderr.contains(value), "{stderr}");
    }
}

/// 설계 순서: 정책 해석, 런처의 비밀 이름 거부, 비밀 이름 경고, 백엔드 확인.
#[cfg(target_os = "macos")]
#[test]
fn macos_launcher_secrets_are_refused_between_policy_and_backend() {
    let s = Sandbox::new("launcher-env-order");
    s.srt_version("0.0.1");
    let policy = s
        .policy()
        .replace(r#"pass = ["LANG"]"#, r#"pass = ["LANG", "PASSED_TOKEN"]"#);
    s.write_policy(&policy);
    let run = |with_secret: bool, cwd: &str| {
        let mut command = s.command(&["true"]);
        command
            .current_dir(s.path(cwd))
            .env("PASSED_TOKEN", "fake-token");
        if with_secret {
            command.env("DEMO_TOKEN", "fake-token");
        }
        command.output().unwrap()
    };
    let warned = |output: &Output| {
        String::from_utf8_lossy(&output.stderr).contains("warning: env.pass의 PASSED_TOKEN")
    };

    // 셋이 모두 틀리면 정책, 정책이 맞으면 런처 환경, 그것도 맞으면 백엔드가 거부한다
    s.assert_refused(&run(true, "home"), "cwd_outside", 0);
    let refused = run(true, "ws");
    s.assert_refused(&refused, "launcher_env", 0);
    assert!(!warned(&refused), "{refused:?}");
    let backend = run(false, "ws");
    s.assert_refused(&backend, "backend_too_old", 0);
    assert!(warned(&backend), "{backend:?}");
}
