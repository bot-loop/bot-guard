//! 허용한 저장소와 경로 안의 파일 변경을 새 브랜치에 올리고 PR을 연다.
//! 기존 브랜치를 고치거나 PR을 합치는 호출은 두지 않는다.

use serde::de::IgnoredAny;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use super::github::{GitHub, Object, Post, Sha, User, declared_sha256, is_path, sha256_hex, text};
use super::{ExecuteError, Handler, Observation};
use crate::approval::Approval;
use crate::config::OpenPrEntry;
use crate::exec::attachments::Attachments;
use crate::exec::http::{Failure, Method, encode};

const MAX_FILES: usize = 20;
const RAW: &str = "application/vnd.github.raw+json";
const FILE_MODE: &str = "100644";

pub(super) struct OpenPr {
    pub(super) github: GitHub,
    pub(super) allowed: Vec<OpenPrEntry>,
}

/// `changes` 첨부. 필드 순서가 정규 바이트의 키 순서다.
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Changes {
    files: Vec<File>,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct File {
    path: String,
    content: String,
}

impl Changes {
    fn to_bytes(&self) -> Vec<u8> {
        serde_json::to_vec(self).expect("문자열만 있는 구조체의 직렬화")
    }

    /// 되읽기가 같은 바이트를 다시 만들 수 있게 정규 바이트만 받는다.
    fn parse(bytes: &[u8]) -> Option<Changes> {
        let changes: Changes = serde_json::from_slice(bytes).ok()?;
        let files = &changes.files;
        let ok = (1..=MAX_FILES).contains(&files.len())
            && files.windows(2).all(|w| w[0].path < w[1].path)
            && files.iter().all(|f| !f.content.contains('\0'))
            && changes.to_bytes() == bytes;
        ok.then_some(changes)
    }
}

#[derive(Deserialize)]
struct Ref {
    object: Object,
}

#[derive(Deserialize)]
struct Tree {
    truncated: bool,
    tree: Vec<TreeEntry>,
}

#[derive(Deserialize)]
struct TreeEntry {
    path: String,
    mode: String,
    #[serde(rename = "type")]
    kind: String,
}

#[derive(Deserialize)]
struct GitCommit {
    tree: Object,
}

#[derive(Deserialize)]
struct Pull {
    number: u64,
    title: String,
    body: Option<String>,
    user: Option<User>,
    base: PullBase,
}

#[derive(Deserialize)]
struct PullBase {
    #[serde(rename = "ref")]
    name: String,
}

#[derive(Deserialize)]
struct PullCommit {
    sha: Sha,
    commit: CommitMessage,
    parents: Vec<Object>,
}

#[derive(Deserialize)]
struct CommitMessage {
    message: String,
}

#[derive(Deserialize)]
struct CommitFiles {
    files: Vec<CommitFile>,
}

#[derive(Deserialize)]
struct CommitFile {
    filename: String,
    /// 이름을 바꾼 파일의 앞 경로. 그 경로의 파일은 지워졌다.
    previous_filename: Option<String>,
}

fn read(approval: &Approval) -> Result<Post<'_>, &'static str> {
    Post::read(approval, "repo")
}

fn changes(approval: &Approval, attachments: &Attachments) -> Result<Changes, &'static str> {
    let bytes = attachments
        .get(text(approval, "changes"))
        .ok_or("attachment_missing")?;
    Changes::parse(bytes).ok_or("changes_format")
}

/// 재시작 뒤에도 같은 이름이 나오게 `proposal_id`에서만 만든다.
fn branch(post: &Post) -> String {
    format!(
        "bot-guard/{}",
        &sha256_hex(post.proposal_id.as_bytes())[..32]
    )
}

/// 커밋 메시지에서 파일 목록 앞까지.
fn message_head(post: &Post) -> String {
    format!("{}\n\nBot-Guard-Proposal: {}", post.title, post.proposal_id)
}

const FILE_LINE: &str = "\nBot-Guard-File: ";

/// 이 제안의 커밋 메시지에 적힌 경로. 경로는 조회 주소에 들어가므로 규칙을 다시 본다.
fn paths_in<'a>(post: &Post, message: &'a str) -> Option<Vec<&'a str>> {
    let mut parts = message
        .strip_prefix(&message_head(post))?
        .trim_end()
        .split(FILE_LINE);
    let paths: Vec<&str> = match parts.next() {
        Some("") => parts.collect(),
        _ => return None,
    };
    ((1..=MAX_FILES).contains(&paths.len()) && paths.iter().all(|p| is_path(p))).then_some(paths)
}

