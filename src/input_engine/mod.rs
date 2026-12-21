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
pub mod chord_compose;
mod engine;
mod hanja_lookup;
mod hanja_word;
mod popup_dispatch;
mod press_key;
mod snippet_track;
mod surrounding;
mod surrounding_word;
mod types;

pub use chord_compose::{compose_chord, ChordEntry, ChordEntryKind, ChordResult};
pub use engine::InputEngine;
pub use snippet_track::{SnippetReplaceKind, SnippetReplacement, SNIPPET_TAIL_CAP};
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
mod tests_chord_compose;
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

/// 룰 B (`key_meta.context_alt`) 의 `to` 한 글자를 **이 자판이 그 키로 내는 자모**로 해석한다.
///
/// `to` 는 호환 자모(`ㅅ`)로 적히는 경우가 많아 역할(초성/종성)이 글자에 없다. 자판 종류와 그 키의
/// 평소 자모(`normal`)로 가른다.
/// - 두벌식: 종성 키가 따로 없고 조합기가 초성→종성을 정하므로 자음은 초성이다
///   (명시 종성 자모가 오면 같은 자음의 초성으로 바꾼다).
/// - 세벌식: 그 키가 평소 **종성**을 내는 키면 자음 `to` 는 종성이다(초성·종성이 서로 다른 키에 있으므로
///   종성 키 자리를 이어받는다). 평소 초성·중성 키면 호환 자음은 초성, 명시 종성 자모는 종성.
///
/// `to` 가 한 글자가 아니거나 자모가 아니면 `None` — 호출자가 키맵의 평소 자모를 쓴다.
pub(crate) fn resolve_context_alt_jamo(
    to: &str,
    composer_type: ComposerType,
    normal: Option<crate::hangul::jamo::JamoEnum>,
) -> Option<crate::hangul::jamo::JamoEnum> {
    use crate::hangul::jamo::JamoEnum;
    let mut chars = to.chars();
    let (t, None) = (chars.next()?, chars.next()) else {
        return None;
    };
    let jamo = crate::keystroke::KeyboardMap::char_to_jamo(t, true)
        .filter(|j| !matches!(j, JamoEnum::Special(_)))?;
    Some(match (composer_type, jamo) {
        (ComposerType::TwoBul, JamoEnum::Jong(jg)) => {
            jg.to_cho().map(JamoEnum::Cho).unwrap_or(jamo)
        }
        (ComposerType::ThreeBul, JamoEnum::Cho(c)) if matches!(normal, Some(JamoEnum::Jong(_))) => {
            c.to_jong().map(JamoEnum::Jong).unwrap_or(jamo)
        }
        _ => jamo,
    })
}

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
pub fn vowel_pull_active_for(config: &Config) -> bool {
    let registry = crate::keystroke::profile::ProfileRegistry::new();
    build_korean_context(&registry, config, ComposerType::TwoBul).vowel_pull_enabled()
}

/// 설정(자판·활성 규칙 세트)대로 만든 컨텍스트에 홀로 쌍자음 풀어쓰기 대상 조합(`X+X=쌍초성`)이
/// 있는지 알려 준다. 설정 화면이 풀어쓰기 항목을 보일지 정하는 데 쓴다. 끌어오기 자판 여부와
/// 무관하다(세벌식 포함).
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
    ctx
}

