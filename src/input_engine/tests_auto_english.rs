//! 자동 영문 전환(`auto_english`) 트리거 동작 + `parse_trigger_key` 단위 테스트.
//!
//! - Functional 트리거: Escape/Slash/ShiftSemicolon 등 `KeyCode` 기반
//! - Character 트리거: `char:/` 등 산출 문자 기반 (레이아웃 무관)
//! - 회귀 핵심: `ko_3bul390` + `char:/` + Shift+G → '/' commit + 영문 전환

use super::test_helpers::create_test_engine;
use super::types::AutoEnglishTrigger;
use super::InputEngine;
use crate::config::{Config, ContentPurpose, InputCategory};
use crate::keycode::{KeyCode, ModifierState};

fn make_engine_with_auto_english(trigger_keys: Vec<&str>) -> (InputEngine, Config) {
    let mut config = Config::default();
    config.engine.auto_english.enabled = true;
    config.engine.auto_english.trigger_keys =
        trigger_keys.into_iter().map(std::string::ToString::to_string).collect();
    let engine = InputEngine::new(&config);
    (engine, config)
}

/// 한국어 레이아웃을 명시한 자동 영문 엔진 헬퍼 (회귀 테스트용).
fn make_engine_with_layout_and_triggers(
    korean_layout: &str,
    trigger_keys: Vec<&str>,
) -> (InputEngine, Config) {
    let mut config = Config::default();
    config.engine.korean.layout = korean_layout.into();
    config.engine.auto_english.enabled = true;
    config.engine.auto_english.trigger_keys =
        trigger_keys.into_iter().map(std::string::ToString::to_string).collect();
    let engine = InputEngine::new(&config);
    (engine, config)
}

/// 기본값(비활성)에서는 Escape가 기존 §3.6 동작만 수행한다.
#[test]
fn test_auto_english_disabled_preserves_escape_passthrough() {
    let mut engine = create_test_engine();
    let config = Config::default();
    let modifier = ModifierState::default();

    engine.set_input_category(InputCategory::Korean);
    engine.press_key(KeyCode::R, modifier, &config); // ㄱ
    engine.press_key(KeyCode::K, modifier, &config); // 가

    let result = engine.press_key(KeyCode::Escape, modifier, &config);
    assert!(result.commit_changed, "조합은 커밋되어야 함");
    assert!(!result.consumed, "ESC 자체는 passthrough");
    assert_eq!(engine.commit_str(), "가");
    // auto_english 비활성이므로 모드는 한글 유지
    assert_eq!(engine.input_category(), InputCategory::Korean);
}

/// Shift+Semicolon → ':' commit + 영문 전환
#[test]
fn test_auto_english_shift_semicolon_commits_colon() {
    let (mut engine, config) = make_engine_with_auto_english(vec!["ShiftSemicolon"]);
    let modifier = ModifierState {
        shift: true,
        ..Default::default()
    };

    engine.set_input_category(InputCategory::Korean);
    let no_shift = ModifierState::default();
    engine.press_key(KeyCode::R, no_shift, &config); // ㄱ
    engine.press_key(KeyCode::K, no_shift, &config); // 가

    let result = engine.press_key(KeyCode::Semicolon, modifier, &config);
    assert!(result.consumed);
    assert!(result.commit_changed);
    assert_eq!(engine.commit_str(), "가:");
    assert_eq!(engine.input_category(), InputCategory::English);
}

/// 비밀번호 필드는 이미 영문 강제 전환이므로 자동 영문 전환 훅이 도달해도 영향 없음.
#[test]
fn test_auto_english_password_field_unchanged() {
    let (mut engine, config) = make_engine_with_auto_english(vec!["Escape"]);
    let modifier = ModifierState::default();

    engine.set_input_category(InputCategory::Korean);
    engine.set_content_purpose(ContentPurpose::Password);

    // 비밀번호 필드에서 한글 키 입력 → press_key 상단 가드가 영문으로 전환
    engine.press_key(KeyCode::A, modifier, &config);
    assert_eq!(engine.input_category(), InputCategory::English);
}

// === Character 카테고리 (key:/char: 이원화) 테스트 ===