/// `paths`의 항목이 `/`로 끝나면 그 아래 전부, 아니면 파일 하나.
fn listed(paths: &[String], path: &str) -> bool {
    paths.iter().any(|entry| match entry.ends_with('/') {
        true => path.starts_with(entry.as_str()),
        false => path == entry,
    })
}

/// 이미 있는 경로는 일반 파일이고, 그 위의 경로는 모두 폴더다.
fn mode_ok(tree: &[TreeEntry], path: &str) -> bool {
    tree.iter().all(|entry| {
        if entry.path == path {
            entry.mode == FILE_MODE && entry.kind == "blob"
        } else if path
            .strip_prefix(entry.path.as_str())
            .is_some_and(|rest| rest.starts_with('/'))
        {
            entry.kind == "tree"
        } else {
            true
        }
    })
}

impl OpenPr {
    fn check_all(&self, approval: &Approval, attachments: &Attachments) -> Result<(), String> {
        let (repo, base) = (text(approval, "repo"), text(approval, "base"));
        let entry = self
            .allowed
            .iter()
            .find(|e| e.repo == repo && e.base == base)
            .ok_or("repo_not_listed")?;
        read(approval)?.body(approval, attachments)?;
        let changes = changes(approval, attachments)?;
        if changes
            .files
            .iter()
            .any(|f| !is_path(&f.path) || !listed(&entry.paths, &f.path))
        {
            return Err("path_not_allowed".into());
        }

        let api = &self.github.api;
        let bound = &approval.bound_sha;
        let head: Ref = api.get(&format!("/repos/{repo}/git/ref/heads/{base}"))?;
        if head.object.sha.as_str() != bound {
            return Err("base_moved".into());
        }
        let tree: Tree = api.get(&format!("/repos/{repo}/git/trees/{bound}?recursive=1"))?;
        if tree.truncated {
            return Err("tree_too_large".into());
        }
        if changes.files.iter().any(|f| !mode_ok(&tree.tree, &f.path)) {
            return Err("path_mode".into());
        }
        Ok(())
    }

    /// 브랜치가 가리키지 않는 커밋을 만든다. 여기까지는 저장소에 보이는 변경이 없다.
    fn commit(&self, approval: &Approval, post: &Post, changes: &Changes) -> Result<Sha, Failure> {
        let api = &self.github.api;
        let git = format!("/repos/{}/git", post.repo);
        let bound = &approval.bound_sha;
        let parent: GitCommit = api.get(&format!("{git}/commits/{bound}"))?;
        let entries: Vec<Value> = changes
            .files
            .iter()
            .map(|f| json!({ "path": f.path, "mode": FILE_MODE, "type": "blob", "content": f.content }))
            .collect();
        let tree: Object = api.send(
            Method::POST,
            &format!("{git}/trees"),
            &json!({ "base_tree": parent.tree.sha.as_str(), "tree": entries }),
            201,
        )?;
        let mut message = message_head(post);
        for file in &changes.files {
            message.push_str(FILE_LINE);
            message.push_str(&file.path);
        }
        let commit: Object = api.send(
            Method::POST,
            &format!("{git}/commits"),
            &json!({ "message": message, "tree": tree.sha.as_str(), "parents": [bound] }),
            201,
        )?;
        Ok(commit.sha)
    }

