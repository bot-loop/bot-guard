//! 도구가 부를 수 있는 GET 경로의 표와 보내기 직전의 대조. 설정 파일로 행을 늘릴 수 없다.
//! 계약은 `docs/design/v0.3-proxy.md`의 #17 절.

use std::collections::BTreeSet;

pub(super) const RAW: &str = "application/vnd.github.raw+json";
const MAX_TARGET_BYTES: usize = 4096;

#[derive(Debug)]
pub(super) struct Endpoint {
    pub(super) template: &'static str,
    /// 받는 쿼리 키. None이면 이름 규칙만 본다.
    pub(super) query: Option<&'static [&'static str]>,
    /// 파일 원문이 아닌 응답을 버린다. 폴더 응답의 `download_url`에는 다른 토큰이 들어 있다.
    pub(super) raw_only: bool,
}

const fn plain(template: &'static str, query: &'static [&'static str]) -> Endpoint {
    Endpoint {
        template,
        query: Some(query),
        raw_only: false,
    }
}

const PAGE: &[&str] = &["per_page", "page"];

pub(super) const ENDPOINTS: [Endpoint; 9] = [
    plain("/repos/{repo}/issues/{number}", &[]),
    plain("/repos/{repo}/issues/{number}/comments", PAGE),
    plain("/repos/{repo}/pulls/{number}", &[]),
    plain("/repos/{repo}/pulls/{number}/files", PAGE),
    plain("/repos/{repo}/pulls/{number}/comments", PAGE),
    plain("/repos/{repo}/pulls/{number}/reviews", PAGE),
    Endpoint {
        template: "/repos/{repo}/contents/{path}",
        query: Some(&["ref"]),
        raw_only: true,
    },
    plain("/repos/{repo}/git/trees/{ref}", &["recursive"]),
    Endpoint {
        template: "/v1/queries/{query}",
        query: None,
        raw_only: false,
    },
];

/// 설정에 적은 `path`(쿼리 앞까지)와 같은 행.
pub(super) fn find(path: &str) -> Option<&'static Endpoint> {
    let path = without_enterprise_prefix(path);
    ENDPOINTS
        .iter()
        .find(|row| match row.template.strip_suffix("{query}") {
            Some(prefix) => path.strip_prefix(prefix).is_some_and(is_query_name),
            None => path == row.template,
        })
}

impl Endpoint {
    pub(super) fn allows_key(&self, key: &str) -> bool {
        match self.query {
            Some(keys) => keys.contains(&key),
            None => is_query_key(key),
        }
    }

    /// 보낼 대상이 정규형이고 이 행의 모양인지 본다. 값을 고치지 않고 받거나 거부만 한다.
    pub(super) fn admits(&self, target: &str) -> bool {
        if target.len() > MAX_TARGET_BYTES {
            return false;
        }
        match target.split_once('?') {
            Some((path, query)) => self.admits_path(path) && self.admits_query(query),
            None => self.admits_path(target),
        }
    }

    fn admits_path(&self, path: &str) -> bool {
        let Some(path) = without_enterprise_prefix(path).strip_prefix('/') else {
            return false;
        };
        if !path.split('/').all(is_segment) {
            return false;
        }
        let mut parts = path.split('/');
        self.template.split('/').skip(1).all(|slot| match slot {
            "{repo}" => parts.next().and(parts.next()).is_some(),
            "{number}" => parts.next().is_some_and(is_number),
            "{path}" => parts.by_ref().count() > 0,
            "{ref}" => parts.next().is_some(),
            "{query}" => parts.next().is_some_and(is_query_name),
            literal => parts.next() == Some(literal),
        }) && parts.next().is_none()
    }

    fn admits_query(&self, query: &str) -> bool {
        let mut seen = BTreeSet::new();
        query.split('&').all(|pair| {
            pair.split_once('=').is_some_and(|(key, value)| {
                self.allows_key(key) && seen.insert(key) && is_segment(value)
            })
        })
    }
}

