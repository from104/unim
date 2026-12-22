//! 프로세스 간 한/영 상태 공유(`mode_sharing: Global`)의 **플랫폼 중립 순수 로직**.
//!
//! Windows 는 입력기(TSF/IMM32 DLL)가 앱 프로세스마다 엔진을 따로 가지므로, "모든 앱/창이 같은
//! 한/영 상태를 공유"하려면 프로세스 사이에 현재 카테고리와 변경 순번을 나눠 가져야 한다. 저장소
//! (명명 공유 메모리)는 `unim-windows-common::mode_share` 가 맡고, 이 모듈은 그 한 칸(`u64`)의
//! 인코딩과 "채택할지" 판정만 한다 — Linux 에서도 단위 테스트한다. Linux 는 데몬 하나가 모든
//! 컨텍스트를 쥐므로(`engine_worker`) 이 모듈을 쓰지 않는다.
//!
//! 한 칸 인코딩: 하위 2비트 = 카테고리(0 없음 / 1 한글 / 2 영문), 나머지 = 순번(변경마다 +1).
//! 한 워드라 원자적 읽기·CAS 로 찢어짐 없이 갱신된다.

use crate::config::{AppRule, InputCategory, ModeSharingMode};

const CAT_MASK: u64 = 0b11;
const SEQ_SHIFT: u32 = 2;

/// 공유 칸의 풀이 — `(카테고리, 순번)`. 카테고리 `None` = 아직 아무도 게시하지 않음.
#[must_use]
pub fn unpack(v: u64) -> (Option<InputCategory>, u64) {
    let cat = match v & CAT_MASK {
        1 => Some(InputCategory::Korean),
        2 => Some(InputCategory::English),
        _ => None,
    };
    (cat, v >> SEQ_SHIFT)
}

/// `cur` 칸에서 `cat` 을 게시한 다음 값 — 순번 +1(래핑). 카테고리가 같아도 순번은 오른다.
#[must_use]
pub fn next_value(cur: u64, cat: InputCategory) -> u64 {
    let (_, seq) = unpack(cur);
    let code = match cat {
        InputCategory::Korean => 1,
        InputCategory::English => 2,
    };
    (seq.wrapping_add(1) << SEQ_SHIFT) | code
}

/// 한/영이 바뀌었을 때 공유 칸에 게시해야 하는지. Global 이고 실제로 바뀐 경우만.
#[must_use]
pub fn should_publish(
    sharing: ModeSharingMode,
    before: InputCategory,
    after: InputCategory,
) -> bool {
    sharing == ModeSharingMode::Global && before != after
}

/// [`decide_adopt`] 입력.
#[derive(Debug, Clone, Copy)]
pub struct AdoptInput {
    pub sharing: ModeSharingMode,
    /// 공유 칸의 카테고리(`None` = 미게시)와 순번.
    pub shared: Option<InputCategory>,
    pub shared_seq: u64,
    /// 이 인스턴스가 마지막으로 맞춰 본 순번.
    pub seen_seq: u64,
    /// 이 프로세스 엔진의 현재 카테고리.
    pub current: InputCategory,
    /// 조합 중(엔진 조합·앱 조합·보유 영문). 조합 중에는 채택하지 않는다.
    pub composing: bool,
    /// 비밀번호·PIN 칸(한글 차단). 임시 영문 강제를 깨면 안 되므로 채택하지 않는다.
    pub blocked: bool,
    /// 포커스 진입이면 순번이 같아도 확인한다(저장값 복구·엔진 리셋 뒤 재동기화).
    pub focus_in: bool,
}

/// 판정 결과.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AdoptDecision {
    /// 아무것도 안 한다(다음 기회에 다시 본다 — 순번을 갱신하지 않는다).
    Skip,
    /// 이미 같은 카테고리 — 순번만 맞춘다.
    MarkSeen,
    /// 엔진을 이 카테고리로 맞추고 순번을 갱신한다.
    Adopt(InputCategory),
}

/// 공유 상태를 엔진에 채택할지 판정한다(Linux `handle_focus_in` 의 Global 분기와 같은 의미).
///
/// 차례: Global 아님·미게시 → Skip / 키 경로인데 순번 그대로 → Skip / 비밀번호 칸·조합 중 → Skip
/// (순번을 갱신하지 않아 나중에 다시 본다) / 이미 같음 → `MarkSeen` / 다름 → Adopt.
/// 앱별 기본 모드(`app_rules`)는 이 판정 뒤의 별도 단계([`app_rule_category`])다 — Linux 순서
/// (Global 먼저, 앱 규칙은 처음 본 앱에만)와 같다.
#[must_use]
pub fn decide_adopt(i: &AdoptInput) -> AdoptDecision {
    if i.sharing != ModeSharingMode::Global {
        return AdoptDecision::Skip;
    }
    let Some(shared) = i.shared else {
        return AdoptDecision::Skip;
    };
    if !i.focus_in && i.shared_seq == i.seen_seq {
        return AdoptDecision::Skip;
    }
    if i.blocked || i.composing {
        return AdoptDecision::Skip;
    }
    if i.current == shared {
        AdoptDecision::MarkSeen
    } else {
        AdoptDecision::Adopt(shared)
    }
}

