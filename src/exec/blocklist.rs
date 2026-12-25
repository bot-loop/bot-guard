//! 게이트웨이가 읽는 차단 목록. 지금 구현은 JSON 파일 하나다.
//! 형식과 쓰기 순서의 계약은 `docs/design/v0.1-executor.md`의 #20 절.

use std::collections::BTreeSet;
use std::fs::{self, File, Metadata, OpenOptions, TryLockError};
use std::io::{self, Read, Write};
use std::os::unix::fs::{MetadataExt, OpenOptionsExt, fchown};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use rustix::fs::OFlags;
use serde::{Deserialize, Serialize};

use super::handlers::ExecuteError;
use crate::actions::Cidr;

const VERSION: u32 = 1;
const MAX_BYTES: usize = 4_194_304;
const MAX_ENTRIES: usize = 10_000;
const LOCK_WAIT: Duration = Duration::from_secs(5);
const LOCK_POLL: Duration = Duration::from_millis(10);

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BlockEntry {
    /// 표준 표기.
    pub cidr: String,
    pub expires_at: i64,
    pub proposal_id: String,
}

impl BlockEntry {
    fn is_active(&self, now: i64) -> bool {
        self.expires_at > now
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BlocklistError {
    Missing,
    Malformed,
    TooLarge,
    /// 다른 프로세스가 잠금을 놓지 않음.
    Busy,
    Io,
}

impl BlocklistError {
    pub fn code(self) -> &'static str {
        match self {
            Self::Missing => "blocklist_missing",
            Self::Malformed => "blocklist_malformed",
            Self::TooLarge => "blocklist_too_large",
            Self::Busy => "blocklist_busy",
            Self::Io => "blocklist_io",
        }
    }
}

impl From<io::Error> for BlocklistError {
    fn from(_: io::Error) -> Self {
        Self::Io
    }
}

pub trait Blocklist: Send + Sync {
    fn list(&self) -> Result<Vec<BlockEntry>, BlocklistError>;
    /// 만료 전인 항목과 겹치면 넣지 않는다. 있던 항목은 바꾸지 않는다.
    fn add(&self, entry: &BlockEntry, now: i64) -> Result<(), ExecuteError>;
    /// 만료된 항목만 지우고 지운 것을 돌려준다.
    fn remove_expired(&self, now: i64) -> Result<Vec<BlockEntry>, BlocklistError>;
}

/// 만료 전인 항목 가운데 `cidr`과 겹치는 것이 있는지. 해석하지 못한 항목은 겹치는 것으로 본다.
pub fn overlaps_active(entries: &[BlockEntry], cidr: &Cidr, now: i64) -> bool {
    entries
        .iter()
        .filter(|e| e.is_active(now))
        .any(|e| Cidr::parse(&e.cidr).is_none_or(|c| c.overlaps(cidr)))
}

/// 만료된 항목을 지우고 다시 읽어 확인한 뒤 지운 수를 돌려준다. 오류는 고정 코드다.
pub fn clean(list: &dyn Blocklist, now: i64) -> Result<usize, &'static str> {
    let before = list.list().map_err(BlocklistError::code)?;
    let removed = list.remove_expired(now).map_err(BlocklistError::code)?;
    // 그사이 실행기가 넣은 항목이 더 있을 수 있어 있던 것만 견준다
    let after: BTreeSet<BlockEntry> = list
        .list()
        .map_err(BlocklistError::code)?
        .into_iter()
        .collect();
    let expired_gone = after.iter().all(|e| e.is_active(now));
    let active_kept = before
        .iter()
        .filter(|e| e.is_active(now))
        .all(|e| after.contains(e));
    if expired_gone && active_kept {
        Ok(removed.len())
    } else {
        Err("readback_mismatch")
    }
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Contents {
    version: u32,
    entries: Vec<BlockEntry>,
}

fn decode(bytes: &[u8]) -> Result<Vec<BlockEntry>, BlocklistError> {
    if bytes.len() > MAX_BYTES {
        return Err(BlocklistError::TooLarge);
    }
    let Contents { version, entries } =
        serde_json::from_slice(bytes).map_err(|_| BlocklistError::Malformed)?;
    if entries.len() > MAX_ENTRIES {
        return Err(BlocklistError::TooLarge);
    }
    let canonical = |s: &str| Cidr::parse(s).is_some_and(|c| c.to_string() == s);
    let mut seen = BTreeSet::new();
    let entries_ok = entries
        .iter()
        .all(|e| e.expires_at > 0 && canonical(&e.cidr) && seen.insert(&e.proposal_id));
    if version != VERSION || !entries_ok {
        return Err(BlocklistError::Malformed);
    }
    Ok(entries)
}

pub struct FileBlocklist {
    file: PathBuf,
    lock_wait: Duration,
}

impl FileBlocklist {
    pub fn new(file: &Path) -> FileBlocklist {
        FileBlocklist {
            file: file.to_owned(),
            lock_wait: LOCK_WAIT,
        }
    }

