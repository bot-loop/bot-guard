//! `params` 값. 문자열, 정수, 문자열 배열만 있고 중복 키를 거부한다.

use std::collections::BTreeMap;
use std::collections::btree_map::Entry;
use std::fmt;

use serde::de::{Deserializer, Error, MapAccess, SeqAccess, Visitor};
use serde::{Deserialize, Serialize};

/// 서명자와 검증자의 값이 일치하는 정수 범위의 끝(RFC 8259 6절).
pub const MAX_SAFE_INT: i64 = (1 << 53) - 1;

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(untagged)]
pub enum ParamValue {
    Text(String),
    Int(i64),
    List(Vec<String>),
}

impl<'de> Deserialize<'de> for ParamValue {
    fn deserialize<D: Deserializer<'de>>(de: D) -> Result<Self, D::Error> {
        struct V;

        // visit_f64가 없으므로 소수, 지수 표기, -0은 타입 오류다.
        impl<'de> Visitor<'de> for V {
            type Value = ParamValue;

            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str("문자열, i64 정수, 문자열 배열")
            }

            fn visit_str<E: Error>(self, v: &str) -> Result<ParamValue, E> {
                Ok(ParamValue::Text(v.to_owned()))
            }

            fn visit_i64<E: Error>(self, v: i64) -> Result<ParamValue, E> {
                Ok(ParamValue::Int(v))
            }

            fn visit_u64<E: Error>(self, v: u64) -> Result<ParamValue, E> {
                i64::try_from(v)
                    .map(ParamValue::Int)
                    .map_err(|_| E::custom("i64 밖의 정수"))
            }

            // 요소는 문자열로만 읽는다. 숫자, null, 배열, 객체는 타입 오류다.
            fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<ParamValue, A::Error> {
                let mut items = Vec::new();
                while let Some(item) = seq.next_element::<String>()? {
                    items.push(item);
                }
                Ok(ParamValue::List(items))
            }
        }

        de.deserialize_any(V)
    }
}

/// `serde_json::Map`과 `BTreeMap` 기본 해석은 중복 키의 앞 값을 조용히 버리므로 직접 넣는다.
pub(super) fn deserialize<'de, D: Deserializer<'de>>(
    de: D,
) -> Result<BTreeMap<String, ParamValue>, D::Error> {
    struct V;

    impl<'de> Visitor<'de> for V {
        type Value = BTreeMap<String, ParamValue>;

        fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
            f.write_str("params 객체")
        }

        fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Self::Value, A::Error> {
            let mut out = BTreeMap::new();
            while let Some((key, value)) = map.next_entry::<String, ParamValue>()? {
                match out.entry(key) {
                    Entry::Vacant(slot) => slot.insert(value),
                    Entry::Occupied(slot) => {
                        return Err(A::Error::custom(format!("중복 키: {}", slot.key())));
                    }
                };
            }
            Ok(out)
        }
    }

    de.deserialize_map(V)
}
