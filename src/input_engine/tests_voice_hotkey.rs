//! 음성 입력 토글 단축키(`voice_hotkeys`) 매칭 회귀 테스트.
//!
//! ATF 핫키와 같은 `[수정자+]* <KeyName>` 표기·**수정자 정확 일치** 규약을 쓴다. 매칭 시
//! 키를 소비하고 `pending_voice_toggle` 만 세운다(호스트가 `take_voice_toggle()` 로 드레인).
//! 호스트가 `set_voice_hotkeys` 로 켜지 않은 엔진(Windows 등)은 아무 것도 소비하지 않는다.

use super::InputEngine;
use crate::config::{Config, InputCategory};
use crate::keycode::{KeyCode, ModifierState};

fn super_shift() -> ModifierState {
    ModifierState {
        super_key: true,
        shift: true,
        ..ModifierState::default()
    }
}

/// 음성 핫키를 켠 엔진 (데몬과 같은 경로).
fn voice_engine(config: &Config) -> InputEngine {
    let mut engine = InputEngine::new(config);
    engine.set_voice_hotkeys(config);
    engine
}

#[test]
fn default_super_shift_a_consumes_and_signals_once() {
    let config = Config::default();
    let mut engine = voice_engine(&config);
    assert!(engine.is_voice_hotkey(KeyCode::A, super_shift()));

    let r = engine.press_key(KeyCode::A, super_shift(), &config);
    assert!(r.consumed, "음성 토글 키는 소비돼야 한다");
    assert!(engine.take_voice_toggle());
    // 드레인은 1회성.
    assert!(!engine.take_voice_toggle());
}

#[test]
fn consumed_in_both_korean_and_english_modes() {
    let config = Config::default();
    for category in [InputCategory::Korean, InputCategory::English] {
        let mut engine = voice_engine(&config);
        engine.set_input_category(category);
        let r = engine.press_key(KeyCode::A, super_shift(), &config);
        assert!(r.consumed, "{category:?} 모드에서도 소비");
        assert!(engine.take_voice_toggle(), "{category:?} 모드에서도 신호");
    }
}

#[test]
fn other_modifier_combos_and_bare_a_pass_through() {
    let config = Config::default();
    let bare = ModifierState::default();
    let shift = ModifierState {
        shift: true,
        ..bare
    };
    let sup = ModifierState {
        super_key: true,
        ..bare
    };
    let ctrl_shift = ModifierState {
        control: true,
        shift: true,
        ..bare
    };
    let super_shift_alt = ModifierState {
        alt: true,
        ..super_shift()
    };
    for m in [bare, shift, sup, ctrl_shift, super_shift_alt] {
        let mut engine = voice_engine(&config); // 조합 상태가 다음 조합으로 새지 않게 매번 새 엔진
        assert!(!engine.is_voice_hotkey(KeyCode::A, m));
        let r = engine.press_key(KeyCode::A, m, &config);
        assert!(!engine.take_voice_toggle(), "정확 일치가 아니면 신호 없음: {m:?}");
        // 한글 모드의 Shift+A(ㅁ 쌍 자모 아님 — 그냥 자모)·맨 A 는 평소처럼 글자가 된다.
        if m == bare || m == shift {
            assert!(r.consumed, "자모 키는 종전대로 엔진이 처리: {m:?}");
        }
    }
    // Super+Shift+다른 키도 통과(앱·데스크톱 단축키 보호).
    let mut engine = voice_engine(&config);
    let r = engine.press_key(KeyCode::B, super_shift(), &config);
    assert!(!r.consumed);
    assert!(!engine.take_voice_toggle());
    assert!(!engine.is_voice_hotkey(KeyCode::Enter, super_shift()));
}

#[test]
fn host_that_did_not_enable_voice_never_consumes() {
    let config = Config::default();
    let mut engine = InputEngine::new(&config); // set_voice_hotkeys 미호출 (Windows 등)
    assert!(!engine.is_voice_hotkey(KeyCode::A, super_shift()));
    let r = engine.press_key(KeyCode::A, super_shift(), &config);
    assert!(!r.consumed);
    assert!(!engine.take_voice_toggle());
}

