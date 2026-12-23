//! 게이트웨이의 차단 목록에 만료가 있는 항목을 넣고 다시 읽어 승인 내용과 비교한다.

use std::collections::BTreeMap;
use std::time::Duration;

use super::github::{proposal_id, text};
use super::{ExecuteError, Handler, Observation};
use crate::actions::Cidr;
use crate::actions::rules::SPECIAL;
use crate::approval::{Approval, ParamValue};
use crate::config::BlockIpConfig;
use crate::exec::Now;
use crate::exec::attachments::Attachments;
use crate::exec::blocklist::{BlockEntry, Blocklist, FileBlocklist, overlaps_active};

/// 하루. 정의의 상한이 늘어도 이보다 길게 차단하지 않는다.
const MAX_TTL_SECS: i64 = 86_400;
/// 남은 시간이 이보다 짧으면 넣지 않는다.
const MIN_LEFT_SECS: i64 = 60;
/// 이보다 넓은 대역은 정의와 상관없이 막지 않는다.
const MIN_PREFIX_V4: u32 = 24;
const MIN_PREFIX_V6: u32 = 48;

pub(super) struct BlockIp {
    gateways: BTreeMap<String, Box<dyn Blocklist>>,
    never_block: Vec<Cidr>,
    readback_attempts: u32,
    readback_interval: Duration,
    now: Now,
}

/// 승인 문서와 설정만으로 정해지는 차단. 재시작 뒤에도 같은 값이 나온다.
struct Block<'a> {
    list: &'a dyn Blocklist,
    cidr: Cidr,
    entry: BlockEntry,
    external_ref: String,
}

fn is_special(cidr: &Cidr) -> bool {
    SPECIAL
        .iter()
        .flat_map(|(_, ranges)| *ranges)
        .any(|range| Cidr::parse(range).is_none_or(|r| r.overlaps(cidr)))
}

impl BlockIp {
    pub(super) fn new(cfg: &BlockIpConfig, now: &Now) -> BlockIp {
        let file = |file| -> Box<dyn Blocklist> { Box::new(FileBlocklist::new(file)) };
        BlockIp {
            gateways: cfg
                .gateways
                .iter()
                .map(|g| (g.name.clone(), file(&g.file)))
                .collect(),
            never_block: cfg.never_block.clone(),
            readback_attempts: cfg.readback_attempts,
            readback_interval: Duration::from_millis(cfg.readback_interval_ms),
            now: now.clone(),
        }
    }

    fn read(&self, approval: &Approval) -> Result<Block<'_>, &'static str> {
        let proposal_id = proposal_id(approval)?;
        let gateway = text(approval, "gateway");
        let list = self.gateways.get(gateway).ok_or("gateway_unknown")?;
        let Some(&ParamValue::Int(ttl)) = approval.params.get("ttl") else {
            return Err("ttl_missing");
        };
        if !(1..=MAX_TTL_SECS).contains(&ttl) {
            return Err("ttl_range");
        }
        let written = text(approval, "cidr");
        let cidr = Cidr::parse(written)
            .filter(|c| c.to_string() == written)
            .ok_or("cidr_not_canonical")?;
        Ok(Block {
            list: list.as_ref(),
            cidr,
            entry: BlockEntry {
                cidr: written.into(),
                expires_at: approval.approved_at.saturating_add(ttl),
                proposal_id: proposal_id.into(),
            },
            external_ref: format!("{gateway}/{cidr}"),
        })
    }

    /// `now`에 넣어도 되는 차단.
    fn ready(&self, approval: &Approval, now: i64) -> Result<Block<'_>, &'static str> {
        let block = self.read(approval)?;
        let cidr = &block.cidr;
        let min_prefix = if cidr.is_v4() {
            MIN_PREFIX_V4
        } else {
            MIN_PREFIX_V6
        };
        if block.entry.expires_at < now.saturating_add(MIN_LEFT_SECS) {
            Err("ttl_elapsed")
        } else if is_special(cidr) {
            Err("cidr_reserved")
        } else if cidr.len() < min_prefix {
            Err("cidr_too_wide")
        } else if self.never_block.iter().any(|r| r.overlaps(cidr)) {
            Err("cidr_protected")
        } else {
            Ok(block)
        }
    }

