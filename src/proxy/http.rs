//! 입구의 HTTP/1.1. 연결 하나에 요청 하나만 받고 닫는다.

use std::io::{ErrorKind, Read, Write};
use std::net::{Shutdown, TcpStream};
use std::os::unix::net::UnixStream;
use std::time::{Duration, Instant};

const MAX_HEAD_BYTES: usize = 8192;
const MAX_HEADERS: usize = 32;
const MAX_BODY_BYTES: usize = 16384;
const WRITE_DEADLINE: Duration = Duration::from_secs(10);
const DRAIN_BYTES: usize = 65536;
const DRAIN_DEADLINE: Duration = Duration::from_secs(1);

pub(super) trait Conn: Read + Write {
    fn read_timeout(&self, timeout: Duration) -> std::io::Result<()>;
    fn write_timeout(&self, timeout: Duration) -> std::io::Result<()>;
    fn close_write(&self) -> std::io::Result<()>;
}

macro_rules! impl_conn {
    ($stream:ty) => {
        impl Conn for $stream {
            fn read_timeout(&self, timeout: Duration) -> std::io::Result<()> {
                self.set_read_timeout(Some(timeout))
            }
            fn write_timeout(&self, timeout: Duration) -> std::io::Result<()> {
                self.set_write_timeout(Some(timeout))
            }
            fn close_write(&self) -> std::io::Result<()> {
                self.shutdown(Shutdown::Write)
            }
        }
    };
}
impl_conn!(TcpStream);
impl_conn!(UnixStream);

/// 거부와 실패의 종류. HTTP 상태와 코드 문자열은 여기서만 정한다.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Failure {
    BadRequest,
    OriginRefused,
    UnknownTool,
    BadArgs,
    NotFound,
    MethodNotAllowed,
    RequestTimeout,
    BodyTooLarge,
    HeadTooLarge,
    UnsupportedMediaType,
    /// 다시 부를 수 있을 때까지의 초
    RateLimited(u64),
    UpstreamRedirect(u16),
    UpstreamStatus(u16),
    UpstreamNotFile,
    UpstreamNotText,
    UpstreamTooLarge,
    UpstreamUnreachable,
    ResponseWithheld,
    Busy,
    TokenUnavailable,
    UpstreamTimeout,
}

impl Failure {
    fn http(self) -> u16 {
        match self {
            Failure::BadRequest => 400,
            Failure::OriginRefused | Failure::UnknownTool | Failure::BadArgs => 403,
            Failure::NotFound => 404,
            Failure::MethodNotAllowed => 405,
            Failure::RequestTimeout => 408,
            Failure::BodyTooLarge => 413,
            Failure::UnsupportedMediaType => 415,
            Failure::RateLimited(_) => 429,
            Failure::HeadTooLarge => 431,
            Failure::UpstreamRedirect(_)
            | Failure::UpstreamStatus(_)
            | Failure::UpstreamNotFile
            | Failure::UpstreamNotText
            | Failure::UpstreamTooLarge
            | Failure::UpstreamUnreachable
            | Failure::ResponseWithheld => 502,
            Failure::Busy | Failure::TokenUnavailable => 503,
            Failure::UpstreamTimeout => 504,
        }
    }

    pub(super) fn code(self) -> &'static str {
        match self {
            Failure::BadRequest => "bad_request",
            Failure::OriginRefused => "origin_refused",
            Failure::UnknownTool => "unknown_tool",
            Failure::BadArgs => "bad_args",
            Failure::NotFound => "not_found",
            Failure::MethodNotAllowed => "method_not_allowed",
            Failure::RequestTimeout => "request_timeout",
            Failure::BodyTooLarge | Failure::HeadTooLarge => "request_too_large",
            Failure::UnsupportedMediaType => "unsupported_media_type",
            Failure::RateLimited(_) => "rate_limited",
            Failure::UpstreamRedirect(_) => "upstream_redirect",
            Failure::UpstreamStatus(_) => "upstream_status",
            Failure::UpstreamNotFile => "upstream_not_file",
            Failure::UpstreamNotText => "upstream_not_text",
            Failure::UpstreamTooLarge => "upstream_too_large",
            Failure::UpstreamUnreachable => "upstream_unreachable",
            Failure::ResponseWithheld => "response_withheld",
            Failure::Busy => "busy",
            Failure::TokenUnavailable => "token_unavailable",
            Failure::UpstreamTimeout => "upstream_timeout",
        }
    }

    pub(super) fn reply(self) -> Reply {
        let mut error = serde_json::json!({ "code": self.code() });
        match self {
            Failure::UpstreamRedirect(status) | Failure::UpstreamStatus(status) => {
                error["status"] = status.into();
            }
            Failure::RateLimited(seconds) => error["retry_after_seconds"] = seconds.into(),
            _ => {}
        }
        Reply {
            http: self.http(),
            body: serde_json::json!({ "ok": false, "error": error })
                .to_string()
                .into_bytes(),
        }
    }
}

