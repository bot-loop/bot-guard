//! CI 설정의 고정과 검사 순서가 되돌아가지 않았는지 본다.

use std::{collections::BTreeSet, fs, path::Path};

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

#[test]
fn verification_order_includes_cargo_deny() {
    let agents = read("AGENTS.md");
    let order = agents
        .lines()
        .find(|line| line.starts_with("- 검증 순서:"))
        .unwrap();
    assert!(order.contains("`cargo deny --locked check`"), "{order}");
}