/// **회귀 방지 핵심**: 세벌식390 + `char:/` + `KeyCode::G` + Shift → '/' commit + 영문 전환
#[test]
fn test_auto_english_character_3bul390_slash() {
    let (mut engine, config) =
        make_engine_with_layout_and_triggers("ko_3bul390", vec!["char:/"]);
    let shift = ModifierState {
        shift: true,
        ..Default::default()
    };

    engine.set_input_category(InputCategory::Korean);

    // 세벌식390 에서 Shift+G = '/' 산출. 한국어 모드에서 트리거 발동해야 함.
    let result = engine.press_key(KeyCode::G, shift, &config);
    assert!(result.consumed, "Shift+G='/'는 IME가 소비하여 commit");
    assert!(result.commit_changed);
    assert!(
        engine.commit_str().ends_with('/'),
        "committed='{}'",
        engine.commit_str()
    );
    assert_eq!(engine.input_category(), InputCategory::English);
}

/// 세벌식390 + `key:Escape` (Functional) → 레이아웃 무관 동작
#[test]
fn test_auto_english_functional_unaffected_by_layout() {
    let (mut engine, config) =
        make_engine_with_layout_and_triggers("ko_3bul390", vec!["key:Escape"]);
    let modifier = ModifierState::default();

    engine.set_input_category(InputCategory::Korean);
    engine.press_key(KeyCode::K, modifier, &config); // 세벌식390 'k' = 'ㄱ' (lower 3rd[7])

    let result = engine.press_key(KeyCode::Escape, modifier, &config);
    assert!(result.commit_changed, "조합이 커밋되어야 함");
    assert!(!result.consumed, "ESC 는 passthrough");
    assert_eq!(engine.input_category(), InputCategory::English);
}

// === Functional 트리거 + slash_context_alt 가드 회귀 (UNIM-TSF-AUTO-ENGLISH-SLASH-CONTEXT-ALT-CONFLICT) ===
//
// legacy 무접두사 `trigger_keys: [Slash]` 는 `Functional { Slash, Some(false) }` 로 파싱된다.
// Functional 분기에 `produced_char` 가드가 없으면 세벌식390 초성-only 컨텍스트에서 '/' 키가
// slash_context_alt(ㅗ 자모 경로) 보다 먼저 트리거를 선점해 '되' 가 'ㄷ/d' 로 깨졌다.

/// 세벌식390 + Functional `Slash` 트리거 + 빈 preedit + '/' → fallback '/' 산출 →
/// Functional 트리거 정상 발동(영문 전환 + '/' commit). 가드가 평문 컨텍스트를 막지 않음을 검증.
#[test]
fn test_auto_english_functional_slash_3bul390_empty_preedit_triggers() {
    let (mut engine, config) =
        make_engine_with_layout_and_triggers("ko_3bul390", vec!["Slash"]);
    let modifier = ModifierState::default();

    engine.set_input_category(InputCategory::Korean);

    // 빈 preedit → slash_context_alt 조건 불충족 → fallback '/' 산출 → 트리거 발동.
    let result = engine.press_key(KeyCode::Slash, modifier, &config);
    assert!(result.consumed, "fallback '/' 산출 → 트리거 소비");
    assert!(result.commit_changed);
    assert!(
        engine.commit_str().ends_with('/'),
        "committed='{}'",
        engine.commit_str()
    );
    assert_eq!(engine.input_category(), InputCategory::English);
}

// === Ctrl/Alt/Super 조합 트리거 (key:Ctrl+B 류) 파서 ===

/// `parse_trigger_key` — 비정상 조합은 현행 정책대로 침묵 무시(None).
#[test]
fn test_parse_trigger_key_modifier_invalid() {
    assert_eq!(InputEngine::parse_trigger_key("key:Foo+B"), None); // 미지 modifier
    assert_eq!(InputEngine::parse_trigger_key("key:Ctrl+Nonsense"), None); // 미지 base
    assert_eq!(InputEngine::parse_trigger_key("key:Ctrl+"), None); // 빈 base
    assert_eq!(InputEngine::parse_trigger_key("key:Ctrl"), None); // 'Ctrl' 자체는 from_name 미지
}

// === Ctrl/Alt/Super 조합 트리거 발동/정확일치/하위호환 (엔진 press flow) ===

