//! 설정 저장소의 허용한 파일에서 digest 한 줄만 바꾼 커밋을 승인한 커밋 바로 위에 올린다.
//! 브랜치가 그사이 움직였으면 올리지 않고, 올린 커밋을 다시 읽어 승인 내용과 비교한다.

use std::ops::Range;

use jiff::Timestamp;
use serde::Deserialize;

use super::github::{
    GitHub, ListedCommit, Object, Sha, commit_marker, declared_sha256, proposal_id, text,
};
use super::{ExecuteError, Handler, Observation};
use crate::approval::{Approval, is_lower_hex};
use crate::config::{PromoteConfig, PromoteFile};
use crate::exec::attachments::Attachments;
use crate::exec::http::encode;

const DIGEST_LEN: usize = 64;
const MAX_FILE_BYTES: usize = 262_144;
/// 되읽는 커밋 목록의 한 쪽.
const PAGE: usize = 100;
/// 실행기와 GitHub의 시계 차이.
const CLOCK_MARGIN_SECS: i64 = 300;

pub(super) struct PromoteDeploy {
    pub(super) github: GitHub,
    pub(super) config: PromoteConfig,
}

/// 승인 문서와 설정만으로 정해지는 승격. 재시작 뒤에도 같은 값이 나온다.
struct Promotion<'a> {
    file: &'a PromoteFile,
    digest: &'a str,
    marker: String,
}

/// 고칠 줄에서 digest가 있는 자리. 접두어 뒤에 소문자 16진 64자만 있는 줄이 하나일 때만 있다.
fn digest_range(content: &str, prefix: &str) -> Option<Range<usize>> {
    let mut found = None;
    let mut start = 0;
    for line in content.split_inclusive('\n') {
        let body = line
            .strip_suffix("\r\n")
            .or_else(|| line.strip_suffix('\n'))
            .unwrap_or(line);
        let is_target = body
            .strip_prefix(prefix)
            .is_some_and(|value| value.len() == DIGEST_LEN && is_lower_hex(value));
        if is_target {
            let range = start + prefix.len()..start + body.len();
            if found.replace(range).is_some() {
                return None;
            }
        }
        start += line.len();
    }
    found
}

#[derive(Deserialize)]
struct CommitDetail {
    parents: Vec<Object>,
    files: Vec<ChangedFile>,
}

#[derive(Deserialize)]
struct ChangedFile {
    filename: String,
    /// 이름을 바꾼 파일의 앞 경로.
    previous_filename: Option<String>,
    additions: u64,
    deletions: u64,
}