fn build_korean_context_inner(
    registry: &crate::keystroke::profile::ProfileRegistry,
    config: &Config,
    fallback_type: ComposerType,
) -> HangulInputContext {
    use crate::keystroke::profile::resolve_inherits;

    let name = config.engine.korean.effective_layout_name();

    let Some(raw) = registry.find_raw(&name) else {
        eprintln!(
            "[UNIM] 프로필 '{}'을(를) 찾지 못함 → enum 경로로 폴백",
            name
        );
        return HangulInputContext::new(fallback_type);
    };

    let mut resolved = match resolve_inherits(&raw, registry) {
        Ok(p) => p,
        Err(e) => {
            eprintln!(
                "[UNIM] 프로필 '{}' 상속 해석·검증 실패: {e} → enum 경로로 폴백",
                name
            );
            return HangulInputContext::new(fallback_type);
        }
    };

    // Config의 active_rule_sets가 `Some(_)`이면 프로필 값을 override (§3.1).
    // 의미 일치:
    //   None         → 프로필 기본값(rule_sets.<name>.active 그대로) 사용
    //   Some(list)   → 명시적 활성 목록 (빈 list 포함, 빈 list = 모두 OFF)
    if let Some(list) = config.engine.korean.active_rule_sets.as_ref() {
        resolved.active_rule_sets = Some(list.clone());
    }

    // Phase 7 와이어링: 사용자 config 의 moachigi 값을 profile.moachigi 에 주입.
    // profile 자체의 bidirectional_combine/chord_window_ms 는 deprecated(항상 false/0)
    // 이므로, supports_moachigi 자판이면 사용자 config 값으로 덮어쓴다.
    // composer 의 is_bidirectional_combine() 는 이 필드를 읽으므로, 주입 누락 시
    // (a,b) 실패 → (b,a) 역순 재시도 경로가 영영 발화하지 않는다.
    if resolved.moachigi.is_some() {
        use crate::keystroke::profile::MoachigiSpec;
        resolved.moachigi = Some(MoachigiSpec {
            bidirectional_combine: config
                .engine
                .korean
                .bidirectional_combine
                .unwrap_or(false),
            chord_window_ms: config.engine.korean.chord_window_ms.unwrap_or(0),
        });
    }

    match HangulInputContext::new_with_profile(&resolved) {
        Ok(ctx) => ctx,
        Err(e) => {
            eprintln!(
                "[UNIM] 프로필 '{}' 빌드 실패: {e:?} → enum 경로로 폴백",
                name
            );
            HangulInputContext::new(fallback_type)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::test_helpers::create_test_engine;
    use crate::config::{Config, InputCategory};
    use crate::keycode::{KeyCode, ModifierState};

    /// 내장 두벌식 순아래: 상속한 2bulstd 겹모음·겹받침과 noshift 규칙이 함께 조합된다.
    /// 설정의 active_rule_sets 로 noshift 를 끄면 쌍초성 규칙만 빠지고 자판은 그대로다.
    #[test]
    fn build_context_2bul_noshift_combines_inherited_and_noshift_rules() {
        use crate::hangul::jamo::{Cho, JamoEnum, Jung};
        let reg = crate::keystroke::profile::ProfileRegistry::builtin_only();
        let mut config = Config::default();
        config.engine.korean.layout = "ko_2bul_noshift".to_string();
        let feed = |ctx: &mut crate::hangul::input_context::HangulInputContext, js: &[JamoEnum]| {
            for j in js {
                ctx.process_jamo(*j);
            }
            ctx.commit();
            let s = ctx.get_committed().to_string();
            ctx.clear_committed();
            s
        };
        let mut ctx = super::build_korean_context(&reg, &config, super::ComposerType::TwoBul);
        let g = JamoEnum::Cho(Cho::G);
        assert_eq!(feed(&mut ctx, &[g, g, JamoEnum::Jung(Jung::O)]), "꼬");
        assert_eq!(feed(&mut ctx, &[g, JamoEnum::Jung(Jung::O), JamoEnum::Jung(Jung::A)]), "과");
        assert_eq!(feed(&mut ctx, &[g, JamoEnum::Jung(Jung::YEO), JamoEnum::Jung(Jung::I)]), "계");
        assert_eq!(feed(&mut ctx, &[g, JamoEnum::Jung(Jung::YA), JamoEnum::Jung(Jung::I)]), "걔");

        config.engine.korean.active_rule_sets = Some(vec![]);
        let mut off = super::build_korean_context(&reg, &config, super::ComposerType::TwoBul);
        assert_eq!(feed(&mut off, &[g, JamoEnum::Jung(Jung::O), JamoEnum::Jung(Jung::A)]), "과");
        assert_ne!(feed(&mut off, &[g, g, JamoEnum::Jung(Jung::O)]), "꼬");
    }

    #[test]
    fn test_engine_creation() {
        let engine = create_test_engine();
        assert_eq!(engine.input_category(), InputCategory::English);
        assert!(!engine.is_composing());
    }

    #[test]
    fn test_english_input() {
        let mut engine = create_test_engine();
        engine.set_input_category(InputCategory::English);

        let config = Config::default();
        let modifier = ModifierState::default();

        let result = engine.press_key(KeyCode::A, modifier, &config);
        assert!(result.consumed);
        assert!(result.commit_changed);
        assert_eq!(engine.commit_str(), "a");
    }

    #[test]
    fn test_input_category_toggle() {
        let mut engine = create_test_engine();
        assert_eq!(engine.input_category(), InputCategory::English);

        let config = Config::default();
        let modifier = ModifierState::default();

        engine.press_key(KeyCode::Korean, modifier, &config);
        assert_eq!(engine.input_category(), InputCategory::Korean);

        engine.press_key(KeyCode::Korean, modifier, &config);
        assert_eq!(engine.input_category(), InputCategory::English);
    }

    #[test]
    fn test_reset() {
        let mut engine = create_test_engine();
        engine.commit_buffer.push_str("test");

        engine.reset();
        assert!(engine.commit_str().is_empty());
        assert!(engine.preedit_str().is_empty());
    }
}