/// Windows 앱별 기본 모드: 프로세스 실행 파일 이름(`kakaotalk.exe` 등)에 맞는 첫 규칙의 카테고리.
///
/// 규칙의 `app_pattern` 을 실행 파일 이름에 대한 부분 일치로 본다(대소문자 무시, 앞뒤 공백 무시,
/// 빈 패턴은 건너뜀). 리눅스(`engine_worker::handle_focus_in`)는 `window_id` 부분 일치이고 대소문자를
/// 가린다 — Windows 실행 파일 이름은 대소문자가 섞여 들어오므로 여기서만 무시한다.
/// 호출부는 앱(프로세스)을 처음 볼 때 한 번만 적용하고, 공유 칸에는 게시하지 않는다(리눅스와 같음).
#[must_use]
pub fn app_rule_category(rules: &[AppRule], process_name: &str) -> Option<InputCategory> {
    let name = process_name.to_lowercase();
    rules.iter().find_map(|r| {
        let pat = r.app_pattern.trim().to_lowercase();
        (!pat.is_empty() && name.contains(&pat)).then_some(r.default_category)
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use InputCategory::{English, Korean};

    fn rule(p: &str, c: InputCategory) -> AppRule {
        AppRule {
            app_pattern: p.to_string(),
            default_category: c,
        }
    }

    #[test]
    fn app_rule_matches_exe_name_case_insensitive() {
        let rules = [rule("KakaoTalk", Korean), rule("wezterm", English)];
        assert_eq!(app_rule_category(&rules, "kakaotalk.exe"), Some(Korean));
        assert_eq!(app_rule_category(&rules, "WezTerm-GUI.exe"), Some(English));
        assert_eq!(app_rule_category(&rules, "notepad.exe"), None);
    }

    #[test]
    fn app_rule_first_match_wins_and_blank_skipped() {
        let rules = [rule("  ", Korean), rule("hwp", English), rule("hwp.exe", Korean)];
        assert_eq!(app_rule_category(&rules, "Hwp.exe"), Some(English));
        assert_eq!(app_rule_category(&[rule("", Korean)], "a.exe"), None);
        assert_eq!(app_rule_category(&[], "a.exe"), None);
    }

    fn base() -> AdoptInput {
        AdoptInput {
            sharing: ModeSharingMode::Global,
            shared: Some(Korean),
            shared_seq: 5,
            seen_seq: 4,
            current: English,
            composing: false,
            blocked: false,
            focus_in: false,
        }
    }

    #[test]
    fn pack_roundtrip_and_seq_increments() {
        assert_eq!(unpack(0), (None, 0));
        let v1 = next_value(0, Korean);
        assert_eq!(unpack(v1), (Some(Korean), 1));
        let v2 = next_value(v1, English);
        assert_eq!(unpack(v2), (Some(English), 2));
        // 같은 카테고리를 다시 게시해도 순번은 오른다.
        assert_eq!(unpack(next_value(v2, English)), (Some(English), 3));
    }

    #[test]
    fn seq_wraps_without_panic() {
        let max_seq = u64::MAX >> SEQ_SHIFT;
        let v = (max_seq << SEQ_SHIFT) | 1;
        assert_eq!(unpack(next_value(v, English)), (Some(English), 0));
    }

    #[test]
    fn publish_only_for_global_and_real_change() {
        assert!(should_publish(ModeSharingMode::Global, English, Korean));
        assert!(!should_publish(ModeSharingMode::Global, Korean, Korean));
        assert!(!should_publish(ModeSharingMode::PerApp, English, Korean));
    }

    #[test]
    fn adopts_when_seq_moved_and_idle() {
        assert_eq!(decide_adopt(&base()), AdoptDecision::Adopt(Korean));
    }

    #[test]
    fn per_app_never_adopts() {
        let i = AdoptInput {
            sharing: ModeSharingMode::PerApp,
            focus_in: true,
            ..base()
        };
        assert_eq!(decide_adopt(&i), AdoptDecision::Skip);
    }

    #[test]
    fn nothing_published_yet_keeps_local_default() {
        let i = AdoptInput {
            shared: None,
            focus_in: true,
            ..base()
        };
        assert_eq!(decide_adopt(&i), AdoptDecision::Skip);
    }

    #[test]
    fn key_path_skips_when_seq_unchanged_but_focus_in_rechecks() {
        let i = AdoptInput {
            seen_seq: 5,
            ..base()
        };
        assert_eq!(decide_adopt(&i), AdoptDecision::Skip);
        let f = AdoptInput {
            focus_in: true,
            ..i
        };
        assert_eq!(decide_adopt(&f), AdoptDecision::Adopt(Korean));
    }

    #[test]
    fn composing_or_password_defers_without_marking_seen() {
        assert_eq!(
            decide_adopt(&AdoptInput {
                composing: true,
                ..base()
            }),
            AdoptDecision::Skip
        );
        assert_eq!(
            decide_adopt(&AdoptInput {
                blocked: true,
                focus_in: true,
                ..base()
            }),
            AdoptDecision::Skip
        );
    }

    #[test]
    fn same_category_only_marks_seen() {
        let i = AdoptInput {
            current: Korean,
            ..base()
        };
        assert_eq!(decide_adopt(&i), AdoptDecision::MarkSeen);
    }
}
