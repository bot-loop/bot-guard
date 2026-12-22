//! `bot-guard run --policy <파일> -- <명령> [인자...]`. 계약은 `docs/design/tasks/bg-11.md`.

use std::ffi::OsString;
use std::path::PathBuf;
use std::process::ExitCode;

use bot_guard::sandbox::{self, Refusal};

const USAGE: &str = "bot-guard run --policy <파일> -- <명령> [인자...]";

/// 런처의 거부를 나타내는 종료 코드.
const REFUSED: u8 = 125;

fn main() -> ExitCode {
    let args: Vec<OsString> = std::env::args_os().skip(1).collect();
    match parse(&args).and_then(|(policy, command)| sandbox::run(&policy, &command)) {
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