    fn sibling(&self, suffix: &str) -> PathBuf {
        let mut path = self.file.clone().into_os_string();
        path.push(suffix);
        path.into()
    }

    /// 심볼릭 링크는 따라가지 않는다. `rename`이 링크를 바꿔 게이트웨이가 읽는 파일은 그대로 남는다.
    fn read(&self) -> Result<(Vec<BlockEntry>, Metadata), BlocklistError> {
        let flags = OFlags::NONBLOCK | OFlags::NOFOLLOW;
        let file = OpenOptions::new()
            .read(true)
            .custom_flags(flags.bits().cast_signed())
            .open(&self.file)
            .map_err(|e| match e.kind() {
                io::ErrorKind::NotFound => BlocklistError::Missing,
                _ => BlocklistError::Io,
            })?;
        let meta = file.metadata()?;
        if !meta.is_file() {
            return Err(BlocklistError::Io);
        }
        let mut bytes = Vec::new();
        file.take(MAX_BYTES as u64 + 1).read_to_end(&mut bytes)?;
        Ok((decode(&bytes)?, meta))
    }

    /// 돌려준 파일을 닫으면 잠금이 풀린다. 잠금 파일은 지우지 않는다.
    fn lock(&self) -> Result<File, BlocklistError> {
        // 목록이 없는 자리에는 잠금 파일도 만들지 않는다
        self.read()?;
        let file = OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(false)
            .mode(0o600)
            .custom_flags(OFlags::NOFOLLOW.bits().cast_signed())
            .open(self.sibling(".lock"))?;
        let deadline = Instant::now() + self.lock_wait;
        loop {
            match file.try_lock() {
                Ok(()) => return Ok(file),
                Err(TryLockError::Error(e)) => return Err(e.into()),
                Err(TryLockError::WouldBlock) if Instant::now() >= deadline => {
                    return Err(BlocklistError::Busy);
                }
                Err(TryLockError::WouldBlock) => std::thread::sleep(LOCK_POLL),
            }
        }
    }

    /// 잠금을 잡고 부른다. 오류면 목록 파일은 그대로다.
    fn replace(&self, entries: Vec<BlockEntry>, old: &Metadata) -> Result<(), BlocklistError> {
        let contents = Contents {
            version: VERSION,
            entries,
        };
        let bytes = serde_json::to_vec(&contents).expect("문자열과 정수뿐인 구조");
        // 다시 읽지 못할 목록은 쓰지 않는다
        decode(&bytes)?;

        let tmp = self.sibling(".tmp");
        // 쓰다가 죽은 프로세스가 남긴 파일
        match fs::remove_file(&tmp) {
            Err(e) if e.kind() != io::ErrorKind::NotFound => return Err(e.into()),
            _ => {}
        }
        let mut out = OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&tmp)?;
        out.write_all(&bytes)?;
        // 소유자나 그룹이 바뀌면 게이트웨이가 새 파일을 읽지 못할 수 있다
        let new = out.metadata()?;
        if (new.uid(), new.gid()) != (old.uid(), old.gid()) {
            fchown(&out, Some(old.uid()), Some(old.gid()))?;
        }
        out.set_permissions(old.permissions())?;
        out.sync_all()?;
        fs::rename(&tmp, &self.file)?;
        Ok(())
    }

    fn sync_dir(&self) -> io::Result<()> {
        let dir = self.file.parent().ok_or(io::ErrorKind::InvalidFilename)?;
        File::open(dir)?.sync_all()
    }
}

impl Blocklist for FileBlocklist {
    fn list(&self) -> Result<Vec<BlockEntry>, BlocklistError> {
        self.read().map(|(entries, _)| entries)
    }

