//! `bot-guard run --policy <파일> -- <명령> [인자...]`,
//! `bot-guard proxy --config <파일> --listen <주소>`, `bot-guard mcp --connect <주소>`,
//! `bot-guard exec init|run|reconcile|cleanup`.
//! 계약은 `docs/design/tasks/bg-11.md`, `bg-16.md`, `docs/design/v0.3-proxy.md`, `v0.1-executor.md`.

use std::ffi::OsString;
use std::path::PathBuf;
use std::process::ExitCode;

use bot_guard::exec;
use bot_guard::mcp;
use bot_guard::proxy::{self, Listen};
use bot_guard::sandbox::{self, Refusal};

const USAGE: &str = "bot-guard run --policy <파일> -- <명령> [인자...]";
const PROXY_USAGE: &str =
    "bot-guard proxy --config <파일> --listen <유닉스 소켓 절대 경로 또는 127.0.0.1:포트>";
const MCP_USAGE: &str = "bot-guard mcp --connect 127.0.0.1:<1~65535>";

/// 런처와 실행기의 거부를 나타내는 종료 코드.
const REFUSED: u8 = 125;

fn main() -> ExitCode {
    let args: Vec<OsString> = std::env::args_os().skip(1).collect();
    let outcome = match args.split_first() {
        Some((sub, rest)) if sub == "proxy" => {
            parse_proxy(rest).and_then(|(config, listen)| proxy::serve(&config, &listen))
        }
        Some((sub, rest)) if sub == "mcp" => parse_mcp(rest).and_then(mcp::serve),
        Some((sub, rest)) if sub == "exec" => exec::cli::main(rest),
        _ => parse(&args).and_then(|(policy, command)| sandbox::run(&policy, &command)),
    };
    match outcome {
        Ok(code) => ExitCode::from(code),
        Err(refusal) => {
            // 표준 오류에 쓰지 못해도 종료 코드가 거부를 알린다
            let _ = sandbox::log(&format!("refused: {refusal}"));
            ExitCode::from(REFUSED)
        }
    }
}

/// 받는 형태는 하나뿐이다. 순서가 다르거나 모르는 옵션이 있으면 거부한다.
fn parse(args: &[OsString]) -> Result<(PathBuf, Vec<String>), Refusal> {
    let usage = || Refusal::new("usage", USAGE);
    let [sub, rest @ ..] = args else {
        return Err(usage());
    };
    if sub != "run" {
        return Err(usage());
    }
    match rest {
        [] => Err(Refusal::new("policy_required", USAGE)),
        [first, ..] if first == "--" => Err(Refusal::new("policy_required", USAGE)),
        [option, file, separator, command @ ..]
            if option == "--policy" && separator == "--" && !command.is_empty() =>
        {
            let command = command
                .iter()
                .map(|a| a.to_str().map(str::to_owned))
                .collect::<Option<Vec<_>>>()
                .ok_or_else(|| Refusal::new("usage", "명령 인자가 UTF-8이 아닙니다"))?;
            Ok((PathBuf::from(file), command))
        }
        _ => Err(usage()),
    }
}

/// `proxy` 뒤의 인자. 토큰을 받는 옵션은 없다.
fn parse_proxy(args: &[OsString]) -> Result<(PathBuf, Listen), Refusal> {
    let usage = || Refusal::new("usage", PROXY_USAGE);
    let [config, file, listen, address] = args else {
        return Err(usage());
    };
    if config != "--config" || listen != "--listen" {
        return Err(usage());
    }
    let address = Listen::parse(address).ok_or_else(usage)?;
    Ok((PathBuf::from(file), address))
}

/// `mcp` 뒤의 인자. 도구 프록시의 TCP 포트를 돌려준다.
fn parse_mcp(args: &[OsString]) -> Result<u16, Refusal> {
    let port = match args {
        [option, address] if option == "--connect" => match Listen::parse(address) {
            Some(Listen::Tcp(port)) if port != 0 => Some(port),
            _ => None,
        },
        _ => None,
    };
    port.ok_or_else(|| Refusal::new("usage", MCP_USAGE))
}
