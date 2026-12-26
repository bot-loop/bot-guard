//! CI 설정의 고정과 검사 순서가 되돌아가지 않았는지 본다.

use std::{collections::BTreeSet, fs, os::unix::fs::PermissionsExt, path::Path, process::Command};

fn read(path: &str) -> String {
    fs::read_to_string(Path::new(env!("CARGO_MANIFEST_DIR")).join(path)).unwrap()
}

fn workflows() -> Vec<(String, String)> {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join(".github/workflows");
    fs::read_dir(dir)
        .unwrap()
        .map(|entry| {
            let name = entry.unwrap().file_name().into_string().unwrap();
            let text = read(&format!(".github/workflows/{name}"));
            (name, text)
        })
        .collect()
}

#[test]
fn actions_are_pinned_to_commit_sha() {
    for (name, text) in workflows() {
        for line in text.lines().filter(|line| line.contains("uses:")) {
            let pinned = line.split_once('@').is_some_and(|(_, rest)| {
                let commit = rest.split_whitespace().next().unwrap_or_default();
                commit.len() == 40 && commit.bytes().all(|b| b.is_ascii_hexdigit())
            });
            assert!(pinned, "{name}: {line}");
        }
    }
}

#[test]
fn rust_toolchain_is_one_exact_version() {
    let mut versions = BTreeSet::new();
    for (name, text) in workflows() {
        let values: Vec<&str> = text
            .lines()
            .filter_map(|line| line.trim().strip_prefix("toolchain:"))
            .map(str::trim)
            .collect();
        let steps = text.matches("uses: dtolnay/rust-toolchain@").count();
        assert_eq!(values.len(), steps, "{name}: toolchain 값이 없는 단계");
        for value in values {
            let parts: Vec<&str> = value.split('.').collect();
            assert!(
                parts.len() == 3 && parts.iter().all(|p| p.parse::<u32>().is_ok()),
                "{name}: {value}"
            );
            versions.insert(value.to_owned());
        }
    }
    assert_eq!(versions.len(), 1, "워크플로의 버전이 다름: {versions:?}");
}

#[test]
fn cargo_deny_runs_on_schedule() {
    let scheduled = workflows().into_iter().any(|(_, text)| {
        text.contains("\n  schedule:\n")
            && text.contains("- cron:")
            && text.contains("run: cargo deny --locked check\n")
            // 조건이 붙으면 예약 실행에서 건너뛸 수 있다
            && !text.lines().any(|line| {
                line.trim_start_matches([' ', '-']).starts_with("if:")
            })
    });
    assert!(scheduled);
}

/// `/tmp`를 읽기로 연 정책의 거부는 빌드 디렉터리가 `/tmp` 아래일 때만 홈과 겹칠 수 있다.
#[test]
fn ci_tests_under_tmp_build_dir() {
    let ci = read(".github/workflows/ci.yml");
    let mut lines = ci.lines().skip_while(|line| {
        *line
            != "      - run: CARGO_TARGET_DIR=/tmp/bot-guard-target cargo test --all-targets --locked"
    });
    assert!(lines.next().is_some(), "/tmp 아래 빌드로 도는 단계가 없음");
    // 다음 줄이 새 단계여야 `if`나 `continue-on-error`가 붙지 않은 것이다
    let next = lines.next().unwrap_or("      - ");
    assert!(next.starts_with("      - "), "{next}");
}

/// `check` job에서 실패를 가리는 줄. job과 모든 단계의 `continue-on-error`, job의 `if`를 찾는다.
/// 값은 보지 않는다. 식이 들어가면 참인지 여기서 알 수 없다.
fn masking_lines(ci: &str) -> Vec<&str> {
    let indent = |line: &str| line.len() - line.trim_start().len();
    let mut lines = ci
        .lines()
        .filter(|line| !line.trim().is_empty() && !line.trim_start().starts_with('#'))
        .skip_while(|line| *line != "jobs:")
        .skip_while(|line| *line != "  check:");
    assert!(lines.next().is_some(), "check job이 없음");
    let job: Vec<&str> = lines.take_while(|line| indent(line) > 2).collect();
    let key_indent = job.first().map_or(0, |line| indent(line));
    assert!(key_indent > 2, "check job이 비었음");
    job.into_iter()
        .filter(|line| {
            let key = line.split(':').next().unwrap_or_default().trim();
            let job_if = indent(line) == key_indent && key.trim_matches(['"', '\'']) == "if";
            job_if || line.contains("continue-on-error")
        })
        .collect()
}

