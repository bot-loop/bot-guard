//! 설정 파일 해석, 값 규칙, 경로 만들기. 기본값을 두지 않고 하나라도 어긋나면 거부한다.

use std::collections::{BTreeMap, BTreeSet};
use std::io::Read;
use std::ops::RangeInclusive;
use std::path::{Path, PathBuf};

use serde::Deserialize;
use serde_json::{Map, Value, json};

use super::allow::{self, Endpoint, is_segment};
use crate::parse_error::{self, nth};
use crate::sandbox::Refusal;

const MAX_CONFIG_BYTES: usize = 65536;
const MAX_FILE_PATH_BYTES: usize = 1024;
const MAX_DESCRIPTION_BYTES: usize = 512;
/// JSON 정수를 손실 없이 주고받는 상한(2^53 - 1).
const MAX_INTEGER: i64 = 9_007_199_254_740_991;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawConfig {
    version: i64,
    limits: RawLimits,
    upstreams: BTreeMap<String, RawUpstream>,
    tools: Vec<RawTool>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawLimits {
    body_bytes: i64,
    calls_per_minute: i64,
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
    description: String,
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
    FilePath {},
}

/// 값 규칙까지 통과한 설정.
#[derive(Debug)]
pub struct Config {
    pub(super) limits: Limits,
    upstreams: BTreeMap<String, Upstream>,
    tools: BTreeMap<String, Tool>,
}

/// 모든 도구와 호출자가 함께 쓰는 상한.
#[derive(Debug)]
pub(super) struct Limits {
    /// 호출자에게 주는 본문의 바이트. JSON으로 감싸기 전 길이.
    pub(super) body_bytes: usize,
    pub(super) calls_per_minute: usize,
}

#[derive(Debug)]
pub(super) struct Upstream {
    pub(super) base_url: String,
    pub(super) token_file: PathBuf,
    pub(super) accept: String,
}

#[derive(Debug)]
pub(super) struct Tool {
    /// 설정을 쓰는 사람이 적은 글. 에이전트가 도구를 고를 때 읽는다.
    pub(super) description: String,
    pub(super) upstream: String,
    pub(super) endpoint: &'static Endpoint,
    path: Vec<Part>,
    query: Vec<(String, Part)>,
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
    FilePath,
}

impl Arg {
    /// 경로나 쿼리에 넣을 문자열. 규칙에 맞지 않으면 None.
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
            Arg::FilePath => value
                .as_str()
                .filter(|v| v.len() <= MAX_FILE_PATH_BYTES && v.split('/').all(is_segment))
                .map(str::to_owned),
        }
    }

    /// 호출자에게 주는 안내. 판정은 `accept`가 한다.
    fn schema(&self) -> Value {
        match self {
            Arg::OneOf(values) => json!({ "type": "string", "enum": values }),
            Arg::Integer { min, max } => {
                json!({ "type": "integer", "minimum": min, "maximum": max })
            }
            Arg::Segment => json!({ "type": "string", "pattern": "^[A-Za-z0-9._-]{1,128}$" }),
            Arg::FilePath => json!({
                "type": "string",
                "maxLength": MAX_FILE_PATH_BYTES,
                "pattern": "^[A-Za-z0-9._-]+(/[A-Za-z0-9._-]+)*$",
            }),
        }
    }
}

impl Tool {
    /// 인자의 JSON Schema(2020-12).
    pub(super) fn input_schema(&self) -> Value {
        let properties: Map<String, Value> = self
            .args
            .iter()
            .map(|(name, arg)| (name.clone(), arg.schema()))
            .collect();
        let required: Vec<&String> = self.args.keys().collect();
        json!({
            "type": "object",
            "properties": properties,
            "required": required,
            "additionalProperties": false,
        })
    }