    fn observe(&self, approval: &Approval) -> Result<Observation, String> {
        let GitHub { api, login } = &self.github;
        let post = read(approval)?;
        let repos = format!("/repos/{}", post.repo);
        let owner = post.repo.split('/').next().unwrap_or_default();
        let head = encode(&format!("{owner}:{}", branch(&post)));
        let pulls: Vec<Pull> =
            api.get(&format!("{repos}/pulls?head={head}&state=all&per_page=50"))?;
        let Some(pull) = pulls.first() else {
            return Ok(Observation::Absent);
        };
        let differs = |detail| Ok(post.mismatch(pull.number, detail));
        if pulls.len() > 1 {
            return differs("duplicate");
        }
        if pull.user.as_ref().is_none_or(|u| u.login != *login) {
            return differs("author");
        }
        if pull.base.name != text(approval, "base") {
            return differs("base");
        }
        if pull.title != post.title {
            return differs("title");
        }
        if !post.body_matches(approval, pull.body.as_deref().unwrap_or_default()) {
            return differs("body");
        }

        // 뒤에 사람이 더한 커밋은 판정에 쓰지 않는다
        let commits: Vec<PullCommit> = api.get(&format!(
            "{repos}/pulls/{}/commits?per_page=100",
            pull.number
        ))?;
        let Some(first) = commits.first() else {
            return differs("commit");
        };
        let bound = matches!(first.parents.as_slice(), [p] if p.sha.as_str() == approval.bound_sha);
        let Some(paths) = paths_in(&post, &first.commit.message).filter(|_| bound) else {
            return differs("commit");
        };
        let sha = first.sha.as_str();
        let changed: CommitFiles = api.get(&format!("{repos}/commits/{sha}"))?;
        if changed
            .files
            .iter()
            .flat_map(|f| [Some(&f.filename), f.previous_filename.as_ref()])
            .flatten()
            .any(|path| !paths.contains(&path.as_str()))
        {
            return differs("extra_files");
        }
        let mut files = Vec::with_capacity(paths.len());
        for path in paths {
            let bytes = api.get_bytes(&format!("{repos}/contents/{path}?ref={sha}"), RAW)?;
            let Ok(content) = String::from_utf8(bytes) else {
                return differs("changes");
            };
            files.push(File {
                path: path.to_owned(),
                content,
            });
        }
        let actual = sha256_hex(&Changes { files }.to_bytes());
        if declared_sha256(approval, "changes") != Some(actual.as_str()) {
            return differs("changes");
        }
        Ok(post.applied(pull.number))
    }
}

impl Handler for OpenPr {
    fn check(&self, approval: &Approval, attachments: &Attachments) -> Result<(), String> {
        self.check_all(approval, attachments)
    }

    fn execute(&self, approval: &Approval, attachments: &Attachments) -> Result<(), ExecuteError> {
        let refuse = |code: &str| ExecuteError::NotApplied(code.into());
        let post = read(approval).map_err(refuse)?;
        let body = post.body(approval, attachments).map_err(refuse)?;
        let changes = changes(approval, attachments).map_err(refuse)?;
        let commit = self
            .commit(approval, &post, &changes)
            .map_err(|failure| ExecuteError::NotApplied(failure.into()))?;

        let api = &self.github.api;
        let repos = format!("/repos/{}", post.repo);
        let branch = branch(&post);
        let IgnoredAny = api.send(
            Method::POST,
            &format!("{repos}/git/refs"),
            &json!({ "ref": format!("refs/heads/{branch}"), "sha": commit.as_str() }),
            201,
        )?;
        // 브랜치가 이미 있으므로 4xx도 적용되지 않은 것으로 볼 수 없다
        let IgnoredAny = api
            .send(
                Method::POST,
                &format!("{repos}/pulls"),
                &json!({
                    "title": post.title, "head": branch, "base": text(approval, "base"),
                    "body": body, "maintainer_can_modify": false,
                }),
                201,
            )
            .map_err(|failure| ExecuteError::Unclear(failure.into()))?;
        Ok(())
    }

    fn readback(&self, approval: &Approval) -> Observation {
        self.observe(approval)
            .unwrap_or_else(Observation::Undetermined)
    }

    fn settle_secs(&self) -> i64 {
        300
    }
}

#[cfg(test)]
mod tests {
    use wiremock::ResponseTemplate;

    use super::super::testing::{LOGIN, Mock, REPO, approval};
    use super::*;
    use crate::approval::ParamValue;

    const BODY: &str = "런북에 되돌리는 절차를 더합니다.";
    const BOUND: &str = "1111111111111111111111111111111111111111";
    const BASE_TREE: &str = "2222222222222222222222222222222222222222";
    const NEW_TREE: &str = "3333333333333333333333333333333333333333";
    const COMMIT: &str = "4444444444444444444444444444444444444444";
    /// `prop-0001`의 SHA-256 앞 32자.
    const BRANCH: &str = "bot-guard/eb70a03f7dd2ed292e8f1eb097abab86";
    const MESSAGE: &str = "런북 보강\n\nBot-Guard-Proposal: prop-0001\nBot-Guard-File: README.md\nBot-Guard-File: docs/new.md";

