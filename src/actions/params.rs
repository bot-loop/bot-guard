//! 파라미터 값을 정의의 타입과 상한에 맞춰 다시 검사한다.

use serde::Deserialize;

use super::cidr::Cidr;
use crate::approval::{Approval, ParamValue, has_control, is_lower_hex};
use crate::config::Lists;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParamSpec {
    pub name: String,
    pub required: bool,
    pub kind: ParamKind,
}

/// 정의의 `type`과 그 타입의 상한.
// 필드가 없는 타입도 `{}`로 적는다. serde는 유닛 변형에서 모르는 필드를 거부하지 않는다.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub enum ParamKind {
    String {
        max_bytes: usize,
    },
    Markdown {
        max_bytes: usize,
    },
    Int {
        min: i64,
        max: i64,
    },
    /// 초 단위 정수.
    Duration {
        max: i64,
    },
    /// `values`와 `values_from` 가운데 하나만 있다.
    Enum {
        values: Option<Vec<String>>,
        values_from: Option<ListRef>,
    },
    Cidr {},
    Sha {},
    /// 객체 유형은 확인하지 못한다. 실행기는 객체 저장소를 읽지 않는다.
    ObjectRef {
        object_types: Vec<String>,
    },
    StringList {
        max_items: usize,
        max_item_bytes: usize,
        values_from: Option<ListRef>,
    },
    Attachment {
        max_bytes: i64,
    },
}

impl ParamKind {
    /// 정의에 적힌 타입 이름. 승인 카드에 들어간다.
    pub(super) fn type_name(&self) -> &'static str {
        match self {
            Self::String { .. } => "string",
            Self::Markdown { .. } => "markdown",
            Self::Int { .. } => "int",
            Self::Duration { .. } => "duration",
            Self::Enum { .. } => "enum",
            Self::Cidr {} => "cidr",
            Self::Sha {} => "sha",
            Self::ObjectRef { .. } => "object_ref",
            Self::StringList { .. } => "string_list",
            Self::Attachment { .. } => "attachment",
        }
    }

    /// 값을 고르는 설정 목록.
    pub(crate) fn list(&self) -> Option<&ListRef> {
        match self {
            Self::Enum { values_from, .. } | Self::StringList { values_from, .. } => {
                values_from.as_ref()
            }
            _ => None,
        }
    }
}

/// 정의에 `config.<이름>`으로 적힌 설정 목록의 이름.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(try_from = "String")]
pub struct ListRef(String);

impl ListRef {
    pub fn name(&self) -> &str {
        &self.0
    }

    /// 목록이 없으면 어떤 값도 들어 있지 않다.
    fn contains(&self, lists: &Lists, value: &str) -> bool {
        lists
            .strings
            .get(&self.0)
            .is_some_and(|list| list.iter().any(|v| v == value))
    }
}

impl TryFrom<String> for ListRef {
    type Error = &'static str;

    fn try_from(s: String) -> Result<ListRef, &'static str> {
        match s.strip_prefix("config.") {
            Some(name) if !name.is_empty() => Ok(ListRef(name.to_owned())),
            _ => Err("config.<이름>이 아닙니다"),
        }
    }
}

/// 어긴 규칙의 고정 코드를 돌려준다.
pub fn check(specs: &[ParamSpec], approval: &Approval, lists: &Lists) -> Result<(), &'static str> {
    if approval
        .params
        .keys()
        .any(|name| specs.iter().all(|s| s.name != *name))
    {
        return Err("param_unknown");
    }
    let mut attached: Vec<&str> = Vec::new();
    for spec in specs {
        let Some(value) = approval.params.get(&spec.name) else {
            if spec.required {
                return Err("param_missing");
            }
            continue;
        };
        check_value(&spec.kind, value, lists)?;
        if let (ParamKind::Attachment { max_bytes }, ParamValue::Text(name)) = (&spec.kind, value) {
            let declared = approval
                .attachments
                .iter()
                .any(|a| a.name == *name && a.size <= *max_bytes);
            if !declared || attached.contains(&name.as_str()) {
                return Err("param_attachment");
            }
            attached.push(name);
        }
    }
    let all_used = approval
        .attachments
        .iter()
        .all(|a| attached.contains(&a.name.as_str()));
    ensure(all_used, "param_attachment")
}