    /// 인자를 검사하고 경로와 쿼리를 만든다. 규칙에 맞지 않으면 None.
    pub(super) fn path(&self, args: &Map<String, Value>) -> Option<String> {
        if args.len() != self.args.len() {
            return None;
        }
        let text = |part: &Part| match part {
            Part::Literal(text) => Some(text.clone()),
            Part::Arg(name) => self.args.get(name)?.accept(args.get(name)?),
        };
        let mut target = String::new();
        for part in &self.path {
            target.push('/');
            target.push_str(&text(part)?);
        }
        for (i, (key, part)) in self.query.iter().enumerate() {
            target.push(if i == 0 { '?' } else { '&' });
            target.push_str(key);
            target.push('=');
            target.push_str(&text(part)?);
        }
        // 인자 검사에 빈틈이 있어도 표의 모양이 아닌 대상은 보내지 않는다
        self.endpoint.admits(&target).then_some(target)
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

fn malformed(source: &str, error: &toml::de::Error) -> Refusal {
    Refusal::new(
        "config_malformed",
        parse_error::describe("프록시 설정", source, error),
    )
}

/// serde는 필드 순서대로 담은 배열도 구조체로 해석해 필드 이름 검사를 건너뛴다.
fn only_tables(table: &toml::Table) -> bool {
    let limits = table.get("limits").is_some_and(toml::Value::is_table);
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
    limits && upstreams && tools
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
                "limits와 upstreams, tools, args의 항목은 테이블이어야 합니다",
            ));
        }
        if raw.version != 1 {
            return Err(Refusal::new("config_version", "version은 1만 받습니다"));
        }
        let limits = limits(&raw.limits)?;

        if raw.upstreams.is_empty() {
            return Err(Refusal::new("config_upstream", "상류가 없습니다"));
        }
        let mut upstreams = BTreeMap::new();
        // 토큰을 이름 자리에 적었을 수 있어 이름 대신 자리를 적는다
        for (i, (name, raw)) in raw.upstreams.into_iter().enumerate() {
            let bad = |why: &str| bad_upstream(i, why);
            if !is_name(&name) {
                return Err(bad("상류 이름 규칙에 맞지 않습니다"));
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
        for (i, raw) in raw.tools.into_iter().enumerate() {
            let bad =
                |why: &str| Refusal::new("config_tool", format!("{}: {why}", nth("tools", i)));
            if !is_name(&raw.name) {
                return Err(bad("도구 이름 규칙에 맞지 않습니다"));
            }
            let name = raw.name.clone();
            let Some(upstream) = upstreams.get(&raw.upstream) else {
                return Err(bad("없는 상류입니다"));
            };
            let tool = tool(raw).map_err(bad)?;
            if tool.endpoint.raw_only && upstream.accept != allow::RAW {
                return Err(bad("파일 조회 상류의 accept는 원문 형식이어야 합니다"));
            }
            if tools.insert(name, tool).is_some() {
                return Err(bad("도구 이름이 겹칩니다"));
            }
        }
        if let Some(i) = upstreams
            .keys()
            .position(|name| !tools.values().any(|t: &Tool| &t.upstream == name))
        {
            return Err(bad_upstream(i, "쓰는 도구가 없습니다"));
        }
        Ok(Config {
            limits,
            upstreams,
            tools,
        })
    }

    pub(super) fn tool(&self, name: &str) -> Option<(&str, &Tool)> {
        self.tools
            .get_key_value(name)
            .map(|(name, tool)| (name.as_str(), tool))
    }

    /// 이름순.
    pub(super) fn tools(&self) -> impl Iterator<Item = (&str, &Tool)> {
        self.tools.iter().map(|(name, tool)| (name.as_str(), tool))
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

/// `i`는 이름순. 해석한 표에는 파일에 적은 순서가 남지 않는다.
fn bad_upstream(i: usize, why: &str) -> Refusal {
    Refusal::new(
        "config_upstream",
        format!("{}: {why}", nth("upstreams 이름순", i)),
    )
}

fn limits(raw: &RawLimits) -> Result<Limits, Refusal> {
    let within = |name: &str, value: i64, range: RangeInclusive<usize>| {
        usize::try_from(value)
            .ok()
            .filter(|value| range.contains(value))
            .ok_or_else(|| {
                let (min, max) = range.into_inner();
                Refusal::new("config_limits", format!("{name}: {min}~{max}만 받습니다"))
            })
    };
    Ok(Limits {
        body_bytes: within("body_bytes", raw.body_bytes, 1024..=1_048_576)?,
        calls_per_minute: within("calls_per_minute", raw.calls_per_minute, 1..=600)?,
    })
}

fn tool(raw: RawTool) -> Result<Tool, &'static str> {
    if !(1..=MAX_DESCRIPTION_BYTES).contains(&raw.description.len())
        || raw.description.contains(char::is_control)
    {
        return Err("description은 제어 문자 없는 1~512바이트여야 합니다");
    }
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
            RawArg::FilePath {} => Arg::FilePath,
        };
        args.insert(name, arg);
    }

    if raw.path.len() > 1024 {
        return Err("path는 1024바이트 이하여야 합니다");
    }
    let (template, pairs) = match raw.path.split_once('?') {
        Some((template, pairs)) => (template, Some(pairs)),
        None => (raw.path.as_str(), None),
    };
    let endpoint = allow::find(template).ok_or("path가 허용 표에 없습니다")?;

    let mut used = BTreeSet::new();
    let mut take = |name: &str, fits: fn(&str, &Arg) -> bool| {
        let arg = args
            .get(name)
            .filter(|_| used.insert(name.to_owned()))
            .ok_or("path의 자리표시자가 args와 맞지 않습니다")?;
        if !fits(name, arg) {
            return Err("인자의 kind나 값이 자리와 맞지 않습니다");
        }
        Ok(Part::Arg(name.to_owned()))
    };
    // 글자 조각은 표와 같은 글자이거나 질의 이름이라 더 볼 것이 없다
    let path = template
        .split('/')
        .skip(1)
        .map(|part| match placeholder(part) {
            Some(name) => take(name, fits_path),
            None => Ok(Part::Literal(part.to_owned())),
        })
        .collect::<Result<Vec<_>, _>>()?;

    let mut keys = BTreeSet::new();
    let mut query = Vec::new();
    for pair in pairs.into_iter().flat_map(|pairs| pairs.split('&')) {
        let (key, value) = pair.split_once('=').ok_or("쿼리는 `키=값`이어야 합니다")?;
        if !endpoint.allows_key(key) || !keys.insert(key) {
            return Err("허용하지 않거나 겹친 쿼리 키입니다");
        }
        let part = match placeholder(value) {
            Some(name) => take(name, |_, arg| fits_query(arg))?,
            None if is_segment(value) => Part::Literal(value.to_owned()),
            None => return Err("쿼리 값이 조각 규칙에 맞지 않습니다"),
        };
        query.push((key.to_owned(), part));
    }
    if used.len() != args.len() {
        return Err("path에 쓰지 않은 인자가 있습니다");
    }
    Ok(Tool {
        description: raw.description,
        upstream: raw.upstream,
        endpoint,
        path,
        query,
        args,
    })
}