    fn observe(&self, approval: &Approval) -> Result<Observation, &'static str> {
        let Block {
            list,
            entry: want,
            external_ref,
            ..
        } = self.read(approval)?;
        let mut last_read = Err("blocklist_unreadable");
        for attempt in 0..self.readback_attempts {
            if attempt > 0 {
                std::thread::sleep(self.readback_interval);
            }
            let Ok(entries) = list.list() else {
                last_read = Err("blocklist_unreadable");
                continue;
            };
            last_read = Ok(());
            let Some(found) = entries.iter().find(|e| e.proposal_id == want.proposal_id) else {
                continue;
            };
            let detail = if found.cidr != want.cidr {
                "cidr"
            } else if found.expires_at != want.expires_at {
                "expires_at"
            } else {
                return Ok(Observation::Applied { external_ref });
            };
            return Ok(Observation::Mismatch {
                external_ref,
                detail: detail.into(),
            });
        }
        last_read?;
        if (self.now)() >= want.expires_at {
            // 정리 명령이 지웠을 수 있다
            return Err("ended_before_readback");
        }
        Ok(Observation::Absent)
    }
}

impl Handler for BlockIp {
    fn check(&self, approval: &Approval, _: &Attachments) -> Result<(), String> {
        let now = (self.now)();
        let block = self.ready(approval, now)?;
        let entries = block.list.list().map_err(|e| e.code())?;
        if overlaps_active(&entries, &block.cidr, now) {
            return Err("already_blocked".into());
        }
        Ok(())
    }

    fn execute(&self, approval: &Approval, _: &Attachments) -> Result<(), ExecuteError> {
        let now = (self.now)();
        let block = self
            .ready(approval, now)
            .map_err(|code| ExecuteError::NotApplied(code.into()))?;
        block.list.add(&block.entry, now)
    }

    fn readback(&self, approval: &Approval) -> Observation {
        self.observe(approval)
            .unwrap_or_else(|code| Observation::Undetermined(code.into()))
    }

    /// 파일은 `execute`가 돌아온 뒤에 늦게 바뀌지 않는다.
    fn settle_secs(&self) -> i64 {
        0
    }
}

#[cfg(test)]
mod tests {
    use std::sync::{Arc, Mutex};

    use serde_json::json;

    use super::super::testing::{APPROVED_AT, approval};
    use super::*;
    use crate::exec::blocklist::BlocklistError;

    const TTL: i64 = 3600;
    const END: i64 = APPROVED_AT + TTL;
    const CIDR: &str = "198.51.100.7/32";

    /// 메모리에 두는 목록. 호출 수를 센다.
    #[derive(Default)]
    struct State {
        entries: Vec<BlockEntry>,
        /// 앞에서부터 이만큼의 `list`가 실패한다.
        unreadable: usize,
        /// `add`가 넣지 않고 돌려주는 값.
        add_returns: Option<Result<(), ExecuteError>>,
        lists: usize,
        adds: Vec<(BlockEntry, i64)>,
    }

    #[derive(Clone, Default)]
    struct Fake(Arc<Mutex<State>>);

    impl Fake {
        fn set(&self, change: impl FnOnce(&mut State)) {
            change(&mut self.0.lock().unwrap());
        }

        fn lists(&self) -> usize {
            self.0.lock().unwrap().lists
        }

        fn adds(&self) -> usize {
            self.0.lock().unwrap().adds.len()
        }
    }

    impl Blocklist for Fake {
        fn list(&self) -> Result<Vec<BlockEntry>, BlocklistError> {
            let mut state = self.0.lock().unwrap();
            state.lists += 1;
            if state.lists <= state.unreadable {
                return Err(BlocklistError::Malformed);
            }
            Ok(state.entries.clone())
        }