#[test]
fn custom_keys_and_empty_list() {
    let mut config = Config::default();
    config.engine.voice.toggle_keys = vec!["Super+F10".to_string(), "Ctrl-Alt-V".to_string()];
    let mut engine = voice_engine(&config);
    let sup = ModifierState {
        super_key: true,
        ..ModifierState::default()
    };
    assert!(engine.press_key(KeyCode::F10, sup, &config).consumed);
    assert!(engine.take_voice_toggle());
    // 기본 키는 더 이상 아니다.
    assert!(!engine.is_voice_hotkey(KeyCode::A, super_shift()));

    // 빈 목록 + 리로드 반영: 단축키가 꺼진다.
    config.engine.voice.toggle_keys.clear();
    engine.set_voice_hotkeys(&config);
    assert!(!engine.press_key(KeyCode::F10, sup, &config).consumed);
    assert!(!engine.take_voice_toggle());
}

#[test]
fn invalid_names_are_dropped_not_fatal() {
    let mut config = Config::default();
    config.engine.voice.toggle_keys = vec![
        "Ctrl+Alt+Return".to_string(), // 정식 이름은 Enter — 미지 이름
        "Hyper+F1".to_string(),        // 미지 수정자
        "Super+Shift+A".to_string(),
    ];
    let engine = voice_engine(&config);
    assert!(engine.is_voice_hotkey(KeyCode::A, super_shift()));
    assert!(InputEngine::parse_atf_hotkey("Ctrl+Alt+Return").is_none());
    assert!(InputEngine::parse_atf_hotkey("Hyper+F1").is_none());
}

#[test]
fn held_key_signals_once_and_repeats_are_still_consumed() {
    let config = Config::default();
    let mut engine = voice_engine(&config);
    // 첫 눌림 — 신호.
    engine.set_voice_key_repeat(false);
    assert!(engine.press_key(KeyCode::A, super_shift(), &config).consumed);
    assert!(engine.take_voice_toggle());
    // 홀드로 인한 반복 눌림 — 시간과 무관하게 소비만 하고 신호 없음.
    engine.set_voice_key_repeat(true);
    for _ in 0..5 {
        let r = engine.press_key(KeyCode::A, super_shift(), &config);
        assert!(r.consumed, "반복도 앱으로 새면 안 된다");
        assert!(!engine.take_voice_toggle(), "반복은 신호 없음");
    }
}

#[test]
fn press_release_press_signals_twice() {
    let config = Config::default();
    let mut engine = voice_engine(&config);
    // 누르고(새 눌림) 떼고(릴리스는 엔진에 안 옴) 다시 누름(새 눌림) — 시간 간격 없이도 2회.
    for _ in 0..2 {
        engine.set_voice_key_repeat(false);
        assert!(engine.press_key(KeyCode::A, super_shift(), &config).consumed);
        assert!(engine.take_voice_toggle());
    }
}

#[test]
fn super_shift_a_with_hanja_popup_open_toggles_voice_and_keeps_popup() {
    use crate::popup::PopupState;
    let config = Config::default();
    let mut engine = voice_engine(&config);
    engine.popup_state = Some(PopupState::new_hanja(
        "한",
        vec![("漢".to_string(), "한".to_string()), ("韓".to_string(), "한".to_string())],
    ));
    engine.hanja_mode = true;
    engine.hanja_target = "한".to_string();

    let r = engine.press_key(KeyCode::A, super_shift(), &config);
    assert!(r.consumed);
    assert!(engine.take_voice_toggle(), "팝업이 열려 있어도 음성 토글");
    assert!(!r.commit_changed, "후보가 선택(확정)되면 안 된다");
    assert!(engine.hanja_mode && engine.popup_state.is_some(), "팝업은 그대로");

    // 맨 Enter 는 종전대로 팝업이 처리한다(선택) — 음성 신호 없음.
    let _ = engine.press_key(KeyCode::Enter, ModifierState::default(), &config);
    assert!(!engine.take_voice_toggle());
}

// ─────────────────────────────────────────────
// 음성 입력 중 Esc = 중지 (Win+H UX)
// ─────────────────────────────────────────────

fn bare() -> ModifierState {
    ModifierState::default()
}

#[test]
fn esc_while_voice_active_is_consumed_and_signals_stop_in_both_modes() {
    let config = Config::default();
    for category in [InputCategory::Korean, InputCategory::English] {
        let mut engine = voice_engine(&config);
        engine.set_input_category(category);
        engine.set_voice_active(true);
        let r = engine.press_key(KeyCode::Escape, bare(), &config);
        assert!(r.consumed, "{category:?}: 듣는 중 Esc 는 앱에 가면 안 된다");
        assert!(engine.take_voice_stop(), "{category:?}: 중지 신호");
        assert!(!engine.take_voice_stop(), "드레인은 1회성");
        assert!(!engine.take_voice_toggle(), "토글 신호와 섞이지 않는다");
    }
}

