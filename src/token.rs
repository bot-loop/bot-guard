//! 토큰 파일. 프록시의 읽기 토큰과 실행기의 변경 토큰이 같은 규칙을 쓴다. 값은 `Authorization` 헤더를 만들 때와 유출 검사에만 쓴다.

use std::io::Read;
use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
use std::path::Path;

use rustix::fs::OFlags;

const MIN_BYTES: usize = 16;
const MAX_BYTES: usize = 4096;

pub(crate) struct Token(String);

impl std::fmt::Debug for Token {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("<가림>")
    }
}

impl Token {
    /// 거부 이유는 고정 문자열이라 파일 내용이나 경로가 섞이지 않는다.
    pub(crate) fn read(path: &Path) -> Result<Token, &'static str> {
        // FIFO를 열다 멈추지 않게 NONBLOCK으로 열고, 연 파일의 종류와 권한을 본다
        let file = std::fs::OpenOptions::new()
            .read(true)
            .custom_flags(OFlags::NONBLOCK.bits().cast_signed())
            .open(path)
            .map_err(|_| "열 수 없습니다")?;
        let meta = file.metadata().map_err(|_| "상태를 읽을 수 없습니다")?;
        if !meta.is_file() {
            return Err("일반 파일이 아닙니다");
        }
        if meta.permissions().mode() & 0o027 != 0 {
            return Err("그룹 쓰기나 다른 사용자 권한이 있습니다");
        }
        let mut bytes = Vec::new();
        // 끝 줄바꿈 하나와 상한 초과를 알아보는 한 바이트
        file.take(MAX_BYTES as u64 + 2)
            .read_to_end(&mut bytes)
            .map_err(|_| "읽을 수 없습니다")?;
        let content = bytes.strip_suffix(b"\n").unwrap_or(&bytes);
        let well_formed = (MIN_BYTES..=MAX_BYTES).contains(&content.len())
            && content
                .iter()
                .all(|&b| b.is_ascii_alphanumeric() || b"._-".contains(&b));
        match std::str::from_utf8(content) {
            Ok(text) if well_formed => Ok(Token(text.to_owned())),
            _ => Err("내용이 토큰 형식이 아닙니다"),
        }
    }

    pub(crate) fn bearer(&self) -> String {
        format!("Bearer {}", self.0)
    }

    pub(crate) fn appears_in(&self, bytes: &[u8]) -> bool {
        bytes.windows(self.0.len()).any(|w| w == self.0.as_bytes())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::proxy::test_dir;
    use std::fs::Permissions;

    fn read(name: &str, content: &[u8]) -> Result<Token, &'static str> {
        let path = test_dir("token").join(name);
        std::fs::write(&path, content).unwrap();
        std::fs::set_permissions(&path, Permissions::from_mode(0o440)).unwrap();
        let token = Token::read(&path);
        std::fs::remove_file(&path).unwrap();
        token
    }

    #[test]
    fn content_rules() {
        let long = "a".repeat(MAX_BYTES);
        for good in ["ghs_1.2-abcdefgh", "abcdefghijklmnop\n", long.as_str()] {
            let name = format!("good{}", good.len());
            assert!(read(&name, good.as_bytes()).is_ok(), "{}", good.len());
        }
        let over = "a".repeat(MAX_BYTES + 1);
        for (i, bad) in [
            "",
            "abcdefghijklmno",
            "abcdefghijklmnop\n\n",
            "abcdefgh ijklmnop",
            "abcdefghijklmnop\r\n",
            over.as_str(),
        ]
        .iter()
        .enumerate()
        {
            assert!(read(&format!("bad{i}"), bad.as_bytes()).is_err(), "{i}");
        }
    }

    #[test]
    fn debug_hides_value() {
        let token = read("debug", b"ghs_SECRETSECRETSECRET").unwrap();
        assert_eq!(format!("{token:?}"), "<가림>");
    }
}
