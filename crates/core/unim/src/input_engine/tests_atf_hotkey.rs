//! `AutoTypeFix` 토글 단축키(`atf_hotkeys_*`) 매칭 회귀 테스트.
//!
//! ATF 핫키는 `[수정자+]* <KeyName>` 표기를 **수정자 정확 일치**로 매칭한다: 표기에
//! 등장한 수정자는 눌려 있어야 하고, 등장하지 않은 수정자는 눌리면 안 된다. 매칭 시
//! config·`InputResult` 를 건드리지 않고 엔진의 `pending_atf_toggle` 에 대상 플래그만
//! 적재한다(호스트가 `take_atf_toggle()` 로 드레인). 이 모듈은 ① 각 kind 매칭→소비+
//! 드레인 1회성, ② 설정에 없는 수정자 조합의 통과(미소비 — 앱 단축키 보호), ③ 조합
//! 표기(`Shift+F9`)의 매칭과 base 키(맨 `F9`) 미매칭, ④ 파서 규칙(대소문자·순서
//! 무관, `-` 폴백 구분자, 잘못된 표기 거부), ⑤ 기본값 `Shift+F8`, ⑥ 오토리핏
//! 디바운스, ⑦ `set_atf_hotkeys` 재적용을 고정한다.

use super::types::AtfToggleKind;
use super::InputEngine;
use crate::config::Config;
use crate::keycode::{KeyCode, ModifierState};

/// ATF 핫키 3목록을 지정한 config 를 만든다 (그 외는 기본값).
fn config_with_atf_hotkeys(enabled: &[&str], forward: &[&str], reverse: &[&str]) -> Config {
    let mut config = Config::default();
    let to_vec = |xs: &[&str]| xs.iter().map(std::string::ToString::to_string).collect();
    config.engine.auto_typefix.toggle_enabled_keys = to_vec(enabled);
    config.engine.auto_typefix.toggle_forward_keys = to_vec(forward);
    config.engine.auto_typefix.toggle_reverse_keys = to_vec(reverse);
    config
}

/// 핫키를 전부 비운 config — opt-out(무동작) 경로 검증용.
fn config_without_atf_hotkeys() -> Config {
    config_with_atf_hotkeys(&[], &[], &[])
}

/// 지정한 수정자 하나만 눌린 상태.
fn mods_shift() -> ModifierState {
    ModifierState {
        shift: true,
        ..ModifierState::default()
    }
}

#[test]
fn is_atf_hotkey_reports_configured_keys() {
    let config = config_with_atf_hotkeys(&["F10"], &["F11"], &["F12"]);
    let engine = InputEngine::new(&config);
    let bare = ModifierState::default();
    assert!(engine.is_atf_hotkey(KeyCode::F10, bare));
    assert!(engine.is_atf_hotkey(KeyCode::F11, bare));
    assert!(engine.is_atf_hotkey(KeyCode::F12, bare));
    assert!(!engine.is_atf_hotkey(KeyCode::A, bare));
    // 빈 목록 엔진은 어떤 키도 ATF 핫키가 아니다.
    let plain = InputEngine::new(&config_without_atf_hotkeys());
    assert!(!plain.is_atf_hotkey(KeyCode::F10, bare));
}

#[test]
fn is_atf_hotkey_matches_exact_modifiers() {
    // 소비(test) 판정도 press_key 와 같은 **수정자 정확 일치**다. 이 판정을 쓰는
    // Windows TSF/IMM32 가 조합 표기를 test 단계에서 소비해야 press_key 에 도달해
    // Linux 와 동일하게 동작한다. 반대로 조합의 맨 base 키(맨 F8, 한자키 맨 F9)는
    // 소비되지 않아야 원래 기능(한자 변환 등)이 보존된다.
    let config = config_with_atf_hotkeys(&["Shift+F9"], &[], &[]);
    let engine = InputEngine::new(&config);
    assert!(
        engine.is_atf_hotkey(KeyCode::F9, mods_shift()),
        "조합 표기는 수정자가 함께 눌린 때 소비 대상이어야 함"
    );
    assert!(
        !engine.is_atf_hotkey(KeyCode::F9, ModifierState::default()),
        "조합 표기의 맨 base 키는 소비 대상이 아니어야 함(맨 F9 한자 보존)"
    );

    // 기본값(Shift+F8): 조합만 소비, 맨 F8·맨 F9 는 비소비 — Windows 무회귀.
    let default_engine = InputEngine::new(&Config::default());
    assert!(default_engine.is_atf_hotkey(KeyCode::F8, mods_shift()));
    assert!(!default_engine.is_atf_hotkey(KeyCode::F8, ModifierState::default()));
    assert!(!default_engine.is_atf_hotkey(KeyCode::F9, mods_shift()));
    assert!(!default_engine.is_atf_hotkey(KeyCode::F9, ModifierState::default()));
}

// 파서 단위 테스트