#[test]
fn esc_while_voice_idle_passes_through_as_before() {
    let config = Config::default();
    let mut engine = voice_engine(&config);
    // set_voice_active 를 부르지 않았거나 false → 종전과 동일(앱으로).
    let r = engine.press_key(KeyCode::Escape, bare(), &config);
    assert!(!r.consumed);
    assert!(!engine.take_voice_stop());
    engine.set_voice_active(true);
    engine.set_voice_active(false);
    let r = engine.press_key(KeyCode::Escape, bare(), &config);
    assert!(!r.consumed);
    assert!(!engine.take_voice_stop());
}

#[test]
fn esc_with_modifiers_passes_through_even_when_active() {
    let config = Config::default();
    let mods = [
        ModifierState { shift: true, ..bare() },
        ModifierState { control: true, ..bare() },
        ModifierState { alt: true, ..bare() },
        ModifierState { super_key: true, ..bare() },
    ];
    for m in mods {
        let mut engine = voice_engine(&config);
        engine.set_voice_active(true);
        let r = engine.press_key(KeyCode::Escape, m, &config);
        assert!(!r.consumed, "수정자 Esc 는 앱 몫: {m:?}");
        assert!(!engine.take_voice_stop());
    }
}

#[test]
fn esc_with_preedit_keeps_commit_behavior_and_voice_keeps_running() {
    let config = Config::default();
    let mut engine = voice_engine(&config);
    engine.set_input_category(InputCategory::Korean);
    engine.set_voice_active(true);
    let r = engine.press_key(KeyCode::A, bare(), &config); // 한글 모드: 자모 조합 시작
    assert!(r.consumed);
    assert!(engine.is_composing());
    let r = engine.press_key(KeyCode::Escape, bare(), &config);
    assert!(!engine.take_voice_stop(), "조합 중 Esc 는 음성을 멈추지 않는다");
    assert!(r.commit_changed || !r.consumed, "종전대로 조합 커밋 후 키 통과");
    // 조합이 끝났으니 다음 Esc 가 음성을 멈춘다.
    let r = engine.press_key(KeyCode::Escape, bare(), &config);
    assert!(r.consumed);
    assert!(engine.take_voice_stop());
}

#[test]
fn esc_with_hanja_popup_closes_popup_and_voice_keeps_running() {
    use crate::popup::PopupState;
    let config = Config::default();
    let mut engine = voice_engine(&config);
    engine.set_voice_active(true);
    engine.popup_state = Some(PopupState::new_hanja(
        "한",
        vec![("漢".to_string(), "한".to_string()), ("韓".to_string(), "한".to_string())],
    ));
    engine.hanja_mode = true;
    engine.hanja_target = "한".to_string();

    let _ = engine.press_key(KeyCode::Escape, bare(), &config);
    assert!(!engine.take_voice_stop(), "팝업 Esc 는 음성을 멈추지 않는다");
    assert!(!engine.hanja_mode && engine.popup_state.is_none(), "팝업은 종전대로 닫힌다");
    // 팝업이 닫힌 뒤의 Esc 는 음성을 멈춘다.
    assert!(engine.press_key(KeyCode::Escape, bare(), &config).consumed);
    assert!(engine.take_voice_stop());
}

#[test]
fn esc_in_password_field_is_not_consumed() {
    use crate::config::ContentPurpose;
    let config = Config::default();
    let mut engine = voice_engine(&config);
    engine.set_voice_active(true);
    engine.set_content_purpose(ContentPurpose::Password);
    let r = engine.press_key(KeyCode::Escape, bare(), &config);
    assert!(!r.consumed, "비밀번호 칸에서는 Esc 를 먹지 않는다(토글과 같은 차단)");
    assert!(!engine.take_voice_stop());
}

#[test]
fn host_that_never_sets_voice_active_is_unaffected() {
    let config = Config::default();
    let mut engine = InputEngine::new(&config); // Windows 등
    let r = engine.press_key(KeyCode::Escape, bare(), &config);
    assert!(!r.consumed);
    assert!(!engine.take_voice_stop());
}
