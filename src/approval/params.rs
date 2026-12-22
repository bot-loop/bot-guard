//! `params` 값. 문자열과 정수만 있고 중복 키를 거부한다.

use std::collections::BTreeMap;
use std::collections::btree_map::Entry;
use std::fmt;

use serde::Deserialize;
use serde::de::{Deserializer, Error, MapAccess, Visitor};

/// 서명자와 검증자의 값이 일치하는 정수 범위의 끝(RFC 8259 6절).
pub const MAX_SAFE_INT: i64 = (1 << 53) - 1;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ParamValue {
    Text(String),
    Int(i64),
}

impl<'de> Deserialize<'de> for ParamValue {
    fn deserialize<D: Deserializer<'de>>(de: D) -> Result<Self, D::Error> {
        struct V;

        // visit_f64가 없으므로 소수, 지수 표기, -0은 타입 오류다.
        impl Visitor<'_> for V {
            type Value = ParamValue;

            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str("문자열 또는 i64 정수")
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
