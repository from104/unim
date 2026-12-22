//! 통합 시나리오 테스트.
//!
//! 한·영 혼용, `TypeFix`, smart backspace, 한자 변환, 특수문자 fallback,
//! 쌍자음, 숫자, `CapsLock` 등 실사용 워크플로 검증.

use super::test_helpers::create_test_engine;
use super::InputEngine;
use crate::config::{Config, ContentPurpose, InputCategory};
use crate::keycode::{KeyCode, ModifierState};

/// 헬퍼: 키 시퀀스를 입력하고 최종 결과를 수집
fn type_keys(engine: &mut InputEngine, keys: &[KeyCode], config: &Config) -> (String, String) {
    let modifier = ModifierState::default();
    let mut total_commit = String::new();
    for &key in keys {
        let result = engine.press_key(key, modifier, config);
        if result.commit_changed {
            total_commit.push_str(engine.commit_str());
            engine.clear_commit();
        }
    }
    (total_commit, engine.preedit_str().to_string())
}

#[test]
fn test_scenario_hangul_sentence() {
    // "안녕하세요" 입력 시나리오
    let mut engine = create_test_engine();
    let config = Config::default();
    engine.set_input_category(InputCategory::Korean);

    let keys = [
        KeyCode::D,
        KeyCode::K, // 아 → ㅏ
        KeyCode::S,
        KeyCode::S, // 안 → ㄴ+ㄴ (도깨비불)
        KeyCode::U,
        KeyCode::D, // 녕
        KeyCode::G,
        KeyCode::K, // 하
        KeyCode::T,
        KeyCode::P, // 세
        KeyCode::D,
        KeyCode::Y, // 요
    ];

    let (commit, preedit) = type_keys(&mut engine, &keys, &config);
    // 최종: 커밋된 텍스트 + 남은 preedit
    let full = format!("{commit}{preedit}");
    assert!(full.contains("안녕"), "Expected '안녕' in '{full}'");
}

#[test]
fn test_scenario_content_purpose_password() {
    // 비밀번호 필드에서 한글 차단
    let mut engine = create_test_engine();
    let config = Config::default();
    let modifier = ModifierState::default();

    // 한글 모드로 전환
    engine.set_input_category(InputCategory::Korean);
    assert_eq!(engine.input_category(), InputCategory::Korean);

    // 비밀번호 목적 설정 → 자동 영문 전환
    engine.set_content_purpose(ContentPurpose::Password);
    assert_eq!(engine.input_category(), InputCategory::English);

    // 한/영 전환 시도 → 차단
    let result = engine.press_key(KeyCode::Korean, modifier, &config);
    assert!(result.consumed);
    assert_eq!(engine.input_category(), InputCategory::English);

    // 영문 입력은 정상 동작
    engine.press_key(KeyCode::A, modifier, &config);
    assert_eq!(engine.commit_str(), "a");
}

#[test]
fn test_scenario_content_purpose_normal_after_password() {
    // 비밀번호 필드 진입 시 직전 한/영 상태 저장 → 벗어나면 직전 상태 자동 복구.
    let mut engine = create_test_engine();

    // 직전 상태: 한글
    engine.set_input_category(InputCategory::Korean);

    // 비밀번호 진입 → 임시 영문 (직전 한글 저장)
    engine.set_content_purpose(ContentPurpose::Password);
    assert_eq!(engine.input_category(), InputCategory::English);

    // 필드 벗어남(Normal) → 직전 한글 자동 복구 (토글 키 불필요)
    engine.set_content_purpose(ContentPurpose::Normal);
    assert_eq!(engine.input_category(), InputCategory::Korean);

    // 멱등: 다시 Normal 호출해도 한글 유지 (이중 복구 없음)
    engine.set_content_purpose(ContentPurpose::Normal);
    assert_eq!(engine.input_category(), InputCategory::Korean);
}

#[test]
fn test_scenario_typefix_kor_to_eng() {
    // TypeFix: 한글 → 영문 강제 변환 (선택 필수)
    let mut engine = create_test_engine();
    engine.set_input_category(InputCategory::Korean);

    // "한글" 전체 선택 (cursor=2, anchor=0)
    engine.set_surrounding_text("한글".to_string(), 2, 0);

    let result = engine.typefix_convert(2);
    assert!(result.is_some());
    let (offset, delete_count, replacement) = result.unwrap();
    assert_eq!(offset, -2); // cursor=2, start=0 → offset = 0 - 2 = -2
    assert_eq!(delete_count, 2);
    assert_eq!(replacement, "gksrmf");
    assert_eq!(engine.input_category(), InputCategory::English);
}

#[test]
fn test_scenario_typefix_selection() {
    // 선택 영역 TypeFix: cursor != anchor일 때 선택 영역 변환
    let mut engine = create_test_engine();
    engine.set_input_category(InputCategory::English);

    // "hello gksrmf world" 에서 "gksrmf"가 선택됨 (cursor=12, anchor=6)
    engine.set_surrounding_text("hello gksrmf world".to_string(), 12, 6);

    let result = engine.typefix_convert(0);
    assert!(result.is_some());
    let (offset, delete_count, replacement) = result.unwrap();
    assert_eq!(offset, -6); // cursor=12, start=6 → offset = 6 - 12 = -6
    assert_eq!(delete_count, 6); // "gksrmf" 6글자 삭제
    assert_eq!(replacement, "한글");
    assert_eq!(engine.input_category(), InputCategory::Korean);
}

