//! 핸들러가 함께 쓰는 HTTP 클라이언트와 오류 분류. 오류에는 고정 코드만 담는다.
//! 응답 본문, 주소, 헤더, 토큰은 옮기지 않는다.

use std::path::PathBuf;
use std::time::Duration;

use serde::de::DeserializeOwned;
use serde_json::Value;
use ureq::AsSendBody;
pub(super) use ureq::http::Method;
use ureq::http::Request;

use super::handlers::ExecuteError;
use crate::token::Token;

const CONNECT_TIMEOUT: Duration = Duration::from_secs(5);
const TOTAL_TIMEOUT: Duration = Duration::from_secs(20);
const MAX_BODY_BYTES: u64 = 16_777_216;
const USER_AGENT: &str = concat!("bot-guard/", env!("CARGO_PKG_VERSION"));

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Failure {
    /// 요청을 보내지 않았다.
    TokenUnavailable,
    /// 기대와 다른 상태 코드.
    Status(u16),
    Malformed,
    Timeout,
    TooLarge,
    Transport,
}

impl From<Failure> for String {
    /// 저장소에 남는 코드.
    fn from(failure: Failure) -> String {
        match failure {
            Failure::TokenUnavailable => "token_unavailable".into(),
            Failure::Status(code) => format!("http_{code}"),
            Failure::Malformed => "response_malformed".into(),
            Failure::Timeout => "timeout".into(),
            Failure::TooLarge => "response_too_large".into(),
            Failure::Transport => "transport".into(),
        }
    }
}

impl From<Failure> for ExecuteError {
    /// 바꾸는 호출의 실패 분류. 적용되지 않은 것이 확실할 때만 `NotApplied`다.
    fn from(failure: Failure) -> ExecuteError {
        match failure {
            Failure::TokenUnavailable => ExecuteError::NotApplied(failure.into()),
            Failure::Status(code) if (400..500).contains(&code) && code != 408 => {
                ExecuteError::NotApplied(failure.into())
            }
            _ => ExecuteError::Unclear(failure.into()),
        }
    }
}

/// 토큰 하나로 부르는 서버 하나.
pub(super) struct Api {
    base_url: String,
    token_file: Option<PathBuf>,
    accept: &'static str,
    agent: ureq::Agent,
}

impl Api {
    /// `base_url`은 설정을 읽을 때 `is_base_url`로 확인한 값이다.
    pub(super) fn new(base_url: &str, token_file: Option<PathBuf>, accept: &'static str) -> Api {
        Api::with_timeouts(base_url, token_file, accept, CONNECT_TIMEOUT, TOTAL_TIMEOUT)
    }

    fn with_timeouts(
        base_url: &str,
        token_file: Option<PathBuf>,
        accept: &'static str,
        connect: Duration,
        total: Duration,
    ) -> Api {
        // 리다이렉트를 따라가거나 환경 변수의 프록시를 쓰면 토큰이 다른 곳으로 나간다
        let agent = ureq::Agent::config_builder()
            .max_redirects(0)
            .http_status_as_error(false)
            .proxy(None)
            .max_idle_connections(0)
            .timeout_connect(Some(connect))
            .timeout_global(Some(total))
            .build()
            .new_agent();
        Api {
            base_url: base_url.to_owned(),
            token_file,
            accept,
            agent,
        }
    }

    /// 200 응답의 JSON.
    pub(super) fn get<T: DeserializeOwned>(&self, path: &str) -> Result<T, Failure> {
        parse(&self.call(Method::GET, path, self.accept, (), 200)?)
    }

    /// 200 응답의 본문 바이트.
    pub(super) fn get_bytes(&self, path: &str, accept: &str) -> Result<Vec<u8>, Failure> {
        self.call(Method::GET, path, accept, (), 200)
    }

    /// 바꾸는 호출. 한 번만 보낸다.
    pub(super) fn send<T: DeserializeOwned>(
        &self,
        method: Method,
        path: &str,
        body: &Value,
        expect: u16,
    ) -> Result<T, Failure> {
        parse(&self.call(method, path, self.accept, body.to_string(), expect)?)
    }

