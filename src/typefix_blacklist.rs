//! `AutoTypeFix` 학습형 오탐 억제 (Blacklist)
//!
//! 사용자가 자동교정 결과를 **백스페이스로 corrected 전체를 지우고** 바로
//! **언어 모드를 전환**하는 자연스러운 롤백 패턴을 관찰해, 해당 ASCII 시퀀스를
//! 임시 억제 단어로 `~/.config/unim/typefix-blacklist.json`에 기록한다.
//!
//! 엔트리 상태:
//! - `Tentative`: 자동 감지된 의심 단어. 억제 효과 있음. 기본 4시간 내 수동 확정 안 되면 Inactive로 전환.
//! - `Confirmed`: GUI에서 사용자가 확정. 영구 억제.
//! - `Inactive`: 만료됨. 기록은 유지되나 억제 효과 없음.
//!
//! 매칭 키: `(ascii, direction, korean_layout, english_layout)`. 같은 물리 키
//! 시퀀스도 레이아웃에 따라 다른 단어로 해석되므로 레이아웃별로 분리 저장.

use serde::{Deserialize, Serialize};
use std::fs;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use crate::config::{
    normalize_english_layout_name, normalize_korean_layout_name, EnglishLayout, KoreanLayout,
};

/// 레거시 enum 변종(`Dubeolsik` 등)·별칭(`2bul` 등)을 정식 이름으로 승격해 저장한다.
fn deserialize_korean_layout<'de, D>(deserializer: D) -> Result<KoreanLayout, D::Error>
where
    D: serde::Deserializer<'de>,
{
    let s = String::deserialize(deserializer)?;
    Ok(normalize_korean_layout_name(&s))
}

/// 레거시 enum 변종(`Qwerty` 등)을 소문자 내장 이름으로 승격해 저장한다.
fn deserialize_english_layout<'de, D>(deserializer: D) -> Result<EnglishLayout, D::Error>
where
    D: serde::Deserializer<'de>,
{
    let s = String::deserialize(deserializer)?;
    Ok(normalize_english_layout_name(&s))
}

/// 교정 방향.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Direction {
    /// 영어 모드 → 한글 교정
    Forward,
    /// 한글 모드 → 영어 교정
    Reverse,
}

/// `AutoTypeFix` 감지 경로에서 blacklist와 소통하기 위한 추상 게이트.
///
/// `auto_typefix.rs`의 `check_forward` / `check_reverse`는 이 trait를 통해서만
/// blacklist를 조회한다. 구현체는 [`Blacklist`]를 비롯해 테스트용 모의 객체
/// (예: `Blacklist::default()`) 무엇이든 가능하다.
///
/// 이 추상은 두 가지 목적을 만족한다:
/// 1. `auto_typefix.rs → typefix_blacklist.rs` 의존성을 **명시적인 trait import**로
///    승격하여 정적 분석 도구가 관계를 추적할 수 있게 한다.
/// 2. 감지 경로의 테스트에서 blacklist를 쉽게 스텁(stub)할 수 있게 한다.
pub trait BlacklistGate {
    /// 주어진 (ascii, direction, layouts) 조합이 **활성 억제 대상**인지 여부.
    fn is_suppressed(
        &self,
        ascii: &str,
        direction: Direction,
        korean_layout: &str,
        english_layout: &str,
    ) -> bool;

    /// 임시(tentative) 엔트리를 등록하거나 기존 엔트리의 hit을 누적한다.
    fn add_or_hit_tentative(
        &mut self,
        ascii: &str,
        direction: Direction,
        korean_layout: &str,
        english_layout: &str,
    );
}

impl BlacklistGate for Blacklist {
    fn is_suppressed(
        &self,
        ascii: &str,
        direction: Direction,
        korean_layout: &str,
        english_layout: &str,
    ) -> bool {
        Blacklist::is_suppressed(self, ascii, direction, korean_layout, english_layout)
    }

    fn add_or_hit_tentative(
        &mut self,
        ascii: &str,
        direction: Direction,
        korean_layout: &str,
        english_layout: &str,
    ) {
        Blacklist::add_or_hit_tentative(self, ascii, direction, korean_layout, english_layout);
    }
}

/// 엔트리 상태.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EntryStatus {
    /// 자동 감지됨 (억제 효과 있음, 만료 대상)
    Tentative,
    /// 사용자 확정 (억제 효과 있음, 영구)
    Confirmed,
    /// 만료/비활성화됨 (기록만 유지)
    Inactive,
}

