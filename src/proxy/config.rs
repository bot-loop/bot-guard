//! 설정 파일 해석, 값 규칙, 경로 만들기. 기본값을 두지 않고 하나라도 어긋나면 거부한다.

use std::collections::{BTreeMap, BTreeSet};
use std::io::Read;
use std::path::{Path, PathBuf};

use serde::Deserialize;
use serde_json::{Map, Value};

use crate::sandbox::Refusal;

const MAX_CONFIG_BYTES: usize = 65536;
/// JSON 정수를 손실 없이 주고받는 상한(2^53 - 1).
const MAX_INTEGER: i64 = 9_007_199_254_740_991;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawConfig {
    version: i64,
    upstreams: BTreeMap<String, RawUpstream>,
    tools: Vec<RawTool>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawUpstream {
    base_url: String,
    token_file: String,
    accept: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawTool {
    name: String,
    upstream: String,
    path: String,
    args: BTreeMap<String, RawArg>,
}

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
enum RawArg {
    OneOf { values: Vec<String> },
    Integer { min: i64, max: i64 },
    // 단위 variant는 모르는 필드를 거부하지 않아 빈 구조체로 둔다
    Segment {},
}

/// 값 규칙까지 통과한 설정.
#[derive(Debug)]
pub struct Config {
    upstreams: BTreeMap<String, Upstream>,
    tools: BTreeMap<String, Tool>,
}

#[derive(Debug)]
pub(super) struct Upstream {
    pub(super) base_url: String,
    pub(super) token_file: PathBuf,
    pub(super) accept: String,
}

#[derive(Debug)]
pub(super) struct Tool {
    pub(super) upstream: String,
    path: Vec<Part>,
    args: BTreeMap<String, Arg>,
}

#[derive(Debug)]
enum Part {
    Literal(String),
    Arg(String),
}

#[derive(Debug)]
pub(super) enum Arg {
    OneOf(Vec<String>),
    Integer { min: u64, max: u64 },
    Segment,
}

impl Arg {
    /// 경로에 넣을 문자열. 규칙에 맞지 않으면 None.
    fn accept(&self, value: &Value) -> Option<String> {
        match self {
            Arg::OneOf(values) => {
                let value = value.as_str()?;
                values.iter().any(|v| v == value).then(|| value.to_owned())
            }
            Arg::Integer { min, max } => {
                let value = value.as_u64()?;
                (*min..=*max).contains(&value).then(|| value.to_string())
            }
            Arg::Segment => value.as_str().filter(|v| is_segment(v)).map(str::to_owned),
        }
    }
}

impl Tool {
    /// 인자를 검사하고 경로를 만든다. 규칙에 맞지 않으면 None.
    pub(super) fn path(&self, args: &Map<String, Value>) -> Option<String> {
        if args.len() != self.args.len() {
            return None;
        }
        let mut path = String::new();
        for part in &self.path {
            path.push('/');
            match part {
                Part::Literal(text) => path.push_str(text),
                Part::Arg(name) => {
                    path.push_str(&self.args.get(name)?.accept(args.get(name)?)?);
                }
            }
        }
        Some(path)
    }
}

/// 설정 파일을 읽는다. 일반 파일만 받고 상한보다 한 바이트까지만 읽는다.
pub(super) fn read_file(path: &Path) -> Result<Vec<u8>, Refusal> {
    let unreadable =
        |why: String| Refusal::new("config_unreadable", format!("{}: {why}", path.display()));
    // FIFO는 여는 것만으로 멈추므로 열기 전에 종류를 본다
    let meta = std::fs::metadata(path).map_err(|e| unreadable(e.to_string()))?;
    if !meta.is_file() {
        return Err(unreadable("일반 파일이 아닙니다".into()));
    }
    let mut bytes = Vec::new();
    std::fs::File::open(path)
        .and_then(|f| f.take(MAX_CONFIG_BYTES as u64 + 1).read_to_end(&mut bytes))
        .map_err(|e| unreadable(e.to_string()))?;
    Ok(bytes)
}

/// `toml`의 `Display`는 원문 줄을 함께 찍으므로 줄 번호와 메시지만 옮긴다.
fn malformed(source: &str, error: &toml::de::Error) -> Refusal {
    let line = error.span().map_or(0, |span| {
        source.as_bytes()[..span.start.min(source.len())]
            .iter()
            .filter(|&&b| b == b'\n')
            .count()
            + 1
    });
    Refusal::new("config_malformed", format!("{line}행: {}", error.message()))
}

/// serde는 필드 순서대로 담은 배열도 구조체로 해석해 필드 이름 검사를 건너뛴다.
fn only_tables(table: &toml::Table) -> bool {
    let upstreams = table
        .get("upstreams")
        .and_then(toml::Value::as_table)
        .is_some_and(|t| t.values().all(toml::Value::is_table));
    let tools = table
        .get("tools")
        .and_then(toml::Value::as_array)
        .is_some_and(|tools| {
            tools.iter().all(|tool| {
                tool.get("args")
                    .and_then(toml::Value::as_table)
                    .is_some_and(|args| args.values().all(toml::Value::is_table))
            })
        });
    upstreams && tools
}

impl Config {
    pub fn parse(bytes: &[u8]) -> Result<Config, Refusal> {
        if bytes.len() > MAX_CONFIG_BYTES {
            return Err(Refusal::new(
                "config_too_large",
                format!("{MAX_CONFIG_BYTES}바이트를 넘습니다"),
            ));
        }
        let source = std::str::from_utf8(bytes)
            .map_err(|_| Refusal::new("config_malformed", "UTF-8이 아닙니다"))?;
        let raw: RawConfig = toml::from_str(source).map_err(|e| malformed(source, &e))?;
        let table: toml::Table = toml::from_str(source).map_err(|e| malformed(source, &e))?;
        if !only_tables(&table) {
            return Err(Refusal::new(
                "config_malformed",
                "upstreams, tools, args의 항목은 테이블이어야 합니다",
            ));
        }
        if raw.version != 1 {
            return Err(Refusal::new("config_version", "version은 1만 받습니다"));
        }

        if raw.upstreams.is_empty() {
            return Err(Refusal::new("config_upstream", "상류가 없습니다"));
        }
        let mut upstreams = BTreeMap::new();
        for (name, raw) in raw.upstreams {
            let bad = |why: &str| Refusal::new("config_upstream", format!("{name}: {why}"));
            if !is_name(&name) {
                return Err(Refusal::new(
                    "config_upstream",
                    "상류 이름 규칙에 맞지 않습니다",
                ));
            }
            if !is_base_url(&raw.base_url) {
                return Err(bad("base_url 규칙에 맞지 않습니다"));
            }
            if !Path::new(&raw.token_file).is_absolute() {
                return Err(bad("token_file은 절대 경로여야 합니다"));
            }
            if !(1..=128).contains(&raw.accept.len())
                || !raw.accept.bytes().all(|b| b.is_ascii_graphic())
            {
                return Err(bad("accept 규칙에 맞지 않습니다"));
            }
            upstreams.insert(
                name,
                Upstream {
                    base_url: raw.base_url,
                    token_file: PathBuf::from(raw.token_file),
                    accept: raw.accept,
                },
            );
        }

        if raw.tools.is_empty() {
            return Err(Refusal::new("config_tool", "도구가 없습니다"));
        }
        let mut tools = BTreeMap::new();
        for raw in raw.tools {
            if !is_name(&raw.name) {
                return Err(Refusal::new(
                    "config_tool",
                    "도구 이름 규칙에 맞지 않습니다",
                ));
            }
            let name = raw.name.clone();
            let bad = |why: &str| Refusal::new("config_tool", format!("{name}: {why}"));
            if !upstreams.contains_key(&raw.upstream) {
                return Err(bad("없는 상류입니다"));
            }
            let tool = tool(raw).map_err(bad)?;
            if tools.insert(name.clone(), tool).is_some() {
                return Err(bad("도구 이름이 겹칩니다"));
            }
        }
        if let Some(name) = upstreams
            .keys()
            .find(|name| !tools.values().any(|t: &Tool| &t.upstream == *name))
        {
            return Err(Refusal::new(
                "config_upstream",
                format!("{name}: 쓰는 도구가 없습니다"),
            ));
        }
        Ok(Config { upstreams, tools })
    }

    pub(super) fn tool(&self, name: &str) -> Option<(&str, &Tool)> {
        self.tools
            .get_key_value(name)
            .map(|(name, tool)| (name.as_str(), tool))
    }

    /// `parse`가 도구의 상류가 있는 이름인지 확인했다.
    pub(super) fn upstream(&self, tool: &Tool) -> &Upstream {
        &self.upstreams[&tool.upstream]
    }

    pub(super) fn token_files(&self) -> impl Iterator<Item = (&str, &Path)> {
        self.upstreams
            .iter()
            .map(|(name, u)| (name.as_str(), u.token_file.as_path()))
    }
}

fn tool(raw: RawTool) -> Result<Tool, &'static str> {
    let mut args = BTreeMap::new();
    for (name, arg) in raw.args {
        if !is_name(&name) {
            return Err("인자 이름 규칙에 맞지 않습니다");
        }
        let arg = match arg {
            RawArg::OneOf { values } => {
                let distinct: BTreeSet<&String> = values.iter().collect();
                if !(1..=256).contains(&values.len()) || distinct.len() != values.len() {
                    return Err("one_of.values는 서로 다른 값 1~256개여야 합니다");
                }
                if !values.iter().all(|v| v.split('/').all(is_segment)) {
                    return Err("one_of.values의 값이 조각 규칙에 맞지 않습니다");
                }
                Arg::OneOf(values)
            }
            RawArg::Integer { min, max } => {
                if !(0 <= min && min <= max && max <= MAX_INTEGER) {
                    return Err("integer의 범위가 올바르지 않습니다");
                }
                Arg::Integer {
                    min: min.unsigned_abs(),
                    max: max.unsigned_abs(),
                }
            }
            RawArg::Segment {} => Arg::Segment,
        };
        args.insert(name, arg);
    }

    let rest = raw
        .path
        .strip_prefix('/')
        .filter(|_| raw.path.len() <= 1024)
        .ok_or("path는 `/`로 시작하는 1024바이트 이하여야 합니다")?;
    let mut used = BTreeSet::new();
    let mut path = Vec::new();
    for part in rest.split('/') {
        let placeholder = part.strip_prefix('{').and_then(|p| p.strip_suffix('}'));
        path.push(match placeholder {
            Some(name) => {
                if !args.contains_key(name) || !used.insert(name) {
                    return Err("path의 자리표시자가 args와 맞지 않습니다");
                }
                Part::Arg(name.to_owned())
            }
            None if is_literal(part) => Part::Literal(part.to_owned()),
            None => return Err("path의 조각이 규칙에 맞지 않습니다"),
        });
    }
    if used.len() != args.len() {
        return Err("path에 쓰지 않은 인자가 있습니다");
    }
    Ok(Tool {
        upstream: raw.upstream,
        path,
        args,
    })
}

fn is_name(name: &str) -> bool {
    name.len() <= 64
        && name.starts_with(|c: char| c.is_ascii_lowercase())
        && name
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_')
}

/// 설정 `path`의 글자 조각.
fn is_literal(part: &str) -> bool {
    !matches!(part, "" | "." | "..")
        && part
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"._~-".contains(&b))
}