/// `ci.yml`의 `check` job만 본다. 다른 워크플로와 job은 조건을 걸 수 있고,
/// `check` 안에서도 한 OS에서만 도는 단계가 있어 단계의 `if`는 막지 않는다.
#[test]
fn ci_check_job_does_not_mask_failure() {
    let ci = read(".github/workflows/ci.yml");
    assert_eq!(masking_lines(&ci), Vec::<&str>::new());
}

#[test]
fn masking_lines_table() {
    let ci = |job: &str, step: &str| {
        format!(
            "on:\n  push:\njobs:\n  before:\n    if: false\n    continue-on-error: true\n\
             \x20 check:\n    runs-on: x\n{job}\n    # continue-on-error: true\n    steps:\n      - uses: a@b\n\
             {step}\n      - if: runner.os == 'Linux'\n        run: c\n      - run: e\n        if: runner.os == 'Linux'\n\
             \x20 after:\n    if: false\n    continue-on-error: true\n"
        )
    };
    assert_eq!(masking_lines(&ci("", "")), Vec::<&str>::new());
    for line in [
        "    continue-on-error: true",
        "    \"continue-on-error\": ${{ matrix.os == 'macos-latest' }}",
        "    if: false",
        "    'if' : false",
    ] {
        assert_eq!(masking_lines(&ci(line, "")), [line]);
    }
    for line in [
        "        continue-on-error: true",
        "      - continue-on-error: true",
        "      - { run: d, continue-on-error: true }",
    ] {
        assert_eq!(masking_lines(&ci("", line)), [line]);
    }
}

#[test]
fn verification_order_includes_cargo_deny() {
    let agents = read("AGENTS.md");
    let order = agents
        .lines()
        .find(|line| line.starts_with("- 검증 순서:"))
        .unwrap();
    assert!(order.contains("`cargo deny --locked check`"), "{order}");
}

/// 마지막 줄을 건너뛰면 고정한 커밋 하나가 생성과 `--check`에서 함께 빠진다.
#[test]
fn pins_script_reads_last_line_without_newline() {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("pins-{}", std::process::id()));
    for sub in ["bin", "scripts", "defs", "actions"] {
        fs::create_dir_all(dir.join(sub)).unwrap();
    }
    fs::write(dir.join("actions/a.yaml"), "id: a\n").unwrap();
    // 네트워크 없이 돌도록 git은 확인한 커밋만 적고, 둘째 커밋은 main에 없다고 답한다
    let git = format!(
        "#!/bin/sh\ncase \"$*\" in\n\
         clone*) ;;\n\
         *merge-base*) echo \"$5\" >> '{root}/seen'; [ \"$5\" != {second} ] ;;\n\
         *archive*) tar -cf \"$5\" -C '{root}' actions ;;\n\
         *) exit 9 ;;\nesac\n",
        root = dir.display(),
        second = "b".repeat(40),
    );
    for (name, body) in [
        ("git", git.as_str()),
        ("yq", "#!/bin/sh\n"),
        ("jq", "#!/bin/sh\n"),
    ] {
        let path = dir.join("bin").join(name);
        fs::write(&path, body).unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o755)).unwrap();
    }
    fs::write(dir.join("scripts/pins.sh"), read("scripts/pins.sh")).unwrap();
    let (first, second) = ("a".repeat(40), "b".repeat(40));
    let commits = format!("{first}\n{second}");
    fs::write(dir.join("defs/ontology-commits.txt"), &commits).unwrap();

    let path = format!(
        "{}:{}",
        dir.join("bin").display(),
        std::env::var("PATH").unwrap()
    );
    let output = Command::new("sh")
        .arg(dir.join("scripts/pins.sh"))
        .arg("--check")
        .env("PATH", path)
        .output()
        .unwrap();
    let seen = fs::read_to_string(dir.join("seen")).unwrap_or_default();
    fs::remove_dir_all(&dir).unwrap();
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert_eq!(seen, format!("{commits}\n"), "{stderr}");
    assert_eq!(output.status.code(), Some(1), "{stderr}");
    assert_eq!(stderr, format!("ontology main에 없는 커밋: {second}\n"));
}