/// GitHub Enterprise Server의 `/api/v3`는 `/repos/` 앞에서만 뗀다.
fn without_enterprise_prefix(path: &str) -> &str {
    path.strip_prefix("/api/v3")
        .filter(|rest| rest.starts_with("/repos/"))
        .unwrap_or(path)
}

/// 경로 조각과 쿼리 값이 함께 쓰는 규칙. `%`를 받지 않아 인코딩한 값이 모두 걸린다.
pub(super) fn is_segment(part: &str) -> bool {
    (1..=128).contains(&part.len())
        && !matches!(part, "." | "..")
        && part
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))
}

fn is_number(part: &str) -> bool {
    !part.starts_with('0') && part.bytes().all(|b| b.is_ascii_digit())
}

/// `^[a-z][a-z0-9-]{0,63}$`
fn is_query_name(name: &str) -> bool {
    is_lower_name(name, 64, b'-')
}

/// `^[a-z][a-z0-9_]{0,31}$`
fn is_query_key(key: &str) -> bool {
    is_lower_name(key, 32, b'_')
}

fn is_lower_name(name: &str, max: usize, joiner: u8) -> bool {
    name.len() <= max
        && name.starts_with(|c: char| c.is_ascii_lowercase())
        && name
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == joiner)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row(template: &str) -> &'static Endpoint {
        let path = template.replace("{query}", "merge-rate");
        let row = find(&path).unwrap();
        assert_eq!(row.template, template);
        row
    }

    #[test]
    fn table_is_pinned() {
        let page = Some(&["per_page", "page"][..]);
        let none = Some(&[][..]);
        let expected = [
            ("/repos/{repo}/issues/{number}", none, false),
            ("/repos/{repo}/issues/{number}/comments", page, false),
            ("/repos/{repo}/pulls/{number}", none, false),
            ("/repos/{repo}/pulls/{number}/files", page, false),
            ("/repos/{repo}/pulls/{number}/comments", page, false),
            ("/repos/{repo}/pulls/{number}/reviews", page, false),
            ("/repos/{repo}/contents/{path}", Some(&["ref"][..]), true),
            (
                "/repos/{repo}/git/trees/{ref}",
                Some(&["recursive"][..]),
                false,
            ),
            ("/v1/queries/{query}", None, false),
        ];
        let table: Vec<_> = ENDPOINTS
            .iter()
            .map(|row| (row.template, row.query, row.raw_only))
            .collect();
        assert_eq!(table, expected);
    }

    #[test]
    fn non_canonical_targets_are_refused() {
        // 모두 거부해서 통과하는 경우를 가르려고 행마다 받아야 하는 대상을 먼저 본다
        for (template, target) in [
            ("/repos/{repo}/issues/{number}", "/repos/o/r/issues/17"),
            (
                "/repos/{repo}/issues/{number}",
                "/api/v3/repos/o/r/issues/17",
            ),
            (
                "/repos/{repo}/issues/{number}/comments",
                "/repos/o/r/issues/17/comments?per_page=30&page=2",
            ),
            ("/repos/{repo}/pulls/{number}", "/repos/o/r/pulls/1"),
            (
                "/repos/{repo}/pulls/{number}/files",
                "/repos/o/r/pulls/1/files?page=1",
            ),
            (
                "/repos/{repo}/pulls/{number}/comments",
                "/repos/o/r/pulls/1/comments",
            ),
            (
                "/repos/{repo}/pulls/{number}/reviews",
                "/repos/o/r/pulls/1/reviews",
            ),
            (
                "/repos/{repo}/contents/{path}",
                "/repos/o/r/contents/.github/a..b/ci.yml?ref=v1.0",
            ),
            (
                "/repos/{repo}/git/trees/{ref}",
                "/repos/o/r/git/trees/main?recursive=1",
            ),
            (
                "/v1/queries/{query}",
                "/v1/queries/merge-rate?since=4w&by_team=a",
            ),
        ] {
            assert!(row(template).admits(target), "{target}");
        }
        let long = format!("/repos/o/r/contents/{}", "a/".repeat(2037) + "aa");
        assert_eq!(long.len(), 4096);
        assert!(row("/repos/{repo}/contents/{path}").admits(&long));

        let contents = "/repos/{repo}/contents/{path}";
        for path in [
            "",
            "..",
            ".",
            "a/../b",
            "a/./b",
            "%2e%2e/b",
            "%252e%252e/b",
            "a%2fb",
            "a\\b",
            "a;b",
            "a#b",
            "a b",
            "가",
            "a//b",
            "/a",
            "a/",
            "a~b",
            "a?",
            "a?ref=",
            "a?ref",
            "a?ref=..",
            "a?ref=a/b",
            "a?ref=%6d",
            "a?ref=main&",
            "a?ref=main&ref=dev",
            "a?ref=main?ref=dev",
            "a?ref=main&page=1",
            "a?page=1",
            "a?Ref=main",
        ] {
            let target = format!("/repos/o/r/contents/{path}");
            assert!(!row(contents).admits(&target), "{target}");
        }
        for target in ["/repos/o/r/contents", "/repos/o/r/contents?ref=main"] {
            assert!(!row(contents).admits(target), "{target}");
        }
        let long = format!("/repos/o/r/contents/{}", "a/".repeat(2038) + "a");
        assert_eq!(long.len(), 4097);
        assert!(!row(contents).admits(&long));
        let part = format!("/repos/o/r/contents/{}", "a".repeat(129));
        assert!(!row(contents).admits(&part));

        let issue = "/repos/{repo}/issues/{number}";
        for target in [
            "",
            "repos/o/r/issues/17",
            "//repos/o/r/issues/17",
            "/repos/o/r/Issues/17",
            "/Repos/o/r/issues/17",
            "/repos/o/issues/17",
            "/repos/o/r/x/issues/17",
            "/repos/o/r/pulls/17",
            "/repos/o/r/issues",
            "/repos/o/r/issues/",
            "/repos/o/r/issues/17/",
            "/repos/o/r/issues/17/comments",
            "/repos/o/r/issues/017",
            "/repos/o/r/issues/0",
            "/repos/o/r/issues/1%37",
            "/repos/o/r/issues/a",
            "/repos/o/r/issues/-1",
            "/repos/o/r/issues/17?",
            "/repos/o/r/issues/17?page=1",
            "/api/v3/api/v3/repos/o/r/issues/17",
            "/api/v4/repos/o/r/issues/17",
            "https://example.com/repos/o/r/issues/17",
        ] {
            assert!(!row(issue).admits(target), "{target}");
        }

        for target in [
            "/v1/queries",
            "/v1/queries/",
            "/v1/queries/Merge",
            "/v1/queries/merge_rate",
            "/v1/queries/1a",
            "/v1/queries/a/b",
            "/v1/query/a",
            "/api/v3/v1/queries/a",
            "/v1/queries/a?Since=1",
            "/v1/queries/a?since-day=1",
            "/v1/queries/a?since=1&since=2",
            "/v1/queries/a?q=a%20b",
        ] {
            assert!(!row("/v1/queries/{query}").admits(target), "{target}");
        }
        for (name, ok) in [(64, true), (65, false)] {
            let target = format!("/v1/queries/{}", "a".repeat(name));
            assert_eq!(row("/v1/queries/{query}").admits(&target), ok);
        }
        for (key, ok) in [(32, true), (33, false)] {
            let target = format!("/v1/queries/a?{}=1", "a".repeat(key));
            assert_eq!(row("/v1/queries/{query}").admits(&target), ok);
        }
        assert!(!row("/repos/{repo}/git/trees/{ref}").admits("/repos/o/r/git/trees/a/b"));
    }
}