/// 조합 중 + `key:Ctrl+B` → 직전 조합만 flush + 영문 전환 + passthrough ('b' 미유입).
#[test]
fn test_auto_english_ctrl_b_composing_flush_passthrough() {
    let (mut engine, config) = make_engine_with_auto_english(vec!["key:Ctrl+B"]);
    engine.set_input_category(InputCategory::Korean);

    let none = ModifierState::default();
    engine.press_key(KeyCode::R, none, &config); // ㄱ
    engine.press_key(KeyCode::K, none, &config); // 가

    let ctrl = ModifierState {
        control: true,
        ..Default::default()
    };
    let result = engine.press_key(KeyCode::B, ctrl, &config);
    assert!(!result.consumed, "Ctrl+B passthrough (tmux prefix)");
    assert!(result.commit_changed, "조합 '가' 가 flush 되어야 함");
    assert_eq!(engine.commit_str(), "가", "flush 는 '가' 만 — 'b' 유입 금지");
    assert_eq!(engine.input_category(), InputCategory::English);
}

/// 정확 일치: `key:Ctrl+B` 등록 시 plain B 는 자모 조합, Ctrl+Alt+B/Ctrl+Shift+B 는 미발동.
#[test]
fn test_auto_english_ctrl_b_exact_match_only() {
    // plain B → 자모(ㅠ) 조합, 전환 없음.
    let (mut engine, config) = make_engine_with_auto_english(vec!["key:Ctrl+B"]);
    engine.set_input_category(InputCategory::Korean);
    let r = engine.press_key(KeyCode::B, ModifierState::default(), &config);
    assert!(r.consumed, "plain B 는 자모로 소비");
    assert_eq!(engine.preedit_str(), "ㅠ");
    assert_eq!(engine.input_category(), InputCategory::Korean);

    // Ctrl+Alt+B → alt 불일치 → 미발동 (기존 가드 통과).
    let (mut engine, config) = make_engine_with_auto_english(vec!["key:Ctrl+B"]);
    engine.set_input_category(InputCategory::Korean);
    let r = engine.press_key(
        KeyCode::B,
        ModifierState {
            control: true,
            alt: true,
            ..Default::default()
        },
        &config,
    );
    assert!(!r.consumed);
    assert_eq!(engine.input_category(), InputCategory::Korean);

    // Ctrl+Shift+B → shift 불일치 → 미발동.
    let (mut engine, config) = make_engine_with_auto_english(vec!["key:Ctrl+B"]);
    engine.set_input_category(InputCategory::Korean);
    let r = engine.press_key(
        KeyCode::B,
        ModifierState {
            control: true,
            shift: true,
            ..Default::default()
        },
        &config,
    );
    assert!(!r.consumed);
    assert_eq!(engine.input_category(), InputCategory::Korean);
}

/// Super+Space, Alt+F1 조합 트리거도 발동 + passthrough (XIM/코어 경로 기준).
#[test]
fn test_auto_english_super_space_and_alt_f1() {
    // Super+Space → 발동.
    let (mut engine, config) = make_engine_with_auto_english(vec!["key:Super+Space"]);
    engine.set_input_category(InputCategory::Korean);
    let r = engine.press_key(
        KeyCode::Space,
        ModifierState {
            super_key: true,
            ..Default::default()
        },
        &config,
    );
    assert!(!r.consumed, "Super+Space passthrough");
    assert_eq!(engine.input_category(), InputCategory::English);

    // Alt+F1 → 발동.
    let (mut engine, config) = make_engine_with_auto_english(vec!["key:Alt+F1"]);
    engine.set_input_category(InputCategory::Korean);
    let r = engine.press_key(
        KeyCode::F1,
        ModifierState {
            alt: true,
            ..Default::default()
        },
        &config,
    );
    assert!(!r.consumed, "Alt+F1 passthrough");
    assert_eq!(engine.input_category(), InputCategory::English);
}