pub(super) struct Reply {
    pub http: u16,
    pub body: Vec<u8>,
}

/// 기한까지 남은 시간만큼만 기다려 읽는다. 읽기마다 새 시간을 주면 느린 연결이 자리를 계속 쥔다.
fn read_some(
    stream: &mut impl Conn,
    buffer: &mut Vec<u8>,
    deadline: Instant,
) -> Result<(), Failure> {
    let mut chunk = [0u8; 4096];
    loop {
        let left = deadline.saturating_duration_since(Instant::now());
        if left.is_zero() {
            return Err(Failure::RequestTimeout);
        }
        stream.read_timeout(left).map_err(|_| Failure::BadRequest)?;
        match stream.read(&mut chunk) {
            Ok(0) => return Err(Failure::BadRequest),
            Ok(n) => {
                buffer.extend_from_slice(&chunk[..n]);
                return Ok(());
            }
            Err(e) if e.kind() == ErrorKind::Interrupted => {}
            Err(e) if matches!(e.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut) => {
                return Err(Failure::RequestTimeout);
            }
            Err(_) => return Err(Failure::BadRequest),
        }
    }
}

/// 받는 요청 둘. 그 밖의 메서드와 경로는 거부한다.
#[derive(Debug, PartialEq, Eq)]
pub(super) enum Inbound {
    /// `POST /v1/call`의 본문
    Call(Vec<u8>),
    /// `GET /v1/tools`
    Tools,
}

/// `host`가 있으면 Host 헤더와 같아야 한다.
pub(super) fn read_request(
    stream: &mut impl Conn,
    host: Option<&str>,
    deadline: Instant,
) -> Result<Inbound, Failure> {
    let mut buffer = Vec::new();
    let (head_len, head) = loop {
        read_some(stream, &mut buffer, deadline)?;
        let mut headers = [httparse::EMPTY_HEADER; MAX_HEADERS];
        let mut request = httparse::Request::new(&mut headers);
        match request.parse(&buffer) {
            Ok(httparse::Status::Complete(len)) if len <= MAX_HEAD_BYTES => {
                break (len, check_head(&request, host)?);
            }
            Ok(httparse::Status::Partial) if buffer.len() < MAX_HEAD_BYTES => {}
            Ok(_) | Err(httparse::Error::TooManyHeaders) => return Err(Failure::HeadTooLarge),
            Err(_) => return Err(Failure::BadRequest),
        }
    };
    let Head::Call(body_len) = head else {
        return Ok(Inbound::Tools);
    };
    while buffer.len() - head_len < body_len {
        read_some(stream, &mut buffer, deadline)?;
    }
    Ok(Inbound::Call(
        buffer[head_len..head_len + body_len].to_vec(),
    ))
}

/// 검사를 통과한 요청 줄과 헤더.
enum Head {
    /// 본문 길이
    Call(usize),
    Tools,
}

fn check_head(request: &httparse::Request, host: Option<&str>) -> Result<Head, Failure> {
    let tools = match (request.method, request.path) {
        (Some("POST"), Some("/v1/call")) => false,
        (Some("GET"), Some("/v1/tools")) => true,
        (Some("POST"), path) if path != Some("/v1/tools") => return Err(Failure::NotFound),
        _ => return Err(Failure::MethodNotAllowed),
    };
    let values = |name: &str| -> Vec<&[u8]> {
        request
            .headers
            .iter()
            .filter(|h| h.name.eq_ignore_ascii_case(name))
            .map(|h| h.value)
            .collect()
    };
    // 브라우저가 연 페이지가 이 포트를 부르는 것과 DNS 리바인딩을 막는다
    if !values("origin").is_empty() {
        return Err(Failure::OriginRefused);
    }
    if host.is_some_and(|host| values("host") != [host.as_bytes()]) {
        return Err(Failure::OriginRefused);
    }
    if tools {
        let no_body = values("transfer-encoding").is_empty()
            && matches!(values("content-length")[..], [] | [b"0"]);
        return no_body.then_some(Head::Tools).ok_or(Failure::BadRequest);
    }
    let json = matches!(values("content-type")[..], [value]
    if value.split(|&b| b == b';').next().is_some_and(|media| {
        media.trim_ascii().eq_ignore_ascii_case(b"application/json")
    }));
    if !json {
        return Err(Failure::UnsupportedMediaType);
    }
    if !values("transfer-encoding").is_empty() {
        return Err(Failure::BadRequest);
    }
    let [length] = values("content-length")[..] else {
        return Err(Failure::BadRequest);
    };
    if length.is_empty() || !length.iter().all(u8::is_ascii_digit) {
        return Err(Failure::BadRequest);
    }
    // 숫자만 남았으므로 해석 실패는 usize를 넘는 길이다
    std::str::from_utf8(length)
        .ok()
        .and_then(|l| l.parse().ok())
        .filter(|&l| l <= MAX_BODY_BYTES)
        .map(Head::Call)
        .ok_or(Failure::BodyTooLarge)
}