        fn add(&self, entry: &BlockEntry, now: i64) -> Result<(), ExecuteError> {
            let mut state = self.0.lock().unwrap();
            state.adds.push((entry.clone(), now));
            if let Some(outcome) = &state.add_returns {
                return outcome.clone();
            }
            state.entries.push(entry.clone());
            Ok(())
        }

        fn remove_expired(&self, _: i64) -> Result<Vec<BlockEntry>, BlocklistError> {
            unreachable!()
        }
    }

    fn handler(fake: &Fake, now: i64) -> BlockIp {
        let list = |fake: Fake| -> Box<dyn Blocklist> { Box::new(fake) };
        BlockIp {
            gateways: BTreeMap::from([
                ("edge-1".into(), list(fake.clone())),
                ("edge-2".into(), list(Fake::default())),
            ]),
            never_block: ["203.0.113.64/26", "2001:db8:1::/64"]
                .map(|s| Cidr::parse(s).unwrap())
                .into(),
            readback_attempts: 3,
            readback_interval: Duration::ZERO,
            now: Arc::new(move || now),
        }
    }

    fn block() -> Approval {
        let params = json!({
            "cidr": CIDR, "ttl": TTL, "gateway": "edge-1", "evidence": "alert:1",
        });
        approval("block_ip", params, &[])
    }

    fn with(param: &str, value: ParamValue) -> Approval {
        let mut approval = block();
        approval.params.insert(param.into(), value);
        approval
    }

    fn with_cidr(cidr: &str) -> Approval {
        with("cidr", ParamValue::Text(cidr.into()))
    }

    fn entry() -> BlockEntry {
        BlockEntry {
            cidr: CIDR.into(),
            expires_at: END,
            proposal_id: "prop-0001".into(),
        }
    }

    fn applied() -> Observation {
        Observation::Applied {
            external_ref: "edge-1/198.51.100.7/32".into(),
        }
    }

    fn undetermined(code: &str) -> Observation {
        Observation::Undetermined(code.into())
    }

    fn check(now: i64, approval: &Approval) -> Result<(), String> {
        handler(&Fake::default(), now).check(approval, &Attachments::none())
    }

    /// `check`와 `execute`가 같은 코드로 거부하고 목록에 닿지 않는다.
    fn assert_refused(now: i64, approval: &Approval, want: &str) {
        let fake = Fake::default();
        let handler = handler(&fake, now);
        let files = Attachments::none();
        assert_eq!(handler.check(approval, &files), Err(want.into()));
        let refused = ExecuteError::NotApplied(want.into());
        assert_eq!(handler.execute(approval, &files), Err(refused), "{want}");
        assert_eq!((fake.lists(), fake.adds()), (0, 0), "{want}");
    }

    #[test]
    fn blocks_and_reads_back() {
        let fake = Fake::default();
        // 만료된 항목은 겹쳐도 막지 않는다
        let old = BlockEntry {
            expires_at: APPROVED_AT + 10,
            proposal_id: "prop-0000".into(),
            ..entry()
        };
        fake.set(|s| s.entries.push(old));
        let handler = handler(&fake, APPROVED_AT + 10);
        let (approval, files) = (block(), Attachments::none());
        assert_eq!(handler.check(&approval, &files), Ok(()));
        assert_eq!(fake.adds(), 0);
        assert_eq!(handler.execute(&approval, &files), Ok(()));
        assert_eq!(handler.readback(&approval), applied());
        assert_eq!(handler.settle_secs(), 0);
        // 만료는 실행한 시각이 아니라 승인 시각부터 센다
        let adds = &fake.0.lock().unwrap().adds;
        assert_eq!(*adds, [(entry(), APPROVED_AT + 10)]);
    }

    #[test]
    fn special_ranges_are_refused() {
        for cidr in [
            "10.0.0.0/24",
            "172.16.5.0/24",
            "192.168.1.1/32",
            "fc00::/48",
            "127.0.0.1/32",
            "::1/128",
            "169.254.169.254/32",
            "fe80::/64",
            "100.64.0.0/24",
            "224.0.0.1/32",
            "255.255.255.255/32",
            "::ffff:198.51.100.7/128",
            "2002:c633:6407::/48",
            // 안에 특수 대역이 든 넓은 대역
            "8.0.0.0/6",
        ] {
            assert_refused(APPROVED_AT, &with_cidr(cidr), "cidr_reserved");
        }
        for cidr in ["198.51.100.0/24", "2001:db8:2::/48"] {
            assert_eq!(check(APPROVED_AT, &with_cidr(cidr)), Ok(()), "{cidr}");
        }
    }

