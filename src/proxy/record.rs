//! 호출 하나의 기록. bot-record의 `record.Step`과 같은 모양이다.

use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde_json::{Value, json};

/// `bot.tool.result_status`의 값.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum ResultStatus {
    Ok,
    Empty,
    Error,
}

impl ResultStatus {
    fn as_str(self) -> &'static str {
        match self {
            ResultStatus::Ok => "ok",
            ResultStatus::Empty => "empty",
            ResultStatus::Error => "error",
        }
    }
}

/// bot-record의 단계 하나. 끝 시각은 시작에 단조 시계로 잰 시간을 더해 시작보다 앞서지 않는다.
pub(super) fn span(tool: &str, start: SystemTime, took: Duration, status: ResultStatus) -> Value {
    json!({
        "name": tool,
        "start": rfc3339(start),
        "end": rfc3339(start + took),
        "attrs": {
            "bot.tool.name": tool,
            "bot.tool.readonly": true,
            "bot.tool.result_status": status.as_str(),
        },
    })
}

/// 밀리초까지의 UTC. 1970년보다 이른 시각은 1970-01-01로 적는다.
pub(super) fn rfc3339(time: SystemTime) -> String {
    let since = time.duration_since(UNIX_EPOCH).unwrap_or_default();
    let (year, month, day) = civil_from_days(since.as_secs() / 86_400);
    let second = since.as_secs() % 86_400;
    format!(
        "{year:04}-{month:02}-{day:02}T{:02}:{:02}:{:02}.{:03}Z",
        second / 3600,
        second / 60 % 60,
        second % 60,
        since.subsec_millis()
    )
}

/// 1970-01-01부터 센 날수를 그레고리력 날짜로 바꾼다.
/// <https://howardhinnant.github.io/date_algorithms.html>의 `civil_from_days`에서 음수를 뺀 것.
fn civil_from_days(days: u64) -> (u64, u64, u64) {
    // 윤일이 해의 끝에 오도록 0000-03-01부터 400년 단위로 센다
    let shifted = days + 719_468;
    let era = shifted / 146_097;
    let day_of_era = shifted % 146_097;
    let year_of_era =
        (day_of_era - day_of_era / 1460 + day_of_era / 36_524 - day_of_era / 146_096) / 365;
    let day_of_year = day_of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
    let from_march = (5 * day_of_year + 2) / 153;
    let day = day_of_year - (153 * from_march + 2) / 5 + 1;
    let month = if from_march < 10 {
        from_march + 3
    } else {
        from_march - 9
    };
    let year = year_of_era + era * 400 + u64::from(month <= 2);
    (year, month, day)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rfc3339_vectors() {
        for (millis, text) in [
            (0, "1970-01-01T00:00:00.000Z"),
            (951_782_400_000, "2000-02-29T00:00:00.000Z"),
            (1_735_689_599_999, "2024-12-31T23:59:59.999Z"),
            (4_107_542_400_000, "2100-03-01T00:00:00.000Z"),
        ] {
            assert_eq!(rfc3339(UNIX_EPOCH + Duration::from_millis(millis)), text);
        }
    }

    #[test]
    fn span_is_a_bot_record_step() {
        let start = UNIX_EPOCH + Duration::from_millis(1_735_689_599_999);
        assert_eq!(
            span(
                "read_issue",
                start,
                Duration::from_millis(2),
                ResultStatus::Empty
            ),
            json!({
                "name": "read_issue",
                "start": "2024-12-31T23:59:59.999Z",
                "end": "2025-01-01T00:00:00.001Z",
                "attrs": {
                    "bot.tool.name": "read_issue",
                    "bot.tool.readonly": true,
                    "bot.tool.result_status": "empty",
                },
            })
        );
    }
}
