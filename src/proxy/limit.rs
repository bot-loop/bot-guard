//! 상류로 보내는 호출 수의 상한. 지난 60초 안에 보낸 시각을 들고 있는 미끄럼 창.

use std::collections::VecDeque;
use std::time::{Duration, Instant};

const WINDOW: Duration = Duration::from_secs(60);

pub(super) struct RateLimit {
    max: usize,
    sent: VecDeque<Instant>,
}

impl RateLimit {
    pub(super) fn new(max: usize) -> RateLimit {
        RateLimit {
            max,
            sent: VecDeque::new(),
        }
    }

    /// 자리가 있으면 하나 쓴다. 없으면 자리가 날 때까지의 초.
    pub(super) fn take(&mut self, now: Instant) -> Result<(), u64> {
        while let Some(&oldest) = self.sent.front() {
            let age = now.saturating_duration_since(oldest);
            if age >= WINDOW {
                self.sent.pop_front();
            } else if self.sent.len() < self.max {
                break;
            } else {
                return Err((WINDOW - age).as_nanos().div_ceil(1_000_000_000) as u64);
            }
        }
        self.sent.push_back(now);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn window_boundary() {
        let mut limit = RateLimit::new(2);
        let start = Instant::now();
        let mut at = |millis| limit.take(start + Duration::from_millis(millis));
        assert_eq!(at(0), Ok(()));
        assert_eq!(at(500), Ok(()));
        assert_eq!(at(1_000), Err(59));
        assert_eq!(at(59_999), Err(1));
        assert_eq!(at(60_000), Ok(()));
        assert_eq!(at(60_001), Err(1));
    }

    #[test]
    fn wait_is_at_most_a_minute() {
        let mut limit = RateLimit::new(1);
        let start = Instant::now();
        assert_eq!(limit.take(start), Ok(()));
        assert_eq!(limit.take(start), Err(60));
    }
}
