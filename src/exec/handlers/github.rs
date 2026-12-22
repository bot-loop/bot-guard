//! GitHub 핸들러가 함께 쓰는 이름·경로 규칙, 제안 표식, 조회 응답의 모양.

use serde::Deserialize;
use sha2::{Digest, Sha256};

use super::Observation;
use crate::approval::{Approval, ParamValue, is_lower_hex};
use crate::config::GithubConfig;
use crate::exec::attachments::Attachments;
use crate::exec::http::Api;

const MARKER_PREFIX: &str = "<!-- bot-guard proposal_id=";
const MAX_BODY_CHARS: usize = 65_536;

/// `^[A-Za-z0-9._-]{1,100}/[A-Za-z0-9._-]{1,100}$`. 두 부분 모두 `.`과 `..`이 아니다.
pub(crate) fn is_repo(s: &str) -> bool {
    let part = |p: &str| {
        (1..=100).contains(&p.len())
            && p != "."
            && p != ".."
            && p.bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))
    };
    s.split_once('/')
        .is_some_and(|(owner, name)| part(owner) && part(name))
}

/// `^[A-Za-z0-9-]{1,39}(\[bot\])?$`.
pub(crate) fn is_login(s: &str) -> bool {
    let name = s.strip_suffix("[bot]").unwrap_or(s);
    (1..=39).contains(&name.len()) && name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
}

/// 빈 조각과 `.`으로 시작하는 조각이 없다. `..`, `//`, `.github/`, `.gitmodules`가 모두 걸린다.
fn segments_ok(s: &str, max: usize) -> bool {
    s.len() <= max
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"._/-".contains(&b))
        && s.split('/').all(|p| !p.is_empty() && !p.starts_with('.'))
}

pub(crate) fn is_branch(s: &str) -> bool {
    segments_ok(s, 200)
}

/// 저장소 안의 파일 경로. 리뷰 규칙을 바꾸는 `CODEOWNERS`는 어느 폴더에 있어도 받지 않는다.
pub(crate) fn is_path(s: &str) -> bool {
    let name = s.rsplit('/').next().unwrap_or(s);
    segments_ok(s, 255) && !name.eq_ignore_ascii_case("CODEOWNERS")
}

pub(super) struct GitHub {
    pub(super) api: Api,
    /// 토큰의 계정. 되읽을 때 작성자와 비교한다.
    pub(super) login: String,
}

impl GitHub {
    pub(super) fn new(cfg: &GithubConfig) -> GitHub {
        GitHub {
            api: Api::new(
                &cfg.base_url,
                Some(cfg.token_file.clone()),
                "application/vnd.github+json",
            ),
            login: cfg.login.clone(),
        }
    }
}

/// 문자열 파라미터. 없으면 빈 문자열이고, 부르는 쪽의 형식 검사가 거부한다.
pub(super) fn text<'a>(approval: &'a Approval, name: &str) -> &'a str {
    match approval.params.get(name) {
        Some(ParamValue::Text(value)) => value,
        _ => "",
    }
}

/// 승인 문서에 적힌 첨부 해시. 바이트가 없는 되읽기에서 쓴다.
pub(super) fn declared_sha256<'a>(approval: &'a Approval, param: &str) -> Option<&'a str> {
    let name = text(approval, param);
    let declared = approval.attachments.iter().find(|a| a.name == name)?;
    Some(&declared.sha256)
}

pub(super) fn sha256_hex(bytes: &[u8]) -> String {
    Sha256::digest(bytes)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

/// 제목과 본문이 있는 글(이슈, PR)의 승인 값.
pub(super) struct Post<'a> {
    pub(super) repo: &'a str,
    pub(super) title: &'a str,
    pub(super) proposal_id: &'a str,
}