    fn add(&self, entry: &BlockEntry, now: i64) -> Result<(), ExecuteError> {
        let refuse = |code: &str| ExecuteError::NotApplied(code.into());
        let failed = |e: BlocklistError| refuse(e.code());
        let cidr = Cidr::parse(&entry.cidr).ok_or_else(|| refuse("cidr_not_canonical"))?;
        let _lock = self.lock().map_err(failed)?;
        let (mut entries, meta) = self.read().map_err(failed)?;
        if overlaps_active(&entries, &cidr, now) {
            return Err(refuse("already_blocked"));
        }
        if entries.iter().any(|e| e.proposal_id == entry.proposal_id) {
            return Err(refuse("proposal_exists"));
        }
        entries.push(entry.clone());
        self.replace(entries, &meta).map_err(failed)?;
        self.sync_dir()
            .map_err(|_| ExecuteError::Unclear("blocklist_sync".into()))
    }

    fn remove_expired(&self, now: i64) -> Result<Vec<BlockEntry>, BlocklistError> {
        let _lock = self.lock()?;
        let (entries, meta) = self.read()?;
        let (active, expired): (Vec<_>, Vec<_>) =
            entries.into_iter().partition(|e| e.is_active(now));
        if !expired.is_empty() {
            self.replace(active, &meta)?;
            self.sync_dir()?;
        }
        Ok(expired)
    }
}

#[cfg(test)]
mod tests {
    use std::fs::Permissions;
    use std::os::unix::fs::{PermissionsExt, symlink};

    use serde_json::{Value, json};

    use super::*;
    use crate::proxy::test_dir;

    const NOW: i64 = 1_800_000_000;
    const EMPTY: &str = r#"{"version":1,"entries":[]}"#;

    /// 차단 목록 하나만 있는 임시 폴더.
    struct Dir(PathBuf);

    impl Dir {
        /// `name`은 테스트마다 다르다.
        fn new(name: &str, contents: &str) -> Dir {
            let dir = Dir(test_dir(&format!("blocklist-{name}")));
            dir.write(contents);
            dir
        }

        fn path(&self) -> PathBuf {
            self.0.join("list.json")
        }

        fn write(&self, contents: &str) {
            fs::write(self.path(), contents).unwrap();
        }

        fn text(&self) -> String {
            fs::read_to_string(self.path()).unwrap()
        }

        fn list(&self) -> FileBlocklist {
            FileBlocklist::new(&self.path())
        }

        fn files(&self) -> Vec<String> {
            let name = |e: io::Result<fs::DirEntry>| e.unwrap().file_name().into_string().unwrap();
            let mut names: Vec<_> = fs::read_dir(&self.0).unwrap().map(name).collect();
            names.sort();
            names
        }
    }

    impl Drop for Dir {
        fn drop(&mut self) {
            fs::set_permissions(&self.0, Permissions::from_mode(0o700)).unwrap();
            fs::remove_dir_all(&self.0).unwrap();
        }
    }

    fn entry(cidr: &str, expires_at: i64, proposal_id: &str) -> BlockEntry {
        BlockEntry {
            cidr: cidr.into(),
            expires_at,
            proposal_id: proposal_id.into(),
        }
    }

    fn file_of(entries: &[BlockEntry]) -> String {
        json!({ "version": 1, "entries": entries }).to_string()
    }

    fn not_applied(code: &str) -> Result<(), ExecuteError> {
        Err(ExecuteError::NotApplied(code.into()))
    }

    #[test]
    fn add_writes_contract_format() {
        let dir = Dir::new("format", EMPTY);
        fs::set_permissions(dir.path(), Permissions::from_mode(0o640)).unwrap();
        // 앞서 죽은 프로세스가 남긴 임시 파일
        fs::write(dir.0.join("list.json.tmp"), "x").unwrap();
        let new = entry("198.51.100.7/32", 1_800_003_600, "prop-0001");
        assert_eq!(dir.list().add(&new, NOW), Ok(()));
        let want = r#"{"version":1,"entries":[{"cidr":"198.51.100.7/32","expires_at":1800003600,"proposal_id":"prop-0001"}]}"#;
        assert_eq!(dir.text(), want);
        assert_eq!(dir.files(), ["list.json", "list.json.lock"]);
        for (name, want) in [("list.json", 0o640), ("list.json.lock", 0o600)] {
            let mode = fs::metadata(dir.0.join(name)).unwrap().permissions().mode();
            assert_eq!(mode & 0o777, want, "{name}");
        }
        assert_eq!(dir.list().list(), Ok(vec![new]));
    }

