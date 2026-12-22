//! 연습 화면의 순수 판단 함수 — UI 툴킷과 무관하다(GTK 판 `practice_page.rs` 에서 옮김).

use crate::active_layout;
use crate::practice_engine::PracticeSession;

/// 실시간 통계 갱신 주기(ms).
pub const TICK_INTERVAL_MS: u64 = 100;
/// Tab 으로 줄을 닫을 때, 입력기의 preedit 확정이 도착하길 기다리는 시간(ms).
pub const TAB_COMMIT_WAIT_MS: u64 = 40;
/// Tab 대체 경로가 조합 중 글자를 직접 덧붙인 뒤, 늦게 도착하는 같은 확정을 삼키는 최대 시간.
pub const LATE_COMMIT_SWALLOW_MS: u64 = 500;
/// 한 `TargetLine` 의 최대 글자 수 — 이보다 길면 띄어쓰기 단위로 잘라 별도 줄로.
pub const MAX_CHARS_PER_LINE: usize = 30;

// =====================================================================
// 헬퍼들
// =====================================================================

pub fn format_stats(s: &PracticeSession) -> (String, String, String, String) {
    // 진행 중인 줄까지 센 값 — 줄을 끝내기 전에도 패널이 움직인다.
    let st = s.live_stats();
    (
        format!("{:.0}", st.wpm()),
        format!("{:.0}", st.cpm()),
        format!("{:.0}", st.accuracy()),
        format!("{:.0}", st.error_rate()),
    )
}

pub fn format_duration(secs: f64) -> String {
    let s = unim_num::f64_to_u64(secs.round());
    format!("{:02}:{:02}", s / 60, s % 60)
}

pub fn line_position_text(idx: usize, total: usize) -> String {
    format!("{} / {}", idx + 1, total)
}

/// 줄 완료 조건 — 자동(`force=false`) 또는 강제(`force=true`).
///
/// 자동: `input == target` (정확 일치) 또는
///   `input` 단어 개수 ≥ `target` 단어 개수이고 `input` 이 whitespace 로 끝남 (Space 트리거).
/// 강제: 무조건 true (Enter/Tab 명시 종료).
/// Tab 으로 줄을 닫을 때 최종 텍스트 결정.
/// - 입력기가 preedit 를 확정해 입력칸 글이 늘었다면 그대로 (`after`).
/// - 확정이 없었다면(버려짐) 눌렀던 시점의 글(`before`) 뒤에 조합 중이던 글(`pre`)을 덧붙인다.
pub fn resolve_tab_text(before: &str, after: &str, pre: &str) -> String {
    if tab_appended_preedit(before, after) {
        format!("{after}{pre}")
    } else {
        after.to_string()
    }
}

/// Tab 대체 경로가 조합 중이던 글자를 직접 덧붙여야 했는지(= 입력기가 확정하지 않았는지).
pub fn tab_appended_preedit(before: &str, after: &str) -> bool {
    after.chars().count() <= before.chars().count()
}

/// 직접 덧붙인 조합 글자(`appended`)와 같은 확정이 `age` 안에 뒤늦게 들어왔으면 삼켜야 하는지.
pub fn should_swallow_late_commit(appended: &str, age: std::time::Duration, incoming: &str) -> bool {
    !appended.is_empty()
        && incoming == appended
        && age < std::time::Duration::from_millis(LATE_COMMIT_SWALLOW_MS)
}

pub fn check_line_done(target: &str, input: &str, force: bool) -> bool {
    if force {
        return true;
    }
    if input == target {
        return true;
    }
    let tw_count = target.split_whitespace().count();
    let iw_count = input.split_whitespace().count();
    tw_count > 0
        && iw_count >= tw_count
        && input.ends_with(|c: char| c.is_whitespace())
}