/// 첨부와의 대조는 문서 전체를 보는 `check`가 한다.
fn check_value(kind: &ParamKind, value: &ParamValue, lists: &Lists) -> Result<(), &'static str> {
    use ParamValue::{Int, List, Text};
    match (kind, value) {
        (ParamKind::String { max_bytes }, Text(s)) => {
            ensure(s.len() <= *max_bytes && !has_control(s), "param_format")
        }
        (ParamKind::Markdown { max_bytes }, Text(s)) => {
            ensure(s.len() <= *max_bytes, "param_format")
        }
        (ParamKind::Int { min, max }, Int(n)) => ensure((min..=max).contains(&n), "param_range"),
        (ParamKind::Duration { max }, Int(n)) => ensure((1..=*max).contains(n), "param_range"),
        (
            ParamKind::Enum {
                values,
                values_from,
            },
            Text(s),
        ) => {
            let listed = values.as_ref().is_some_and(|vs| vs.contains(s))
                || values_from.as_ref().is_some_and(|r| r.contains(lists, s));
            ensure(listed, "param_not_listed")
        }
        (ParamKind::Cidr {}, Text(s)) => ensure(Cidr::parse(s).is_some(), "param_format"),
        (ParamKind::Sha {}, Text(s)) => ensure(
            matches!(s.len(), 40 | 64) && is_lower_hex(s),
            "param_format",
        ),
        (ParamKind::ObjectRef { .. }, Text(s)) => ensure(
            (1..=1024).contains(&s.len()) && !has_control(s),
            "param_format",
        ),
        (
            ParamKind::StringList {
                max_items,
                max_item_bytes,
                values_from,
            },
            List(items),
        ) => {
            ensure(
                items.len() <= *max_items && items.iter().all(|i| i.len() <= *max_item_bytes),
                "param_format",
            )?;
            let listed = values_from
                .as_ref()
                .is_none_or(|r| items.iter().all(|i| r.contains(lists, i)));
            ensure(listed, "param_not_listed")
        }
        (ParamKind::Attachment { .. }, Text(_)) => Ok(()),
        _ => Err("param_type"),
    }
}