    /// 속한 그룹마다 본다. 보조 그룹이 없는 계정에서는 자기 그룹만 확인한다.
    #[test]
    fn group_is_kept() {
        let dir = Dir::new("group", EMPTY);
        let mut groups = rustix::process::getgroups().unwrap();
        groups.push(rustix::process::getegid());
        for (i, group) in groups.into_iter().enumerate() {
            let gid = group.as_raw();
            std::os::unix::fs::chown(dir.path(), None, Some(gid)).unwrap();
            let new = entry(&format!("198.51.100.{i}/32"), NOW + 1, &format!("p{i}"));
            assert_eq!(dir.list().add(&new, NOW), Ok(()), "{gid}");
            assert_eq!(fs::metadata(dir.path()).unwrap().gid(), gid);
            // 만료 정리도 파일을 새로 쓴다
            assert_eq!(clean(&dir.list(), NOW + 1), Ok(1), "{gid}");
            assert_eq!(fs::metadata(dir.path()).unwrap().gid(), gid);
        }
    }

    #[test]
    fn overlapping_entry_is_not_added() {
        let old = [
            entry("198.51.100.0/25", NOW + 1, "active"),
            entry("203.0.113.0/24", NOW, "expired"),
        ];
        let dir = Dir::new("overlap", &file_of(&old));
        let before = dir.text();
        for cidr in ["198.51.100.0/25", "198.51.100.0/24", "198.51.100.7/32"] {
            let new = entry(cidr, NOW + 100, "new");
            let got = dir.list().add(&new, NOW);
            assert_eq!(got, not_applied("already_blocked"), "{cidr}");
        }
        // 같은 제안이 두 번 있으면 파일 전체를 읽지 못하게 된다
        let same = entry("198.51.100.128/25", NOW + 100, "expired");
        assert_eq!(dir.list().add(&same, NOW), not_applied("proposal_exists"));
        assert_eq!(dir.text(), before);

        // 만료된 항목과는 겹쳐도 되고 있던 항목은 그대로 남는다
        let new = entry("203.0.113.7/32", NOW + 100, "new");
        assert_eq!(dir.list().add(&new, NOW), Ok(()));
        let want = [old.as_slice(), &[new]].concat();
        assert_eq!(dir.list().list().unwrap(), want);
    }

    #[test]
    fn cleanup_keeps_active_entries() {
        let entries = [
            entry("198.51.100.1/32", NOW - 1, "before"),
            entry("198.51.100.2/32", NOW, "now"),
            entry("198.51.100.3/32", NOW + 1, "after"),
        ];
        let dir = Dir::new("cleanup", &file_of(&entries));
        let removed = dir.list().remove_expired(NOW).unwrap();
        assert_eq!(removed, entries[..2]);
        assert_eq!(dir.list().list().unwrap(), entries[2..]);

        // 지울 것이 없으면 파일을 바꾸지 않는다
        let inode = fs::metadata(dir.path()).unwrap().ino();
        assert_eq!(dir.list().remove_expired(NOW), Ok(vec![]));
        assert_eq!(fs::metadata(dir.path()).unwrap().ino(), inode);
    }

    /// 지웠다고 답하고 목록이 다른 `Blocklist`.
    struct Lying {
        before: Vec<BlockEntry>,
        after: Vec<BlockEntry>,
        removed: std::sync::atomic::AtomicBool,
    }

    impl Blocklist for Lying {
        fn list(&self) -> Result<Vec<BlockEntry>, BlocklistError> {
            let removed = self.removed.load(std::sync::atomic::Ordering::SeqCst);
            Ok(if removed { &self.after } else { &self.before }.clone())
        }
        fn add(&self, _: &BlockEntry, _: i64) -> Result<(), ExecuteError> {
            unreachable!()
        }
        fn remove_expired(&self, _: i64) -> Result<Vec<BlockEntry>, BlocklistError> {
            self.removed
                .store(true, std::sync::atomic::Ordering::SeqCst);
            Ok(self.before[..1].to_vec())
        }
    }

    #[test]
    fn clean_compares_after_removal() {
        let expired = entry("198.51.100.1/32", NOW, "expired");
        let active = entry("198.51.100.2/32", NOW + 1, "active");
        let changed = entry("198.51.100.2/32", NOW + 2, "active");
        let added = entry("198.51.100.3/32", NOW + 9, "added");
        let mismatch = Err("readback_mismatch");
        for (after, want) in [
            (vec![active.clone()], Ok(1)),
            // 그사이 실행기가 넣은 항목
            (vec![active.clone(), added], Ok(1)),
            (vec![expired.clone(), active.clone()], mismatch),
            (vec![], mismatch),
            (vec![changed], mismatch),
        ] {
            let list = Lying {
                before: vec![expired.clone(), active.clone()],
                after: after.clone(),
                removed: false.into(),
            };
            assert_eq!(clean(&list, NOW), want, "{after:?}");
        }
    }

