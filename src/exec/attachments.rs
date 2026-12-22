//! 핸들러에 넘기는 첨부.

use std::collections::BTreeMap;

/// 해시와 크기를 확인한 첨부. 필드가 비공개라 이 모듈 밖에서 바이트를 넣을 수 없다.
pub struct Attachments(BTreeMap<String, Vec<u8>>);

impl Attachments {
    pub fn none() -> Attachments {
        Attachments(BTreeMap::new())
    }

    pub fn get(&self, name: &str) -> Option<&[u8]> {
        self.0.get(name).map(Vec::as_slice)
    }

    #[cfg(test)]
    pub(crate) fn for_test(items: &[(&str, &[u8])]) -> Attachments {
        Attachments(
            items
                .iter()
                .map(|(name, bytes)| ((*name).to_owned(), bytes.to_vec()))
                .collect(),
        )
    }
}
