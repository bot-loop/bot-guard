//! 액션별 확인, 호출, 되읽기. 계약은 `docs/design/v0.1-executor.md`.

mod block_ip;
mod create_issue;
pub(crate) mod github;
mod mute_alert;
mod open_pr;
mod promote_deploy;
#[cfg(test)]
pub(super) mod testing;

use super::{Attachments, Now};
use crate::approval::Approval;
use crate::config::ExecConfig;
use block_ip::BlockIp;
use create_issue::CreateIssue;
use github::GitHub;
use mute_alert::MuteAlert;
use open_pr::OpenPr;
use promote_deploy::PromoteDeploy;

/// 구현한 핸들러 이름. handlers.txt와 같다.
pub const NAMES: &[&str] = &[
    "block_ip",
    "create_issue",
    "mute_alert",
    "open_pr",
    "promote_deploy",
];

/// 설정이 있는 핸들러만 만든다.
pub fn build(cfg: &ExecConfig, now: &Now) -> Vec<(&'static str, Box<dyn Handler>)> {
    let mut handlers: Vec<(&'static str, Box<dyn Handler>)> = Vec::new();
    if let Some(block_ip) = &cfg.block_ip {
        handlers.push(("block_ip", Box::new(BlockIp::new(block_ip, now))));
    }
    if let Some(github) = &cfg.github {
        handlers.push(("create_issue", Box::new(CreateIssue(GitHub::new(github)))));
    }
    if let Some(alertmanager) = &cfg.alertmanager {
        let handler = MuteAlert::new(alertmanager, now);
        handlers.push(("mute_alert", Box::new(handler)));
    }
    if let Some(github) = &cfg.github {
        handlers.push((
            "open_pr",
            Box::new(OpenPr {
                github: GitHub::new(github),
                allowed: cfg.open_pr.clone(),
            }),
        ));
        if let Some(promote) = &cfg.promote {
            handlers.push((
                "promote_deploy",
                Box::new(PromoteDeploy {
                    github: GitHub::new(github),
                    config: promote.clone(),
                }),
            ));
        }
    }
    handlers
}

/// 오류 문자열에 토큰, 요청 헤더, 첨부 내용을 넣지 않는다. 저장소에 남는다.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ExecuteError {
    /// 적용되지 않은 것이 확실할 때만: 요청을 보내기 전 실패, 대상이 명시적으로 거부(408을 뺀 4xx).
    NotApplied(String),
    /// 그 밖의 전부: 시간 초과, 연결 끊김, 408, 5xx, 응답 해석 실패.
    Unclear(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Observation {
    Applied {
        external_ref: String,
    },
    Absent,
    Mismatch {
        external_ref: String,
        detail: String,
    },
    Undetermined(String),
    /// 이 액션은 대상을 다시 읽는 방법이 아직 없음.
    NoReader,
}

pub trait Handler: Send + Sync {
    /// 읽기만 한다. 바깥 시스템을 바꾸지 않는다.
    fn check(&self, approval: &Approval, attachments: &Attachments) -> Result<(), String>;
    /// 바깥 시스템을 바꾸는 호출. 스스로 재시도하지 않는다. 시간 제한을 반드시 둔다.
    /// 죽은 프로세스는 응답을 잃으므로 `proposal_id`를 대상에 남겨 되읽기 때 찾을 수 있게 한다.
    fn execute(&self, approval: &Approval, attachments: &Attachments) -> Result<(), ExecuteError>;
    /// 읽기만 한다. 재시작 뒤 새 프로세스에서 첨부 없이 승인 내용만으로 답할 수 있어야 한다.
    fn readback(&self, approval: &Approval) -> Observation;
    /// 호출 뒤 이만큼 지나야 `Absent`를 실패로 확정한다. 0 이상.
    /// 호출 직전 시각부터 재므로 `execute`의 시간 제한보다 길게 둔다.
    fn settle_secs(&self) -> i64;
}

pub trait Resolver: Send + Sync {
    /// 허용 목록 검사. 거부하면 고정 코드를 돌려준다.
    fn for_execute(&self, approval: &Approval) -> Result<&dyn Handler, String>;
    /// 되읽기용. 허용 목록에서 빠진 버전이라도 핸들러가 남아 있으면 돌려준다.
    fn for_readback(&self, approval: &Approval) -> Option<&dyn Handler>;
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::*;
    use crate::config::GuardConfig;

    #[test]
    fn names_match_file_and_build() {
        let file: Vec<&str> = include_str!("handlers.txt").lines().collect();
        assert_eq!(file, NAMES);
        assert!(NAMES.is_sorted());

        let now: Now = Arc::new(|| 0);
        let example = include_str!("../../../guard.toml.example");
        let names = |cfg: &ExecConfig| -> Vec<&str> {
            build(cfg, &now).iter().map(|(name, _)| *name).collect()
        };
        let mut cfg = GuardConfig::from_toml_str(example).unwrap().exec.unwrap();
        assert_eq!(names(&cfg), NAMES);

        let github = cfg.github.take();
        assert_eq!(names(&cfg), ["block_ip", "mute_alert"]);

        cfg.github = github;
        cfg.alertmanager = None;
        assert_eq!(
            names(&cfg),
            ["block_ip", "create_issue", "open_pr", "promote_deploy"]
        );

        cfg.promote = None;
        assert_eq!(names(&cfg), ["block_ip", "create_issue", "open_pr"]);

        cfg.github = None;
        assert_eq!(names(&cfg), ["block_ip"]);

        cfg.block_ip = None;
        assert!(names(&cfg).is_empty());
    }
}
