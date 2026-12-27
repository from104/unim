//! 한자 즐겨찾기 저장소
//!
//! 사용자가 팝업에서 스페이스 키로 토글한 한자 후보를 영구 저장하고,
//! 다음 한자 변환 시 즐겨찾기 항목이 후보 목록 상단에 노출되도록 한다.
//!
//! 데이터는 `~/.local/share/unim/hanja-bookmarks.json` 에 JSON으로 저장된다.
//! 포맷: `{ "한글": ["漢", "韓", ...], ... }`
//!
//! 엔진은 여러 개다(Linux 는 입력 칸마다, Windows 는 앱마다). 모두 같은 파일을 쓰므로
//! 자기 사본을 통째로 저장하면 다른 엔진이 등록한 것이 사라진다. 그래서:
//!
//! - 팝업을 열 때 파일을 다시 읽고([`HanjaBookmarkStore::refresh`]),
//! - 토글은 잠금을 잡고 파일을 다시 읽은 뒤 **그 항목 하나만** 바꿔 원자적으로 저장한다.
//! - 파일을 읽지 못하면 덮어쓰지 않는다. 내용이 깨진 파일은 `.broken-*` 으로 보관한다.

use std::collections::{BTreeMap, BTreeSet};
use std::fs::{File, OpenOptions, TryLockError};
use std::io;
use std::path::{Path, PathBuf};
use std::time::Duration;

/// 한글 → 즐겨찾기된 한자 집합
type Entries = BTreeMap<String, BTreeSet<String>>;

/// 잠금·읽기 재시도 간격. 입력 처리 중이라 짧게 잡는다.
const RETRY_INTERVAL: Duration = Duration::from_millis(10);
/// 다른 엔진이 저장을 끝내기를 기다리는 횟수.
const LOCK_TRIES: u32 = 20;
/// 토글 때 파일 읽기·쓰기 시도 횟수. 잠깐의 실패를 넘긴다 — 백신 검사, 옛 판이 쓰는 중인 파일,
/// 다른 엔진이 읽는 순간의 교체 거부(Windows 는 열려 있는 파일로의 rename 을 거부할 수 있다).
const IO_TRIES: u32 = 5;

/// 디스크에서 읽은 결과.
enum DiskRead {
    /// 정상. 파일이 없으면 빈 목록.
    Entries(Entries),
    /// 0바이트. 옛 판(0.5.2 이하)이 쓰려고 비운 순간일 수 있어 빈 목록으로 믿지 않는다.
    Empty,
    /// 읽었으나 내용이 깨짐.
    Broken,
    /// 읽지 못함(권한·공유 위반 등). 내용을 모르므로 덮어쓰면 안 된다.
    Failed(io::Error),
}

/// 한자 즐겨찾기 저장소
///
/// 한글 음절(key) → 즐겨찾기된 한자 문자열 집합(value).
/// 각 토글 시 즉시 디스크에 저장된다.
#[derive(Debug, Default)]
pub struct HanjaBookmarkStore {
    /// 마지막으로 읽거나 저장한 상태
    entries: Entries,
    /// 저장 파일 경로 (None이면 메모리 전용)
    path: Option<PathBuf>,
}

impl HanjaBookmarkStore {
    /// 기본 경로(`~/.local/share/unim/hanja-bookmarks.json`)에서 로드.
    ///
    /// 이 크레이트의 단위 시험에서는 메모리 전용이다(시험이 사용자의 실제 파일을 바꾸거나,
    /// 나란히 도는 시험끼리 상태를 나눠 갖지 않게 한다).
    #[must_use]
    pub fn load_default() -> Self {
        if cfg!(test) {
            return Self::default();
        }
        Self::load_from_path(Self::default_path())
    }

    /// 지정된 경로에서 로드. 파일이 없거나 읽지 못하면 빈 저장소.
    #[must_use]
    pub fn load_from_path(path: Option<PathBuf>) -> Self {
        let mut store = Self { entries: Entries::new(), path };
        store.refresh();
        store
    }

    /// 다른 엔진이 바꾼 내용을 다시 읽는다. 읽지 못하면 지금 상태를 유지한다.
    pub fn refresh(&mut self) {
        if let Some(DiskRead::Entries(entries)) = self.read_disk() {
            self.entries = entries;
        }
    }