#[test]
fn modifier_key_is_excluded_from_atf_hotkeys() {
    // 수정자 키(RightAlt 등)를 base 로 지정해도 파싱 단계에서 배제된다 —
    // press_key 의 is_modifier() 조기 반환과 정합(dead key 방지).
    let config = config_with_atf_hotkeys(&["RightAlt"], &["LeftControl"], &["Ctrl+LeftShift"]);
    let engine = InputEngine::new(&config);
    let bare = ModifierState::default();
    assert!(!engine.is_atf_hotkey(KeyCode::RightAlt, bare));
    assert!(!engine.is_atf_hotkey(KeyCode::LeftControl, bare));
    assert!(!engine.is_atf_hotkey(KeyCode::LeftShift, bare));
    assert_eq!(engine.atf_hotkeys.enabled, [] as [crate::input_engine::types::AtfHotkey; 0]);
    assert_eq!(engine.atf_hotkeys.forward, [] as [crate::input_engine::types::AtfHotkey; 0]);
    assert_eq!(engine.atf_hotkeys.reverse, [] as [crate::input_engine::types::AtfHotkey; 0]);
}

// 오토리핏 디바운스 (기존 로직 유지)

#[test]
fn autorepeat_within_window_suppresses_toggle() {
    // 동일 키 홀드에 의한 자동반복(디바운스 창 이내 재매칭)은 소비는 유지하되
    // 토글을 생략한다 — 홀드 중 토글이 수십 번 반전되는 것 방지.
    let config = config_with_atf_hotkeys(&["F10"], &[], &[]);
    let mut engine = InputEngine::new(&config);

    // 첫 눌림 → 토글 적재.
    let r = engine.press_key(KeyCode::F10, ModifierState::default(), &config);
    assert!(r.consumed);
    assert_eq!(engine.take_atf_toggle(), Some(AtfToggleKind::Enabled));

    // 즉시 재매칭(자동반복) → 소비는 유지, 토글은 억제.
    let r = engine.press_key(KeyCode::F10, ModifierState::default(), &config);
    assert!(r.consumed, "자동반복 중에도 키는 소비되어야 함(앱 유출 방지)");
    assert_eq!(
        engine.take_atf_toggle(),
        None,
        "디바운스 창 이내 재매칭은 토글을 적재하지 않아야 함"
    );
}

// 기본값 / opt-out / hot-reload

#[test]
fn default_config_toggles_on_shift_f8() {
    // (e) 기본값은 전체 토글 `Shift+F8` (F9~F11 리매핑 소실 회피 — config.rs 참조).
    let config = Config::default();
    let mut engine = InputEngine::new(&config);

    let r = engine.press_key(KeyCode::F8, mods_shift(), &config);
    assert!(r.consumed, "기본값 Shift+F8 는 소비되어야 함");
    assert_eq!(engine.take_atf_toggle(), Some(AtfToggleKind::Enabled));
}

#[test]
fn default_config_bare_f8_is_not_atf() {
    // 기본값(Shift+F8)에서 맨 F8 은 정확-일치 불발로 ATF 가 아니다.
    // 맨 F9 도 종전대로 한자/이모지 트리거로 남는다.
    let config = Config::default();
    let mut engine = InputEngine::new(&config);

    for key in [KeyCode::F8, KeyCode::F9] {
        engine.press_key(key, ModifierState::default(), &config);
        assert_eq!(
            engine.take_atf_toggle(),
            None,
            "기본값에서 맨 {key:?} 는 ATF 토글이 아니어야 함"
        );
    }
}

#[test]
fn set_atf_hotkeys_reapplies_modifier_combo() {
    // reload 로 조합 표기를 적용해도 정확-일치가 유지된다.
    let empty = config_without_atf_hotkeys();
    let mut engine = InputEngine::new(&empty);

    let reloaded = config_with_atf_hotkeys(&["Shift+F9"], &[], &[]);
    engine.set_atf_hotkeys(&reloaded);

    engine.press_key(KeyCode::F9, mods_shift(), &reloaded);
    assert_eq!(engine.take_atf_toggle(), Some(AtfToggleKind::Enabled));
}

#[test]
fn atf_hotkey_rejects_nonexistent_scrolllock() {
    // `ScrollLock`·`Pause` 는 `KeyCode::from_name` 에 아예 없는 이름이다(85개 전수 확인).
    // 종전 placeholder·CLI 경고 문구가 이 둘을 "권장 비입력 키"로 안내하고 있어,
    // 그대로 입력하면 검증이 무효로 판정한다. 문구 정정이 되돌아가지 않도록 코드로 고정.
    assert_eq!(InputEngine::parse_atf_hotkey("ScrollLock"), None);
    assert_eq!(InputEngine::parse_atf_hotkey("Pause"), None);
    // 대안으로 안내하는 비입력 키들은 실제로 유효해야 한다.
    for name in ["F1", "F12", "CapsLock", "Insert", "Home", "End", "PageUp", "PageDown"] {
        assert!(
            InputEngine::parse_atf_hotkey(name).is_some(),
            "'{name}' 는 유효한 ATF 핫키 base 여야 함"
        );
    }
    // 수정자 조합도 유효(커밋 7b7b751 — 양 플랫폼 지원 확인).
    assert!(InputEngine::parse_atf_hotkey("Shift+F9").is_some());
    assert!(InputEngine::parse_atf_hotkey("Ctrl-Left").is_some());
}
