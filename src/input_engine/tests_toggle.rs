//! 한/영 전환키(`toggle_keys`) 처리 회귀 테스트.
//!
//! 핵심 회귀: `RightAlt` 처럼 그 자체가 수정자인 토글키는, `press_key` 의
//! `is_modifier()` 가드와 Ctrl/Alt/Super 단축키 가드가 토글 분기보다 앞에 있던
//! 종전 코드에서 항상 먼저 걸러져 **토글이 죽어 있었다**(`VK_HANGUL` 만 동작).
//! 이 모듈은 `RightAlt` 토글이 실제로 동작하고, 소비(consumed) 여부가 토글 동작과
//! 일치하며, 단축키 조합(Ctrl+RightAlt)은 토글하지 않음을 고정한다.

use super::InputEngine;
use crate::config::{Config, InputCategory};
use crate::keycode::{KeyCode, ModifierState};

/// `RightAlt` 는 실제 입력 시 자기 자신이 Alt 비트를 세운다.
fn alt_down() -> ModifierState {
    ModifierState {
        alt: true,
        ..ModifierState::default()
    }
}

#[test]
fn right_alt_toggles_even_without_alt_bit() {
    // 프런트엔드/플랫폼에 따라 RightAlt 누름 이벤트에서 Alt 비트가 아직 안 설정될
    // 수 있다. 그 경우에도 토글되어야 한다.
    let config = Config::default();
    let mut engine = InputEngine::new(&config);
    engine.set_input_category(InputCategory::Korean);

    let r = engine.press_key(KeyCode::RightAlt, ModifierState::default(), &config);
    assert!(r.consumed);
    assert_eq!(engine.input_category(), InputCategory::English);
}

#[test]
fn ctrl_right_alt_is_shortcut_not_toggle() {
    // Ctrl+RightAlt 는 단축키로 통과해야 한다(토글 X, 소비 X).
    let config = Config::default();
    let mut engine = InputEngine::new(&config);
    engine.set_input_category(InputCategory::Korean);

    let mods = ModifierState {
        control: true,
        alt: true,
        ..ModifierState::default()
    };
    let r = engine.press_key(KeyCode::RightAlt, mods, &config);
    assert!(!r.consumed, "Ctrl+RightAlt 는 단축키 — 통과");
    assert_eq!(
        engine.input_category(),
        InputCategory::Korean,
        "모드 변화 없어야 함"
    );
}

#[test]
fn right_alt_commits_composition_before_toggle() {
    // 조합 중 RightAlt → 커밋 발생 + 영문 전환.
    let config = Config::default();
    let mut engine = InputEngine::new(&config);
    engine.set_input_category(InputCategory::Korean);

    engine.press_key(KeyCode::R, ModifierState::default(), &config); // ㄱ
    engine.press_key(KeyCode::K, ModifierState::default(), &config); // 가
    assert!(engine.is_composing(), "조합 중이어야 함");

    let r = engine.press_key(KeyCode::RightAlt, alt_down(), &config);
    assert!(r.commit_changed, "조합이 커밋되어야 함");
    assert_eq!(engine.commit_str(), "가");
    assert_eq!(engine.input_category(), InputCategory::English);
}

// `parse_switch_key` — 전환키/한자키 표기 검증 술어 (CLI·설정앱·D-Bus 공용 SoT)

#[test]
fn parse_switch_key_matches_engine_filter() {
    // 검증 술어(`parse_switch_key`)와 엔진이 실제로 적용하는 필터의 동치를 고정한다.
    // 어긋나면 GUI/CLI 가 "유효"라고 한 키가 엔진에서 죽거나 그 반대가 된다.
    let specs = ["Korean", "RigthAlt", "F9", "Shift+F9", "Hanja", ""];
    let mut config = Config::default();
    config.engine.toggle_keys = specs.iter().map(std::string::ToString::to_string).collect();
    config.engine.hanja_keys = specs.iter().map(std::string::ToString::to_string).collect();

    let expected = specs
        .iter()
        .filter(|s| InputEngine::parse_switch_key(s).is_some())
        .count();
    let engine = InputEngine::new(&config);
    assert_eq!(engine.toggle_keys.len(), expected);
    assert_eq!(engine.hanja_keys.len(), expected);

    // 재적용 경로(`set_switch_keys`)도 동일 필터여야 한다.
    let mut engine2 = InputEngine::new(&Config::default());
    engine2.set_switch_keys(&config);
    assert_eq!(engine2.toggle_keys.len(), expected);
    assert_eq!(engine2.hanja_keys.len(), expected);
}