impl EntryStatus {
    #[must_use]
    pub fn is_active(self) -> bool {
        matches!(self, EntryStatus::Tentative | EntryStatus::Confirmed)
    }
}

/// 억제 단어 엔트리.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct BlacklistEntry {
    pub ascii: String,
    pub direction: Direction,
    /// 자판 프로필 이름. 역직렬화 시 레거시 enum 이름·별칭을 정식 이름으로 정규화.
    #[serde(deserialize_with = "deserialize_korean_layout")]
    pub korean_layout: KoreanLayout,
    /// 영문 자판 프로필 이름. 역직렬화 시 레거시 enum 이름을 소문자로 승격.
    #[serde(deserialize_with = "deserialize_english_layout")]
    pub english_layout: EnglishLayout,
    pub status: EntryStatus,
    /// 최초 관찰 시각 (Unix seconds)
    pub observed_at: u64,
    /// 최근 감지 시각 (Unix seconds)
    pub last_seen_at: u64,
    /// 누적 감지 횟수
    pub hit_count: u32,
}

fn default_version() -> u8 {
    1
}

/// 억제 단어 컨테이너. 파일 R/W + 매칭 + 만료 처리를 담당한다.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Blacklist {
    #[serde(default = "default_version")]
    pub version: u8,
    #[serde(default)]
    pub entries: Vec<BlacklistEntry>,

    /// 런타임 상태 — 파일로 직렬화하지 않음.
    #[serde(skip)]
    last_modified: Option<SystemTime>,
    #[serde(skip)]
    last_checked: Option<SystemTime>,
    /// 파일이 존재하나 읽을 수 없어 빈 목록으로 동작 중 — 저장 거부.
    #[serde(skip)]
    unreadable: bool,
}

impl Default for Blacklist {
    fn default() -> Self {
        Self {
            version: 1,
            entries: Vec::new(),
            last_modified: None,
            last_checked: None,
            unreadable: false,
        }
    }
}

/// Inactive 억제 단어를 남겨 두는 기간(일). 마지막으로 걸린 시각 기준.
pub const INACTIVE_RETENTION_DAYS: u64 = 30;