    #[test]
    fn malformed_file_is_not_replaced() {
        let good = json!({
            "cidr": "198.51.100.7/32", "expires_at": NOW - 1, "proposal_id": "p",
        });
        let with = |key: &str, value: Value| {
            let mut entry = good.clone();
            entry[key] = value;
            json!({ "version": 1, "entries": [entry] }).to_string()
        };
        let dir = Dir::new("malformed", &with("proposal_id", json!("ok")));
        assert!(dir.list().list().is_ok());
        let new = entry("203.0.113.7/32", NOW + 100, "new");
        for text in [
            String::new(),
            "[]".into(),
            format!("{EMPTY}{EMPTY}"),
            r#"{"version":1}"#.into(),
            r#"{"version":2,"entries":[]}"#.into(),
            r#"{"version":1,"entries":[],"extra":1}"#.into(),
            r#"{"version":1,"entries":[],"entries":[]}"#.into(),
            json!({ "version": 1, "entries": [good, good] }).to_string(),
            with("extra", json!(1)),
            with("expires_at", json!(0)),
            with("expires_at", json!(-1)),
            with("expires_at", json!("1800000000")),
            with("cidr", json!("198.51.100.7")),
            with("cidr", json!("198.51.100.7/24")),
            with("cidr", json!("2001:DB8::/48")),
        ] {
            dir.write(&text);
            let list = dir.list();
            assert_eq!(list.list(), Err(BlocklistError::Malformed), "{text}");
            assert_eq!(list.add(&new, NOW), not_applied("blocklist_malformed"));
            assert_eq!(list.remove_expired(NOW), Err(BlocklistError::Malformed));
            assert_eq!(dir.text(), text);
        }
    }

    #[test]
    fn missing_file_is_not_created() {
        let dir = Dir::new("missing", EMPTY);
        fs::remove_file(dir.path()).unwrap();
        let new = entry("203.0.113.7/32", NOW + 100, "new");
        let list = dir.list();
        assert_eq!(list.list(), Err(BlocklistError::Missing));
        assert_eq!(list.add(&new, NOW), not_applied("blocklist_missing"));
        assert_eq!(list.remove_expired(NOW), Err(BlocklistError::Missing));
        assert_eq!(dir.files(), [""; 0]);
    }

    #[test]
    fn links_and_special_files_are_refused() {
        let dir = Dir::new("link", EMPTY);
        let new = entry("203.0.113.7/32", NOW + 100, "new");
        let real = dir.0.join("real.json");
        fs::rename(dir.path(), &real).unwrap();
        symlink(&real, dir.path()).unwrap();
        assert_eq!(dir.list().add(&new, NOW), not_applied("blocklist_io"));
        assert_eq!(fs::read_to_string(&real).unwrap(), EMPTY);

        fs::remove_file(dir.path()).unwrap();
        fs::create_dir(dir.path()).unwrap();
        assert_eq!(dir.list().list(), Err(BlocklistError::Io));

        fs::remove_dir(dir.path()).unwrap();
        dir.write(EMPTY);
        let elsewhere = dir.0.join("elsewhere");
        symlink(&elsewhere, dir.0.join("list.json.lock")).unwrap();
        assert_eq!(dir.list().add(&new, NOW), not_applied("blocklist_io"));
        assert!(!elsewhere.exists());
        assert_eq!(dir.text(), EMPTY);
    }

    #[test]
    fn cleanup_refuses_links() {
        let expired = file_of(&[entry("198.51.100.7/32", NOW, "expired")]);
        let dir = Dir::new("cleanup-link", &expired);
        let real = dir.0.join("real.json");
        fs::rename(dir.path(), &real).unwrap();
        symlink(&real, dir.path()).unwrap();
        assert_eq!(clean(&dir.list(), NOW), Err("blocklist_io"));
        assert_eq!(fs::read_to_string(&real).unwrap(), expired);
        assert!(fs::symlink_metadata(dir.path()).unwrap().is_symlink());
    }

