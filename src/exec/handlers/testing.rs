//! 핸들러 단위 테스트 도우미. 127.0.0.1의 mock 서버와 가짜 토큰 파일을 쓴다.

use std::collections::BTreeMap;
use std::os::unix::fs::PermissionsExt;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use serde_json::{Value, json};
use wiremock::matchers::any;
use wiremock::{MockServer, Request, ResponseTemplate};

use super::github::sha256_hex;
use super::{Handler, build};
use crate::approval::{Approval, Attachment};
use crate::config::GuardConfig;
use crate::exec::Now;

pub(crate) const TOKEN: &str = "ghs_FAKEFAKEFAKEFAKE";
pub(crate) const LOGIN: &str = "example-bot";
pub(crate) const REPO: &str = "example-org/example-repo";
pub(crate) const APPROVED_AT: i64 = 1_800_000_000;

type Routes = Arc<Mutex<BTreeMap<String, ResponseTemplate>>>;

/// `on`으로 정한 요청에만 답하고 나머지는 404인 서버.
pub(crate) struct Mock {
    routes: Routes,
    server: MockServer,
    runtime: tokio::runtime::Runtime,
    dir: PathBuf,
}

fn line(request: &Request) -> String {
    let url = &request.url;
    let query = url.query().map_or(String::new(), |q| format!("?{q}"));
    format!("{} {}{query}", request.method, url.path())
}

impl Mock {
    /// `name`은 테스트마다 다르다. 토큰 파일을 두는 폴더 이름이 된다.
    pub(crate) fn new(name: &str) -> Mock {
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(1)
            .enable_all()
            .build()
            .unwrap();
        let server = runtime.block_on(MockServer::start());
        let routes = Routes::default();
        let answers = routes.clone();
        let answer = move |request: &Request| {
            let routes = answers.lock().unwrap();
            routes
                .get(&line(request))
                .cloned()
                .unwrap_or_else(|| ResponseTemplate::new(404))
        };
        runtime.block_on(server.register(wiremock::Mock::given(any()).respond_with(answer)));
        let dir = crate::proxy::test_dir(&format!("handler-{name}"));
        let mock = Mock {
            routes,
            server,
            runtime,
            dir,
        };
        std::fs::write(mock.token_file(), TOKEN).unwrap();
        let mode = std::fs::Permissions::from_mode(0o600);
        std::fs::set_permissions(mock.token_file(), mode).unwrap();
        mock
    }

    pub(crate) fn token_file(&self) -> PathBuf {
        self.dir.join("token")
    }

    pub(crate) fn base_url(&self) -> String {
        self.server.uri()
    }

    /// `request`는 `POST /repos/a/b/issues?x=1`처럼 메서드, 경로, 쿼리 전체. 다시 부르면 바꾼다.
    pub(crate) fn respond(&self, request: &str, response: ResponseTemplate) {
        let mut routes = self.routes.lock().unwrap();
        routes.insert(request.into(), response);
    }

    pub(crate) fn on(&self, request: &str, status: u16, body: &Value) {
        self.respond(request, ResponseTemplate::new(status).set_body_json(body));
    }

    pub(crate) fn raw_requests(&self) -> Vec<Request> {
        self.runtime
            .block_on(self.server.received_requests())
            .unwrap()
    }

    /// 받은 요청의 메서드와 주소.
    pub(crate) fn log(&self) -> Vec<String> {
        self.raw_requests().iter().map(line).collect()
    }

    /// 받은 요청 가운데 하나의 JSON 본문.
    pub(crate) fn sent(&self, request: &str) -> Value {
        let requests = self.raw_requests();
        let mut found = requests.iter().filter(|r| line(r) == request);
        let body = found.next().unwrap().body_json().unwrap();
        assert!(found.next().is_none(), "두 번 보냄: {request}");
        body
    }

    /// 이 서버를 가리키는 설정으로 만든 핸들러.
    pub(crate) fn handler(&self, name: &str) -> Box<dyn Handler> {
        // RFC 8032 7.1 TEST 1 공개 키(시험용)
        let toml = format!(
            "[approval]\nmin_approvers = 1\nmax_ttl_secs = 86400\nclock_skew_secs = 60\n\
             [[approval.keys]]\nid = \"a\"\npublic_key = \"11qYAYKxCrfVS_7TyWQHOg7hcvPapiMlrwIaaPcHURo\"\n\
             [exec.github]\nbase_url = {:?}\nlogin = {LOGIN:?}\ntoken_file = {:?}\n\
             [[exec.open_pr]]\nrepo = {REPO:?}\nbase = \"main\"\npaths = [\"docs/\", \"README.md\"]\n",
            self.base_url(),
            self.token_file(),
        );
        let cfg = GuardConfig::from_toml_str(&toml).unwrap().exec.unwrap();
        let now: Now = Arc::new(|| APPROVED_AT + 10);
        let mut handlers = build(&cfg, &now).into_iter();
        handlers.find(|(n, _)| *n == name).unwrap().1
    }
}

impl Drop for Mock {
    fn drop(&mut self) {
        std::fs::remove_dir_all(&self.dir).unwrap();
    }
}

/// `files`는 `(이름, 내용)`이고 해시와 크기를 계산해 적는다.
pub(crate) fn approval(action: &str, params: Value, files: &[(&str, &[u8])]) -> Approval {
    let mut approval: Approval = serde_json::from_value(json!({
        "proposal_id": "prop-0001", "action": action, "target": REPO, "reason": "",
        "bound_sha": "", "approvers": ["alice"], "approved_at": APPROVED_AT,
        "expires_at": APPROVED_AT + 3600, "nonce": "a".repeat(32), "traceparent": "",
        "action_type_version": "0123456789abcdef", "params": params, "attachments": [],
        "card_template": 1, "card_sha256": "0".repeat(64),
    }))
    .unwrap();
    approval.attachments = files
        .iter()
        .map(|(name, bytes)| Attachment {
            name: (*name).into(),
            sha256: sha256_hex(bytes),
            size: i64::try_from(bytes.len()).unwrap(),
        })
        .collect();
    approval
}

pub(crate) fn issue_approval(body: &[u8]) -> Approval {
    let params = json!({
        "tracker": "github", "container": REPO, "title": "응답 지연 증가", "body": "body.md",
        "labels": ["bug", "ops"], "dedupe_key": "k", "evidence": "alert:1",
    });
    approval("create_issue", params, &[("body.md", body)])
}