impl PromoteDeploy {
    fn read<'a>(&'a self, approval: &'a Approval) -> Result<Promotion<'a>, &'static str> {
        let marker = commit_marker(proposal_id(approval)?);
        let digest = text(approval, "image_digest");
        if digest.len() != DIGEST_LEN || !is_lower_hex(digest) {
            return Err("digest_format");
        }
        let to_env = text(approval, "to_env");
        if text(approval, "from_env") == to_env {
            return Err("same_env");
        }
        let service = text(approval, "service");
        let file = self
            .config
            .files
            .iter()
            .find(|f| f.service == service && f.env == to_env)
            .ok_or("service_not_listed")?;
        Ok(Promotion {
            file,
            digest,
            marker,
        })
    }

    /// 배포 노트의 해시. 노트는 커밋에 옮기지 않는다.
    fn notes<'a>(
        approval: &'a Approval,
        attachments: &Attachments,
    ) -> Result<&'a str, &'static str> {
        attachments
            .get(text(approval, "notes"))
            .and_then(|_| declared_sha256(approval, "notes"))
            .ok_or("attachment_missing")
    }

    fn check_head(&self, approval: &Approval) -> Result<(), String> {
        let PromoteConfig { repo, branch, .. } = &self.config;
        if self.github.head(repo, branch)?.as_str() != approval.bound_sha {
            return Err("head_moved".into());
        }
        Ok(())
    }

    /// 승인한 커밋의 파일에서 digest만 바꾼 전체 내용.
    fn promoted(&self, approval: &Approval, promotion: &Promotion) -> Result<String, String> {
        let PromoteFile {
            path, line_prefix, ..
        } = promotion.file;
        let bytes = self
            .github
            .file(&self.config.repo, path, &approval.bound_sha)?;
        if bytes.len() > MAX_FILE_BYTES {
            return Err("config_file".into());
        }
        let mut content = String::from_utf8(bytes).map_err(|_| "config_file")?;
        let range = digest_range(&content, line_prefix).ok_or("config_line")?;
        if content[range.clone()] == *promotion.digest {
            return Err("already_current".into());
        }
        content.replace_range(range, promotion.digest);
        Ok(content)
    }

    fn check_all(&self, approval: &Approval, attachments: &Attachments) -> Result<(), String> {
        let promotion = self.read(approval)?;
        Self::notes(approval, attachments)?;
        self.check_head(approval)?;
        let tree = self.github.tree(&self.config.repo, &approval.bound_sha)?;
        // 목록이 잘려 경로가 없어도 거부한다
        let entry = tree.tree.iter().find(|e| e.path == promotion.file.path);
        if !entry.is_some_and(|e| e.is_plain_file()) {
            return Err("config_file".into());
        }
        self.promoted(approval, &promotion)?;
        Ok(())
    }

    /// 브랜치가 아직 가리키지 않는 승격 커밋.
    fn commit(&self, approval: &Approval, attachments: &Attachments) -> Result<Sha, String> {
        let promotion = self.read(approval)?;
        let notes = Self::notes(approval, attachments)?;
        self.check_head(approval)?;
        let content = self.promoted(approval, &promotion)?;
        let PromoteFile {
            service, env, path, ..
        } = promotion.file;
        let message = format!(
            "{service} {env} 이미지 승격\n\n{}\nRelease-Notes-SHA256: {notes}",
            promotion.marker
        );
        let commit = self.github.commit(
            &self.config.repo,
            &approval.bound_sha,
            [(path.as_str(), content.as_str())],
            &message,
        )?;
        Ok(commit)
    }

    fn observe(&self, approval: &Approval) -> Result<Observation, String> {
        let promotion = self.read(approval)?;
        let PromoteFile {
            path, line_prefix, ..
        } = promotion.file;
        let PromoteConfig { repo, branch, .. } = &self.config;
        let since = Timestamp::from_second(approval.approved_at.saturating_sub(CLOCK_MARGIN_SECS))
            .map_err(|_| "approved_at_range")?;
        let commits: Vec<ListedCommit> = self.github.api.get(&format!(
            "/repos/{repo}/commits?sha={}&path={}&since={}&per_page={PAGE}",
            encode(branch),
            encode(path),
            encode(&since.to_string()),
        ))?;
        let found: Vec<&ListedCommit> = commits
            .iter()
            .filter(|c| c.commit.message.lines().any(|l| l == promotion.marker))
            .collect();
        // 새 커밋이 앞에 온다. 겹쳤을 때도 먼저 들어간 커밋을 가리킨다
        let Some(commit) = found.last() else {
            return if commits.len() >= PAGE {
                Err("too_many_commits".into())
            } else {
                Ok(Observation::Absent)
            };
        };
        let sha = commit.sha.as_str();
        let external_ref = format!("{repo}@{sha}");
        let differs = |detail: &str| {
            Ok(Observation::Mismatch {
                external_ref: external_ref.clone(),
                detail: detail.into(),
            })
        };
        if found.len() > 1 {
            return differs("duplicate");
        }
        let detail: CommitDetail = self
            .github
            .api
            .get(&format!("/repos/{repo}/commits/{sha}"))?;
        if !matches!(detail.parents.as_slice(), [p] if p.sha.as_str() == approval.bound_sha) {
            return differs("parent");
        }
        let one_line = matches!(
            detail.files.as_slice(),
            [ChangedFile { filename, previous_filename: None, additions: 1, deletions: 1 }]
                if filename == path
        );
        if !one_line {
            return differs("diff");
        }
        let content = String::from_utf8(self.github.file(repo, path, sha)?).unwrap_or_default();
        let value = digest_range(&content, line_prefix).map(|range| &content[range]);
        if value != Some(promotion.digest) {
            return differs("value");
        }
        Ok(Observation::Applied { external_ref })
    }
}