fn placeholder(part: &str) -> Option<&str> {
    part.strip_prefix('{')?.strip_suffix('}')
}

/// 경로 자리표시자가 받는 인자인지 본다. `{repo}`의 목록이 허용 저장소 목록이다.
fn fits_path(slot: &str, arg: &Arg) -> bool {
    match slot {
        "repo" => {
            matches!(arg, Arg::OneOf(values) if values.iter().all(|v| v.split('/').count() == 2))
        }
        "number" => matches!(arg, Arg::Integer { min: 1.., .. }),
        "path" => matches!(arg, Arg::FilePath | Arg::OneOf(_)),
        "ref" => !matches!(arg, Arg::Integer { .. }) && fits_query(arg),
        _ => false,
    }
}

fn fits_query(arg: &Arg) -> bool {
    match arg {
        Arg::Integer { .. } | Arg::Segment => true,
        Arg::OneOf(values) => values.iter().all(|v| !v.contains('/')),
        Arg::FilePath => false,
    }
}

fn is_name(name: &str) -> bool {
    name.len() <= 64
        && name.starts_with(|c: char| c.is_ascii_lowercase())
        && name
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_')
}

/// `https://<호스트>[:포트]` 또는 `http://127.0.0.1:<포트>`.
pub(crate) fn is_base_url(url: &str) -> bool {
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
                "path = \"/repos/{repo}/git/trees/{ref}?recursive={number}\"",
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

    fn github() -> Config {
        Config::parse(include_bytes!("../../testdata/proxy/github.toml")).unwrap()
    }

    /// 상류 하나와 도구 하나인 설정. `args`는 `[tools.args]` 아래의 줄.
    fn tool_config(accept: &str, path: &str, args: &str) -> String {
        format!(
            "version = 1\n[limits]\nbody_bytes = 1024\ncalls_per_minute = 1\n\
             [upstreams.up]\nbase_url = \"https://example.com\"\n\
             token_file = \"/t\"\naccept = \"{accept}\"\n[[tools]]\nname = \"t\"\n\
             description = \"d\"\nupstream = \"up\"\npath = \"{path}\"\n[tools.args]\n{args}"
        )
    }

    fn result(accept: &str, path: &str, args: &str) -> Result<(), &'static str> {
        Config::parse(tool_config(accept, path, args).as_bytes())
            .map(|_| ())
            .map_err(|refusal| refusal.code)
    }

    const REPO: &str = "repo = { kind = \"one_of\", values = [\"o/r\"] }\n";
    const NUMBER: &str = "number = { kind = \"integer\", min = 1, max = 9 }\n";

    #[test]
    fn github_example_parses() {
        let config = github();
        let repo = "example-org/example-repo";
        let one = json!({"repo": repo, "number": 17});
        let paged = json!({"repo": repo, "number": 17, "page": 2});
        let expected = [
            (
                "list_files",
                json!({"repo": repo, "ref": "main"}),
                "/git/trees/main?recursive=1",
            ),
            (
                "read_file",
                json!({"repo": repo, "path": "src/proxy/mod.rs", "ref": "main"}),
                "/contents/src/proxy/mod.rs?ref=main",
            ),
            ("read_issue", one.clone(), "/issues/17"),
            (
                "read_issue_comments",
                paged.clone(),
                "/issues/17/comments?per_page=30&page=2",
            ),
            ("read_pull_request", one.clone(), "/pulls/17"),
            (
                "read_pull_request_comments",
                paged.clone(),
                "/pulls/17/comments?per_page=30&page=2",
            ),
            ("read_pull_request_diff", one, "/pulls/17"),
            (
                "read_pull_request_files",
                paged.clone(),
                "/pulls/17/files?per_page=30&page=2",
            ),
            (
                "read_pull_request_reviews",
                paged,
                "/pulls/17/reviews?per_page=30&page=2",
            ),
        ];
        let names: Vec<&str> = config.tools.keys().map(String::as_str).collect();
        assert_eq!(names, expected.each_ref().map(|(name, _, _)| *name));
        for (name, args, target) in expected {
            let (_, tool) = config.tool(name).unwrap();
            assert_eq!(
                tool.path(args.as_object().unwrap()),
                Some(format!("/repos/{repo}{target}")),
                "{name}"
            );
        }
        let accept = |name| &config.upstream(config.tool(name).unwrap().1).accept;
        assert_eq!(accept("read_file"), allow::RAW);
        assert_eq!(
            accept("read_pull_request_diff"),
            "application/vnd.github.diff"
        );
    }

    #[test]
    fn paths_outside_table_are_refused() {
        // 인자는 자리표시자에 맞춰 두어 표 대조만 거부 이유가 되게 한다
        for path in [
            "/search/issues",
            "/search/code",
            "/graphql",
            "/api/graphql",
            "/v1/query",
            "/v1/queries",
            "/v1/queries/{query}",
            "/v1/queries/a/b",
            "/v1/queries/A",
            "/repos/{repo}",
            "/repos/{repo}/issues",
            "/repos/{owner}/{name}/issues/{number}",
            "/repos/{repo}/issues/{number}/",
            "/REPOS/{repo}/issues/{number}",
            "/repos/o/r/issues/{number}",
            "/api/v3/v1/queries/a",
            "/api/v1/query",
        ] {
            let args: String = [
                ("{repo}", REPO),
                ("{number}", NUMBER),
                ("{query}", "query = { kind = \"segment\" }\n"),
                ("{owner}", "owner = { kind = \"segment\" }\n"),
                ("{name}", "name = { kind = \"segment\" }\n"),
            ]
            .iter()
            .filter(|(slot, _)| path.contains(slot))
            .map(|(_, line)| *line)
            .collect();
            let refusal = Config::parse(tool_config("a/b", path, &args).as_bytes()).unwrap_err();
            assert_eq!(refusal.code, "config_tool", "{path}");
            assert!(refusal.to_string().contains("허용 표"), "{path}: {refusal}");
        }
        assert_eq!(result("a/b", "/v1/queries/a", ""), Ok(()));
    }

    #[test]
    fn enterprise_prefix() {
        let source = tool_config(
            "a/b",
            "/api/v3/repos/{repo}/issues/{number}",
            &format!("{REPO}{NUMBER}"),
        );
        let config = Config::parse(source.as_bytes()).unwrap();
        let args = json!({"repo": "o/r", "number": 7});
        assert_eq!(
            config
                .tool("t")
                .unwrap()
                .1
                .path(args.as_object().unwrap())
                .unwrap(),
            "/api/v3/repos/o/r/issues/7"
        );
    }

    #[test]
    fn placeholder_kinds() {
        const SEGMENT: &str = "{ kind = \"segment\" }";
        const FILE: &str = "{ kind = \"file_path\" }";
        const INTEGER: &str = "{ kind = \"integer\", min = 1, max = 9 }";
        const ZERO: &str = "{ kind = \"integer\", min = 0, max = 9 }";
        const ONE: &str = "{ kind = \"one_of\", values = [\"a\"] }";
        const TWO: &str = "{ kind = \"one_of\", values = [\"a/b\"] }";
        const THREE: &str = "{ kind = \"one_of\", values = [\"a/b/c\"] }";
        const MIXED: &str = "{ kind = \"one_of\", values = [\"a/b\", \"a\"] }";
        const ALL: [&str; 8] = [SEGMENT, FILE, INTEGER, ZERO, ONE, TWO, THREE, MIXED];
        for (name, path, others, good) in [
            (
                "repo",
                "/repos/{repo}/issues/{number}",
                NUMBER.to_owned(),
                &[TWO][..],
            ),
            (
                "number",
                "/repos/{repo}/issues/{number}",
                REPO.to_owned(),
                &[INTEGER],
            ),
            (
                "path",
                "/repos/{repo}/contents/{path}",
                REPO.to_owned(),
                &[FILE, ONE, TWO, THREE, MIXED],
            ),
            (
                "ref",
                "/repos/{repo}/git/trees/{ref}",
                REPO.to_owned(),
                &[SEGMENT, ONE],
            ),
            // 쿼리 값은 이름이 `repo`여도 쿼리 자리의 규칙을 따른다
            (
                "repo",
                "/v1/queries/a?since={repo}",
                String::new(),
                &[SEGMENT, INTEGER, ZERO, ONE],
            ),
        ] {
            for kind in ALL {
                let expected = if good.contains(&kind) {
                    Ok(())
                } else {
                    Err("config_tool")
                };
                let args = format!("{others}{name} = {kind}\n");
                assert_eq!(result(allow::RAW, path, &args), expected, "{path} {args}");
            }
        }

        let issue = "/repos/{repo}/issues/{number}";
        assert_eq!(result("a/b", issue, REPO), Err("config_tool"));
        let unused = format!("{REPO}{NUMBER}extra = {SEGMENT}\n");
        assert_eq!(result("a/b", issue, &unused), Err("config_tool"));
        let extra_field = format!("{REPO}path = {{ kind = \"file_path\", max = 1 }}\n");
        assert_eq!(
            result(allow::RAW, "/repos/{repo}/contents/{path}", &extra_field),
            Err("config_malformed")
        );
    }

    #[test]
    fn query_rules() {
        let since = "since = { kind = \"segment\" }\n";
        for (path, args) in [
            ("/v1/queries/a?since={since}", since),
            ("/v1/queries/a?x={since}&by_team=a.b-c_D", since),
        ] {
            assert_eq!(result("a/b", path, args), Ok(()), "{path}");
        }
        for (path, args) in [
            ("/v1/queries/a?", ""),
            ("/v1/queries/a?since", ""),
            ("/v1/queries/a?since=", ""),
            ("/v1/queries/a?=1", ""),
            ("/v1/queries/a?since=1&", ""),
            ("/v1/queries/a?since=1&since=2", ""),
            ("/v1/queries/a?since=1?x=2", ""),
            ("/v1/queries/a?Since=1", ""),
            ("/v1/queries/a?since-day=1", ""),
            ("/v1/queries/a?since=a%20b", ""),
            ("/v1/queries/a?since=a/b", ""),
            ("/v1/queries/a?since=..", ""),
            ("/v1/queries/a?since=1#x", ""),
            ("/v1/queries/a?since=x{since}", since),
            ("/v1/queries/a?{since}=1", since),
            ("/v1/queries/a?since={other}", since),
            ("/v1/queries/a?since={since}&until={since}", since),
        ] {
            assert_eq!(result("a/b", path, args), Err("config_tool"), "{path}");
        }

        let args = format!("{REPO}{NUMBER}");
        let files = "/repos/{repo}/pulls/{number}/files";
        for (query, expected) in [
            ("?per_page=30&page=1", Ok(())),
            ("?page=1", Ok(())),
            ("?per_page=30&per_page=100", Err("config_tool")),
            ("?ref=main", Err("config_tool")),
        ] {
            let path = format!("{files}{query}");
            assert_eq!(result("a/b", &path, &args), expected, "{path}");
        }
        let issue = "/repos/{repo}/issues/{number}?page=1";
        assert_eq!(result("a/b", issue, &args), Err("config_tool"));

        let pairs = |last: usize| {
            let mut path = "/v1/queries/a?".to_owned();
            for i in 0..7 {
                path += &format!("k{i}={}&", "a".repeat(128));
            }
            path += "z=";
            path + &"a".repeat(last)
        };
        let fill = 1024 - pairs(0).len();
        assert!(fill < 128);
        assert_eq!(result("a/b", &pairs(fill), ""), Ok(()));
        assert_eq!(result("a/b", &pairs(fill + 1), ""), Err("config_tool"));
    }

    #[test]
    fn contents_needs_raw_accept() {
        let args = format!("{REPO}path = {{ kind = \"file_path\" }}\n");
        let path = "/repos/{repo}/contents/{path}";
        assert_eq!(result(allow::RAW, path, &args), Ok(()));
        for accept in [
            "application/vnd.github+json",
            "application/vnd.github.raw",
            "application/vnd.github.object+json",
        ] {
            assert_eq!(result(accept, path, &args), Err("config_tool"), "{accept}");
        }
    }

    #[test]
    fn file_path_rules() {
        let accept = |value: Value| Arg::FilePath.accept(&value);
        let max = "a/".repeat(511) + "aa";
        assert_eq!(max.len(), 1024);
        for good in ["a", ".github/workflows/ci.yml", max.as_str()] {
            assert_eq!(accept(json!(good)).as_deref(), Some(good));
        }
        let long = format!("{max}a");
        for bad in [
            "", "/", "/a", "a/", "a//b", ".", "..", "../a", "a/./b", "a/../b", "%2e%2e/a", "a~b",
            "a b", "a?b", "a#b", "@types/a", "[id]", "가", &long,
        ] {
            assert_eq!(accept(json!(bad)), None, "{bad}");
        }
        assert_eq!(accept(json!(1)), None);
    }

    #[test]
    fn built_target_is_checked_again() {
        let tool = |value: &str| Tool {
            description: "d".into(),
            upstream: "up".into(),
            endpoint: allow::find("/repos/{repo}/contents/{path}").unwrap(),
            path: ["repos", "o", "r", "contents"]
                .map(|text| Part::Literal(text.into()))
                .into_iter()
                .chain([Part::Arg("path".into())])
                .collect(),
            query: Vec::new(),
            args: BTreeMap::from([("path".into(), Arg::OneOf(vec![value.into()]))]),
        };
        let build = |value: &str| {
            let args = json!({ "path": value });
            tool(value).path(args.as_object().unwrap())
        };
        assert_eq!(build("a/b").as_deref(), Some("/repos/o/r/contents/a/b"));
        assert_eq!(build("a/../b"), None);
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
limits = { body_bytes = 1024, calls_per_minute = 1 }
upstreams = { github = ["https://api.github.com", "/t", "a/b"] }
[[tools]]
name = "a"
description = "d"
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
    fn limits_rules() {
        let body = "body_bytes = 49152";
        let calls = "calls_per_minute = 60";
        for (from, to) in [
            (body, "body_bytes = 1024"),
            (body, "body_bytes = 1048576"),
            (calls, "calls_per_minute = 1"),
            (calls, "calls_per_minute = 600"),
        ] {
            assert!(Config::parse(edited(from, to).as_bytes()).is_ok(), "{to}");
        }
        for (from, to, expected) in [
            (body, "body_bytes = 1023", "config_limits"),
            (body, "body_bytes = 1048577", "config_limits"),
            (body, "body_bytes = -1", "config_limits"),
            (body, "body_bytes = \"49152\"", "config_malformed"),
            (body, "", "config_malformed"),
            (calls, "calls_per_minute = 0", "config_limits"),
            (calls, "calls_per_minute = 601", "config_limits"),
            (calls, "", "config_malformed"),
            (
                calls,
                "calls_per_minute = 60\nburst = 1",
                "config_malformed",
            ),
        ] {
            assert_eq!(code(&edited(from, to)), expected, "{to:?}");
        }
        let table = "[limits]\nbody_bytes = 49152\ncalls_per_minute = 60\n";
        for to in ["", "limits = [1024, 1]\n"] {
            assert_eq!(code(&edited(table, to)), "config_malformed", "{to:?}");
        }
    }

    #[test]
    fn description_rules() {
        let line = EXAMPLE
            .lines()
            .find(|line| line.starts_with("description = "))
            .unwrap();
        let config = |description: &str| {
            Config::parse(edited(line, &format!("description = {description}")).as_bytes())
        };
        let max = "a".repeat(512);
        for good in ["a", "이슈 하나의 제목, 본문, 상태", max.as_str()] {
            let config = config(&format!("\"{good}\"")).unwrap();
            let (_, tool) = config.tool("github_get_issue").unwrap();
            assert_eq!(tool.description, good);
        }
        let over = format!("\"{max}a\"");
        let wide = format!("\"{}\"", "가".repeat(171));
        for bad in [
            "\"\"",
            "\"a\\nb\"",
            "\"a\\tb\"",
            "\"a\\u001bb\"",
            "\"a\\u007fb\"",
            "\"a\\u0085b\"",
            over.as_str(),
            wide.as_str(),
        ] {
            assert_eq!(config(bad).unwrap_err().code, "config_tool", "{bad}");
        }
        assert_eq!(code(&edited(line, "")), "config_malformed");
    }

    #[test]
    fn input_schema_matches_kinds() {
        let config = github();
        let schema = |name: &str| config.tool(name).unwrap().1.input_schema();
        let repo = json!({"type": "string", "enum": ["example-org/example-repo"]});
        let segment = json!({"type": "string", "pattern": "^[A-Za-z0-9._-]{1,128}$"});
        assert_eq!(
            schema("read_file"),
            json!({
                "type": "object",
                "properties": {
                    "repo": repo,
                    "path": {
                        "type": "string",
                        "maxLength": 1024,
                        "pattern": "^[A-Za-z0-9._-]+(/[A-Za-z0-9._-]+)*$",
                    },
                    "ref": segment,
                },
                "required": ["path", "ref", "repo"],
                "additionalProperties": false,
            })
        );
        assert_eq!(
            schema("read_issue"),
            json!({
                "type": "object",
                "properties": {
                    "repo": repo,
                    "number": {"type": "integer", "minimum": 1, "maximum": 9_007_199_254_740_991_i64},
                },
                "required": ["number", "repo"],
                "additionalProperties": false,
            })
        );
        let source = tool_config("a/b", "/v1/queries/a", "");
        let config = Config::parse(source.as_bytes()).unwrap();
        assert_eq!(
            config.tool("t").unwrap().1.input_schema(),
            json!({
                "type": "object",
                "properties": {},
                "required": [],
                "additionalProperties": false,
            })
        );
    }

    const TOKEN: &str = "ghs_FAKEFAKEFAKEFAKE";

    #[test]
    fn parse_error_has_line_and_no_input() {
        for (from, to, kind) in [
            ("accept =", "TOKEN = 1\naccept =", "모르는 키입니다"),
            ("accept =", "token = \"TOKEN\"\naccept =", "모르는 키입니다"),
            (
                "body_bytes = 49152",
                "body_bytes = \"TOKEN\"",
                "값의 타입이 다릅니다",
            ),
            (
                "accept =",
                "token = \"TOKEN\naccept =",
                "문법이나 값이 올바르지 않습니다",
            ),
            (
                "accept =",
                "TOKEN\naccept =",
                "문법이나 값이 올바르지 않습니다",
            ),
        ] {
            let source = edited(from, &to.replace("TOKEN", TOKEN));
            let line = 1 + source.lines().position(|l| l.contains(TOKEN)).unwrap();
            let refusal = Config::parse(source.as_bytes()).unwrap_err();
            assert_eq!(refusal.code, "config_malformed");
            assert_eq!(
                refusal.detail,
                format!("프록시 설정 {line}행: {kind}"),
                "{to}"
            );
        }
        // `kind`로 갈리는 표 안의 오류는 그 표의 머리 줄을 가리킨다
        let head = "[tools.args.number]\nkind = \"integer\"\n";
        let source = edited(head, &format!("{head}{TOKEN} = 1\n"));
        let line = 1 + source
            .lines()
            .position(|l| l == "[tools.args.number]")
            .unwrap();
        let refusal = Config::parse(source.as_bytes()).unwrap_err();
        assert_eq!(
            refusal.detail,
            format!("프록시 설정 {line}행: 모르는 키입니다")
        );
    }

    #[test]
    fn value_error_has_position_and_no_input() {
        // 소문자만 있는 토큰은 이름 규칙을 통과한다
        let name = "ghs_fakefakefakefake";
        let upstream = |name: &str| {
            format!(
                "[upstreams.{name}]\nbase_url = \"https://a.example.com\"\n\
                 token_file = \"/t\"\naccept = \"a\"\n\n[[tools]]\n"
            )
        };
        let bad_url = upstream(name).replace("https:", "ftp:");
        for (from, to, want) in [
            ("[[tools]]\n", upstream(name), "upstreams 이름순 1번째: "),
            ("[[tools]]\n", upstream(TOKEN), "upstreams 이름순 1번째: "),
            ("[[tools]]\n", bad_url, "upstreams 이름순 1번째: "),
            (
                "name = \"github_get_issue\"",
                format!("name = \"{TOKEN}\""),
                "tools 1번째: ",
            ),
            (
                "name = \"github_get_issue\"\ndescription = \"",
                format!("name = \"{name}\"\ndescription = \"\\n"),
                "tools 1번째: ",
            ),
            (
                "upstream = \"github\"",
                format!("upstream = \"{TOKEN}\""),
                "tools 1번째: ",
            ),
        ] {
            let text = Config::parse(edited(from, &to).as_bytes())
                .unwrap_err()
                .to_string();
            assert!(text.contains(want), "{to}: {text}");
            assert!(!text.contains("ghs_"), "{text}");
        }
    }
}