    #[test]
    fn protected_range_is_refused() {
        for cidr in [
            "203.0.113.64/26",
            // 안쪽
            "203.0.113.100/32",
            "2001:db8:1::5/128",
            // 바깥쪽
            "203.0.113.0/24",
            "2001:db8:1::/48",
        ] {
            assert_refused(APPROVED_AT, &with_cidr(cidr), "cidr_protected");
        }
        assert_eq!(check(APPROVED_AT, &with_cidr("203.0.113.0/26")), Ok(()));
    }

    #[test]
    fn wide_cidr_is_refused() {
        for cidr in ["198.51.100.0/23", "2001:db8:2::/47"] {
            assert_refused(APPROVED_AT, &with_cidr(cidr), "cidr_too_wide");
        }
        // 전체 대역은 특수 대역을 품어 앞의 검사가 먼저 거부한다
        for cidr in ["0.0.0.0/0", "::/0"] {
            assert_refused(APPROVED_AT, &with_cidr(cidr), "cidr_reserved");
        }
    }

    #[test]
    fn cidr_must_be_canonical() {
        for cidr in [
            "",
            "198.51.100.7",
            "198.51.100.7/24",
            "2001:DB8:2::/48",
            "2001:db8:2:0::/48",
        ] {
            assert_refused(APPROVED_AT, &with_cidr(cidr), "cidr_not_canonical");
        }
        let mut missing = block();
        missing.params.remove("cidr");
        assert_refused(APPROVED_AT, &missing, "cidr_not_canonical");
    }

    #[test]
    fn missing_ttl_is_refused() {
        let mut missing = block();
        missing.params.remove("ttl");
        for approval in [missing, with("ttl", ParamValue::Text("3600".into()))] {
            assert_refused(APPROVED_AT, &approval, "ttl_missing");
            let got = handler(&Fake::default(), APPROVED_AT).readback(&approval);
            assert_eq!(got, undetermined("ttl_missing"));
        }
    }

    #[test]
    fn ttl_table() {
        let day = with("ttl", ParamValue::Int(86_400));
        assert_eq!(check(APPROVED_AT, &day), Ok(()));
        for bad in [86_401, i64::MAX, 0, -1] {
            let approval = with("ttl", ParamValue::Int(bad));
            assert_refused(APPROVED_AT, &approval, "ttl_range");
        }
        assert_eq!(check(END - 60, &block()), Ok(()));
        for now in [END - 59, END, END + 1] {
            assert_refused(now, &block(), "ttl_elapsed");
        }
    }

    #[test]
    fn unknown_gateway_and_proposal_are_refused() {
        let other = with("gateway", ParamValue::Text("edge-9".into()));
        assert_refused(APPROVED_AT, &other, "gateway_unknown");
        let got = handler(&Fake::default(), APPROVED_AT).readback(&other);
        assert_eq!(got, undetermined("gateway_unknown"));

        let mut approval = block();
        approval.proposal_id = "a b".into();
        assert_refused(APPROVED_AT, &approval, "proposal_id_unsupported");
    }

    #[test]
    fn active_overlap_is_refused() {
        let fake = Fake::default();
        let handler = handler(&fake, APPROVED_AT);
        // 해석하지 못한 항목은 겹치는 것으로 본다
        for cidr in ["198.51.100.0/24", CIDR, "x"] {
            let active = BlockEntry {
                cidr: cidr.into(),
                expires_at: APPROVED_AT + 1,
                proposal_id: "prop-0000".into(),
            };
            fake.set(|s| s.entries = vec![active]);
            let got = handler.check(&block(), &Attachments::none());
            assert_eq!(got, Err("already_blocked".into()), "{cidr}");
        }
        fake.set(|s| (s.lists, s.unreadable) = (0, 1));
        let got = handler.check(&block(), &Attachments::none());
        assert_eq!(got, Err("blocklist_malformed".into()));
        assert_eq!(fake.adds(), 0);
    }

