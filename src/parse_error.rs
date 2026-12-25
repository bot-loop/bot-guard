//! 설정 세 가지(정책 파일, `guard.toml`, 프록시 설정)의 해석 오류 문구. 입력에 있던 글은 옮기지 않는다.

/// 파일 종류, 줄 번호, 오류 종류. `toml`의 `Display`는 원문 줄을, `message()`는 모르는 키와
/// 틀린 값을 그대로 담으므로 어느 쪽도 문구에 넣지 않는다.
pub(crate) fn describe(file: &str, source: &str, error: &toml::de::Error) -> String {
    let line = error.span().map_or(0, |span| {
        source.as_bytes()[..span.start.min(source.len())]
            .iter()
            .filter(|&&b| b == b'\n')
            .count()
            + 1
    });
    format!("{file} {line}행: {}", kind(error.message()))
}

/// `toml`은 오류 종류를 따로 주지 않아 메시지의 앞부분으로 가른다. 모르는 메시지는 종류를 좁히지 않는다.
fn kind(message: &str) -> String {
    // serde의 `missing_field`는 `&'static str`만 받는다. 키 이름은 입력이 아닌 이 저장소의 구조체에서 온다
    if let Some(field) = message
        .strip_prefix("missing field `")
        .and_then(|rest| rest.strip_suffix('`'))
    {
        return format!("필수 키가 없습니다({field})");
    }
    let prefixes = [
        ("unknown field ", "모르는 키입니다"),
        ("unknown variant ", "허용하지 않는 값입니다"),
        ("invalid value: ", "허용하지 않는 값입니다"),
        ("invalid type: ", "값의 타입이 다릅니다"),
        ("duplicate key", "같은 키가 두 번 있습니다"),
    ];
    prefixes
        .iter()
        .find(|(prefix, _)| message.starts_with(prefix))
        .map_or("문법이나 값이 올바르지 않습니다", |(_, kind)| kind)
        .into()
}

/// 값 대신 오류에 적는 배열 항목의 자리. `i`는 0부터.
pub(crate) fn nth(field: &str, i: usize) -> String {
    format!("{field} {}번째", i + 1)
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use serde::Deserialize;

    use super::*;

    #[derive(Debug, Deserialize)]
    #[serde(deny_unknown_fields)]
    #[expect(dead_code, reason = "해석 오류만 본다")]
    struct Sample {
        small: u8,
        one: Option<One>,
        tagged: Option<BTreeMap<String, Tagged>>,
    }

    #[derive(Debug, Deserialize)]
    enum One {
        #[serde(rename = "srt")]
        Srt,
    }

    #[derive(Debug, Deserialize)]
    #[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
    enum Tagged {
        Empty {},
    }

    #[test]
    fn kind_and_line_without_input() {
        const TOKEN: &str = "ghs_FAKEVALUE0123";
        for (source, line, kind) in [
            ("small = 1\nTOKEN = 1", 2, "모르는 키입니다"),
            (
                "small = 1\n[tagged.a]\nkind = \"empty\"\nTOKEN = 1",
                2,
                "모르는 키입니다",
            ),
            ("\nsmall = \"TOKEN\"", 2, "값의 타입이 다릅니다"),
            ("small = 300", 1, "허용하지 않는 값입니다"),
            ("small = 1\none = \"TOKEN\"", 2, "허용하지 않는 값입니다"),
            (
                "small = 1\none = { TOKEN = 1 }",
                2,
                "허용하지 않는 값입니다",
            ),
            (
                "small = 1\nTOKEN = 1\nTOKEN = 2",
                3,
                "같은 키가 두 번 있습니다",
            ),
            (
                "small = 1\n\none = TOKEN",
                3,
                "문법이나 값이 올바르지 않습니다",
            ),
            ("small = 1\n[TOKEN\n", 2, "문법이나 값이 올바르지 않습니다"),
            ("one = \"srt\"", 1, "필수 키가 없습니다(small)"),
            // 값이 `missing field`나 `expected`로 메시지를 흉내 내도 옮기지 않는다
            (
                "small = \"missing field `TOKEN`\"",
                1,
                "값의 타입이 다릅니다",
            ),
            ("\"missing field `TOKEN\" = \"`\"", 1, "모르는 키입니다"),
        ] {
            let source = source.replace("TOKEN", TOKEN);
            let error = toml::from_str::<Sample>(&source).unwrap_err();
            let text = describe("설정", &source, &error);
            assert_eq!(text, format!("설정 {line}행: {kind}"), "{source}");
        }
    }
}