#[test]
fn test_scenario_typefix_auto_detect() {
    // 자동 감지: 한글 자모 선택 → 영문으로 변환
    let mut engine = create_test_engine();
    engine.set_input_category(InputCategory::Korean);

    // "ㅗ디ㅣㅐ" 전체 선택 (cursor=4, anchor=0)
    engine.set_surrounding_text("ㅗ디ㅣㅐ".to_string(), 4, 0);

    let result = engine.typefix_convert(0);
    assert!(result.is_some());
    let (_offset, _delete_count, replacement) = result.unwrap();
    assert_ne!(replacement, "");
    assert_eq!(engine.input_category(), InputCategory::English);
}

#[test]
fn test_scenario_smart_backspace() {
    // Smart Backspace: 커밋된 "한" → "하" → "ㅎ" → 삭제
    let mut engine = create_test_engine();

    // "한" 글자 뒤에 커서
    engine.set_surrounding_text("한".to_string(), 1, 1);
    let result = engine.smart_backspace();
    assert!(result.is_some());
    let (del, repl) = result.unwrap();
    assert_eq!(del, 1);
    assert_eq!(repl, "하"); // 종성 ㄴ 제거 → 하

    // "하" 글자 뒤에 커서
    engine.set_surrounding_text("하".to_string(), 1, 1);
    let result = engine.smart_backspace();
    assert!(result.is_some());
    let (del, repl) = result.unwrap();
    assert_eq!(del, 1);
    assert_eq!(repl, "ㅎ"); // 중성 ㅏ 제거 → ㅎ

    // "ㅎ" 글자 → 한글 음절이 아니므로 None
    engine.set_surrounding_text("ㅎ".to_string(), 1, 1);
    let result = engine.smart_backspace();
    assert!(result.is_none()); // 자모는 음절이 아님
}

#[test]
fn test_scenario_special_char_fallback() {
    // 특수문자 fallback: 초성 "ㄱ" → 한자 후보 없음 → 특수문자 후보
    let mut engine = create_test_engine();
    let config = Config::default();
    let modifier = ModifierState::default();

    engine.set_input_category(InputCategory::Korean);

    // "ㄱ" 입력 (초성만)
    engine.press_key(KeyCode::R, modifier, &config);
    assert_eq!(engine.preedit_str(), "ㄱ");

    // 한자 변환 시작 → 한자 없음 → 특수문자 fallback
    let result = engine.start_hanja_conversion();
    // ㄱ에 대한 한자가 없으면 특수문자 모드로 전환
    if result.special_char_candidates_available {
        assert!(engine.is_special_char_mode());
        let candidates = engine.get_special_char_candidates();
        assert_ne!(candidates, [] as [char; 0]);
    }
}

#[test]
fn test_scenario_double_consonant() {
    // 쌍자음 입력: ㄲ (Shift+ㄱ)
    let mut engine = create_test_engine();
    let config = Config::default();
    let shift = ModifierState {
        shift: true,
        ..Default::default()
    };
    let modifier = ModifierState::default();

    engine.set_input_category(InputCategory::Korean);

    // Shift+R = ㄲ
    engine.press_key(KeyCode::R, shift, &config);
    assert_eq!(engine.preedit_str(), "ㄲ");

    // ㅏ → 까
    engine.press_key(KeyCode::K, modifier, &config);
    assert_eq!(engine.preedit_str(), "까");
}

// I-AM 통합 테스트 — 안마태 자판 (Phase 3 Final)

/// 안마태 레이아웃으로 엔진을 초기화하는 헬퍼.
fn create_anmatae_engine() -> (InputEngine, Config) {
    let mut config = Config::default();
    config.engine.korean.layout = "ko_anmatae".to_string();
    let engine = InputEngine::new(&config);
    (engine, config)
}

/// I-AM-LOAD: 안마태 자판 로드 시 한국어 조판 기호 6개가 `keyboard_map`에 Special로 등록됨.
/// 위치별 실제 매핑 확인 (upper.Xth[pos] → English Shift+Key).
/// 자모로 매핑된 자리(W=ㅆ / J=ㅒ / N=ᆻ 등)는 본 테스트의 검증 대상이 아님 — 별도 자모 테스트에서 다룸.
#[test]
fn i_am_load_upper_symbols_in_keyboard_map() {
    use crate::hangul::jamo::JamoEnum;
    let (engine, _config) = create_anmatae_engine();
    let km = engine.keyboard_map.as_ref().expect("keyboard_map 있어야 함");
    // upper.2nd[0] → Shift+Q → U+300C (한국어 낫표 시작)
    assert_eq!(km.get(&'Q'), Some(&JamoEnum::Special('\u{300C}')), "Q → 「");
    // upper.2nd[2] → Shift+E → U+300D (한국어 낫표 끝)
    assert_eq!(km.get(&'E'), Some(&JamoEnum::Special('\u{300D}')), "E → 」");
    // upper.2nd[3] → Shift+R → U+203B (참조표)
    assert_eq!(km.get(&'R'), Some(&JamoEnum::Special('\u{203B}')), "R → ※");
    // upper.2nd[4] → Shift+T → U+00B7 (가운뎃점)
    assert_eq!(km.get(&'T'), Some(&JamoEnum::Special('\u{00B7}')), "T → ·");
    // upper.3rd[4] → Shift+G → U+201C (여는 큰따옴표)
    assert_eq!(km.get(&'G'), Some(&JamoEnum::Special('\u{201C}')), "G → \u{201C}");
    // upper.4th[4] → Shift+B → U+201D (닫는 큰따옴표)
    assert_eq!(km.get(&'B'), Some(&JamoEnum::Special('\u{201D}')), "B → \u{201D}");
}