    /// 파일을 한 번 읽는다. 메모리 전용이면 `None`.
    fn read_disk(&self) -> Option<DiskRead> {
        let content = match std::fs::read(self.path.as_ref()?) {
            Ok(c) => c,
            // 대상이 없어진 심볼릭 링크(빠진 드라이브 등)는 "파일 없음"이 아니다.
            Err(e) if e.kind() == io::ErrorKind::NotFound
                && !self.path.as_ref()?.is_symlink() =>
            {
                return Some(DiskRead::Entries(Entries::new()));
            }
            Err(e) => return Some(DiskRead::Failed(e)),
        };
        if content.trim_ascii().is_empty() {
            return Some(DiskRead::Empty);
        }
        // 메모장 등이 붙인 UTF-8 BOM 은 건너뛴다.
        let json = content.strip_prefix(b"\xEF\xBB\xBF").unwrap_or(&content);
        Some(serde_json::from_slice(json).map_or(DiskRead::Broken, DiskRead::Entries))
    }

    /// 기본 저장 경로.
    fn default_path() -> Option<PathBuf> {
        crate::paths::data_dir().map(|p| p.join("unim").join("hanja-bookmarks.json"))
    }

    /// 즐겨찾기 여부 조회.
    #[must_use]
    pub fn is_bookmarked(&self, hangul: &str, hanja: &str) -> bool {
        self.entries
            .get(hangul)
            .is_some_and(|set| set.contains(hanja))
    }

    /// 즐겨찾기 토글. 토글 뒤 상태(true=등록됨)를 반환하고 파일에 저장.
    ///
    /// 화면에 보이던 상태(메모리)의 반대로 만든다. 저장하지 못하면 아무것도 바꾸지 않고
    /// 원래 상태를 돌려준다 — 저장된 것처럼 보였다가 나중에 사라지지 않게 한다.
    pub fn toggle(&mut self, hangul: &str, hanja: &str) -> bool {
        let old_state = self.is_bookmarked(hangul, hanja);
        match self.set_and_save(hangul, hanja, !old_state) {
            Ok(()) => !old_state,
            Err(e) => {
                // 한글·한자 평문은 남기지 않는다.
                crate::unim_log!("ENGINE", "한자 즐겨찾기 저장 실패 — 바꾸지 않음: {:?}", e.kind());
                old_state
            }
        }
    }

    /// 파일의 최신 내용에 항목 하나만 반영해 저장하고, 성공하면 메모리에도 옮긴다.
    fn set_and_save(&mut self, hangul: &str, hanja: &str, on: bool) -> io::Result<()> {
        let Some(ref path) = self.path else {
            set_entry(&mut self.entries, hangul, hanja, on);
            return Ok(());
        };
        // 링크로 관리하는 파일이면 잠금·보관·저장을 모두 실제 파일 자리에서 한다.
        let target = crate::atomic_io::resolve_write_target(path);
        // 저장이 끝날 때까지 잡고 있는다.
        let _lock = lock_beside(&target)?;
        let (mut entries, broken) = self.read_for_update()?;
        set_entry(&mut entries, hangul, hanja, on);
        let content = serde_json::to_string_pretty(&entries)?;
        let kept = if broken {
            let kept = crate::atomic_io::quarantine(&target)?;
            crate::private_files::protect(&kept);
            Some(kept)
        } else {
            None
        };
        let mut tries = 1;
        while let Err(e) = crate::atomic_io::atomic_write(&target, &content) {
            if tries >= IO_TRIES {
                if let Some(kept) = kept {
                    let _ = std::fs::rename(kept, &target);
                }
                return Err(e);
            }
            tries += 1;
            std::thread::sleep(RETRY_INTERVAL);
        }
        self.entries = entries;
        Ok(())
    }

    /// 고쳐 쓸 바탕과 "디스크 파일이 깨졌는가"를 돌려준다. 끝내 읽지 못하면 오류.
    /// 깨졌거나 0바이트로 남아 있으면 메모리 상태를 바탕으로 쓴다.
    fn read_for_update(&self) -> io::Result<(Entries, bool)> {
        let mut tries = 1;
        loop {
            match self.read_disk() {
                Some(DiskRead::Entries(entries)) => return Ok((entries, false)),
                Some(_) if tries < IO_TRIES => {
                    tries += 1;
                    std::thread::sleep(RETRY_INTERVAL);
                }
                Some(DiskRead::Failed(e)) => return Err(e),
                Some(DiskRead::Broken) => return Ok((self.entries.clone(), true)),
                Some(DiskRead::Empty) | None => return Ok((self.entries.clone(), false)),
            }
        }
    }

    /// 주어진 한글 키에 대한 즐겨찾기 한자 목록 (정렬된 순서).
    #[must_use]
    pub fn list(&self, hangul: &str) -> Vec<String> {
        self.entries
            .get(hangul)
            .map(|set| set.iter().cloned().collect())
            .unwrap_or_default()
    }

    /// 테스트용: 경로 설정
    #[cfg(test)]
    fn with_path(path: &Path) -> Self {
        Self::load_from_path(Some(path.to_path_buf()))
    }
}

