//! 입력 엔진 모듈
//!
//! 실시간 키 입력을 처리하고 한국어 조합을 관리하는 핵심 엔진입니다.
//!
//! 외부 노출 경로(`crate::input_engine::{InputEngine, InputResult, PopupAction}`)는
//! 이전과 동일하다. 내부 구현은 책임별 서브모듈로 분리되어 있으며, 각 서브모듈은
//! `impl InputEngine { … }` 부분 블록을 다시 열어 메서드를 추가하는 분산 impl 패턴을
//! 사용한다.

mod candidates;
mod chord_buffer;
pub use unim_hangul::hangul::chord_compose;
mod engine;
mod engine_state;
mod hanja_lookup;
mod hanja_word;
mod keypad;
mod popup_dispatch;
mod press_key;
mod snippet_track;
mod surrounding;
mod surrounding_word;
mod types;

pub use chord_compose::{compose_chord, ChordEntry, ChordEntryKind, ChordResult};
pub use engine::InputEngine;
pub use snippet_track::{SnippetMark, SnippetReplaceKind, SnippetReplacement, SNIPPET_TAIL_CAP};
pub use surrounding_word::DeferTrigger;
pub use types::{
    AtfHotkey, AtfToggleKind, HanjaReplacement, HanjaSource, InputResult, PageDirection,
    PopupAction, SurroundingWordCarry, HANJA_MAX_KEY_CHARS, RECENT_SYLLABLE_CAP,
    SURROUNDING_CAP_POINTER_HINTS, SURROUNDING_CAP_REPLACE, SURROUNDING_CAP_SELECTION_RELIABLE,
    SURROUNDING_DEFER_TOTAL_MAX_MS, SURROUNDING_DEFER_WAIT_MS, SURROUNDING_HINT_FIELD_FOCUS, SURROUNDING_SETTLE_MS,
    SURROUNDING_HINT_KEY, SURROUNDING_HINT_POINTER_PLAIN, SURROUNDING_HINT_POINTER_SELECT,
    SURROUNDING_HINT_PRIMARY_CHANGED, SURROUNDING_HINT_POINTER_APP, SURROUNDING_HINT_PRIMARY_EMPTY, SURROUNDING_HINT_SELECTION_UNKNOWN,
};

use crate::config::Config;
use crate::hangul::input_context::{ComposerType, HangulInputContext};

#[cfg(test)]
mod test_helpers;
#[cfg(test)]
mod tests_chord;
#[cfg(test)]
mod tests_composition;
#[cfg(test)]
mod tests_scenarios;
#[cfg(test)]
mod tests_auto_english;
#[cfg(test)]
mod tests_vowel_pull;
#[cfg(test)]
mod tests_unpack_lone;
#[cfg(test)]
mod tests_popup_change_page;
#[cfg(test)]
mod tests_profile;
#[cfg(test)]
mod tests_toggle;
#[cfg(test)]
mod tests_atf_hotkey;
#[cfg(test)]
mod tests_voice_hotkey;
#[cfg(test)]
mod tests_hanja_word;
#[cfg(test)]
mod tests_hanja_userdict;
#[cfg(test)]
mod tests_surrounding_contract;
#[cfg(test)]
mod tests_surrounding_word;
#[cfg(test)]
mod tests_snippet;
#[cfg(test)]
mod tests_keypad;

pub(crate) use unim_hangul::input::resolve_context_alt_jamo;

/// Config로부터 `HangulInputContext`를 구성.
///
/// 우선 `ProfileRegistry`로 `effective_layout_name()`에 해당하는 프로필을 찾고
/// inherits 해석 + `active_rule_sets` override를 적용해 `new_with_profile` 경로로
/// 생성. 어떤 단계라도 실패하면 enum 기반 legacy 경로로 안전 폴백한다.
///
/// 폴백이 발생하면 stderr에 원인을 기록하되, 엔진 시작은 계속한다.
///
/// 레지스트리를 주입받는다 — 엔진 구성 한 번에 사용자 자판 폴더를 한 번만 스캔하려는 것.
/// 설정(자판·활성 규칙 세트)대로 만든 컨텍스트에서 모음 끌어오기가 켜지는지 알려 준다.
/// 설정 화면이 끌어오기 항목을 보일지 정하는 데 쓴다(규칙 세트를 끄면 대상이 사라진다).
#[must_use]
pub fn vowel_pull_active_for(config: &Config) -> bool {
    let registry = crate::keystroke::profile::ProfileRegistry::new();
    build_korean_context(&registry, config, ComposerType::TwoBul).vowel_pull_enabled()
}

/// 설정(자판·활성 규칙 세트)대로 만든 컨텍스트에 홀로 쌍자음 풀어쓰기 대상 조합(`X+X=쌍초성`)이
/// 있는지 알려 준다. 설정 화면이 풀어쓰기 항목을 보일지 정하는 데 쓴다. 끌어오기 자판 여부와
/// 무관하다(세벌식 포함).
#[must_use]
pub fn unpack_lone_double_available_for(config: &Config) -> bool {
    let registry = crate::keystroke::profile::ProfileRegistry::new();
    build_korean_context(&registry, config, ComposerType::TwoBul).unpack_lone_double_available()
}

pub(crate) fn build_korean_context(
    registry: &crate::keystroke::profile::ProfileRegistry,
    config: &Config,
    fallback_type: ComposerType,
) -> HangulInputContext {
    let mut ctx = build_korean_context_inner(registry, config, fallback_type);
    // 폴백 컨텍스트에도 넣어 둔다 — 레이아웃 스냅샷 경로가 앞 컨텍스트 값을 옮겨 담는다.
    ctx.set_vowel_pull_stretch_cancel(config.engine.korean.vowel_pull.stretch_cancel);
    ctx.set_unpack_lone_double_override(config.engine.korean.unpack_lone_double.as_override());
    ctx.set_keypad(keypad::load_keypad(registry, config.engine.keypad_layout()), true);
    ctx
}

fn build_korean_context_inner(
    registry: &crate::keystroke::profile::ProfileRegistry,
    config: &Config,
    fallback_type: ComposerType,
) -> HangulInputContext {
    let korean = &config.engine.korean;
    let name = korean.effective_layout_name();
    let options = unim_hangul::InputOptions {
        active_rule_sets: korean.active_rule_sets.clone(),
        bidirectional_combine: korean.bidirectional_combine.unwrap_or(false),
        chord_window_ms: korean.chord_window_ms.unwrap_or(0),
        vowel_pull_stretch_cancel: korean.vowel_pull.stretch_cancel,
        unpack_lone_double: korean.unpack_lone_double.as_override(),
    };
    unim_hangul::input::context_for_layout(registry, &name, &options).unwrap_or_else(|e| {
        eprintln!("[UNIM] 자판 '{name}': {e} → enum 경로로 폴백");
        HangulInputContext::new(fallback_type)
    })
}
