//! 도구 호출 하나. 도구 찾기, 인자 검사, 토큰 읽기, 상류 호출, 유출 검사, 로그.

use std::time::{Duration, Instant};

use serde::Deserialize;
use serde_json::{Map, Value};

use super::allow;
use super::config::{Config, Tool};
use super::http::{Failure, Reply};
use super::log;
use super::token::Token;

const MAX_UPSTREAM_BYTES: u64 = 1_048_576;
const USER_AGENT: &str = concat!("bot-guard/", env!("CARGO_PKG_VERSION"));

pub(super) struct Timeouts {
    pub connect: Duration,
    pub total: Duration,
}

pub(super) struct Proxy {
    config: Config,
    agent: ureq::Agent,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Request {
    tool: String,
    args: Map<String, Value>,
}

/// 로그 한 줄에 들어갈 값. 호출자가 보낸 문자열은 담지 않는다.
struct Record<'a> {
    tool: &'a str,
    status: Option<u16>,
    token: Option<Token>,
}

impl Proxy {
    pub(super) fn new(config: Config, timeouts: Timeouts) -> Proxy {
        // 리다이렉트를 따라가거나 환경 변수의 프록시를 쓰면 토큰이 다른 곳으로 나간다
        let agent = ureq::Agent::config_builder()
            .max_redirects(0)
            .http_status_as_error(false)
            .proxy(None)
            .max_idle_connections(0)
            .timeout_connect(Some(timeouts.connect))
            .timeout_global(Some(timeouts.total))
            .build()
            .new_agent();
        Proxy { config, agent }
    }

    pub(super) fn call(&self, request: &[u8]) -> Reply {
        let started = Instant::now();
        let mut record = Record {
            tool: "-",
            status: None,
            token: None,
        };
        let (mut reply, mut result) = match self.perform(request, &mut record) {
            Ok(body) => {
                let body = serde_json::json!({ "ok": true, "body": body });
                let reply = Reply {
                    http: 200,
                    body: body.to_string().into_bytes(),
                };
                (reply, "ok")
            }
            Err(failure) => (failure.reply(), failure.code()),
        };
        // 성공과 오류가 모두 지나는 한 곳에서, 보낼 바이트를 다 만든 뒤에 본다
        if record.token.is_some_and(|t| t.appears_in(&reply.body)) {
            reply = Failure::ResponseWithheld.reply();
            result = Failure::ResponseWithheld.code();
        }
        let status = record.status.map_or("-".to_owned(), |s| s.to_string());
        log(&format!(
            "call tool={} result={result} status={status} bytes={} ms={}",
            record.tool,
            reply.body.len(),
            started.elapsed().as_millis()
        ));
        reply
    }

    fn perform<'a>(&'a self, request: &[u8], record: &mut Record<'a>) -> Result<String, Failure> {
        // serde는 배열도 구조체로 해석하므로 객체인지 먼저 본다
        if !request.trim_ascii_start().starts_with(b"{") {
            return Err(Failure::BadRequest);
        }
        let request: Request = serde_json::from_slice(request).map_err(|_| Failure::BadRequest)?;
        let (name, tool) = self
            .config
            .tool(&request.tool)
            .ok_or(Failure::UnknownTool)?;
        record.tool = name;
        let path = tool.path(&request.args).ok_or(Failure::BadArgs)?;
        let upstream = self.config.upstream(tool);
        let token = Token::read(&upstream.token_file).map_err(|_| Failure::TokenUnavailable)?;
        let token = record.token.insert(token);
        self.get(tool, &path, token, &mut record.status)
    }

    /// 상류로 나가는 유일한 요청. 에이전트가 보낸 헤더는 넘기지 않는다.
    fn get(
        &self,
        tool: &Tool,
        path: &str,
        token: &Token,
        status: &mut Option<u16>,
    ) -> Result<String, Failure> {
        let upstream = self.config.upstream(tool);
        // ureq의 오류 문자열에는 주소가 들어 있어 종류만 옮긴다
        let failure = |error: ureq::Error| match error {
            ureq::Error::Timeout(_) => Failure::UpstreamTimeout,
            ureq::Error::BodyExceedsLimit(_) => Failure::UpstreamTooLarge,
            _ => Failure::UpstreamUnreachable,
        };
        let mut response = self
            .agent
            .get(format!("{}{path}", upstream.base_url))
            .header("Authorization", token.bearer())
            .header("Accept", &upstream.accept)
            .header("Accept-Encoding", "identity")
            .header("User-Agent", USER_AGENT)
            .call()
            .map_err(failure)?;
        let code = response.status().as_u16();
        *status = Some(code);
        if (300..400).contains(&code) {
            return Err(Failure::UpstreamRedirect(code));
        }
        if code != 200 {
            return Err(Failure::UpstreamStatus(code));
        }
        if tool.endpoint.raw_only {
            let media = response
                .headers()
                .get("content-type")
                .and_then(|value| value.to_str().ok())
                .and_then(|value| value.split(';').next())
                .map(str::trim);
            if media != Some(allow::RAW) {
                return Err(Failure::UpstreamNotFile);
            }
        }
        // 압축된 본문은 유출 검사를 거칠 수 없다
        if response.headers().contains_key("content-encoding") {
            return Err(Failure::UpstreamNotText);
        }
        let body = response
            .body_mut()
            .with_config()
            .limit(MAX_UPSTREAM_BYTES)
            .read_to_vec()
            .map_err(failure)?;
        String::from_utf8(body).map_err(|_| Failure::UpstreamNotText)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::proxy::test_dir;
    use std::io::{Read, Write};
    use std::net::TcpListener;
    use std::os::unix::fs::PermissionsExt;

    #[test]
    fn timeout_is_reported() {
        let dir = test_dir("timeout");
        let token = dir.join("token");
        std::fs::write(&token, "ghs_FAKEFAKEFAKEFAKE").unwrap();
        std::fs::set_permissions(&token, std::fs::Permissions::from_mode(0o400)).unwrap();
        // 헤더 전에 멈춘 상류와 본문 중간에 멈춘 상류
        for sent in ["", "HTTP/1.1 200 OK\r\nContent-Length: 10\r\n\r\nab"] {
            let listener = TcpListener::bind("127.0.0.1:0").unwrap();
            let port = listener.local_addr().unwrap().port();
            std::thread::spawn(move || {
                let (mut stream, _) = listener.accept().unwrap();
                let mut head = [0u8; 4096];
                assert!(stream.read(&mut head).unwrap() > 0);
                stream.write_all(sent.as_bytes()).unwrap();
                std::thread::sleep(Duration::from_secs(5));
            });
            let config = format!(
                "version = 1\n[upstreams.a]\nbase_url = \"http://127.0.0.1:{port}\"\n\
                 token_file = \"{}\"\naccept = \"a/b\"\n\
                 [[tools]]\nname = \"t\"\nupstream = \"a\"\npath = \"/v1/queries/x\"\nargs = {{}}\n",
                token.display()
            );
            let proxy = Proxy::new(
                Config::parse(config.as_bytes()).unwrap(),
                Timeouts {
                    connect: Duration::from_millis(500),
                    total: Duration::from_millis(500),
                },
            );
            let started = Instant::now();
            let reply = proxy.call(br#"{"tool":"t","args":{}}"#);
            assert_eq!(reply.http, 504, "{sent:?}");
            assert_eq!(
                reply.body,
                br#"{"error":{"code":"upstream_timeout"},"ok":false}"#
            );
            assert!(started.elapsed() < Duration::from_secs(3));
        }
        std::fs::remove_dir_all(dir).unwrap();
    }
}