/// 목록에서 항목 하나를 켜거나 끈다.
fn set_entry(entries: &mut Entries, hangul: &str, hanja: &str, on: bool) {
    if on {
        entries.entry(hangul.to_string()).or_default().insert(hanja.to_string());
    } else if let Some(set) = entries.get_mut(hangul) {
        set.remove(hanja);
        if set.is_empty() {
            entries.remove(hangul);
        }
    }
}

/// 읽고-고치고-쓰는 동안 잡는 프로세스 간 잠금(`<파일>.lock`). 파일을 놓으면 풀린다.
///
/// 저장이 rename 이라 본 파일 자체는 잠글 수 없다. 다른 엔진이 끝내 놓지 않으면 오류
/// (겹쳐 쓰면 한쪽이 사라진다). 잠금 파일을 못 만들거나 잠금을 지원하지 않는 파일시스템이면
/// `None` — 바로 앞에서 다시 읽으므로 겹칠 틈이 아주 짧아 그대로 진행한다.
fn lock_beside(target: &Path) -> io::Result<Option<File>> {
    if let Some(parent) = target.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let mut name = target.as_os_str().to_owned();
    name.push(".lock");
    // append 만으로 열면 Windows 에서 잠글 수 없다(std `File::lock` 문서) — write 로 연다.
    let Ok(file) = OpenOptions::new().create(true).truncate(false).write(true).open(name) else {
        return Ok(None);
    };
    for _ in 0..LOCK_TRIES {
        match file.try_lock() {
            Ok(()) => return Ok(Some(file)),
            Err(TryLockError::WouldBlock) => std::thread::sleep(RETRY_INTERVAL),
            Err(TryLockError::Error(_)) => return Ok(None),
        }
    }
    Err(io::ErrorKind::WouldBlock.into())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    fn temp_path(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("unim-bm-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        dir.join(name)
    }

    #[test]
    fn persistence_roundtrip() {
        let path = temp_path("roundtrip.json");
        let _ = std::fs::remove_file(&path);
        {
            let mut store = HanjaBookmarkStore::with_path(&path);
            store.toggle("한", "韓");
            store.toggle("한", "漢");
            store.toggle("국", "國");
        }
        let store = HanjaBookmarkStore::with_path(&path);
        assert!(store.is_bookmarked("한", "韓"));
        assert!(store.is_bookmarked("한", "漢"));
        assert!(store.is_bookmarked("국", "國"));
        assert!(!store.is_bookmarked("한", "恨"));
    }

    #[test]
    fn list_returns_bookmarks_for_key() {
        let path = temp_path("list.json");
        let _ = std::fs::remove_file(&path);
        let mut store = HanjaBookmarkStore::with_path(&path);
        store.toggle("한", "韓");
        store.toggle("한", "漢");
        let list = store.list("한");
        assert_eq!(list.len(), 2);
        assert!(list.contains(&"韓".to_string()));
        assert!(list.contains(&"漢".to_string()));
    }

    #[test]
    fn corrupt_file_falls_back_to_empty() {
        let path = temp_path("corrupt.json");
        let mut f = std::fs::File::create(&path).unwrap();
        f.write_all(b"{not valid json").unwrap();
        let store = HanjaBookmarkStore::with_path(&path);
        assert!(!store.is_bookmarked("한", "韓"));
    }

    /// 두 앱(엔진)이 같은 파일을 연 채 번갈아 등록·해제해도 서로의 변경을 지우지 않는다.
    #[test]
    fn alternating_stores_keep_each_others_changes() {
        let path = temp_path("two-apps.json");
        let _ = std::fs::remove_file(&path);
        let mut a = HanjaBookmarkStore::with_path(&path);
        let mut b = HanjaBookmarkStore::with_path(&path);
        assert!(a.toggle("한", "韓"));
        assert!(b.toggle("국", "國"));
        assert!(a.toggle("한", "漢"));
        assert!(!a.toggle("한", "韓"));
        assert!(b.toggle("민", "民"));
        let disk = HanjaBookmarkStore::with_path(&path);
        assert_eq!(disk.list("한"), ["漢"]);
        assert_eq!(disk.list("국"), ["國"]);
        assert_eq!(disk.list("민"), ["民"]);
    }

    /// 시작할 때 파일을 못 읽었어도, 나중에 하나를 등록할 때 기존 항목이 남는다.
    #[test]
    fn failed_first_read_does_not_lose_entries_on_toggle() {
        let path = temp_path("read-once.json");
        std::fs::write(&path, r#"{"한": ["#).unwrap();
        let mut store = HanjaBookmarkStore::with_path(&path);
        std::fs::write(&path, r#"{"한": ["韓"], "국": ["國"]}"#).unwrap();
        assert!(store.toggle("민", "民"));
        let disk = HanjaBookmarkStore::with_path(&path);
        assert!(disk.is_bookmarked("한", "韓") && disk.is_bookmarked("국", "國"));
        assert!(disk.is_bookmarked("민", "民"));
    }

    /// 여러 엔진이 동시에 등록해도 하나도 빠지지 않는다(잠금 + 다시 읽기).
    #[test]
    fn concurrent_toggles_all_survive() {
        let path = temp_path("concurrent.json");
        let _ = std::fs::remove_file(&path);
        std::thread::scope(|s| {
            for t in 0..3 {
                let path = &path;
                s.spawn(move || {
                    let mut store = HanjaBookmarkStore::with_path(path);
                    for i in 0..5 {
                        // 느린 CI 에서 잠금 대기를 넘기면 "안 바뀜"이 정상이다. 다시 누른다.
                        while !store.toggle(&format!("키{t}"), &format!("{i}")) {}
                    }
                });
            }
        });
        let disk = HanjaBookmarkStore::with_path(&path);
        for t in 0..3 {
            assert_eq!(disk.list(&format!("키{t}")).len(), 5);
        }
    }

    /// 읽지 못하는 파일은 덮어쓰지 않고, 토글은 "안 바뀜"으로 알린다.
    #[test]
    fn unreadable_file_refuses_toggle() {
        // 폴더를 두면 root 로 돌려도 읽기가 실패한다.
        let path = temp_path("unreadable.json");
        std::fs::create_dir_all(&path).unwrap();
        let mut store = HanjaBookmarkStore::with_path(&path);
        assert!(!store.toggle("한", "韓"));
        assert!(!store.is_bookmarked("한", "韓"));
        assert!(path.is_dir());
    }

    /// 깨진 파일은 지우지 않고 보관하며, 알고 있던 즐겨찾기로 새 파일을 만든다.
    #[test]
    fn broken_file_is_kept_aside_and_known_entries_survive() {
        let dir = temp_path("broken-dir");
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("hanja-bookmarks.json");
        let mut store = HanjaBookmarkStore::with_path(&path);
        store.toggle("한", "韓");
        std::fs::write(&path, b"{broken").unwrap();
        store.refresh();
        assert!(store.is_bookmarked("한", "韓"));
        assert!(store.toggle("국", "國"));
        let disk = HanjaBookmarkStore::with_path(&path);
        assert!(disk.is_bookmarked("한", "韓") && disk.is_bookmarked("국", "國"));
        let kept = std::fs::read_dir(&dir)
            .unwrap()
            .map(|e| e.unwrap().path())
            .find(|p| p.to_string_lossy().contains(".broken-"))
            .expect("보관본");
        assert_eq!(std::fs::read(kept).unwrap(), b"{broken");
    }

    /// 다른 엔진이 저장하는 중(잠금)이면 겹쳐 쓰지 않고, 풀리면 저장된다.
    #[test]
    fn held_lock_refuses_then_allows_toggle() {
        let path = temp_path("locked.json");
        let _ = std::fs::remove_file(&path);
        let mut store = HanjaBookmarkStore::with_path(&path);
        let held = lock_beside(&path).unwrap().expect("잠금이 실제로 걸려야 한다");
        assert!(!store.toggle("한", "韓"));
        assert!(!path.exists());
        drop(held);
        assert!(store.toggle("한", "韓"));
    }

    /// 옛 판이 파일을 비운 순간(0바이트)을 "즐겨찾기 없음"으로 믿지 않는다. BOM 은 읽는다.
    #[test]
    fn emptied_file_keeps_known_entries_and_bom_is_read() {
        let path = temp_path("emptied.json");
        std::fs::write(&path, "\u{feff}{\"한\": [\"韓\"]}").unwrap();
        let mut store = HanjaBookmarkStore::with_path(&path);
        std::fs::write(&path, b"").unwrap();
        store.refresh();
        assert!(store.toggle("국", "國"));
        let disk = HanjaBookmarkStore::with_path(&path);
        assert!(disk.is_bookmarked("한", "韓") && disk.is_bookmarked("국", "國"));
    }

    /// 링크로 관리하는 파일: 깨져도 링크는 남고, 대상이 없으면 일반 파일로 바꾸지 않는다.
    #[cfg(unix)]
    #[test]
    fn symlink_is_preserved() {
        let dir = temp_path("link-dir");
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let (real, link) = (dir.join("real.json"), dir.join("link.json"));
        std::os::unix::fs::symlink(&real, &link).unwrap();
        let mut store = HanjaBookmarkStore::with_path(&link);
        assert!(!store.toggle("한", "韓"));
        std::fs::write(&real, b"{broken").unwrap();
        assert!(store.toggle("한", "韓"));
        assert!(link.is_symlink());
        assert!(HanjaBookmarkStore::with_path(&real).is_bookmarked("한", "韓"));
    }
}