// `try_auto_english_combo` — TSF `OnTestKeyDown` 투기적 호출용 멱등 헬퍼 (D-1)
//
// (조합 트리거 매칭/비매칭) × (조합 중/유휴) 4조합. 실 press flow(`press_key`)와
// 달리 이 헬퍼는 preedit/commit_buffer 를 절대 건드리지 않는다 — "멱등"은 반환값이
// 아니라 **관측 가능한 엔진 상태**(input_category, preedit, commit_buffer) 기준으로
// 검증한다: `match_auto_english_trigger` 자체가 input_category==Korean 에서만
// 매칭하므로, 카테고리가 이미 English 로 바뀐 뒤의 2번째 호출은 반환값이 false 로
// 바뀌는 게 정상이다(더 옮길 카테고리가 없다는 뜻) — 그래도 상태는 1번 호출 후와
// 완전히 동일해야 진짜 멱등이다.

fn ctrl_b() -> (KeyCode, ModifierState) {
    (
        KeyCode::B,
        ModifierState {
            control: true,
            ..Default::default()
        },
    )
}

/// 매칭 + 유휴: 카테고리가 English 로 전환되고, 연속 2회 호출해도 상태가 동일하다
/// (2회차는 반환값만 false — 이미 English 라 `match_auto_english_trigger` 가
/// Korean 전용 가드에 걸려 재매칭하지 않기 때문. 상태 자체는 불변).
#[test]
fn test_try_auto_english_combo_matched_idle() {
    let (mut engine, _config) = make_engine_with_auto_english(vec!["key:Ctrl+B"]);
    engine.set_input_category(InputCategory::Korean);
    let (kc, m) = ctrl_b();

    let first = engine.try_auto_english_combo(kc, m);
    assert!(first, "등록된 조합은 1회차에 매칭돼야 함");
    assert_eq!(engine.input_category(), InputCategory::English);
    assert!(engine.preedit_str().is_empty(), "유휴라 preedit 없음");
    assert!(engine.commit_str().is_empty(), "커밋 부작용 없어야 함");

    let second = engine.try_auto_english_combo(kc, m);
    assert!(!second, "이미 English 라 2회차는 더 옮길 카테고리가 없음");
    assert_eq!(
        engine.input_category(),
        InputCategory::English,
        "멱등: 상태는 1회차 이후와 동일해야 함"
    );
    assert_eq!(engine.preedit_str(), "");
    assert!(engine.commit_str().is_empty(), "2회차도 커밋 부작용 없어야 함");
}

// `is_valid_auto_english_key` — 트리거 표기 검증 술어 (CLI·설정앱·D-Bus 공용 SoT)

/// 검증 술어가 인정해야 하는 표기 (출하 기본값 + 대표 문법).
const VALID_AUTO_ENGLISH_SPECS: &[&str] = &[
    "key:Escape",
    "char:/",
    "Escape",
    "key:Ctrl+B",
    "key:ShiftSemicolon",
    "key:shift+ctrl+B",
    "key:Super+Space",
];

/// 검증 술어가 거부해야 하는 표기.
const INVALID_AUTO_ENGLISH_SPECS: &[&str] = &[
    "key:Ctrl+",
    "char:",
    "key: Escape",
    "Ctrl+B",
    "key:Ctrl-Left",
    "key:escape",
    "",
];

#[test]
fn is_valid_auto_english_key_accepts_defaults() {
    for spec in VALID_AUTO_ENGLISH_SPECS {
        assert!(
            InputEngine::is_valid_auto_english_key(spec),
            "'{spec}' 는 유효한 자동 영문 트리거 표기여야 함"
        );
    }
}

#[test]
fn is_valid_auto_english_key_rejects() {
    for spec in INVALID_AUTO_ENGLISH_SPECS {
        assert!(
            !InputEngine::is_valid_auto_english_key(spec),
            "'{spec}' 는 거부되어야 함"
        );
    }
}

#[test]
fn parse_auto_english_triggers_drops_invalid_preserving_order() {
    // 로그 부수효과가 붙어도 결과 Vec 은 종전 `filter_map` 과 동일해야 한다(I5).
    let names: Vec<String> = ["key:Escape", "key:Ctrl+", "char:/", "Ctrl+B"]
        .iter()
        .map(std::string::ToString::to_string)
        .collect();
    let legacy: Vec<AutoEnglishTrigger> = names
        .iter()
        .filter_map(|n| InputEngine::parse_trigger_key(n))
        .collect();
    assert_eq!(InputEngine::parse_auto_english_triggers(&names), legacy);
    assert_eq!(legacy.len(), 2);
    assert_eq!(legacy[1], AutoEnglishTrigger::Character('/'));
}