    #[test]
    fn failed_add_is_not_applied() {
        let fake = Fake::default();
        let handler = handler(&fake, APPROVED_AT);
        for error in [
            ExecuteError::NotApplied("blocklist_busy".into()),
            ExecuteError::Unclear("blocklist_sync".into()),
        ] {
            fake.set(|s| s.add_returns = Some(Err(error.clone())));
            let got = handler.execute(&block(), &Attachments::none());
            assert_eq!(got, Err(error));
        }
        assert_eq!(fake.adds(), 2);
        assert_eq!(handler.readback(&block()), Observation::Absent);
    }

    #[test]
    fn silent_add_is_absent() {
        let fake = Fake::default();
        fake.set(|s| s.add_returns = Some(Ok(())));
        let handler = handler(&fake, APPROVED_AT);
        assert_eq!(handler.execute(&block(), &Attachments::none()), Ok(()));
        assert_eq!(handler.readback(&block()), Observation::Absent);
    }

    #[test]
    fn readback_mismatch_table() {
        let fake = Fake::default();
        let handler = handler(&fake, APPROVED_AT);
        let other_cidr = BlockEntry {
            cidr: "198.51.100.8/32".into(),
            ..entry()
        };
        let ends = |expires_at| BlockEntry {
            expires_at,
            ..entry()
        };
        for (found, detail) in [
            (other_cidr, "cidr"),
            (ends(END + 1), "expires_at"),
            (ends(END - 1), "expires_at"),
        ] {
            fake.set(|s| (s.entries, s.lists) = (vec![found.clone()], 0));
            let want = Observation::Mismatch {
                external_ref: "edge-1/198.51.100.7/32".into(),
                detail: detail.into(),
            };
            assert_eq!(handler.readback(&block()), want, "{found:?}");
            // 값이 다르면 다시 읽지 않는다
            assert_eq!(fake.lists(), 1);
        }
        // 같은 대역이라도 다른 제안의 항목은 이 실행의 결과가 아니다
        let other = BlockEntry {
            proposal_id: "prop-0002".into(),
            ..entry()
        };
        fake.set(|s| s.entries = vec![other]);
        assert_eq!(handler.readback(&block()), Observation::Absent);
    }

    #[test]
    fn readback_attempts_are_bounded() {
        let fake = Fake::default();
        let handler = handler(&fake, APPROVED_AT);
        assert_eq!(handler.readback(&block()), Observation::Absent);
        assert_eq!(fake.lists(), 3);

        // 셋째에 읽히면 그 값으로 정한다
        fake.set(|s| (s.lists, s.unreadable, s.entries) = (0, 2, vec![entry()]));
        assert_eq!(handler.readback(&block()), applied());
        assert_eq!(fake.lists(), 3);

        fake.set(|s| (s.lists, s.unreadable) = (0, 3));
        let unreadable = undetermined("blocklist_unreadable");
        assert_eq!(handler.readback(&block()), unreadable);
        assert_eq!(fake.lists(), 3);
    }

    #[test]
    fn readback_waits_between_attempts() {
        let mut handler = handler(&Fake::default(), APPROVED_AT);
        handler.readback_interval = Duration::from_millis(20);
        let start = std::time::Instant::now();
        assert_eq!(handler.readback(&block()), Observation::Absent);
        assert!(start.elapsed() >= Duration::from_millis(40));
    }

    #[test]
    fn missing_after_end_is_undetermined() {
        let fake = Fake::default();
        let read = |now| handler(&fake, now).readback(&block());
        assert_eq!(read(END - 1), Observation::Absent);
        assert_eq!(read(END), undetermined("ended_before_readback"));
        // 만료됐어도 아직 정리하지 않았으면 넣은 것을 확인할 수 있다
        fake.set(|s| s.entries = vec![entry()]);
        assert_eq!(read(END + 1), applied());
    }
}