    /// 실행 기록과 표준 오류에서 본 코드를 설계 문서의 표에서 찾을 수 있어야 한다.
    #[test]
    fn codes_are_in_design_doc() {
        let doc = include_str!("../../docs/design/v0.1-executor.md");
        let (_, rest) = doc.split_once("### 차단 목록의 거부 코드\n").unwrap();
        let (section, _) = rest.split_once("\n### ").unwrap();
        let listed: BTreeSet<&str> = section
            .lines()
            .filter_map(|line| line.strip_prefix("| `")?.split_once("` |"))
            .map(|(code, _)| code)
            .collect();
        let errors = [
            BlocklistError::Missing,
            BlocklistError::Malformed,
            BlocklistError::TooLarge,
            BlocklistError::Busy,
            BlocklistError::Io,
        ];
        let mut want = BTreeSet::from(["already_blocked", "proposal_exists", "readback_mismatch"]);
        want.extend(errors.map(BlocklistError::code));
        assert_eq!(listed, want);
    }

    #[test]
    fn size_limits() {
        let full: Vec<_> = (0..MAX_ENTRIES)
            .map(|i| entry("198.51.100.7/32", NOW, &format!("p{i}")))
            .collect();
        let dir = Dir::new("size", &file_of(&full));
        let new = entry("203.0.113.7/32", NOW + 100, "new");
        let list = dir.list();
        let before = dir.text();
        assert_eq!(list.list().unwrap().len(), MAX_ENTRIES);
        assert_eq!(list.add(&new, NOW), not_applied("blocklist_too_large"));
        assert_eq!(dir.text(), before);
        dir.write(&file_of(&[full.as_slice(), &[new]].concat()));
        assert_eq!(list.list(), Err(BlocklistError::TooLarge));

        let pad = |len: usize| EMPTY.to_owned() + &" ".repeat(len - EMPTY.len());
        dir.write(&pad(MAX_BYTES));
        assert_eq!(list.list(), Ok(vec![]));
        dir.write(&pad(MAX_BYTES + 1));
        assert_eq!(list.list(), Err(BlocklistError::TooLarge));
    }

    #[test]
    fn concurrent_adds_are_kept() {
        let dir = Dir::new("concurrent", EMPTY);
        let list = FileBlocklist {
            file: dir.path(),
            // 느린 디스크에서도 차례가 돌아오게 한다
            lock_wait: Duration::from_secs(120),
        };
        std::thread::scope(|scope| {
            for i in 0..16 {
                let list = &list;
                scope.spawn(move || {
                    let new = entry(&format!("198.51.100.{i}/32"), NOW + 1, &format!("p{i}"));
                    assert_eq!(list.add(&new, NOW), Ok(()));
                });
            }
        });
        assert_eq!(list.list().unwrap().len(), 16);
    }

    #[test]
    fn held_lock_is_busy() {
        let dir = Dir::new("busy", &file_of(&[entry("198.51.100.7/32", NOW, "p")]));
        let before = dir.text();
        let held = dir.list().lock().unwrap();
        let list = FileBlocklist {
            file: dir.path(),
            lock_wait: Duration::from_millis(50),
        };
        let new = entry("203.0.113.7/32", NOW + 100, "new");
        assert_eq!(list.add(&new, NOW), not_applied("blocklist_busy"));
        assert_eq!(list.remove_expired(NOW), Err(BlocklistError::Busy));
        assert_eq!(dir.text(), before);
        drop(held);
        assert_eq!(list.add(&new, NOW), Ok(()));
    }

    /// 폴더를 읽을 권한이 없으면 이름은 바뀌고 폴더의 `sync_all`만 실패한다.
    #[test]
    fn failure_after_rename_is_unclear() {
        let dir = Dir::new("sync", EMPTY);
        let new = entry("203.0.113.7/32", NOW + 1, "new");
        let mode = |mode| fs::set_permissions(&dir.0, Permissions::from_mode(mode)).unwrap();
        mode(0o300);
        let unclear = Err(ExecuteError::Unclear("blocklist_sync".into()));
        assert_eq!(dir.list().add(&new, NOW), unclear);
        assert_eq!(dir.list().list(), Ok(vec![new]));

        // 폴더에 쓰지 못하면 바뀐 것이 없다
        mode(0o500);
        let other = entry("198.51.100.7/32", NOW + 1, "other");
        assert_eq!(dir.list().add(&other, NOW), not_applied("blocklist_io"));
        assert_eq!(dir.list().list().unwrap().len(), 1);
    }
}
