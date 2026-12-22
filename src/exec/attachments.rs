//! 승인 문서에 적힌 크기와 SHA-256으로 확인한 첨부. 핸들러는 확인한 바이트만 받는다.

use std::collections::{BTreeMap, BTreeSet};
use std::io::Read;

use sha2::{Digest, Sha256};

use crate::approval::Attachment;

/// 확인하지 않은 첨부를 주는 쪽.
pub trait AttachmentSource {
    fn names(&self) -> Vec<String>;
    fn open(&self, name: &str) -> std::io::Result<Box<dyn Read + '_>>;
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AttachmentError {
    Missing,
    Unexpected,
    Size,
    Hash,
    Io,
}

impl AttachmentError {
    /// 기록에 쓰는 고정 코드.
    pub fn code(&self) -> &'static str {
        match self {
            Self::Missing => "attachment_missing",
            Self::Unexpected => "attachment_unexpected",
            Self::Size => "attachment_size",
            Self::Hash => "attachment_hash",
            Self::Io => "attachment_io",
        }
    }
}

impl std::fmt::Display for AttachmentError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::Missing => "승인 문서에 적힌 첨부를 받지 못했습니다",
            Self::Unexpected => "승인 문서에 없는 첨부를 받았습니다",
            Self::Size => "첨부의 크기가 승인 문서와 다릅니다",
            Self::Hash => "첨부의 SHA-256이 승인 문서와 다릅니다",
            Self::Io => "첨부를 읽지 못했습니다",
        })
    }
}

impl std::error::Error for AttachmentError {}

fn sha256_hex(bytes: &[u8]) -> String {
    Sha256::digest(bytes)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

/// 해시와 크기를 확인한 첨부. 필드가 비공개라 이 모듈 밖에서 바이트를 넣을 수 없다.
pub struct Attachments(BTreeMap<String, Vec<u8>>);

impl Attachments {
    pub fn none() -> Attachments {
        Attachments(BTreeMap::new())
    }

    /// 첨부마다 한 번만 열고, 선언한 크기보다 한 바이트까지만 읽는다.
    /// 해시를 계산한 바이트를 그대로 옮겨 확인한 뒤에 바뀔 틈이 없다.
    pub fn read(
        declared: &[Attachment],
        source: &dyn AttachmentSource,
    ) -> Result<Attachments, AttachmentError> {
        let received = source.names();
        let names: BTreeSet<&str> = received.iter().map(String::as_str).collect();
        if declared.iter().any(|a| !names.contains(a.name.as_str())) {
            return Err(AttachmentError::Missing);
        }
        // 선언한 이름은 서로 다르므로(승인 문서 규칙) 수가 다르면 모르는 이름이나 겹친 이름이 있다
        if received.len() != declared.len() {
            return Err(AttachmentError::Unexpected);
        }
        let mut verified = BTreeMap::new();
        for attachment in declared {
            let size = u64::try_from(attachment.size).map_err(|_| AttachmentError::Size)?;
            let mut bytes = Vec::new();
            source
                .open(&attachment.name)
                .and_then(|r| r.take(size.saturating_add(1)).read_to_end(&mut bytes))
                .map_err(|_| AttachmentError::Io)?;
            if bytes.len() as u64 != size {
                return Err(AttachmentError::Size);
            }
            if sha256_hex(&bytes) != attachment.sha256 {
                return Err(AttachmentError::Hash);
            }
            verified.insert(attachment.name.clone(), bytes);
        }
        Ok(Attachments(verified))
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

#[cfg(test)]
mod tests {
    use std::cell::Cell;
    use std::io;

    use super::*;

    /// 이름마다 `reader`가 만든 것을 준다.
    struct Source<'a> {
        names: &'a [&'a str],
        reader: &'a dyn Fn() -> io::Result<Box<dyn Read + 'a>>,
    }

    impl AttachmentSource for Source<'_> {
        fn names(&self) -> Vec<String> {
            self.names.iter().map(|n| (*n).to_owned()).collect()
        }

        fn open(&self, _: &str) -> io::Result<Box<dyn Read + '_>> {
            (self.reader)()
        }
    }

    fn declared(name: &str, bytes: &[u8]) -> Attachment {
        Attachment {
            name: name.into(),
            sha256: sha256_hex(bytes),
            size: i64::try_from(bytes.len()).unwrap(),
        }
    }

    fn read(declared: &[Attachment], names: &[&str], bytes: &[u8]) -> Result<(), AttachmentError> {
        let reader = || Ok(Box::new(bytes) as Box<dyn Read>);
        let source = Source {
            names,
            reader: &reader,
        };
        Attachments::read(declared, &source).map(|_| ())
    }

    #[test]
    fn size_mismatch_is_reported() {
        let body = [declared("a", b"body")];
        assert_eq!(read(&body, &["a"], b"body"), Ok(()));
        for wrong in [&b""[..], b"bod", b"body ", b"body body"] {
            let got = read(&body, &["a"], wrong);
            assert_eq!(got, Err(AttachmentError::Size), "{wrong:?}");
        }
    }

    #[test]
    fn reading_stops_after_one_extra_byte() {
        struct Endless<'a>(&'a Cell<usize>);
        impl Read for Endless<'_> {
            fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
                let given = self.0.get() + buf.len();
                // 상한이 없으면 메모리를 다 쓰기 전에 멈춘다
                assert!(given < 1 << 24, "계속 읽는다");
                self.0.set(given);
                buf.fill(b'x');
                Ok(buf.len())
            }
        }
        for size in [1, 100, 1_048_576] {
            let given = Cell::new(0);
            let reader = || Ok(Box::new(Endless(&given)) as Box<dyn Read>);
            let source = Source {
                names: &["a"],
                reader: &reader,
            };
            let declared = [declared("a", &vec![b'x'; size])];
            let got = Attachments::read(&declared, &source).map(|_| ());
            assert_eq!(got, Err(AttachmentError::Size));
            assert_eq!(given.get(), size + 1);
        }
    }

    #[test]
    fn name_set_table() {
        let one = [declared("a", b"x")];
        let two = [declared("a", b"x"), declared("b", b"x")];
        let missing = Err(AttachmentError::Missing);
        let unexpected = Err(AttachmentError::Unexpected);
        for (declared, names, want) in [
            (&[][..], &[][..], Ok(())),
            (&two, &["b", "a"], Ok(())),
            (&one, &[], missing.clone()),
            (&one, &["A"], missing.clone()),
            (&two, &["a", "a"], missing),
            (&[], &["a"], unexpected.clone()),
            (&one, &["a", "b"], unexpected.clone()),
            (&one, &["a", "a"], unexpected),
        ] {
            assert_eq!(read(declared, names, b"x"), want, "{names:?}");
        }
    }

    #[test]
    fn read_failure_is_io() {
        struct Broken;
        impl Read for Broken {
            fn read(&mut self, _: &mut [u8]) -> io::Result<usize> {
                Err(io::Error::other("x"))
            }
        }
        let closed = || Err(io::Error::other("x"));
        let broken = || Ok(Box::new(Broken) as Box<dyn Read>);
        let readers: [&dyn Fn() -> io::Result<Box<dyn Read>>; 2] = [&closed, &broken];
        for reader in readers {
            let source = Source {
                names: &["a"],
                reader,
            };
            let got = Attachments::read(&[declared("a", b"x")], &source).map(|_| ());
            assert_eq!(got, Err(AttachmentError::Io));
        }
    }
}