/// 한 줄이 `max_chars` 보다 길면 띄어쓰기 단위로 잘라 여러 줄로 분할.
/// 띄어쓰기가 없는 long word 도 `max_chars` 단위로 강제 분할.
pub fn split_long_line(line: &str, max_chars: usize) -> Vec<String> {
    if line.chars().count() <= max_chars {
        return vec![line.to_string()];
    }
    let mut out: Vec<String> = Vec::new();
    let mut current = String::new();
    for word in line.split_whitespace() {
        let word_chars = word.chars().count();
        let cur_chars = current.chars().count();
        let separator = usize::from(!current.is_empty());
        if !current.is_empty() && cur_chars + separator + word_chars > max_chars {
            out.push(std::mem::take(&mut current));
        }
        if !current.is_empty() {
            current.push(' ');
        }
        current.push_str(word);
        // word 자체가 max_chars 초과 — 강제 분할.
        while current.chars().count() > max_chars {
            let taken: String = current.chars().take(max_chars).collect();
            out.push(taken);
            current = current.chars().skip(max_chars).collect();
        }
    }
    if !current.is_empty() {
        out.push(current);
    }
    if out.is_empty() {
        out.push(line.to_string());
    }
    out
}

/// 프로필 메타데이터의 `display_name` (현재 로케일) → 없으면 `name` → 없으면 `fallback`.
pub fn profile_display_name(
    profile: &unim::keystroke::profile::LayoutProfile,
    fallback: &str,
) -> String {
    let locale = crate::platform::detect_locale();
    if let Some(dn) = profile.metadata.display_name.as_ref() {
        let t = dn.resolve(locale).trim();
        if !t.is_empty() {
            return t.to_string();
        }
    }
    let n = profile.name.trim();
    if !n.is_empty() {
        return n.to_string();
    }
    fallback.to_string()
}

/// 헤더 부제 — 예: "두벌식 표준 · `ko_2bulstd` / QWERTY · `en_qwerty`".
/// 영문 자판 이름도 프로필 메타데이터(현지화)가 우선이고, 없으면 내장 짧은 라벨.
pub fn layout_subtitle(
    ko_code: &str,
    ko_profile: &unim::keystroke::profile::LayoutProfile,
    en_code: &str,
    en_profile: Option<&unim::keystroke::profile::LayoutProfile>,
) -> String {
    let ko_name = profile_display_name(ko_profile, ko_code);
    let ko_part = if ko_name == ko_code {
        ko_code.to_string()
    } else {
        format!("{ko_name} · {ko_code}")
    };
    let en_label = en_profile
        .map(|p| profile_display_name(p, ""))
        .filter(|n| !n.is_empty())
        .unwrap_or_else(|| active_layout::english_layout_label(en_code));
    let en_part = if en_label == en_code {
        en_code.to_string()
    } else {
        format!("{en_label} · {en_code}")
    };
    format!("{ko_part} / {en_part}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tab_text_uses_committed_when_im_committed() {
        assert_eq!(resolve_tab_text("안녕", "안녕하", "하"), "안녕하");
    }

    #[test]
    fn tab_text_appends_preedit_when_im_dropped_it() {
        assert_eq!(resolve_tab_text("안녕", "안녕", "하"), "안녕하");
    }

    #[test]
    fn late_commit_swallowed_only_when_same_text_and_in_time() {
        use std::time::Duration;
        let ms = Duration::from_millis;
        assert!(should_swallow_late_commit("하", ms(100), "하"));
        assert!(!should_swallow_late_commit("하", ms(100), "가"), "다른 글자는 통과");
        assert!(!should_swallow_late_commit("하", ms(600), "하"), "시간이 지나면 통과");
        assert!(!should_swallow_late_commit("", ms(0), ""), "빈 글자는 삼키지 않음");
    }

    #[test]
    fn tab_appended_flag_matches_resolve() {
        assert!(tab_appended_preedit("안녕", "안녕"));
        assert!(!tab_appended_preedit("안녕", "안녕하"));
    }

    #[test]
    fn tab_text_without_preedit_is_unchanged() {
        assert_eq!(resolve_tab_text("abc", "abc", ""), "abc");
    }
}