/// 인자에서 오는 조각.
fn is_segment(part: &str) -> bool {
    part.len() <= 128 && !part.contains('~') && is_literal(part)
}

/// `https://<호스트>[:포트]` 또는 `http://127.0.0.1:<포트>`.
fn is_base_url(url: &str) -> bool {
    let port_ok = |port: &str| {
        !port.starts_with('0')
            && port.bytes().all(|b| b.is_ascii_digit())
            && port.parse::<u16>().is_ok()
    };
    if let Some(port) = url.strip_prefix("http://127.0.0.1:") {
        return port_ok(port);
    }
    let Some(authority) = url.strip_prefix("https://") else {
        return false;
    };
    let (host, port) = match authority.split_once(':') {
        Some((host, port)) => (host, Some(port)),
        None => (authority, None),
    };
    port.is_none_or(port_ok)
        && host.len() <= 253
        && host.split('.').all(|label| {
            !label.is_empty()
                && label
                    .bytes()
                    .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
        })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    const EXAMPLE: &str = include_str!("../../testdata/proxy/proxy.toml");

    fn edited(from: &str, to: &str) -> String {
        assert!(EXAMPLE.contains(from), "{from}");
        EXAMPLE.replacen(from, to, 1)
    }

    fn code(source: &str) -> &'static str {
        Config::parse(source.as_bytes()).unwrap_err().code
    }

    #[test]
    fn example_file_parses() {
        let config = Config::parse(EXAMPLE.as_bytes()).unwrap();
        let (_, tool) = config.tool("github_get_issue").unwrap();
        assert_eq!(config.upstream(tool).base_url, "https://api.github.com");
        let args = json!({"repo": "example-org/example-repo", "number": 16});
        assert_eq!(
            tool.path(args.as_object().unwrap()).unwrap(),
            "/repos/example-org/example-repo/issues/16"
        );
    }

    #[test]
    fn method_field_is_rejected() {
        let source = edited(
            "upstream = \"github\"",
            "upstream = \"github\"\nmethod = \"DELETE\"",
        );
        assert_eq!(code(&source), "config_malformed");
    }

    #[test]
    fn args_outside_rules_are_refused() {
        let source = edited("kind = \"integer\"\nmin = 1", "kind = \"integer\"\nmin = 5")
            .replace("max = 9007199254740991", "max = 10")
            .replace(
                "path = \"/repos/{repo}/issues/{number}\"",
                "path = \"/repos/{repo}/issues/{number}/{ref}\"",
            )
            + "\n[tools.args.ref]\nkind = \"segment\"\n";
        let config = Config::parse(source.as_bytes()).unwrap();
        let (_, tool) = config.tool("github_get_issue").unwrap();
        let path = |repo: Value, number: Value, reference: Value| {
            let args = json!({"repo": repo, "number": number, "ref": reference});
            tool.path(args.as_object().unwrap())
        };
        let repo = || json!("example-org/example-repo");
        for number in [5, 10] {
            assert!(path(repo(), json!(number), json!("main")).is_some());
        }
        for bad in [
            json!("example-org/other"),
            json!("Example-org/example-repo"),
            json!(1),
        ] {
            assert_eq!(path(bad.clone(), json!(5), json!("main")), None, "{bad}");
        }
        for bad in [
            json!(4),
            json!(11),
            json!(-5),
            json!("5"),
            json!(5.0),
            json!(null),
        ] {
            assert_eq!(path(repo(), bad.clone(), json!("main")), None, "{bad}");
        }
        let long = "a".repeat(129);
        for bad in ["", ".", "..", "a/b", "a~b", "a b", "%2e", long.as_str()] {
            assert_eq!(path(repo(), json!(5), json!(bad)), None, "{bad:?}");
        }
        assert!(path(repo(), json!(5), json!("a".repeat(128))).is_some());
        for args in [
            json!({"repo": repo(), "number": 5}),
            json!({"repo": repo(), "number": 5, "ref": "main", "extra": 1}),
            json!({"repo": repo(), "number": 5, "other": "main"}),
        ] {
            assert_eq!(tool.path(args.as_object().unwrap()), None, "{args}");
        }
    }

    #[test]
    fn path_template_rules() {
        let template = "path = \"/repos/{repo}/issues/{number}\"";
        for bad in [
            "repos/{repo}/{number}",
            "/repos//{repo}/{number}",
            "/repos/{repo}/{number}/",
            "/./{repo}/{number}",
            "/../{repo}/{number}",
            "/a%2f/{repo}/{number}",
            "/a?x/{repo}/{number}",
            "/a#x/{repo}/{number}",
            "/a b/{repo}/{number}",
            "/{repo}.json/{number}",
            "/{repo}/{number}/{repo}",
            "/{repo}/{number}/{other}",
            "/{repo}",
        ] {
            let source = edited(template, &format!("path = \"{bad}\""));
            assert_eq!(code(&source), "config_tool", "{bad}");
        }
        let long = format!("path = \"/{}/{{repo}}/{{number}}\"", "a".repeat(1024));
        assert_eq!(code(&edited(template, &long)), "config_tool");

        let value = "values = [\"example-org/example-repo\"]";
        for bad in [
            "[]",
            "[\"\"]",
            "[\"a/../b\"]",
            "[\"a//b\"]",
            "[\"/a\"]",
            "[\"a?b\"]",
            "[\"a~b\"]",
            "[\"a\", \"a\"]",
        ] {
            let source = edited(value, &format!("values = {bad}"));
            assert_eq!(code(&source), "config_tool", "{bad}");
        }
    }

    #[test]
    fn base_url_rules() {
        let from = "https://api.github.com";
        for good in ["https://example.com:8443", "http://127.0.0.1:1"] {
            assert!(
                Config::parse(edited(from, good).as_bytes()).is_ok(),
                "{good}"
            );
        }
        for bad in [
            "http://example.com",
            "http://localhost:1",
            "http://127.0.0.1",
            "http://127.0.0.1:0",
            "http://127.0.0.1:1@example.com",
            "https://u@example.com",
            "https://example.com/",
            "https://example.com/api",
            "https://example.com?x",
            "https://Example.com",
            "https://",
            "ftp://example.com",
        ] {
            assert_eq!(code(&edited(from, bad)), "config_upstream", "{bad}");
        }
    }

    #[test]
    fn malformed_config_is_rejected() {
        let missing = edited("accept = \"application/vnd.github+json\"\n", "");
        assert_eq!(code(&missing), "config_malformed");
        for (from, to) in [
            ("version = 1", "version = 1\nextra = 1"),
            ("accept =", "extra = 1\naccept ="),
            ("name =", "extra = 1\nname ="),
            ("kind = \"one_of\"", "kind = \"one_of\"\nextra = 1"),
            ("kind = \"integer\"", "kind = \"integer\"\nextra = 1"),
            ("kind = \"one_of\"", "kind = \"segment\""),
            ("kind = \"integer\"", "kind = \"other\""),
        ] {
            assert_eq!(code(&edited(from, to)), "config_malformed", "{to}");
        }
        let segment = edited(
            "kind = \"one_of\"\nvalues = [\"example-org/example-repo\"]",
            "kind = \"segment\"\nextra = 1",
        );
        assert_eq!(code(&segment), "config_malformed");

        let upstream_array = r#"version = 1
upstreams = { github = ["https://api.github.com", "/t", "a/b"] }
[[tools]]
name = "a"
upstream = "github"
path = "/a"
args = {}
"#;
        assert_eq!(code(upstream_array), "config_malformed");
        let arg_array = edited(
            "[tools.args.number]\nkind = \"integer\"\nmin = 1\nmax = 9007199254740991",
            "",
        )
        .replace(
            "[tools.args.repo]",
            "[tools.args]\nnumber = [\"integer\", 1, 2]\n[tools.args.repo]",
        );
        assert_eq!(code(&arg_array), "config_malformed");

        let tool = &EXAMPLE[EXAMPLE.find("[[tools]]").unwrap()..];
        assert_eq!(code(&format!("{EXAMPLE}\n{tool}")), "config_tool");
        assert_eq!(
            code(&edited("upstream = \"github\"", "upstream = \"none\"")),
            "config_tool"
        );
        let unused = edited(
            "[[tools]]",
            "[upstreams.other]\nbase_url = \"https://example.com\"\ntoken_file = \"/t\"\naccept = \"a/b\"\n\n[[tools]]",
        );
        assert_eq!(code(&unused), "config_upstream");
        assert_eq!(
            code(&edited("version = 1", "version = 2")),
            "config_version"
        );
        for (from, to) in [
            ("min = 1", "min = -1"),
            ("min = 1", "min = 2\nmax = 1 #"),
            ("max = 9007199254740991", "max = 9007199254740992"),
            ("[tools.args.number]", "[tools.args.Number]"),
            ("name = \"github_get_issue\"", "name = \"Bad\""),
        ] {
            let source = edited(from, to).replace("max = 1 #\nmax = 9007199254740991", "max = 1");
            assert_eq!(code(&source), "config_tool", "{to}");
        }
        for (from, to) in [
            ("/run/bot-guard/github-read-token", "relative"),
            ("application/vnd.github+json", "a b"),
        ] {
            assert_eq!(code(&edited(from, to)), "config_upstream", "{to}");
        }
        let large = format!("{EXAMPLE}#{}", "a".repeat(65537 - EXAMPLE.len() - 1));
        assert_eq!(large.len(), 65537);
        assert_eq!(code(&large), "config_too_large");
        assert!(Config::parse(&large.as_bytes()[..65536]).is_ok());
    }

    #[test]
    fn error_does_not_echo_source() {
        let secret = "ghs_FAKEFAKEFAKEFAKE";
        for source in [
            edited("accept =", &format!("token = \"{secret}\"\naccept =")),
            edited("accept =", &format!("token = \"{secret}\naccept =")),
        ] {
            let refusal = Config::parse(source.as_bytes()).unwrap_err();
            assert_eq!(refusal.code, "config_malformed");
            assert!(!refusal.to_string().contains(secret), "{refusal}");
        }
    }
}