    fn call(
        &self,
        method: Method,
        path: &str,
        accept: &str,
        body: impl AsSendBody,
        expect: u16,
    ) -> Result<Vec<u8>, Failure> {
        let mut request = Request::builder()
            .method(method)
            .uri(format!("{}{path}", self.base_url))
            .header("Accept", accept)
            .header("Content-Type", "application/json")
            .header("Accept-Encoding", "identity")
            .header("User-Agent", USER_AGENT);
        if let Some(file) = &self.token_file {
            let token = Token::read(file).map_err(|_| Failure::TokenUnavailable)?;
            request = request.header("Authorization", token.bearer());
        }
        let request = request.body(body).map_err(|_| Failure::Transport)?;
        // ureq의 오류 문자열에는 주소가 들어 있어 종류만 옮긴다
        let failure = |error: ureq::Error| match error {
            ureq::Error::Timeout(_) => Failure::Timeout,
            ureq::Error::BodyExceedsLimit(_) => Failure::TooLarge,
            _ => Failure::Transport,
        };
        let mut response = self.agent.run(request).map_err(failure)?;
        let code = response.status().as_u16();
        if code != expect {
            return Err(Failure::Status(code));
        }
        response
            .body_mut()
            .with_config()
            .limit(MAX_BODY_BYTES)
            .read_to_vec()
            .map_err(failure)
    }
}

fn parse<T: DeserializeOwned>(body: &[u8]) -> Result<T, Failure> {
    serde_json::from_slice(body).map_err(|_| Failure::Malformed)
}

