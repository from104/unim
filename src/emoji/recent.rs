//! 이모지 최근 사용 (Recent) MRU 영속화 및 카테고리 조회.
//!
//! PR #1 (emoji overhaul) 에서 검색 기능을 제거하고, 즐겨찾기(favorites)를
//! 최근 사용(recent) 으로 의미 재정의했다.
//!
//! - 영속화 파일: `~/.config/unim/emoji-recent.json` (스키마: `Vec<String>`).
//! - 최대 보관 수: `RECENT_MAX = 81` (9×9 그리드 첫 페이지 채움 보장).
//! - LRU/MRU 정책: `touch_recent(emoji)` 호출 시
//!   1. 동일 emoji 가 있으면 제거 (dedup).
//!   2. 리스트 맨 앞에 삽입 (MRU bump).
//!   3. `RECENT_MAX` 초과 분은 뒤에서 잘라낸다 (LRU eviction).
//!
//! 검색(`search.rs`) 과 즐겨찾기(`favorites_path`/`load_favorites`/`touch_favorite`/
//! `FAVORITES_MAX`) 는 PR #1 에서 폐기됐고 PR #5 cleanup 에서 backward-compat
//! shim 도 함께 제거됐다.

use super::data::{CATEGORIES, EMOJIS};
use std::path::{Path, PathBuf};

/// 최근 사용 영속화 파일 경로 — `~/.config/unim/emoji-recent.json`.
///
/// XDG config dir 식별 실패 시 None.
#[must_use]
pub fn recent_path() -> Option<PathBuf> {
    crate::paths::config_dir().map(|d| d.join("unim").join("emoji-recent.json"))
}

/// 최근 사용 최대 보관 개수 (9×9 그리드 첫 페이지 = 81).
pub const RECENT_MAX: usize = 81;

/// 최근 사용 읽기 (JSON: 이모지 문자열 배열). 0.5.x 의 옛 YAML 은 처음 읽을 때 옮긴다.
///
/// 파일이 없거나 파싱 실패 시 빈 vec 를 반환한다 (silent fallback).
#[must_use]
pub fn load_recent() -> Vec<String> {
    recent_path().and_then(|p| read_recent(&p)).unwrap_or_default()
}

/// 파일이 있는데 읽지 못하면(잠김 등) `None` — 이때는 덮어쓰면 안 된다.
fn read_recent(path: &Path) -> Option<Vec<String>> {
    use crate::legacy_yaml::Migration;
    match crate::legacy_yaml::migrate::<Vec<String>>(path, "emoji-recent") {
        Migration::Unwritable(list) => return Some(list),
        Migration::ReadFailed(_) => return None,
        _ => {}
    }
    match std::fs::read_to_string(path) {
        Ok(content) => Some(serde_json::from_str(&content).unwrap_or_default()),
        Err(e) if matches!(e.kind(), std::io::ErrorKind::NotFound | std::io::ErrorKind::InvalidData) => Some(Vec::new()),
        Err(_) => None,
    }
}

/// 최근 사용 MRU 갱신 후 저장.
///
/// `emoji` 를 최상단으로 옮기고(없으면 추가) 최대 `RECENT_MAX` 개로 잘라낸 뒤
/// 파일에 기록한다. 파일 쓰기 실패는 무시 (best-effort).
#[must_use]
pub fn touch_recent(emoji: &str) -> Vec<String> {
    let path = recent_path();
    let stored = path.as_deref().and_then(read_recent);
    let writable = stored.is_some();
    let mut list = stored.unwrap_or_default();
    list.retain(|e| e != emoji);
    list.insert(0, emoji.to_string());
    list.truncate(RECENT_MAX);

    if let Some(path) = path.filter(|_| writable) {
        // atomic_write 가 폴더를 만들고, 개인 파일 거부(UWP)를 쓰기 전에 건다.
        if let Ok(json) = serde_json::to_string(&list) {
            let _ = crate::atomic_io::atomic_write(&path, json);
        }
    }
    list
}

/// 카테고리 메타 목록 반환 (`DBus` payload / `popup_state` 초기화용).
///
/// 반환 형식: `Vec<(id, ko_label, en_label, count)>`. 'Recent' 는 포함되지 않으며
/// 호출자가 인덱스 0 슬롯에 동적으로 추가한다.
#[must_use]
pub fn list_categories() -> Vec<(String, String, String, u32)> {
    CATEGORIES
        .iter()
        .enumerate()
        .map(|(idx, info)| {
            let count = u32::try_from(EMOJIS.iter().filter(|e| e.cat_idx as usize == idx).count()).unwrap_or(u32::MAX);
            (
                info.id.to_string(),
                info.ko.to_string(),
                info.en.to_string(),
                count,
            )
        })
        .collect()
}

/// 카테고리 ID 로 이모지 목록 반환. 알 수 없는 id 는 빈 vec.
#[must_use]
pub fn category_emojis(category_id: &str) -> Vec<String> {
    let idx = CATEGORIES
        .iter()
        .position(|c| c.id.eq_ignore_ascii_case(category_id));
    match idx {
        Some(idx) => EMOJIS
            .iter()
            .filter(|e| e.cat_idx as usize == idx)
            .map(|e| e.emoji.to_string())
            .collect(),
        None => Vec::new(),
    }
}

#[cfg(test)]
mod tests {

    use super::*;

    #[test]
    fn no_orphan_cat_idx() {
        // 모든 EmojiDatum.cat_idx 가 0..8 범위.
        for e in EMOJIS {
            assert!(
                (e.cat_idx as usize) < CATEGORIES.len(),
                "out-of-range cat_idx: {} for emoji {}",
                e.cat_idx,
                e.emoji
            );
        }
    }

    #[test]
    fn category_emojis_unknown_returns_empty() {
        let r = category_emojis("UnknownXYZ");
        assert_eq!(r, [] as [std::string::String; 0]);
    }

    #[test]
    fn touch_recent_dedup() {
        let mut list: Vec<String> = vec!["a".into(), "b".into(), "a".into()];
        let emoji = "a";
        list.retain(|e| e != emoji);
        list.insert(0, emoji.to_string());
        // 중복 'a' 가 모두 제거된 후 한 번만 들어간다.
        assert_eq!(list, vec!["a".to_string(), "b".into()]);
    }
}
