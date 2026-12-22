//! 승인 문서용 JSON 해석. 객체만 받는다.
//!
//! serde derive 구조체는 JSON 배열도 필드 순서대로 받는다. 배열에는 필드 이름이 없어
//! 모르는 필드 검사가 돌지 않고 서명자(Go)의 해석과도 갈리므로, 객체가 아니면 거부한다.

use std::fmt;
use std::marker::PhantomData;

use serde::Deserialize;
use serde::de::value::MapAccessDeserializer;
use serde::de::{Deserializer, MapAccess, Visitor};

/// `T`를 JSON 객체에서만 해석하는 포장.
pub(super) struct ObjectOnly<T>(pub T);

impl<'de, T: Deserialize<'de>> Deserialize<'de> for ObjectOnly<T> {
    fn deserialize<D: Deserializer<'de>>(de: D) -> Result<Self, D::Error> {
        struct V<T>(PhantomData<T>);

        impl<'de, T: Deserialize<'de>> Visitor<'de> for V<T> {
            type Value = ObjectOnly<T>;

            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str("JSON 객체")
            }

            fn visit_map<A: MapAccess<'de>>(self, map: A) -> Result<Self::Value, A::Error> {
                T::deserialize(MapAccessDeserializer::new(map)).map(ObjectOnly)
            }
        }

        de.deserialize_map(V(PhantomData))
    }
}

/// 맨 위 값이 객체인 JSON만 받는다. 모르는 필드와 중복 키는 `T`의 derive가 거부하고,
/// 뒤에 붙은 비공백 바이트는 여기서 거부한다.
pub(super) fn parse<'de, T: Deserialize<'de>>(bytes: &'de [u8]) -> Result<T, String> {
    let mut de = serde_json::Deserializer::from_slice(bytes);
    let ObjectOnly(value) = ObjectOnly::<T>::deserialize(&mut de).map_err(|e| e.to_string())?;
    de.end().map_err(|e| e.to_string())?;
    Ok(value)
}