fn ensure(ok: bool, code: &'static str) -> Result<(), &'static str> {
    if ok { Ok(()) } else { Err(code) }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use super::*;
    use crate::approval::Attachment;

    fn text(s: &str) -> ParamValue {
        ParamValue::Text(s.into())
    }

    fn list(items: &[&str]) -> ParamValue {
        ParamValue::List(items.iter().map(|s| (*s).into()).collect())
    }

    fn lists() -> Lists {
        let names = vec!["bug".to_owned(), "ops".to_owned()];
        Lists {
            strings: BTreeMap::from([("labels".to_owned(), names)]),
            ..Lists::default()
        }
    }

    fn labels() -> Option<ListRef> {
        Some(ListRef("labels".into()))
    }

    fn approval(params: Vec<(&str, ParamValue)>, attachments: &[(&str, i64)]) -> Approval {
        Approval {
            proposal_id: "p-1".into(),
            action: "a".into(),
            target: "t".into(),
            reason: String::new(),
            bound_sha: String::new(),
            approvers: vec!["alice".into()],
            approved_at: 1,
            expires_at: 2,
            nonce: "a".repeat(32),
            traceparent: String::new(),
            action_type_version: "0".repeat(16),
            params: params.into_iter().map(|(k, v)| (k.into(), v)).collect(),
            attachments: attachments
                .iter()
                .map(|(name, size)| Attachment {
                    name: (*name).into(),
                    sha256: "0".repeat(64),
                    size: *size,
                })
                .collect(),
            card_template: 1,
            card_sha256: "0".repeat(64),
        }
    }

    fn spec(name: &str, required: bool, kind: ParamKind) -> ParamSpec {
        ParamSpec {
            name: name.into(),
            required,
            kind,
        }
    }

    #[test]
    fn value_table() {
        let string = ParamKind::String { max_bytes: 4 };
        let markdown = ParamKind::Markdown { max_bytes: 4 };
        let int = ParamKind::Int { min: -2, max: 3 };
        let duration = ParamKind::Duration { max: 60 };
        let fixed = ParamKind::Enum {
            values: Some(vec!["github".into()]),
            values_from: None,
        };
        let from_config = ParamKind::Enum {
            values: None,
            values_from: labels(),
        };
        let from_missing = ParamKind::Enum {
            values: None,
            values_from: Some(ListRef("ghost".into())),
        };
        let object = ParamKind::ObjectRef {
            object_types: vec!["Alert".into()],
        };
        let free_list = ParamKind::StringList {
            max_items: 2,
            max_item_bytes: 3,
            values_from: None,
        };
        let label_list = ParamKind::StringList {
            max_items: 2,
            max_item_bytes: 3,
            values_from: labels(),
        };
        let hex = |n| text(&"a".repeat(n));
        let format = Err("param_format");
        let range = Err("param_range");
        let not_listed = Err("param_not_listed");
        let wrong_type = Err("param_type");
        let cases = [
            (&string, text("abcd"), Ok(())),
            (&string, text("abcde"), format),
            // 글자 수가 아니라 바이트 수
            (&string, text("가나"), format),
            (&string, text("a\nb"), format),
            (&string, ParamValue::Int(1), wrong_type),
            (&markdown, text("a\nb"), Ok(())),
            (&markdown, text("abcde"), format),
            (&markdown, list(&["a"]), wrong_type),
            (&int, ParamValue::Int(-2), Ok(())),
            (&int, ParamValue::Int(3), Ok(())),
            (&int, ParamValue::Int(-3), range),
            (&int, ParamValue::Int(4), range),
            (&int, text("1"), wrong_type),
            (&duration, ParamValue::Int(1), Ok(())),
            (&duration, ParamValue::Int(60), Ok(())),
            (&duration, ParamValue::Int(0), range),
            (&duration, ParamValue::Int(61), range),
            (&duration, text("60"), wrong_type),
            (&fixed, text("github"), Ok(())),
            (&fixed, text("Github"), not_listed),
            (&fixed, ParamValue::Int(1), wrong_type),
            (&from_config, text("bug"), Ok(())),
            (&from_config, text("bu"), not_listed),
            (&from_missing, text("bug"), not_listed),
            (&ParamKind::Cidr {}, text("203.0.113.0/24"), Ok(())),
            (&ParamKind::Cidr {}, text("203.0.113.1/24"), format),
            (&ParamKind::Cidr {}, ParamValue::Int(1), wrong_type),
            (&ParamKind::Sha {}, hex(40), Ok(())),
            (&ParamKind::Sha {}, hex(64), Ok(())),
            (&ParamKind::Sha {}, hex(41), format),
            (&ParamKind::Sha {}, text(&"A".repeat(40)), format),
            (&ParamKind::Sha {}, ParamValue::Int(1), wrong_type),
            (&object, text(&"o".repeat(1024)), Ok(())),
            (&object, text(&"o".repeat(1025)), format),
            (&object, text(""), format),
            (&object, text("a\u{7f}"), format),
            (&object, list(&["a"]), wrong_type),
            (&free_list, list(&["abc", "d"]), Ok(())),
            (&free_list, list(&["a", "b", "c"]), format),
            (&free_list, list(&["abcd"]), format),
            (&free_list, text("a"), wrong_type),
            (&label_list, list(&["ops", "bug"]), Ok(())),
            (&label_list, list(&["bug", "x"]), not_listed),
        ];
        for (kind, value, want) in cases {
            let label = format!("{kind:?} {value:?}");
            let specs = [spec("p", true, kind.clone())];
            let a = approval(vec![("p", value)], &[]);
            assert_eq!(check(&specs, &a, &lists()), want, "{label}");
        }
    }

    #[test]
    fn names_follow_definition() {
        let kind = ParamKind::String { max_bytes: 4 };
        let specs = [spec("a", true, kind.clone()), spec("b", false, kind)];
        let run = |params| check(&specs, &approval(params, &[]), &Lists::default());
        assert_eq!(run(vec![("a", text("x"))]), Ok(()));
        assert_eq!(run(vec![("b", text("x"))]), Err("param_missing"));
        assert_eq!(
            run(vec![("a", text("x")), ("c", text("x"))]),
            Err("param_unknown")
        );
        // 선택 파라미터도 값이 있으면 검사한다.
        assert_eq!(
            run(vec![("a", text("x")), ("b", text("long!"))]),
            Err("param_format")
        );
    }

    #[test]
    fn attachment_table() {
        let kind = ParamKind::Attachment { max_bytes: 10 };
        let specs = [spec("a", true, kind.clone()), spec("b", false, kind)];
        let one = || vec![("a", text("x.md"))];
        let cases = [
            (one(), vec![("x.md", 10)], Ok(())),
            (one(), vec![("x.md", 11)], Err("param_attachment")),
            (one(), vec![], Err("param_attachment")),
            (one(), vec![("y.md", 1)], Err("param_attachment")),
            // 카드에 뜻이 적히지 않은 첨부
            (
                one(),
                vec![("x.md", 1), ("y.md", 1)],
                Err("param_attachment"),
            ),
            (
                vec![("a", text("x.md")), ("b", text("x.md"))],
                vec![("x.md", 1)],
                Err("param_attachment"),
            ),
            (
                vec![("a", text("x.md")), ("b", text("y.md"))],
                vec![("x.md", 1), ("y.md", 1)],
                Ok(()),
            ),
            (vec![("a", ParamValue::Int(1))], vec![], Err("param_type")),
        ];
        for (params, attachments, want) in cases {
            let label = format!("{params:?} {attachments:?}");
            let a = approval(params, &attachments);
            assert_eq!(check(&specs, &a, &Lists::default()), want, "{label}");
        }
    }
}
