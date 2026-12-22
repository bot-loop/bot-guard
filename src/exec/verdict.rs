//! 실행 상태와 되읽기 결과 판정. 입출력이 없다.

use super::handlers::Observation;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum State {
    Started,
    Succeeded,
    Failed,
    Unknown,
}

impl State {
    /// DB 값.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Started => "started",
            Self::Succeeded => "succeeded",
            Self::Failed => "failed",
            Self::Unknown => "unknown",
        }
    }

    pub(super) fn parse(s: &str) -> Option<State> {
        [Self::Started, Self::Succeeded, Self::Failed, Self::Unknown]
            .into_iter()
            .find(|state| state.as_str() == s)
    }

    /// 공통 기록의 `bot.execution_status`. `started`는 내보내지 않는다.
    pub fn record_status(self) -> Option<&'static str> {
        match self {
            Self::Started => None,
            Self::Succeeded => Some("success"),
            Self::Failed => Some("failure"),
            Self::Unknown => Some("undecidable"),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Verdict {
    pub state: State,
    pub reason: &'static str,
    pub detail: String,
    pub external_ref: String,
}

impl Verdict {
    pub(super) fn new(state: State, reason: &'static str, detail: String) -> Verdict {
        Verdict {
            state,
            reason,
            detail,
            external_ref: String::new(),
        }
    }
}

/// `Absent`는 호출 뒤 `settle_secs`가 지나야 실패다. 시계가 뒤로 가면 미확인으로 남는다.
pub(super) fn judge(obs: Observation, calling_at: i64, now: i64, settle_secs: i64) -> Verdict {
    match obs {
        Observation::Applied { external_ref } => Verdict {
            external_ref,
            ..Verdict::new(State::Succeeded, "readback_ok", String::new())
        },
        Observation::Absent if now.saturating_sub(calling_at) >= settle_secs => {
            Verdict::new(State::Failed, "readback_absent", String::new())
        }
        Observation::Absent => Verdict::new(State::Unknown, "settling", String::new()),
        Observation::Mismatch {
            external_ref,
            detail,
        } => Verdict {
            external_ref,
            ..Verdict::new(State::Failed, "readback_mismatch", detail)
        },
        Observation::Undetermined(why) => {
            Verdict::new(State::Unknown, "readback_undetermined", why)
        }
        Observation::NoReader => Verdict::new(State::Unknown, "no_reader", String::new()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn verdict(state: State, reason: &'static str, detail: &str, external_ref: &str) -> Verdict {
        Verdict {
            state,
            reason,
            detail: detail.into(),
            external_ref: external_ref.into(),
        }
    }

    #[test]
    fn judge_table() {
        let applied = Observation::Applied {
            external_ref: "r".into(),
        };
        let mismatch = Observation::Mismatch {
            external_ref: "r".into(),
            detail: "d".into(),
        };
        let ok = verdict(State::Succeeded, "readback_ok", "", "r");
        let absent = verdict(State::Failed, "readback_absent", "", "");
        let settling = verdict(State::Unknown, "settling", "", "");
        let cases = [
            (applied, 100, 30, ok),
            (Observation::Absent, 129, 30, settling.clone()),
            (Observation::Absent, 130, 30, absent.clone()),
            (Observation::Absent, 100, 0, absent),
            (Observation::Absent, 99, 0, settling.clone()),
            (Observation::Absent, i64::MIN, 30, settling),
            (
                mismatch,
                100,
                30,
                verdict(State::Failed, "readback_mismatch", "d", "r"),
            ),
            (
                Observation::Undetermined("503".into()),
                1000,
                30,
                verdict(State::Unknown, "readback_undetermined", "503", ""),
            ),
            (
                Observation::NoReader,
                1000,
                30,
                verdict(State::Unknown, "no_reader", "", ""),
            ),
        ];
        for (obs, now, settle, want) in cases {
            let label = format!("{obs:?} now={now} settle={settle}");
            assert_eq!(judge(obs, 100, now, settle), want, "{label}");
        }
    }

    #[test]
    fn record_status_matches_bot_record() {
        assert_eq!(State::Started.record_status(), None);
        assert_eq!(State::Succeeded.record_status(), Some("success"));
        assert_eq!(State::Failed.record_status(), Some("failure"));
        assert_eq!(State::Unknown.record_status(), Some("undecidable"));
    }
}