/// 응답을 쓰고 남은 요청을 버린 뒤 닫는다. 읽지 않은 데이터를 둔 채 닫으면 RST가 나가
/// 클라이언트가 응답 대신 연결 오류를 받는다. 상대가 이미 끊었으면 알릴 곳이 없어 그만둔다.
pub(super) fn respond(stream: &mut impl Conn, reply: &Reply) {
    let mut bytes = format!(
        "HTTP/1.1 {} \r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
        reply.http,
        reply.body.len()
    )
    .into_bytes();
    bytes.extend_from_slice(&reply.body);
    if write_all(stream, &bytes, Instant::now() + WRITE_DEADLINE).is_err()
        || stream.close_write().is_err()
    {
        return;
    }
    let deadline = Instant::now() + DRAIN_DEADLINE;
    let mut rest = Vec::new();
    while rest.len() < DRAIN_BYTES && read_some(stream, &mut rest, deadline).is_ok() {}
}

fn write_all(stream: &mut impl Conn, mut bytes: &[u8], deadline: Instant) -> std::io::Result<()> {
    while !bytes.is_empty() {
        let left = deadline.saturating_duration_since(Instant::now());
        if left.is_zero() {
            return Err(ErrorKind::TimedOut.into());
        }
        stream.write_timeout(left)?;
        match stream.write(bytes) {
            Ok(0) => return Err(ErrorKind::WriteZero.into()),
            Ok(n) => bytes = &bytes[n..],
            Err(e) if e.kind() == ErrorKind::Interrupted => {}
            Err(e) => return Err(e),
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc;

    /// 다른 스레드가 `bytes`를 보내고 연결을 연 채로 둔다.
    fn read(bytes: Vec<u8>) -> Result<Vec<u8>, Failure> {
        let (mut client, mut server) = UnixStream::pair().unwrap();
        let (done, wait) = mpsc::channel::<()>();
        std::thread::spawn(move || {
            // 서버가 다 읽기 전에 거부하면 쓰기가 실패할 수 있다
            let _ = client.write_all(&bytes);
            let _ = wait.recv();
        });
        let result = read_request(
            &mut server,
            Some("127.0.0.1:1"),
            Instant::now() + Duration::from_secs(5),
        );
        drop(done);
        result.map(|inbound| match inbound {
            Inbound::Call(body) => body,
            Inbound::Tools => panic!("본문이 없는 요청"),
        })
    }

    fn request(headers: &str, body: &str) -> Vec<u8> {
        format!(
            "POST /v1/call HTTP/1.1\r\nHost: 127.0.0.1:1\r\nContent-Type: application/json\r\n{headers}\r\n{body}"
        )
        .into_bytes()
    }

    #[test]
    fn request_rules() {
        assert_eq!(
            read(request("Content-Length: 2\r\n", "{}xx")).unwrap(),
            b"{}"
        );
        for headers in [
            "",
            "Content-Length: 2\r\nContent-Length: 2\r\n",
            "Content-Length: -1\r\n",
            "Content-Length: +1\r\n",
            "Content-Length: \r\n",
            "Transfer-Encoding: chunked\r\n",
            "Content-Length: 2\r\nTransfer-Encoding: chunked\r\n",
        ] {
            assert_eq!(
                read(request(headers, "{}")),
                Err(Failure::BadRequest),
                "{headers:?}"
            );
        }
        let body = "a".repeat(MAX_BODY_BYTES);
        let max = format!("Content-Length: {MAX_BODY_BYTES}\r\n");
        assert_eq!(read(request(&max, &body)).unwrap().len(), MAX_BODY_BYTES);
        for length in ["16385", "99999999999999999999999"] {
            let over = format!("Content-Length: {length}\r\n");
            assert_eq!(read(request(&over, "")), Err(Failure::BodyTooLarge));
        }

        let head = |total: usize| {
            let base = request("Content-Length: 0\r\nX: \r\n", "").len();
            let pad = "a".repeat(total - base);
            read(request(&format!("Content-Length: 0\r\nX: {pad}\r\n"), ""))
        };
        assert_eq!(head(MAX_HEAD_BYTES), Ok(Vec::new()));
        assert_eq!(head(MAX_HEAD_BYTES + 1), Err(Failure::HeadTooLarge));
        let many = "X: 1\r\n".repeat(MAX_HEADERS);
        assert_eq!(read(request(&many, "")), Err(Failure::HeadTooLarge));
    }

    #[test]
    fn slow_request_hits_deadline() {
        let (mut client, mut server) = UnixStream::pair().unwrap();
        std::thread::spawn(move || {
            for byte in request("Content-Length: 2\r\n", "{}") {
                if client.write_all(&[byte]).is_err() {
                    return;
                }
                std::thread::sleep(Duration::from_millis(20));
            }
        });
        let started = Instant::now();
        let result = read_request(&mut server, None, started + Duration::from_millis(300));
        assert_eq!(result, Err(Failure::RequestTimeout));
        assert!(started.elapsed() < Duration::from_secs(2));
    }
}
