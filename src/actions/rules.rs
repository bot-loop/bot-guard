//! 정의의 `execute` 단계 규칙. 이름과 뜻은 ontology의 「등록된 규칙 함수」를 따른다.

use std::collections::BTreeMap;

use serde::Deserialize;
use serde::de::DeserializeOwned;
use serde_json::Value;

use super::CheckSpec;
use super::cidr::Cidr;
use super::params::ListRef;
use crate::approval::ParamValue;
use crate::config::{Lists, Window};

/// 특수 대역. IPv4와 IPv6 특수 용도 주소, IPv6 주소 공간의 IANA 등록부에서 옮겼다.
/// 문서용 대역은 넣지 않는다. 근거는 `docs/design/v0.1-executor.md` #4 절.
pub(crate) const SPECIAL: &[(&str, &[&str])] = &[
    (
        "private",
        &["10.0.0.0/8", "172.16.0.0/12", "192.168.0.0/16", "fc00::/7"],
    ),
    ("loopback", &["127.0.0.0/8", "::1/128"]),
    ("link_local", &["169.254.0.0/16", "fe80::/10"]),
    (
        "reserved",
        &[
            "0.0.0.0/8",
            "100.64.0.0/10",
            "192.0.0.0/24",
            "192.88.99.0/24",
            "198.18.0.0/15",
            "224.0.0.0/4",
            "240.0.0.0/4",
            // 유니캐스트로 나눠 주는 2000::/3 밖 전부
            "::/3",
            "4000::/2",
            "8000::/1",
            "2001::/23",
            "2002::/16",
        ],
    ),
];