impl<'a> Post<'a> {
    /// `repo_param`은 저장소 이름이 든 파라미터.
    pub(super) fn read(approval: &'a Approval, repo_param: &str) -> Result<Post<'a>, &'static str> {
        let post = Post {
            repo: text(approval, repo_param),
            title: text(approval, "title"),
            proposal_id: &approval.proposal_id,
        };
        if !is_repo(post.repo) {
            return Err("repo_format");
        }
        let id = post.proposal_id;
        // HTML 주석과 커밋 메시지에 그대로 들어간다
        if !(1..=128).contains(&id.len())
            || !id
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"._:-".contains(&b))
        {
            return Err("proposal_id_unsupported");
        }
        if post.title.is_empty() || post.title.trim() != post.title {
            return Err("title_format");
        }
        Ok(post)
    }

    /// 본문 끝에 붙는 이 제안의 표식.
    pub(super) fn marker(&self) -> String {
        format!("{MARKER_PREFIX}{} -->", self.proposal_id)
    }

    /// 첨부에 표식을 더한, 실제로 보내는 본문.
    pub(super) fn body(
        &self,
        approval: &Approval,
        attachments: &Attachments,
    ) -> Result<String, &'static str> {
        let bytes = attachments
            .get(text(approval, "body"))
            .ok_or("attachment_missing")?;
        let body = std::str::from_utf8(bytes)
            .ok()
            .filter(|body| !body.contains('\0'))
            .ok_or("body_not_text")?;
        if body.contains(MARKER_PREFIX) {
            return Err("body_has_marker");
        }
        let full = format!("{body}\n\n{}", self.marker());
        if full.chars().count() > MAX_BODY_CHARS {
            return Err("body_too_long");
        }
        Ok(full)
    }

    /// 되읽은 본문에서 표식을 떼면 승인한 첨부와 같은지.
    pub(super) fn body_matches(&self, approval: &Approval, body: &str) -> bool {
        body.strip_suffix(&format!("\n\n{}", self.marker()))
            .is_some_and(|body| {
                declared_sha256(approval, "body") == Some(sha256_hex(body.as_bytes()).as_str())
            })
    }

    pub(super) fn applied(&self, number: u64) -> Observation {
        Observation::Applied {
            external_ref: self.reference(number),
        }
    }

    pub(super) fn mismatch(&self, number: u64, detail: &str) -> Observation {
        Observation::Mismatch {
            external_ref: self.reference(number),
            detail: detail.into(),
        }
    }

    fn reference(&self, number: u64) -> String {
        format!("{}#{number}", self.repo)
    }
}

#[derive(Deserialize)]
pub(super) struct User {
    pub(super) login: String,
}

/// 커밋이나 트리의 해시. 다음 요청의 주소에 들어가므로 형식을 확인한 값만 담는다.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(try_from = "String")]
pub(super) struct Sha(String);

impl Sha {
    pub(super) fn as_str(&self) -> &str {
        &self.0
    }
}

impl TryFrom<String> for Sha {
    type Error = &'static str;

    fn try_from(s: String) -> Result<Sha, &'static str> {
        if matches!(s.len(), 40 | 64) && is_lower_hex(&s) {
            Ok(Sha(s))
        } else {
            Err("해시 형식이 아닙니다")
        }
    }
}

/// `{"sha": ...}`만 읽는 응답.
#[derive(Deserialize)]
pub(super) struct Object {
    pub(super) sha: Sha,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn repo_table() {
        let long = "a".repeat(100);
        for good in [
            "a/b",
            "example-org/example.repo_1",
            &format!("{long}/{long}"),
        ] {
            assert!(is_repo(good), "{good}");
        }
        for bad in [
            "",
            "a",
            "a/",
            "/b",
            "a/b/c",
            "./b",
            "a/..",
            "a/b?c",
            "a/b c",
            "a/한글",
            &format!("a/{long}a"),
        ] {
            assert!(!is_repo(bad), "{bad}");
        }
    }

    #[test]
    fn login_table() {
        let long = "a".repeat(39);
        for good in ["example-bot", "example-bot[bot]", &long] {
            assert!(is_login(good), "{good}");
        }
        for bad in ["", "[bot]", "a_b", "a[bot]x", &format!("{long}a")] {
            assert!(!is_login(bad), "{bad}");
        }
    }

    #[test]
    fn branch_table() {
        let long = "a".repeat(200);
        for good in ["main", "release/1.0", &long] {
            assert!(is_branch(good), "{good}");
        }
        for bad in [
            "",
            "/a",
            "a/",
            "a//b",
            "a/../b",
            ".a",
            "a/.b",
            "a?b",
            "a b",
            &format!("{long}a"),
        ] {
            assert!(!is_branch(bad), "{bad}");
        }
    }

    #[test]
    fn sha_table() {
        for good in ["a".repeat(40), "0".repeat(64)] {
            assert!(Sha::try_from(good).is_ok());
        }
        for bad in ["a".repeat(41), "A".repeat(40), "a/..".repeat(10)] {
            assert!(Sha::try_from(bad.clone()).is_err(), "{bad}");
        }
    }

    #[test]
    fn proposal_id_table() {
        let mut approval = super::super::testing::issue_approval(b"x");
        let long = "a".repeat(128);
        for good in ["prop-0001", "a.b_c:d", &long] {
            approval.proposal_id = good.into();
            assert!(Post::read(&approval, "container").is_ok(), "{good}");
        }
        for bad in ["", "a b", "a-->", "a\nb", "한글", &format!("{long}a")] {
            approval.proposal_id = bad.into();
            let code = Post::read(&approval, "container").err();
            assert_eq!(code, Some("proposal_id_unsupported"), "{bad}");
        }
    }
}