fn now_unix() -> u64 {
    SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

fn get_mtime(path: &Path) -> Option<SystemTime> {
    fs::metadata(path).and_then(|m| m.modified()).ok()
}

impl Blacklist {
    /// 기본 경로: `~/.config/unim/typefix-blacklist.json`
    #[must_use]
    pub fn default_path() -> Option<PathBuf> {
        crate::paths::config_dir().map(|p| p.join("unim").join("typefix-blacklist.json"))
    }

    /// 파일이 있으나 읽을 수 없어(파싱 실패·미지원 버전) 읽기 전용 빈 목록으로 동작 중인지.
    #[must_use]
    pub fn is_unreadable(&self) -> bool {
        self.unreadable
    }

    /// 깨진 파일을 `<path>.broken-YYYYMMDD-HHMMSS` 로 옮긴다. 이후 새로 로드하면 빈 목록으로 시작.
    ///
    /// # Errors
    ///
    /// 파일·입출력이 실패하면 `io::Error` 를 돌려준다.
    pub fn quarantine(path: &Path) -> std::io::Result<PathBuf> {
        crate::atomic_io::quarantine(path)
    }

    /// 지정된 경로에서 로드. 파일이 없으면 빈 Blacklist. 파싱 실패 시 빈 목록 + 저장 금지.
    #[must_use]
    pub fn load_from_path(path: &Path) -> Self {
        use crate::atomic_io::{read_json, FileRead};
        let mut bl = match read_json::<Blacklist>(path, "typefix-blacklist", true) {
            FileRead::Missing => Self::default(),
            FileRead::Parsed(bl) if bl.version <= 1 => bl,
            FileRead::Parsed(_) => {
                crate::unim_log!(
                    "ENGINE",
                    "typefix-blacklist 지원하지 않는 버전 — 읽기 전용(빈 목록)으로 동작"
                );
                Self {
                    unreadable: true,
                    ..Self::default()
                }
            }
            FileRead::Unreadable => Self {
                unreadable: true,
                ..Self::default()
            },
        };
        bl.last_modified = get_mtime(path);
        bl.last_checked = Some(SystemTime::now());
        bl
    }

    /// 기본 경로에서 로드.
    #[must_use]
    pub fn load_from_default_path() -> Self {
        match Self::default_path() {
            Some(path) => Self::load_from_path(&path),
            None => Self::default(),
        }
    }

    /// 지정된 경로에 원자적으로 저장 (프로세스 고유 tmp + rename, 심볼릭 링크
    /// 대상 추적). 자세한 근거는 `crate::atomic_io` 참고.
    ///
    /// 읽을 수 없는 파일에서 온 인스턴스이거나 디스크의 현재 파일이 파싱되지 않으면
    /// 거부한다(`atomic_io::is_unreadable_err`). 파일이 없으면 새로 만든다.
    ///
    /// # Errors
    ///
    /// 파일·입출력이 실패하면 `io::Error` 를 돌려준다.
    pub fn save_to_path(&self, path: &Path) -> std::io::Result<()> {
        use crate::atomic_io::{read_json_current, FileRead};

        if self.unreadable {
            return Err(crate::atomic_io::unreadable_error(path));
        }
        match read_json_current::<Blacklist>(path, "typefix-blacklist", false) {
            FileRead::Unreadable => return Err(crate::atomic_io::unreadable_error(path)),
            FileRead::Parsed(d) if d.version > 1 => {
                return Err(crate::atomic_io::unreadable_error(path))
            }
            _ => {}
        }
        let content = serde_json::to_string_pretty(self)
            .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e))?;
        crate::atomic_io::atomic_write(path, content)
    }

    /// 기본 경로에 저장.
    ///
    /// # Errors
    ///
    /// 파일·입출력이 실패하면 `io::Error` 를 돌려준다.
    pub fn save_to_default_path(&mut self) -> std::io::Result<()> {
        let Some(path) = Self::default_path() else {
            return Err(std::io::Error::new(
                std::io::ErrorKind::NotFound,
                "typefix-blacklist 경로를 찾을 수 없음",
            ));
        };
        self.save_to_path(&path)?;
        self.last_modified = get_mtime(&path);
        Ok(())
    }

    /// 읽기 전용 상태인데 JSON 이 없을 때 다시 읽어 본다. 풀렸으면 true.
    ///
    /// 깨진 파일이 보관(이동)돼 사라졌으면 빈 목록으로 새로 시작한다. 옛 YAML 을 아직 읽지
    /// 못하는 중이면 그대로 둔다 — 여기서 풀면 빈 JSON 이 저장돼 옛 목록을 영영 옮기지 못한다.
    fn recover_without_file(&mut self, path: &Path) -> bool {
        if !self.unreadable {
            return false;
        }
        let fresh = Self::load_from_path(path);
        if fresh.unreadable {
            return false;
        }
        *self = fresh;
        true
    }

    /// 파일 변경 시 재로드 (2초 throttling).
    pub fn reload_if_changed(&mut self) -> bool {
        let now = SystemTime::now();
        if let Some(last) = self.last_checked
            && let Ok(dur) = now.duration_since(last)
                && dur.as_secs() < 2 {
                    return false;
                }
        self.last_checked = Some(now);

        let Some(path) = Self::default_path() else {
            return false;
        };
        let Some(current) = get_mtime(&path) else {
            return self.recover_without_file(&path);
        };
        let should_reload = match self.last_modified {
            Some(saved) => current > saved,
            None => true,
        };
        if !should_reload {
            return false;
        }

        let reloaded = Self::load_from_path(&path);
        let last_checked = self.last_checked;
        *self = reloaded;
        self.last_checked = last_checked;
        true
    }

    /// 해당 입력이 **활성** 억제 대상인지 확인.
    #[must_use]
    pub fn is_suppressed(&self, ascii: &str, direction: Direction, kl: &str, el: &str) -> bool {
        self.entries.iter().any(|e| {
            e.status.is_active()
                && e.direction == direction
                && e.korean_layout == kl
                && e.english_layout == el
                && e.ascii == ascii
        })
    }

    fn find_idx(&self, ascii: &str, direction: Direction, kl: &str, el: &str) -> Option<usize> {
        self.entries.iter().position(|e| {
            e.direction == direction
                && e.korean_layout == kl
                && e.english_layout == el
                && e.ascii == ascii
        })
    }

    /// tentative 엔트리 추가. 이미 있으면 `hit_count` 증가 + `last_seen_at` 갱신.
    /// 기존 엔트리가 Inactive이면 Tentative로 되살린다 (`observed_at`은 현재 시각으로 리셋).
    pub fn add_or_hit_tentative(&mut self, ascii: &str, direction: Direction, kl: &str, el: &str) {
        let now = now_unix();
        match self.find_idx(ascii, direction, kl, el) {
            Some(idx) => {
                let e = &mut self.entries[idx];
                e.hit_count = e.hit_count.saturating_add(1);
                e.last_seen_at = now;
                if e.status == EntryStatus::Inactive {
                    e.status = EntryStatus::Tentative;
                    e.observed_at = now;
                }
            }
            None => self.entries.push(BlacklistEntry {
                ascii: ascii.to_string(),
                direction,
                korean_layout: kl.to_string(),
                english_layout: el.to_string(),
                status: EntryStatus::Tentative,
                observed_at: now,
                last_seen_at: now,
                hit_count: 1,
            }),
        }
    }

    /// 만료 기간이 지난 Tentative 엔트리를 Inactive로 전환하고, 마지막으로 걸린 지
    /// [`INACTIVE_RETENTION_DAYS`] 일이 지난 Inactive 는 지운다.
    /// Confirmed는 건드리지 않는다.
    pub fn expire_tentatives(&mut self, expiry_hours: u16) {
        let expiry_secs = u64::from(expiry_hours) * 60 * 60;
        let now = now_unix();
        for e in &mut self.entries {
            if e.status == EntryStatus::Tentative && now.saturating_sub(e.observed_at) > expiry_secs
            {
                e.status = EntryStatus::Inactive;
            }
        }
        // Inactive 는 억제하지 않는 항목이라, 오래 다시 걸리지 않은 것은 지워도 동작이 같다.
        // 두면 장기 사용에서 목록과 파일이 끝없이 자란다. 같은 오타가 다시 나면 새로 학습된다.
        let keep_secs = INACTIVE_RETENTION_DAYS * 24 * 60 * 60;
        self.entries.retain(|e| {
            e.status != EntryStatus::Inactive
                || now.saturating_sub(e.observed_at.max(e.last_seen_at)) <= keep_secs
        });
    }

    pub fn promote_to_confirmed(&mut self, idx: usize) {
        if let Some(e) = self.entries.get_mut(idx) {
            e.status = EntryStatus::Confirmed;
        }
    }

    pub fn deactivate(&mut self, idx: usize) {
        if let Some(e) = self.entries.get_mut(idx) {
            e.status = EntryStatus::Inactive;
        }
    }

    pub fn reactivate_as_confirmed(&mut self, idx: usize) {
        if let Some(e) = self.entries.get_mut(idx) {
            e.status = EntryStatus::Confirmed;
            e.last_seen_at = now_unix();
        }
    }

    pub fn remove(&mut self, idx: usize) {
        if idx < self.entries.len() {
            self.entries.remove(idx);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{Duration, SystemTime};

    /// 테스트 전용 고유 임시 경로. tempfile 의존성 없이 `std::env::temp_dir()` + PID + nano 조합으로 충돌 회피.
    fn unique_temp_path(name: &str) -> PathBuf {
        let nanos = SystemTime::now()
            .duration_since(SystemTime::UNIX_EPOCH)
            .map_or(0, |d| d.as_nanos());
        std::env::temp_dir().join(format!(
            "unim-test-{}-{}-{}.json",
            std::process::id(),
            nanos,
            name
        ))
    }

    fn sample_entry(ascii: &str, status: EntryStatus, observed_at: u64) -> BlacklistEntry {
        BlacklistEntry {
            ascii: ascii.to_string(),
            direction: Direction::Forward,
            korean_layout: "ko_2bulstd".to_string(),
            english_layout: "qwerty".to_string(),
            status,
            observed_at,
            last_seen_at: observed_at,
            hit_count: 1,
        }
    }

    #[test]
    fn is_suppressed_active_states() {
        let mut bl = Blacklist::default();
        bl.entries
            .push(sample_entry("gksrmf", EntryStatus::Tentative, 0));
        bl.entries
            .push(sample_entry("world", EntryStatus::Confirmed, 0));
        bl.entries
            .push(sample_entry("inactive", EntryStatus::Inactive, 0));

        assert!(bl.is_suppressed("gksrmf", Direction::Forward, "ko_2bulstd", "qwerty"));
        assert!(bl.is_suppressed("world", Direction::Forward, "ko_2bulstd", "qwerty"));
        assert!(!bl.is_suppressed("inactive", Direction::Forward, "ko_2bulstd", "qwerty"));
        // 다른 방향/레이아웃은 매칭 안 됨
        assert!(!bl.is_suppressed("gksrmf", Direction::Reverse, "ko_2bulstd", "qwerty"));
        assert!(!bl.is_suppressed("gksrmf", Direction::Forward, "ko_3bul390", "qwerty"));
        assert!(!bl.is_suppressed("gksrmf", Direction::Forward, "ko_2bulstd", "dvorak"));
    }

    #[test]
    fn add_or_hit_tentative_creates_and_hits() {
        let mut bl = Blacklist::default();
        bl.add_or_hit_tentative("gksrmf", Direction::Forward, "ko_2bulstd", "qwerty");
        assert_eq!(bl.entries.len(), 1);
        assert_eq!(bl.entries[0].hit_count, 1);
        assert_eq!(bl.entries[0].status, EntryStatus::Tentative);

        bl.add_or_hit_tentative("gksrmf", Direction::Forward, "ko_2bulstd", "qwerty");
        assert_eq!(bl.entries.len(), 1, "중복 생성 금지");
        assert_eq!(bl.entries[0].hit_count, 2);

        // 다른 방향은 별도 엔트리
        bl.add_or_hit_tentative("gksrmf", Direction::Reverse, "ko_2bulstd", "qwerty");
        assert_eq!(bl.entries.len(), 2);
    }

    #[test]
    fn add_or_hit_revives_inactive() {
        let mut bl = Blacklist::default();
        bl.entries
            .push(sample_entry("gksrmf", EntryStatus::Inactive, 0));
        bl.add_or_hit_tentative("gksrmf", Direction::Forward, "ko_2bulstd", "qwerty");
        assert_eq!(bl.entries.len(), 1);
        assert_eq!(bl.entries[0].status, EntryStatus::Tentative);
    }

    #[test]
    fn expire_tentatives_transitions_only_old() {
        let now = now_unix();
        let hour_secs = 60 * 60u64;
        let mut bl = Blacklist::default();
        // 10시간 전 tentative → 만료 대상 (4시간 임계)
        bl.entries.push(sample_entry(
            "old",
            EntryStatus::Tentative,
            now.saturating_sub(10 * hour_secs),
        ));
        // 2시간 전 tentative → 유지
        bl.entries.push(sample_entry(
            "fresh",
            EntryStatus::Tentative,
            now.saturating_sub(2 * hour_secs),
        ));
        // 오래된 confirmed → 유지
        bl.entries.push(sample_entry(
            "confirmed",
            EntryStatus::Confirmed,
            now.saturating_sub(10 * hour_secs),
        ));

        bl.expire_tentatives(4);

        assert_eq!(bl.entries[0].status, EntryStatus::Inactive);
        assert_eq!(bl.entries[1].status, EntryStatus::Tentative);
        assert_eq!(bl.entries[2].status, EntryStatus::Confirmed);
    }

    #[test]
    fn expire_removes_old_inactive_only() {
        let mut bl = Blacklist::default();
        let now = now_unix();
        let day = 24 * 60 * 60;
        bl.entries.push(sample_entry(
            "old",
            EntryStatus::Inactive,
            now.saturating_sub((INACTIVE_RETENTION_DAYS + 1) * day),
        ));
        bl.entries.push(sample_entry(
            "recent",
            EntryStatus::Inactive,
            now.saturating_sub((INACTIVE_RETENTION_DAYS - 1) * day),
        ));
        bl.entries.push(sample_entry(
            "confirmed",
            EntryStatus::Confirmed,
            now.saturating_sub(365 * day),
        ));

        bl.expire_tentatives(4);

        let left: Vec<&str> = bl.entries.iter().map(|e| e.ascii.as_str()).collect();
        assert_eq!(left, vec!["recent", "confirmed"]);
    }

    #[test]
    fn promote_deactivate_reactivate_remove() {
        let mut bl = Blacklist::default();
        bl.entries
            .push(sample_entry("a", EntryStatus::Tentative, 0));
        bl.promote_to_confirmed(0);
        assert_eq!(bl.entries[0].status, EntryStatus::Confirmed);
        bl.deactivate(0);
        assert_eq!(bl.entries[0].status, EntryStatus::Inactive);
        bl.reactivate_as_confirmed(0);
        assert_eq!(bl.entries[0].status, EntryStatus::Confirmed);
        bl.remove(0);
        assert!(bl.entries.is_empty());
        // 범위 밖 index는 no-op
        bl.promote_to_confirmed(0);
        bl.remove(0);
    }

    #[test]
    fn json_round_trip() {
        let path = unique_temp_path("round-trip");

        let mut bl = Blacklist::default();
        bl.entries
            .push(sample_entry("gksrmf", EntryStatus::Tentative, 1_713_258_000));
        bl.entries
            .push(sample_entry("world", EntryStatus::Confirmed, 1_713_258_000));

        bl.save_to_path(&path).unwrap();
        let reloaded = Blacklist::load_from_path(&path);

        assert_eq!(reloaded.entries.len(), 2);
        assert_eq!(reloaded.entries[0].ascii, "gksrmf");
        assert_eq!(reloaded.entries[0].status, EntryStatus::Tentative);
        assert_eq!(reloaded.entries[1].status, EntryStatus::Confirmed);
        assert_eq!(reloaded.version, 1);

        let _ = fs::remove_file(&path);
    }

    #[test]
    fn load_missing_file_returns_default() {
        let path = unique_temp_path("missing");
        let bl = Blacklist::load_from_path(&path);
        assert!(bl.entries.is_empty());
        assert_eq!(bl.version, 1);
    }

    // SystemTime 관련 sanity — 컴파일러가 의존성 제대로 잡는지
    #[test]
    fn now_unix_is_positive() {
        assert!(now_unix() > 0);
        let _ = SystemTime::now() + Duration::from_secs(1);
    }

    #[test]
    fn corrupt_file_loads_readonly_and_save_refuses() {
        let path = unique_temp_path("corrupt");
        let body = "version: 1\nentries: [깨짐\n";
        fs::write(&path, body).unwrap();
        let mut d = Blacklist::load_from_path(&path);
        assert!(d.is_unreadable());
        d.add_or_hit_tentative("abc", Direction::Forward, "k", "e");
        let err = d.save_to_path(&path).unwrap_err();
        assert!(crate::atomic_io::is_unreadable_err(&err));
        assert_eq!(fs::read_to_string(&path).unwrap(), body);
        let _ = fs::remove_file(&path);
    }

    #[test]
    fn save_refuses_when_disk_file_broke_after_load() {
        let path = unique_temp_path("broke-later");
        let d = Blacklist::load_from_path(&path); // 없는 파일 → 정상 빈 인스턴스
        assert!(!d.is_unreadable());
        let body = "entries: [깨짐\n";
        fs::write(&path, body).unwrap();
        assert!(d.save_to_path(&path).is_err());
        assert_eq!(fs::read_to_string(&path).unwrap(), body);
        let _ = fs::remove_file(&path);
    }

    #[test]
    fn newer_version_is_unreadable() {
        let path = unique_temp_path("newer");
        let body = r#"{"version":9}"#;
        fs::write(&path, body).unwrap();
        let d = Blacklist::load_from_path(&path);
        assert!(d.is_unreadable());
        assert!(d.save_to_path(&path).is_err());
        assert_eq!(fs::read_to_string(&path).unwrap(), body);
        let _ = fs::remove_file(&path);
    }

    #[test]
    fn quarantine_then_fresh_start_creates_file() {
        let path = unique_temp_path("quar");
        let body = "entries: [깨짐\n";
        fs::write(&path, body).unwrap();
        let kept = Blacklist::quarantine(&path).unwrap();
        assert!(!path.exists());
        assert_eq!(fs::read_to_string(&kept).unwrap(), body);
        let d = Blacklist::load_from_path(&path);
        assert!(!d.is_unreadable());
        d.save_to_path(&path).unwrap();
        assert!(path.exists());
        let _ = fs::remove_file(&path);
        let _ = fs::remove_file(&kept);
    }

    /// 옛 YAML 을 읽지 못하는 동안에는 저장 금지를 풀지 않고, 읽히면 풀린다.
    #[test]
    fn locked_legacy_yaml_keeps_save_blocked() {
        let dir = std::env::temp_dir().join(format!("unim-typefix-blacklist-locked-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let yaml = dir.join("typefix-blacklist.yaml");
        std::fs::create_dir_all(&yaml).unwrap(); // 폴더라서 읽기 오류가 난다
        let json = dir.join("typefix-blacklist.json");
        let mut d = Blacklist::load_from_path(&json);
        assert!(d.is_unreadable());
        assert!(!d.recover_without_file(&json));
        assert!(d.save_to_path(&json).is_err());
        assert!(!json.exists());

        std::fs::remove_dir(&yaml).unwrap();
        std::fs::write(&yaml, "version: 1\n").unwrap();
        assert!(d.recover_without_file(&json));
        assert!(!d.is_unreadable());
        assert!(json.exists(), "옛 파일이 옮겨져야 한다");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