    const HEAD: &str = "GET /repos/example-org/example-repo/git/ref/heads/main";
    const TREE: &str = "GET /repos/example-org/example-repo/git/trees/1111111111111111111111111111111111111111?recursive=1";
    const PARENT: &str =
        "GET /repos/example-org/example-repo/git/commits/1111111111111111111111111111111111111111";
    const POST_TREE: &str = "POST /repos/example-org/example-repo/git/trees";
    const POST_COMMIT: &str = "POST /repos/example-org/example-repo/git/commits";
    const POST_REF: &str = "POST /repos/example-org/example-repo/git/refs";
    const POST_PULL: &str = "POST /repos/example-org/example-repo/pulls";
    const PULLS: &str = "GET /repos/example-org/example-repo/pulls?head=example-org%3Abot-guard%2Feb70a03f7dd2ed292e8f1eb097abab86&state=all&per_page=50";
    const COMMITS: &str = "GET /repos/example-org/example-repo/pulls/7/commits?per_page=100";
    const FILES: &str =
        "GET /repos/example-org/example-repo/commits/4444444444444444444444444444444444444444";
    const README: &str = "GET /repos/example-org/example-repo/contents/README.md?ref=4444444444444444444444444444444444444444";
    const NEW: &str = "GET /repos/example-org/example-repo/contents/docs/new.md?ref=4444444444444444444444444444444444444444";