/// 인자와 설정 목록을 미리 해석한 규칙.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Rule {
    CidrNotIn { param: String, ranges: Vec<Cidr> },
    CidrPrefixMin { param: String, v4: u32, v6: u32 },
    CidrDisjoint { param: String, list: Vec<Cidr> },
    InConfig { param: String, list: Vec<String> },
    OutsideWindow { windows: Vec<Window> },
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RangesArgs {
    param: String,
    ranges: Vec<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct PrefixArgs {
    param: String,
    v4: u32,
    v6: u32,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ListArgs {
    param: String,
    config: ListRef,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct WindowArgs {
    config: ListRef,
}

impl Rule {
    /// 오류는 `ConfigError::BadExec`의 `reason`이다.
    pub fn compile(check: &CheckSpec, lists: &Lists) -> Result<Rule, &'static str> {
        let strings = |list: &ListRef| lists.strings.get(list.name()).ok_or("list_missing");
        match check.rule.as_str() {
            "cidr_not_in" => {
                let RangesArgs { param, ranges } = args(check)?;
                let ranges = special(&ranges).ok_or("rule_args")?;
                Ok(Rule::CidrNotIn { param, ranges })
            }
            "cidr_prefix_min" => {
                let PrefixArgs { param, v4, v6 } = args(check)?;
                if !(1..=32).contains(&v4) || !(1..=128).contains(&v6) {
                    return Err("rule_args");
                }
                Ok(Rule::CidrPrefixMin { param, v4, v6 })
            }
            "cidr_disjoint" => {
                let ListArgs { param, config } = args(check)?;
                let list = strings(&config)?
                    .iter()
                    .map(|s| Cidr::parse(s))
                    .collect::<Option<Vec<_>>>()
                    // 빈 목록은 보호할 대역을 적는 것을 잊은 설정으로 본다.
                    .filter(|list| !list.is_empty())
                    .ok_or("list_value")?;
                Ok(Rule::CidrDisjoint { param, list })
            }
            "in_config" => {
                let ListArgs { param, config } = args(check)?;
                let list = strings(&config)?.clone();
                Ok(Rule::InConfig { param, list })
            }
            "outside_window" => {
                let WindowArgs { config } = args(check)?;
                let windows = lists.windows.get(config.name()).ok_or("list_missing")?;
                Ok(Rule::OutsideWindow {
                    windows: windows.clone(),
                })
            }
            _ => Err("unknown_rule"),
        }
    }

    /// 파라미터가 없거나 해석되지 않으면 통과하지 못한다.
    pub fn holds(&self, params: &BTreeMap<String, ParamValue>, now: i64) -> bool {
        let text = |name: &String| match params.get(name) {
            Some(ParamValue::Text(s)) => Some(s),
            _ => None,
        };
        let cidr = |name| text(name).and_then(|s| Cidr::parse(s));
        match self {
            Rule::CidrNotIn {
                param,
                ranges: list,
            }
            | Rule::CidrDisjoint { param, list } => {
                cidr(param).is_some_and(|c| !list.iter().any(|r| r.overlaps(&c)))
            }
            Rule::CidrPrefixMin { param, v4, v6 } => {
                cidr(param).is_some_and(|c| c.len() >= if c.is_v4() { *v4 } else { *v6 })
            }
            Rule::InConfig { param, list } => text(param).is_some_and(|s| list.contains(s)),
            Rule::OutsideWindow { windows } => {
                !windows.iter().any(|w| (w.start..w.end).contains(&now))
            }
        }
    }
}

fn args<T: DeserializeOwned>(check: &CheckSpec) -> Result<T, &'static str> {
    serde_json::from_value(Value::Object(check.args.clone())).map_err(|_| "rule_args")
}

/// 모르는 이름이 있거나 이름이 하나도 없으면 None.
fn special(names: &[String]) -> Option<Vec<Cidr>> {
    let mut out = Vec::new();
    for name in names {
        let (_, ranges) = SPECIAL.iter().find(|(known, _)| known == name)?;
        for range in *ranges {
            out.push(Cidr::parse(range)?);
        }
    }
    (!out.is_empty()).then_some(out)
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    const NOW: i64 = 1000;

    fn check(rule: &str, args: Value) -> CheckSpec {
        let Value::Object(args) = args else {
            panic!("객체가 아님: {args}")
        };
        CheckSpec {
            id: "c".into(),
            rule: rule.into(),
            args,
        }
    }

    fn lists() -> Lists {
        let strings = [
            ("never_block", vec!["203.0.113.0/24", "2001:db8::/32"]),
            ("repos", vec!["example-org/a"]),
            ("empty", vec![]),
        ];
        Lists {
            strings: strings
                .into_iter()
                .map(|(k, v)| (k.into(), v.into_iter().map(String::from).collect()))
                .collect(),
            windows: BTreeMap::from([
                (
                    "freeze".into(),
                    vec![
                        Window { start: 0, end: 10 },
                        Window {
                            start: NOW,
                            end: NOW + 10,
                        },
                    ],
                ),
                ("no_freeze".into(), vec![]),
            ]),
        }
    }

    fn params(value: &str) -> BTreeMap<String, ParamValue> {
        BTreeMap::from([("p".into(), ParamValue::Text(value.into()))])
    }

    #[test]
    fn rule_table() {
        let not_in = check(
            "cidr_not_in",
            json!({"param": "p", "ranges": ["private", "loopback"]}),
        );
        let prefix = check("cidr_prefix_min", json!({"param": "p", "v4": 24, "v6": 48}));
        let disjoint = check(
            "cidr_disjoint",
            json!({"param": "p", "config": "config.never_block"}),
        );
        let in_config = check("in_config", json!({"param": "p", "config": "config.repos"}));
        let window = check("outside_window", json!({"config": "config.freeze"}));
        let no_window = check("outside_window", json!({"config": "config.no_freeze"}));
        let cases = [
            (&not_in, "198.51.100.0/24", NOW, true),
            (&not_in, "10.1.0.0/16", NOW, false),
            (&not_in, "10.0.0.0/7", NOW, false),
            (&not_in, "fd00::/8", NOW, false),
            // 적지 않은 이름의 대역은 보지 않는다
            (&not_in, "169.254.0.0/16", NOW, true),
            (&not_in, "잘못된 값", NOW, false),
            (&prefix, "198.51.100.0/24", NOW, true),
            (&prefix, "198.51.100.0/23", NOW, false),
            (&prefix, "2001:db8::/48", NOW, true),
            (&prefix, "2001:db8::/47", NOW, false),
            (&prefix, "2001:db8::/32", NOW, false),
            (&disjoint, "198.51.100.0/24", NOW, true),
            (&disjoint, "203.0.113.7/32", NOW, false),
            (&disjoint, "203.0.112.0/23", NOW, false),
            (&disjoint, "2001:db8:1::/48", NOW, false),
            (&in_config, "example-org/a", NOW, true),
            (&in_config, "example-org/A", NOW, false),
            (&in_config, "example-org/ab", NOW, false),
            (&window, "", NOW - 1, true),
            (&window, "", NOW, false),
            (&window, "", NOW + 9, false),
            (&window, "", NOW + 10, true),
            (&window, "", 5, false),
            (&no_window, "", NOW, true),
        ];
        for (spec, value, now, want) in cases {
            let rule = Rule::compile(spec, &lists()).unwrap();
            assert_eq!(
                rule.holds(&params(value), now),
                want,
                "{} {value} {now}",
                spec.rule
            );
        }
        for spec in [&not_in, &prefix, &disjoint, &in_config] {
            let rule = Rule::compile(spec, &lists()).unwrap();
            assert!(!rule.holds(&BTreeMap::new(), NOW), "{}", spec.rule);
            let number = BTreeMap::from([("p".into(), ParamValue::Int(1))]);
            assert!(!rule.holds(&number, NOW), "{}", spec.rule);
        }
    }

    /// 표의 대역마다 첫 주소와 끝 주소. 표와 따로 글자로 적는다.
    #[test]
    fn special_ranges_are_refused() {
        let table: [(&str, &[&str]); 4] = [
            (
                "private",
                &[
                    "10.0.0.0/32",
                    "10.255.255.255/32",
                    "172.16.0.0/32",
                    "172.31.255.255/32",
                    "192.168.0.0/32",
                    "192.168.255.255/32",
                    "fc00::/128",
                    "fdff:ffff:ffff:ffff:ffff:ffff:ffff:ffff/128",
                ],
            ),
            (
                "loopback",
                &["127.0.0.0/32", "127.255.255.255/32", "::1/128"],
            ),
            (
                "link_local",
                &[
                    "169.254.0.0/32",
                    "169.254.255.255/32",
                    "fe80::/128",
                    "febf:ffff:ffff:ffff:ffff:ffff:ffff:ffff/128",
                ],
            ),
            (
                "reserved",
                &[
                    "0.0.0.0/32",
                    "0.255.255.255/32",
                    "100.64.0.0/32",
                    "100.127.255.255/32",
                    "192.0.0.0/32",
                    "192.0.0.255/32",
                    "192.88.99.0/32",
                    "192.88.99.255/32",
                    "198.18.0.0/32",
                    "198.19.255.255/32",
                    "224.0.0.0/32",
                    "239.255.255.255/32",
                    "240.0.0.0/32",
                    "255.255.255.255/32",
                    "::/128",
                    "1fff:ffff:ffff:ffff:ffff:ffff:ffff:ffff/128",
                    "4000::/128",
                    "7fff:ffff:ffff:ffff:ffff:ffff:ffff:ffff/128",
                    "8000::/128",
                    "ffff:ffff:ffff:ffff:ffff:ffff:ffff:ffff/128",
                    "2001::/128",
                    "2001:1ff:ffff:ffff:ffff:ffff:ffff:ffff/128",
                    "2002::/128",
                    "2002:ffff:ffff:ffff:ffff:ffff:ffff:ffff/128",
                ],
            ),
        ];
        for (name, addresses) in table {
            let spec = check("cidr_not_in", json!({"param": "p", "ranges": [name]}));
            let rule = Rule::compile(&spec, &Lists::default()).unwrap();
            for address in addresses {
                assert!(!rule.holds(&params(address), NOW), "{name} {address}");
            }
            // 이웃한 공인 주소와 문서용 대역은 막지 않는다.
            for address in [
                "9.255.255.255/32",
                "11.0.0.0/32",
                "172.15.255.255/32",
                "172.32.0.0/32",
                "192.0.1.0/32",
                "192.0.2.0/24",
                "198.51.100.0/24",
                "203.0.113.0/24",
                "223.255.255.255/32",
                "2001:200::/32",
                "2001:db8::/32",
                "2003::/16",
                "3fff:ffff::/32",
            ] {
                assert!(rule.holds(&params(address), NOW), "{name} {address}");
            }
        }
    }

    #[test]
    fn compile_errors() {
        let ranges = |v: Value| json!({"param": "p", "ranges": v});
        let config = |name: &str| json!({"param": "p", "config": name});
        let cases = [
            ("no_such_rule", json!({"param": "p"}), "unknown_rule"),
            (
                "attachment_items_max",
                json!({"param": "p", "max": 30}),
                "unknown_rule",
            ),
            ("cidr_not_in", ranges(json!([])), "rule_args"),
            ("cidr_not_in", ranges(json!(["ghost"])), "rule_args"),
            ("cidr_not_in", ranges(json!("private")), "rule_args"),
            ("cidr_not_in", json!({"ranges": ["private"]}), "rule_args"),
            (
                "cidr_not_in",
                json!({"param": "p", "ranges": ["private"], "force": true}),
                "rule_args",
            ),
            (
                "cidr_prefix_min",
                json!({"param": "p", "v4": 24}),
                "rule_args",
            ),
            (
                "cidr_prefix_min",
                json!({"param": "p", "v4": 0, "v6": 48}),
                "rule_args",
            ),
            (
                "cidr_prefix_min",
                json!({"param": "p", "v4": 33, "v6": 48}),
                "rule_args",
            ),
            (
                "cidr_prefix_min",
                json!({"param": "p", "v4": 24, "v6": 129}),
                "rule_args",
            ),
            ("cidr_disjoint", config("never_block"), "rule_args"),
            ("cidr_disjoint", config("config.ghost"), "list_missing"),
            ("cidr_disjoint", config("config.empty"), "list_value"),
            ("cidr_disjoint", config("config.repos"), "list_value"),
            ("in_config", config("config.ghost"), "list_missing"),
            // 시간대 이름은 문자열 목록이 아니다
            ("in_config", config("config.freeze"), "list_missing"),
            ("outside_window", config("config.freeze"), "rule_args"),
            (
                "outside_window",
                json!({"config": "config.repos"}),
                "list_missing",
            ),
        ];
        for (rule, args, want) in cases {
            let spec = check(rule, args);
            assert_eq!(Rule::compile(&spec, &lists()), Err(want), "{spec:?}");
        }
    }
}