impl Handler for PromoteDeploy {
    fn check(&self, approval: &Approval, attachments: &Attachments) -> Result<(), String> {
        self.check_all(approval, attachments)
    }

    fn execute(&self, approval: &Approval, attachments: &Attachments) -> Result<(), ExecuteError> {
        let commit = self
            .commit(approval, attachments)
            .map_err(ExecuteError::NotApplied)?;
        let PromoteConfig { repo, branch, .. } = &self.config;
        self.github.fast_forward(repo, branch, &commit)?;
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
    use serde_json::{Value, json};
    use wiremock::ResponseTemplate;

    use super::super::testing::{LOGIN, Mock, approval};
    use super::*;
    use crate::approval::ParamValue;
    use crate::config::GithubConfig;

    const REPO: &str = "example-org/example-config";
    const PATH: &str = "apps/checkout/prod/kustomization.yaml";
    const PREFIX: &str = "    digest: sha256:";
    const NOTES: &[u8] = "재시도 간격을 줄입니다.".as_bytes();
    const OLD: &str = "0000000000000000000000000000000000000000000000000000000000000000";
    const NEW: &str = "00000000000000000000000000000000000000000000000000000000000000ab";

    const BOUND: &str = "1111111111111111111111111111111111111111";
    const BASE_TREE: &str = "2222222222222222222222222222222222222222";
    const NEW_TREE: &str = "3333333333333333333333333333333333333333";
    const COMMIT: &str = "4444444444444444444444444444444444444444";
    const OTHER: &str = "5555555555555555555555555555555555555555";
    /// 마지막 줄은 `NOTES`의 SHA-256.
    const MESSAGE: &str = "service:checkout prod 이미지 승격\n\nBot-Guard-Proposal: prop-0001\nRelease-Notes-SHA256: NOTES_HASH";

    const HEAD: &str = "GET /repos/example-org/example-config/git/ref/heads/main";
    const TREE: &str = "GET /repos/example-org/example-config/git/trees/1111111111111111111111111111111111111111?recursive=1";
    const BEFORE: &str = "GET /repos/example-org/example-config/contents/apps/checkout/prod/kustomization.yaml?ref=1111111111111111111111111111111111111111";
    const PARENT: &str = "GET /repos/example-org/example-config/git/commits/1111111111111111111111111111111111111111";
    const POST_TREE: &str = "POST /repos/example-org/example-config/git/trees";
    const POST_COMMIT: &str = "POST /repos/example-org/example-config/git/commits";
    const PATCH_REF: &str = "PATCH /repos/example-org/example-config/git/refs/heads/main";
    /// 승인 시각 1800000000(2027-01-15T08:00:00Z)의 300초 전부터.
    const COMMITS: &str = "GET /repos/example-org/example-config/commits?sha=main&path=apps%2Fcheckout%2Fprod%2Fkustomization.yaml&since=2027-01-15T07%3A55%3A00Z&per_page=100";
    const DETAIL: &str =
        "GET /repos/example-org/example-config/commits/4444444444444444444444444444444444444444";
    const AFTER: &str = "GET /repos/example-org/example-config/contents/apps/checkout/prod/kustomization.yaml?ref=4444444444444444444444444444444444444444";

    /// 줄 끝 문자, 빈칸, 비슷한 줄이 섞이고 마지막 줄바꿈이 없는 설정 파일.
    fn config_with(digest: &str) -> String {
        format!(
            "# 결제\r\nimages:\n  - name: checkout  \r\n    digest: sha256:{digest}\r\n\
             \t# 앞 값 sha256:{OLD}\n\n  - name: sidecar\n     digest: sha256:{OLD}\n\
             \x20   digest: sha512:{OLD}\n    digest: sha256:{OLD} # 고정\nend: \"끝\""
        )
    }

    fn promotion() -> (Approval, Attachments) {
        let params = json!({
            "service": "service:checkout", "from_env": "staging", "to_env": "prod",
            "image_digest": NEW, "check_run": "check:1", "notes": "notes.md",
        });
        let files = [("notes.md", NOTES)];
        let mut approval = approval("promote_deploy", params, &files);
        approval.target = "service:checkout".into();
        approval.bound_sha = BOUND.into();
        (approval, Attachments::for_test(&files))
    }

    fn with(param: &str, value: &str) -> Approval {
        let (mut approval, _) = promotion();
        let value = ParamValue::Text(value.into());
        approval.params.insert(param.into(), value);
        approval
    }

    fn raw(mock: &Mock, request: &str, content: &[u8]) {
        mock.respond(request, ResponseTemplate::new(200).set_body_bytes(content));
    }

    fn message() -> String {
        MESSAGE.replace("NOTES_HASH", &super::super::github::sha256_hex(NOTES))
    }

    fn listed(sha: &str, message: &str) -> Value {
        json!({ "sha": sha, "commit": { "message": message }, "parents": [{ "sha": BOUND }] })
    }

    fn detail() -> Value {
        let file =
            json!({ "filename": PATH, "status": "modified", "additions": 1, "deletions": 1 });
        json!({ "sha": COMMIT, "parents": [{ "sha": BOUND }], "files": [file] })
    }

    fn head_at(mock: &Mock, sha: &str) {
        let object = json!({ "type": "commit", "sha": sha });
        mock.on(
            HEAD,
            200,
            &json!({ "ref": "refs/heads/main", "object": object }),
        );
    }

    fn handler(mock: &Mock) -> PromoteDeploy {
        let github = GithubConfig {
            base_url: mock.base_url(),
            login: LOGIN.into(),
            token_file: mock.token_file(),
        };
        let file = |env: &str, path: &str| PromoteFile {
            service: "service:checkout".into(),
            env: env.into(),
            path: path.into(),
            line_prefix: PREFIX.into(),
        };
        PromoteDeploy {
            github: GitHub::new(&github),
            config: PromoteConfig {
                repo: REPO.into(),
                branch: "main".into(),
                files: vec![file("dev", "apps/checkout/dev.yaml"), file("prod", PATH)],
            },
        }
    }

    /// 성공하는 응답을 모두 넣은 서버.
    fn setup(name: &str) -> (Mock, PromoteDeploy) {
        let mock = Mock::new(&format!("promote-{name}"));
        head_at(&mock, BOUND);
        let tree = json!([
            { "path": "apps", "mode": "040000", "type": "tree" },
            { "path": PATH, "mode": "100644", "type": "blob" },
        ]);
        mock.on(TREE, 200, &json!({ "truncated": false, "tree": tree }));
        raw(&mock, BEFORE, config_with(OLD).as_bytes());
        let parent = json!({ "sha": BOUND, "tree": { "sha": BASE_TREE } });
        mock.on(PARENT, 200, &parent);
        mock.on(POST_TREE, 201, &json!({ "sha": NEW_TREE }));
        mock.on(POST_COMMIT, 201, &json!({ "sha": COMMIT }));
        mock.on(PATCH_REF, 200, &json!({ "object": { "sha": COMMIT } }));
        // 뒤에 들어온 다른 커밋은 판정에 쓰이지 않는다
        let commits = json!([listed(OTHER, "다른 변경"), listed(COMMIT, &message())]);
        mock.on(COMMITS, 200, &commits);
        mock.on(DETAIL, 200, &detail());
        raw(&mock, AFTER, config_with(NEW).as_bytes());
        let handler = handler(&mock);
        (mock, handler)
    }

    fn not_applied(code: &str) -> Result<(), ExecuteError> {
        Err(ExecuteError::NotApplied(code.into()))
    }

    fn applied() -> Observation {
        Observation::Applied {
            external_ref: format!("{REPO}@{COMMIT}"),
        }
    }

    fn mismatch(detail: &str) -> Observation {
        Observation::Mismatch {
            external_ref: format!("{REPO}@{COMMIT}"),
            detail: detail.into(),
        }
    }

    fn undetermined(code: &str) -> Observation {
        Observation::Undetermined(code.into())
    }

    /// 바꾸는 요청이 하나도 나가지 않았다.
    fn assert_read_only(mock: &Mock) {
        assert!(mock.log().iter().all(|l| l.starts_with("GET ")));
    }

    #[test]
    fn promotes_and_reads_back() {
        let (mock, handler) = setup("ok");
        let (approval, files) = promotion();
        handler.check(&approval, &files).unwrap();
        assert_eq!(mock.log(), [HEAD, TREE, BEFORE]);
        handler.execute(&approval, &files).unwrap();
        assert_eq!(handler.readback(&approval), applied());
        assert_eq!(mock.log()[9..], [COMMITS, DETAIL, AFTER]);
    }

    /// 받은 요청 전체를 순서대로 비교한다. head를 한 번 더 읽어 부모로 쓰면 실패한다.
    #[test]
    fn commit_request_is_exact() {
        let (mock, handler) = setup("request");
        let (approval, files) = promotion();
        handler.execute(&approval, &files).unwrap();
        let want = [HEAD, BEFORE, PARENT, POST_TREE, POST_COMMIT, PATCH_REF];
        assert_eq!(mock.log(), want);
        let entry = json!({
            "path": PATH, "mode": "100644", "type": "blob", "content": config_with(NEW),
        });
        assert_eq!(
            mock.sent(POST_TREE),
            json!({ "base_tree": BASE_TREE, "tree": [entry] })
        );
        assert_eq!(
            mock.sent(POST_COMMIT),
            json!({ "message": message(), "tree": NEW_TREE, "parents": [BOUND] })
        );
        assert_eq!(
            mock.sent(PATCH_REF),
            json!({ "sha": COMMIT, "force": false })
        );
    }

    #[test]
    fn moved_head_is_refused() {
        let (mock, handler) = setup("head");
        let (approval, files) = promotion();
        head_at(&mock, OTHER);
        assert_eq!(
            handler.check(&approval, &files),
            Err("head_moved".to_owned())
        );
        mock.on(HEAD, 404, &json!({}));
        assert_eq!(handler.check(&approval, &files), Err("http_404".to_owned()));
        assert_read_only(&mock);
    }

    #[test]
    fn head_moved_before_execute_is_not_applied() {
        let (mock, handler) = setup("head-late");
        let (approval, files) = promotion();
        handler.check(&approval, &files).unwrap();
        head_at(&mock, OTHER);
        assert_eq!(
            handler.execute(&approval, &files),
            not_applied("head_moved")
        );
        assert_read_only(&mock);
    }

    /// head를 확인한 뒤에 다른 커밋이 올라가면 GitHub가 ref 갱신을 거부한다.
    #[test]
    fn concurrent_update_is_not_applied() {
        let (mock, handler) = setup("race");
        let (approval, files) = promotion();
        mock.on(PATCH_REF, 422, &json!({ "message": "x" }));
        mock.on(COMMITS, 200, &json!([listed(OTHER, "다른 변경")]));
        assert_eq!(handler.execute(&approval, &files), not_applied("http_422"));
        let patches = mock.log().iter().filter(|l| *l == PATCH_REF).count();
        assert_eq!(patches, 1);
        assert_eq!(handler.readback(&approval), Observation::Absent);
    }

    #[test]
    fn unclear_update_is_not_failure() {
        let (mock, handler) = setup("unclear");
        let (approval, files) = promotion();
        for status in [201, 302, 408, 500] {
            mock.on(PATCH_REF, status, &json!({}));
            let want = Err(ExecuteError::Unclear(format!("http_{status}")));
            assert_eq!(handler.execute(&approval, &files), want);
        }
    }

    /// 브랜치를 옮기기 전의 실패는 상태 코드와 관계없이 적용되지 않은 것이다.
    #[test]
    fn failure_before_update_is_not_applied() {
        let (approval, files) = promotion();
        let steps = [HEAD, BEFORE, PARENT, POST_TREE, POST_COMMIT];
        for (i, request) in steps.into_iter().enumerate() {
            let (mock, handler) = setup(&format!("before-{i}"));
            for status in [403, 500] {
                mock.on(request, status, &json!({}));
                let want = not_applied(&format!("http_{status}"));
                assert_eq!(handler.execute(&approval, &files), want, "{request}");
            }
            assert!(!mock.log().iter().any(|l| l == PATCH_REF));
        }
    }

    #[test]
    fn config_line_table() {
        let (mock, handler) = setup("line");
        let (approval, files) = promotion();
        let line = format!("{PREFIX}{OLD}");
        let upper = OLD.replace('0', "A");
        for (content, want) in [
            (line.clone(), Ok(())),
            (format!("{line}\n"), Ok(())),
            (format!("a\r\n{line}\r\nb\r\n"), Ok(())),
            (format!("{line}\n{line} # 고정\n"), Ok(())),
            (String::new(), Err("config_line")),
            ("images: []\n".into(), Err("config_line")),
            (format!("{line}\n{line}\n"), Err("config_line")),
            (format!("{line}\r\n{PREFIX}{NEW}\r\n"), Err("config_line")),
            (format!("{line} # 고정\n"), Err("config_line")),
            (format!("{line} \n"), Err("config_line")),
            (format!("{line}\r"), Err("config_line")),
            (format!("{line}\r\r\n"), Err("config_line")),
            (format!("{line}0\n"), Err("config_line")),
            (format!("{PREFIX}{}\n", &OLD[1..]), Err("config_line")),
            (format!("{PREFIX}{upper}\n"), Err("config_line")),
            (format!(" {line}\n"), Err("config_line")),
            (format!("- {line}\n"), Err("config_line")),
            (format!("{PREFIX}{NEW}\n"), Err("already_current")),
        ] {
            raw(&mock, BEFORE, content.as_bytes());
            let want = want.map_err(str::to_owned);
            assert_eq!(handler.check(&approval, &files), want, "{content:?}");
            if let Err(code) = want {
                assert_eq!(handler.execute(&approval, &files), not_applied(&code));
            }
        }
        assert_read_only(&mock);
    }

    #[test]
    fn only_one_line_changes() {
        let (mock, handler) = setup("bytes");
        let (approval, files) = promotion();
        handler.execute(&approval, &files).unwrap();
        let sent = mock.sent(POST_TREE);
        assert_eq!(sent["tree"].as_array().unwrap().len(), 1);
        let content = sent["tree"][0]["content"].as_str().unwrap();
        // `OLD`와 `NEW`는 마지막 두 글자만 다르므로 그 자리를 뺀 나머지가 같아야 한다
        let before = config_with(OLD);
        let at = before.find(&format!("{PREFIX}{OLD}\r\n")).unwrap() + PREFIX.len() + 62;
        assert_eq!(content.len(), before.len());
        assert_eq!(content[..at], before[..at]);
        assert_eq!(content[at..at + 2], *"ab");
        assert_eq!(content[at + 2..], before[at + 2..]);
    }

    #[test]
    fn unlisted_service_is_refused() {
        let (mock, handler) = setup("service");
        let (_, files) = promotion();
        for (param, value) in [
            ("service", "service:other"),
            ("service", "service:checkout2"),
            ("service", ""),
            ("to_env", "Prod"),
            ("to_env", "qa"),
            ("to_env", ""),
        ] {
            let approval = with(param, value);
            assert_eq!(
                handler.check(&approval, &files),
                Err("service_not_listed".to_owned()),
                "{param}={value}"
            );
            assert_eq!(
                handler.execute(&approval, &files),
                not_applied("service_not_listed")
            );
            // 설정에서 뺀 서비스는 되읽을 자리를 모른다
            assert_eq!(
                handler.readback(&approval),
                undetermined("service_not_listed")
            );
        }
        assert!(mock.log().is_empty());
    }

    #[test]
    fn argument_table() {
        let (mock, handler) = setup("args");
        let (approval, files) = promotion();
        let mut spaced = approval.clone();
        spaced.proposal_id = "a\nb".into();
        for (approval, want) in [
            (spaced, "proposal_id_unsupported"),
            (with("image_digest", &NEW[..40]), "digest_format"),
            (with("image_digest", &"A".repeat(64)), "digest_format"),
            (with("image_digest", ""), "digest_format"),
            (with("from_env", "prod"), "same_env"),
            (with("notes", "other.md"), "attachment_missing"),
        ] {
            assert_eq!(handler.check(&approval, &files), Err(want.to_owned()));
            assert_eq!(handler.execute(&approval, &files), not_applied(want));
        }
        let none = Attachments::none();
        let missing = "attachment_missing";
        assert_eq!(handler.check(&approval, &none), Err(missing.to_owned()));
        assert!(mock.log().is_empty());
    }

    #[test]
    fn config_file_table() {
        let (mock, handler) = setup("file");
        let (approval, files) = promotion();
        for (path, mode, kind, ok) in [
            (PATH, "100644", "blob", true),
            (PATH, "100755", "blob", false),
            (PATH, "120000", "blob", false),
            (PATH, "160000", "commit", false),
            (PATH, "040000", "tree", false),
            ("apps/checkout/prod", "040000", "tree", false),
        ] {
            let entry = json!({ "path": path, "mode": mode, "type": kind });
            mock.on(TREE, 200, &json!({ "truncated": true, "tree": [entry] }));
            let want = if ok {
                Ok(())
            } else {
                Err("config_file".to_owned())
            };
            assert_eq!(handler.check(&approval, &files), want, "{path} {mode}");
        }

        let entry = json!({ "path": PATH, "mode": "100644", "type": "blob" });
        mock.on(TREE, 200, &json!({ "truncated": false, "tree": [entry] }));
        let sized = |len: usize| {
            let mut content = format!("{PREFIX}{OLD}\n").into_bytes();
            content.resize(len, b'#');
            content
        };
        raw(&mock, BEFORE, &sized(262_144));
        assert_eq!(handler.check(&approval, &files), Ok(()));
        let mut binary = sized(200);
        binary[199] = 0xff;
        for content in [sized(262_145), binary] {
            raw(&mock, BEFORE, &content);
            assert_eq!(
                handler.check(&approval, &files),
                Err("config_file".to_owned())
            );
            assert_eq!(
                handler.execute(&approval, &files),
                not_applied("config_file")
            );
        }
        assert_read_only(&mock);
    }

    #[test]
    fn readback_mismatch_table() {
        let (approval, _) = promotion();
        let edited = |pointer: &str, to: Value| {
            let mut value = detail();
            *value.pointer_mut(pointer).unwrap() = to;
            value
        };
        let file = |to: Value| {
            let mut value = detail();
            value["files"][0]
                .as_object_mut()
                .unwrap()
                .extend(to.as_object().unwrap().clone());
            value
        };
        let two =
            json!([detail()["files"][0], { "filename": "b", "additions": 1, "deletions": 0 }]);
        let twice = json!([listed(OTHER, &message()), listed(COMMIT, &message())]);
        for (i, (request, body, want)) in [
            (COMMITS, twice, "duplicate"),
            (DETAIL, edited("/parents/0/sha", json!(OTHER)), "parent"),
            (DETAIL, edited("/parents", json!([])), "parent"),
            (
                DETAIL,
                edited("/parents", json!([{ "sha": BOUND }, { "sha": OTHER }])),
                "parent",
            ),
            (DETAIL, edited("/files", json!([])), "diff"),
            (DETAIL, edited("/files", two), "diff"),
            (DETAIL, file(json!({ "filename": "b" })), "diff"),
            (DETAIL, file(json!({ "previous_filename": "b" })), "diff"),
            (DETAIL, file(json!({ "additions": 2 })), "diff"),
            (DETAIL, file(json!({ "additions": 0 })), "diff"),
            (DETAIL, file(json!({ "deletions": 2 })), "diff"),
            (DETAIL, file(json!({ "deletions": 0 })), "diff"),
        ]
        .into_iter()
        .enumerate()
        {
            let (mock, handler) = setup(&format!("mismatch-{i}"));
            assert_eq!(handler.readback(&approval), applied());
            mock.on(request, 200, &body);
            assert_eq!(handler.readback(&approval), mismatch(want), "{body}");
        }

        let (mock, handler) = setup("mismatch-value");
        let double = format!("{PREFIX}{NEW}\n{PREFIX}{NEW}\n");
        for content in [config_with(OLD).as_bytes(), b"", b"\xff", double.as_bytes()] {
            raw(&mock, AFTER, content);
            assert_eq!(handler.readback(&approval), mismatch("value"));
        }
    }

    #[test]
    fn missing_commit_table() {
        let (mock, handler) = setup("missing");
        let (approval, _) = promotion();
        let other = |n: usize| -> Vec<Value> { vec![listed(OTHER, "다른 변경"); n] };
        for wrong in [
            message().replace("prop-0001", "prop-00011"),
            message().replace("Bot-Guard-Proposal", "> Bot-Guard-Proposal"),
            message().replace("prop-0001", "prop-0001 "),
        ] {
            mock.on(COMMITS, 200, &json!([listed(COMMIT, &wrong)]));
            assert_eq!(
                handler.readback(&approval),
                Observation::Absent,
                "{wrong:?}"
            );
        }
        for (n, want) in [
            (0, Observation::Absent),
            (99, Observation::Absent),
            (100, undetermined("too_many_commits")),
        ] {
            mock.on(COMMITS, 200, &json!(other(n)));
            assert_eq!(handler.readback(&approval), want, "{n}");
        }
        // 한 쪽이 가득 차도 찾은 커밋은 판정한다
        let mut full = other(99);
        full.push(listed(COMMIT, &message()));
        mock.on(COMMITS, 200, &json!(full));
        assert_eq!(handler.readback(&approval), applied());
    }

    #[test]
    fn approved_at_out_of_range_is_undetermined() {
        let (mock, handler) = setup("approved-at");
        let (mut approval, _) = promotion();
        let last = Timestamp::MAX.as_second() + CLOCK_MARGIN_SECS;
        for approved_at in [last + 1, i64::MAX, i64::MIN] {
            approval.approved_at = approved_at;
            let want = undetermined("approved_at_range");
            assert_eq!(handler.readback(&approval), want, "{approved_at}");
        }
        assert!(mock.log().is_empty());
        // 표현할 수 있는 마지막 시각은 요청까지 간다
        approval.approved_at = last;
        assert_eq!(handler.readback(&approval), undetermined("http_404"));
        assert_eq!(mock.log().len(), 1);
    }

    #[test]
    fn unreadable_response_is_undetermined() {
        let (approval, _) = promotion();
        for (i, request) in [COMMITS, DETAIL, AFTER].into_iter().enumerate() {
            let (mock, handler) = setup(&format!("unread-{i}"));
            for status in [403, 404, 500] {
                mock.on(request, status, &json!({}));
                let want = undetermined(&format!("http_{status}"));
                assert_eq!(handler.readback(&approval), want, "{request}");
            }
        }
        // 응답의 커밋 해시는 다음 주소에 들어가므로 형식이 다르면 읽지 않는다
        let (mock, handler) = setup("unread-sha");
        mock.on(COMMITS, 200, &json!([listed("../../x", &message())]));
        assert_eq!(
            handler.readback(&approval),
            undetermined("response_malformed")
        );
    }
}