/// `[A-Za-z0-9._~-]` 밖의 바이트를 퍼센트 인코딩한 쿼리 값.
pub(super) fn encode(value: &str) -> String {
    value
        .bytes()
        .map(|b| match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'.' | b'_' | b'~' | b'-' => {
                char::from(b).to_string()
            }
            _ => format!("%{b:02X}"),
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use std::io::{Read, Write};
    use std::net::TcpListener;
    use std::time::Instant;

    use serde::de::IgnoredAny;
    use serde_json::json;
    use wiremock::ResponseTemplate;

    use super::super::handlers::testing::{Mock, TOKEN};
    use super::*;

    const JSON: &str = "application/json";

    fn api(mock: &Mock) -> Api {
        Api::new(&mock.base_url(), Some(mock.token_file()), JSON)
    }

    fn post(api: &Api) -> Result<IgnoredAny, Failure> {
        api.send(Method::POST, "/x", &json!({ "a": 1 }), 201)
    }

    #[test]
    fn classification_table() {
        let mock = Mock::new("classification");
        let api = api(&mock);
        let not_applied = |code: &str| Err(ExecuteError::NotApplied(code.into()));
        let unclear = |code: &str| Err(ExecuteError::Unclear(code.into()));
        for (status, want) in [
            (201, Ok(())),
            (200, unclear("http_200")),
            (202, unclear("http_202")),
            (302, unclear("http_302")),
            (400, not_applied("http_400")),
            (401, not_applied("http_401")),
            (403, not_applied("http_403")),
            (404, not_applied("http_404")),
            (408, unclear("http_408")),
            (409, not_applied("http_409")),
            (422, not_applied("http_422")),
            (429, not_applied("http_429")),
            (499, not_applied("http_499")),
            (500, unclear("http_500")),
            (502, unclear("http_502")),
            (503, unclear("http_503")),
        ] {
            mock.on("POST /x", status, &json!({}));
            let got = post(&api).map(|_| ()).map_err(ExecuteError::from);
            assert_eq!(got, want, "{status}");
        }

        mock.respond("POST /x", ResponseTemplate::new(201).set_body_string("{"));
        let malformed = post(&api).unwrap_err();
        assert_eq!(Err(malformed.into()), unclear("response_malformed"));

        for (failure, want) in [
            (Failure::TokenUnavailable, not_applied("token_unavailable")),
            (Failure::Timeout, unclear("timeout")),
            (Failure::TooLarge, unclear("response_too_large")),
            (Failure::Transport, unclear("transport")),
        ] {
            assert_eq!(Err(failure.into()), want);
        }
    }

    #[test]
    fn request_headers_are_fixed() {
        let mock = Mock::new("headers");
        mock.on("GET /x", 200, &json!({}));
        let no_token = Api::new(&mock.base_url(), None, JSON);
        for api in [api(&mock), no_token] {
            let _: IgnoredAny = api.get("/x").unwrap();
        }
        let requests = mock.raw_requests();
        let header = |i: usize, name: &str| {
            let value = requests[i].headers.get(name)?;
            Some(value.to_str().unwrap().to_owned())
        };
        for i in 0..2 {
            assert_eq!(header(i, "accept").unwrap(), JSON);
            assert_eq!(header(i, "content-type").unwrap(), JSON);
            assert_eq!(header(i, "accept-encoding").unwrap(), "identity");
            assert_eq!(header(i, "user-agent").unwrap(), USER_AGENT);
        }
        let bearer = format!("Bearer {TOKEN}");
        assert_eq!(header(0, "authorization"), Some(bearer));
        assert_eq!(header(1, "authorization"), None);
    }

    #[test]
    fn missing_token_sends_nothing() {
        let mock = Mock::new("no-token");
        mock.on("POST /x", 201, &json!({}));
        let api = api(&mock);
        std::fs::remove_file(mock.token_file()).unwrap();
        assert_eq!(post(&api).unwrap_err(), Failure::TokenUnavailable);
        assert!(mock.log().is_empty());
    }

    #[test]
    fn redirect_is_not_followed() {
        let mock = Mock::new("redirect");
        mock.on("GET /y", 201, &json!({}));
        mock.on("POST /y", 201, &json!({}));
        for status in [301, 302, 307, 308] {
            let to = format!("{}/y", mock.base_url());
            let redirect = ResponseTemplate::new(status).insert_header("location", to);
            mock.respond("POST /x", redirect);
            assert_eq!(post(&api(&mock)).unwrap_err(), Failure::Status(status));
        }
        assert_eq!(mock.log(), ["POST /x"; 4]);
    }

    #[test]
    fn body_limit_is_reported() {
        let mock = Mock::new("body-limit");
        let api = api(&mock);
        let limit = usize::try_from(MAX_BODY_BYTES).unwrap();
        for (len, want) in [(limit, Ok(limit)), (limit + 1, Err(Failure::TooLarge))] {
            let body = ResponseTemplate::new(200).set_body_bytes(vec![b'a'; len]);
            mock.respond("GET /x", body);
            assert_eq!(api.get_bytes("/x", JSON).map(|b| b.len()), want);
        }
    }

    #[test]
    fn timeout_and_lost_connection_are_unclear() {
        // 응답하지 않는 서버, 본문 중간에 멈춘 서버, 바로 끊는 서버
        for (sent, stall, want) in [
            ("", true, Failure::Timeout),
            (
                "HTTP/1.1 201 Created\r\nContent-Length: 10\r\n\r\n{",
                true,
                Failure::Timeout,
            ),
            ("", false, Failure::Transport),
        ] {
            let listener = TcpListener::bind("127.0.0.1:0").unwrap();
            let base_url = format!("http://{}", listener.local_addr().unwrap());
            std::thread::spawn(move || {
                let (mut stream, _) = listener.accept().unwrap();
                let mut head = [0u8; 4096];
                assert!(stream.read(&mut head).unwrap() > 0);
                stream.write_all(sent.as_bytes()).unwrap();
                if stall {
                    std::thread::sleep(Duration::from_secs(5));
                }
            });
            let limit = Duration::from_millis(500);
            let api = Api::with_timeouts(&base_url, None, JSON, limit, limit);
            let started = Instant::now();
            assert_eq!(post(&api).unwrap_err(), want, "{sent:?} {stall}");
            assert!(started.elapsed() < Duration::from_secs(3));
        }
    }

    const PROXY_CHILD: &str = "BG_HTTP_PROXY_CHILD";

    /// 환경 변수를 바꾸는 대신 이 테스트만 자식 프로세스로 다시 띄운다.
    #[test]
    fn environment_proxy_is_ignored() {
        if std::env::var_os(PROXY_CHILD).is_some() {
            let mock = Mock::new("env-proxy");
            mock.on("POST /x", 201, &json!({}));
            assert!(post(&api(&mock)).is_ok());
            return;
        }
        let output = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "exec::http::tests::environment_proxy_is_ignored"])
            .env(PROXY_CHILD, "1")
            .env("ALL_PROXY", "http://127.0.0.1:1")
            .env("HTTP_PROXY", "http://127.0.0.1:1")
            .env_remove("NO_PROXY")
            .env_remove("no_proxy")
            .output()
            .unwrap();
        let stdout = String::from_utf8_lossy(&output.stdout);
        assert!(output.status.success(), "{stdout}");
        assert!(stdout.contains("1 passed"), "{stdout}");
    }

    #[test]
    fn query_values_are_encoded_by_byte() {
        assert_eq!(encode("aZ09._~-"), "aZ09._~-");
        assert_eq!(
            encode("a:b/c&d=e%+ 가"),
            "a%3Ab%2Fc%26d%3De%25%2B%20%EA%B0%80"
        );
    }
}