    fn changes_of(files: &[(&str, &str)]) -> Vec<u8> {
        // `json!`은 키를 이름순으로 쓰므로 객체는 글자로 만든다
        let files: Vec<String> = files
            .iter()
            .map(|(path, content)| {
                format!(r#"{{"path":{},"content":{}}}"#, json!(path), json!(content))
            })
            .collect();
        format!(r#"{{"files":[{}]}}"#, files.join(",")).into_bytes()
    }

    fn default_changes() -> Vec<u8> {
        changes_of(&[
            ("README.md", "# 예시\n\t\"따옴표\"\n"),
            ("docs/new.md", "새 문서\n"),
        ])
    }

    fn with_changes(changes: &[u8]) -> (Approval, Attachments) {
        let params = json!({
            "repo": REPO, "base": "main", "title": "런북 보강",
            "body": "body.md", "changes": "changes.json",
        });
        let files = [("body.md", BODY.as_bytes()), ("changes.json", changes)];
        let mut approval = approval("open_pr", params, &files);
        approval.bound_sha = BOUND.into();
        (approval, Attachments::for_test(&files))
    }

    fn sent_body() -> String {
        format!("{BODY}\n\n<!-- bot-guard proposal_id=prop-0001 -->")
    }

    fn pull() -> Value {
        json!({
            "number": 7, "title": "런북 보강", "body": sent_body(),
            "user": { "login": LOGIN }, "base": { "ref": "main" }, "state": "open",
        })
    }

    fn first_commit() -> Value {
        json!({ "sha": COMMIT, "commit": { "message": MESSAGE }, "parents": [{ "sha": BOUND }] })
    }

    /// 성공하는 응답을 모두 넣은 서버.
    fn setup(name: &str) -> (Mock, Box<dyn Handler>) {
        let mock = Mock::new(name);
        mock.on(
            HEAD,
            200,
            &json!({ "ref": "refs/heads/main", "object": { "type": "commit", "sha": BOUND } }),
        );
        let tree = json!([
            { "path": "README.md", "mode": "100644", "type": "blob" },
            { "path": "docs", "mode": "040000", "type": "tree" },
            { "path": "docs/old.md", "mode": "100644", "type": "blob" },
        ]);
        mock.on(TREE, 200, &json!({ "truncated": false, "tree": tree }));
        mock.on(
            PARENT,
            200,
            &json!({ "sha": BOUND, "tree": { "sha": BASE_TREE } }),
        );
        mock.on(POST_TREE, 201, &json!({ "sha": NEW_TREE }));
        mock.on(POST_COMMIT, 201, &json!({ "sha": COMMIT }));
        mock.on(POST_REF, 201, &json!({ "ref": "x" }));
        mock.on(POST_PULL, 201, &pull());
        mock.on(PULLS, 200, &json!([pull()]));
        // 사람이 뒤에 더한 커밋은 판정에 쓰이지 않는다
        let later = json!({ "sha": NEW_TREE, "commit": { "message": "x" }, "parents": [{ "sha": COMMIT }] });
        mock.on(COMMITS, 200, &json!([first_commit(), later]));
        let files = json!([{ "filename": "README.md" }, { "filename": "docs/new.md" }]);
        mock.on(FILES, 200, &json!({ "sha": COMMIT, "files": files }));
        raw(&mock, README, "# 예시\n\t\"따옴표\"\n".as_bytes());
        raw(&mock, NEW, "새 문서\n".as_bytes());
        let handler = mock.handler("open_pr");
        (mock, handler)
    }

    fn raw(mock: &Mock, request: &str, content: &[u8]) {
        mock.respond(request, ResponseTemplate::new(200).set_body_bytes(content));
    }

    fn applied() -> Observation {
        Observation::Applied {
            external_ref: "example-org/example-repo#7".into(),
        }
    }

    #[test]
    fn opens_and_reads_back() {
        let (mock, handler) = setup("pr-ok");
        let (approval, files) = with_changes(&default_changes());
        handler.check(&approval, &files).unwrap();
        handler.execute(&approval, &files).unwrap();
        assert_eq!(handler.readback(&approval), applied());

        let entries = json!([
            { "path": "README.md", "mode": "100644", "type": "blob", "content": "# 예시\n\t\"따옴표\"\n" },
            { "path": "docs/new.md", "mode": "100644", "type": "blob", "content": "새 문서\n" },
        ]);
        assert_eq!(
            mock.sent(POST_TREE),
            json!({ "base_tree": BASE_TREE, "tree": entries })
        );
        assert_eq!(
            mock.sent(POST_COMMIT),
            json!({ "message": MESSAGE, "tree": NEW_TREE, "parents": [BOUND] })
        );
        assert_eq!(
            mock.sent(POST_REF),
            json!({ "ref": format!("refs/heads/{BRANCH}"), "sha": COMMIT })
        );
        assert_eq!(
            mock.sent(POST_PULL),
            json!({
                "title": "런북 보강", "head": BRANCH, "base": "main", "body": sent_body(),
                "maintainer_can_modify": false,
            })
        );
        let accept = |request: &str| {
            let requests = mock.raw_requests();
            let i = mock.log().iter().position(|l| l == request).unwrap();
            requests[i].headers["accept"].to_str().unwrap().to_owned()
        };
        assert_eq!(accept(README), "application/vnd.github.raw+json");
        assert_eq!(accept(PULLS), "application/vnd.github+json");
    }

    /// 받은 요청 전체를 순서대로 비교한다. 다른 호출이 하나라도 더해지면 실패한다.
    #[test]
    fn request_log_is_exact() {
        let (mock, handler) = setup("pr-log");
        let (approval, files) = with_changes(&default_changes());
        handler.check(&approval, &files).unwrap();
        handler.execute(&approval, &files).unwrap();
        handler.readback(&approval);
        let want = [
            HEAD,
            TREE,
            PARENT,
            POST_TREE,
            POST_COMMIT,
            POST_REF,
            POST_PULL,
            PULLS,
            COMMITS,
            FILES,
            README,
            NEW,
        ];
        assert_eq!(mock.log(), want);
    }

    #[test]
    fn unlisted_repo_is_refused() {
        let (mock, handler) = setup("pr-repo");
        for (param, value) in [
            ("repo", "example-org/other"),
            ("repo", "Example-Org/example-repo"),
            ("repo", ""),
            ("base", "release"),
            ("base", ""),
        ] {
            let (mut approval, files) = with_changes(&default_changes());
            approval
                .params
                .insert(param.into(), ParamValue::Text(value.into()));
            let code = handler.check(&approval, &files).unwrap_err();
            assert_eq!(code, "repo_not_listed", "{param}={value}");
        }
        assert!(mock.log().is_empty());
    }

    #[test]
    fn path_table() {
        let (mock, handler) = setup("pr-path");
        let check = |path: &str| {
            let (approval, files) = with_changes(&changes_of(&[(path, "x")]));
            handler.check(&approval, &files)
        };
        for path in [
            "README.md",
            "docs/a.md",
            "docs/b/c/d.md",
            "docs/CODEOWNERS.md",
        ] {
            assert_eq!(check(path), Ok(()), "{path}");
        }
        let calls = mock.log().len();
        for path in [
            "",
            ".github/workflows/a.yml",
            "docs/.github/a.yml",
            "docs/.gitattributes",
            "../a",
            "docs/../a",
            "docs/./a",
            "/docs/a",
            "docs/",
            "docs",
            "docs//a",
            "docs/CODEOWNERS",
            "docs/codeowners",
            "docsx/a",
            "README.md.txt",
            "README.md/a",
            "src/main.rs",
            "docs/a b",
            "docs/a?ref=x",
            "docs/%2e%2e/a",
            "docs/한글.md",
            &format!("docs/{}", "a".repeat(251)),
        ] {
            assert_eq!(check(path), Err("path_not_allowed".into()), "{path}");
        }
        assert_eq!(mock.log().len(), calls);
        // 허용한 파일 사이에 하나만 섞여도 거부한다
        let mixed = changes_of(&[("README.md", "x"), ("docs/a", "x"), ("src/a", "x")]);
        let (approval, files) = with_changes(&mixed);
        let code = handler.check(&approval, &files).unwrap_err();
        assert_eq!(code, "path_not_allowed");
    }

    #[test]
    fn changes_format_table() {
        let (_mock, handler) = setup("pr-changes");
        let check = |bytes: &[u8]| {
            let (approval, files) = with_changes(bytes);
            handler.check(&approval, &files)
        };
        let many = |n: usize| {
            let paths: Vec<String> = (0..n).map(|i| format!("docs/{i:02}")).collect();
            let files: Vec<(&str, &str)> = paths.iter().map(|p| (p.as_str(), "x")).collect();
            changes_of(&files)
        };
        assert_eq!(check(&many(20)), Ok(()));
        for bad in [
            many(21),
            many(0),
            // 순서, 중복, NUL
            changes_of(&[("docs/b", "x"), ("docs/a", "x")]),
            changes_of(&[("docs/a", "x"), ("docs/a", "y")]),
            changes_of(&[("docs/a", "x\0")]),
            // 정규 바이트가 아님
            br#"{"files": [{"path":"docs/a","content":"x"}]}"#.to_vec(),
            br#"{"files":[{"content":"x","path":"docs/a"}]}"#.to_vec(),
            br#"{"files":[{"path":"docs/\u0061","content":"x"}]}"#.to_vec(),
            br#"{"files":[["docs/a","x"]]}"#.to_vec(),
            // 모르는 필드, 중복 키, 뒤에 붙은 바이트
            br#"{"files":[{"path":"docs/a","content":"x","mode":"120000"}]}"#.to_vec(),
            br#"{"files":[{"path":"docs/a","path":"docs/b","content":"x"}]}"#.to_vec(),
            br#"{"files":[{"path":"docs/a","content":"x"}]}{}"#.to_vec(),
            b"{\"files\":[{\"path\":\"docs/a\",\"content\":\"\xff\"}]}".to_vec(),
        ] {
            let label = String::from_utf8_lossy(&bad).into_owned();
            assert_eq!(check(&bad), Err("changes_format".into()), "{label}");
        }
        let (mut approval, files) = with_changes(&default_changes());
        let missing = ParamValue::Text("other.json".into());
        approval.params.insert("changes".into(), missing);
        let code = handler.check(&approval, &files).unwrap_err();
        assert_eq!(code, "attachment_missing");
    }

    /// 글 규칙은 `create_issue`와 같은 함수를 쓴다. 여기서는 부르는지만 본다.
    #[test]
    fn text_rules_are_applied() {
        let (mock, handler) = setup("pr-text");
        let (approval, _) = with_changes(&default_changes());
        let mut untitled = approval.clone();
        let blank = ParamValue::Text(" ".into());
        untitled.params.insert("title".into(), blank);
        let mut spaced = approval.clone();
        spaced.proposal_id = "a b".into();
        let changes = default_changes();
        let files = |body| Attachments::for_test(&[("body.md", body), ("changes.json", &changes)]);
        for (approval, body, want) in [
            (&untitled, BODY.as_bytes(), "title_format"),
            (&spaced, BODY.as_bytes(), "proposal_id_unsupported"),
            (&approval, b"\xff", "body_not_text"),
        ] {
            assert_eq!(handler.check(approval, &files(body)).unwrap_err(), want);
        }
        assert!(mock.log().is_empty());
    }

    #[test]
    fn moved_base_is_refused() {
        let (mock, handler) = setup("pr-base");
        let (approval, files) = with_changes(&default_changes());
        mock.on(HEAD, 200, &json!({ "object": { "sha": COMMIT } }));
        let code = handler.check(&approval, &files).unwrap_err();
        assert_eq!(code, "base_moved");
        mock.on(HEAD, 404, &json!({}));
        assert_eq!(handler.check(&approval, &files).unwrap_err(), "http_404");
    }

    #[test]
    fn truncated_tree_is_refused() {
        let (mock, handler) = setup("pr-tree");
        let (approval, files) = with_changes(&default_changes());
        mock.on(TREE, 200, &json!({ "truncated": true, "tree": [] }));
        let code = handler.check(&approval, &files).unwrap_err();
        assert_eq!(code, "tree_too_large");
    }

    #[test]
    fn symlink_parent_is_refused() {
        let (mock, handler) = setup("pr-mode");
        let (approval, files) = with_changes(&changes_of(&[("docs/a/b.md", "x")]));
        for (path, mode, kind, ok) in [
            ("docs", "040000", "tree", true),
            ("docs", "120000", "blob", false),
            ("docs", "160000", "commit", false),
            ("docs/a", "040000", "tree", true),
            ("docs/a", "120000", "blob", false),
            ("docs/a", "100644", "blob", false),
            ("docs/a/b.md", "100644", "blob", true),
            ("docs/a/b.md", "100755", "blob", false),
            ("docs/a/b.md", "120000", "blob", false),
            ("docs/a/b.md", "040000", "tree", false),
            ("docs/a/b.md", "160000", "commit", false),
            // 이름의 앞부분만 같은 다른 경로
            ("docs/a/b", "120000", "blob", true),
            ("doc", "120000", "blob", true),
        ] {
            let entry = json!({ "path": path, "mode": mode, "type": kind });
            mock.on(TREE, 200, &json!({ "truncated": false, "tree": [entry] }));
            let want = if ok { Ok(()) } else { Err("path_mode".into()) };
            assert_eq!(handler.check(&approval, &files), want, "{path} {mode}");
        }
    }

    /// 브랜치를 만들기 전의 실패는 상태 코드와 관계없이 적용되지 않은 것이다.
    #[test]
    fn failure_before_branch_is_not_applied() {
        for (i, request) in [PARENT, POST_TREE, POST_COMMIT].into_iter().enumerate() {
            let (mock, handler) = setup(&format!("pr-before-{i}"));
            let (approval, files) = with_changes(&default_changes());
            for status in [403, 500] {
                mock.on(request, status, &json!({}));
                let want = ExecuteError::NotApplied(format!("http_{status}"));
                assert_eq!(handler.execute(&approval, &files), Err(want), "{request}");
            }
            mock.on(
                request,
                if i == 0 { 200 } else { 201 },
                &json!({ "sha": "x" }),
            );
            let want = ExecuteError::NotApplied("response_malformed".into());
            assert_eq!(handler.execute(&approval, &files), Err(want), "{request}");
            assert!(!mock.log().iter().any(|l| l == POST_REF || l == POST_PULL));
        }
    }

    #[test]
    fn branch_failure_follows_classification() {
        let (mock, handler) = setup("pr-ref");
        let (approval, files) = with_changes(&default_changes());
        // 422는 같은 이름의 브랜치가 이미 있는 경우다. 덮어쓰지 않는다
        for (status, want) in [
            (422, ExecuteError::NotApplied("http_422".into())),
            (500, ExecuteError::Unclear("http_500".into())),
        ] {
            mock.on(POST_REF, status, &json!({}));
            assert_eq!(handler.execute(&approval, &files), Err(want));
        }
        assert!(!mock.log().iter().any(|l| l == POST_PULL));
    }

    #[test]
    fn pull_failure_is_unclear() {
        let (mock, handler) = setup("pr-pull");
        let (approval, files) = with_changes(&default_changes());
        for status in [403, 422, 500] {
            mock.on(POST_PULL, status, &json!({}));
            let want = ExecuteError::Unclear(format!("http_{status}"));
            assert_eq!(handler.execute(&approval, &files), Err(want));
        }
        mock.on(PULLS, 200, &json!([]));
        assert_eq!(handler.readback(&approval), Observation::Absent);
    }

    #[test]
    fn readback_mismatch_table() {
        let (approval, _) = with_changes(&default_changes());
        let edited = |mut value: Value, pointer: &str, to: Value| {
            *value.pointer_mut(pointer).unwrap() = to;
            json!([value])
        };
        let files = |names: Value| json!({ "files": names });
        let second = "Bot-Guard-File: docs/new.md";
        let message = |from: &str, to: &str| {
            assert!(MESSAGE.contains(from));
            edited(
                first_commit(),
                "/commit/message",
                json!(MESSAGE.replace(from, to)),
            )
        };
        let cases = [
            (PULLS, json!([pull(), pull()]), "duplicate"),
            (
                PULLS,
                edited(pull(), "/user/login", json!("mallory")),
                "author",
            ),
            (PULLS, edited(pull(), "/user", Value::Null), "author"),
            (PULLS, edited(pull(), "/base/ref", json!("release")), "base"),
            (PULLS, edited(pull(), "/title", json!("x")), "title"),
            (
                PULLS,
                edited(pull(), "/body", json!(sent_body().replace("런북", "문서"))),
                "body",
            ),
            (PULLS, edited(pull(), "/body", json!(BODY)), "body"),
            (PULLS, edited(pull(), "/body", Value::Null), "body"),
            (COMMITS, json!([]), "commit"),
            (COMMITS, message("prop-0001", "prop-0002"), "commit"),
            (COMMITS, message("prop-0001", "prop-00011"), "commit"),
            (COMMITS, message("docs/new.md", "../new.md"), "commit"),
            (
                COMMITS,
                edited(first_commit(), "/parents/0/sha", json!(NEW_TREE)),
                "commit",
            ),
            (
                COMMITS,
                edited(
                    first_commit(),
                    "/parents",
                    json!([{ "sha": BOUND }, { "sha": NEW_TREE }]),
                ),
                "commit",
            ),
            (
                FILES,
                files(json!([{ "filename": "README.md" }, { "filename": "src/a" }])),
                "extra_files",
            ),
            (
                FILES,
                files(json!([{ "filename": "docs/new.md", "previous_filename": "src/a" }])),
                "extra_files",
            ),
            (COMMITS, message(&format!("\n{second}"), ""), "extra_files"),
        ];
        for (i, (request, body, want)) in cases.into_iter().enumerate() {
            let (mock, handler) = setup(&format!("pr-mismatch-{i}"));
            assert_eq!(handler.readback(&approval), applied());
            mock.on(request, 200, &body);
            let mismatch = Observation::Mismatch {
                external_ref: "example-org/example-repo#7".into(),
                detail: want.into(),
            };
            assert_eq!(handler.readback(&approval), mismatch, "{body}");
        }

        let changed = Observation::Mismatch {
            external_ref: "example-org/example-repo#7".into(),
            detail: "changes".into(),
        };
        let (mock, handler) = setup("pr-mismatch-content");
        for content in ["다른 문서\n".as_bytes(), b"\xff"] {
            raw(&mock, NEW, content);
            assert_eq!(handler.readback(&approval), changed);
        }
        // 빠진 파일이 커밋에도 없으면 내용 해시로 드러난다
        mock.on(COMMITS, 200, &message(&format!("\n{second}"), ""));
        mock.on(FILES, 200, &files(json!([{ "filename": "README.md" }])));
        assert_eq!(handler.readback(&approval), changed);
    }

    #[test]
    fn readback_error_is_undetermined() {
        let (approval, _) = with_changes(&default_changes());
        for (i, request) in [PULLS, COMMITS, FILES, NEW].into_iter().enumerate() {
            let (mock, handler) = setup(&format!("pr-unread-{i}"));
            for status in [403, 404, 500] {
                mock.on(request, status, &json!({}));
                let want = Observation::Undetermined(format!("http_{status}"));
                assert_eq!(handler.readback(&approval), want, "{request}");
            }
        }
        // 응답의 커밋 해시는 다음 주소에 들어가므로 형식이 다르면 읽지 않는다
        let (mock, handler) = setup("pr-unread-sha");
        let mut commit = first_commit();
        commit["sha"] = json!("../../x");
        mock.on(COMMITS, 200, &json!([commit]));
        let want = Observation::Undetermined("response_malformed".into());
        assert_eq!(handler.readback(&approval), want);
    }
}
