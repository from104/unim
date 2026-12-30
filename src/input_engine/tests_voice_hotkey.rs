//! 음성 입력 토글 단축키(`voice_hotkeys`) 매칭 회귀 테스트.
//!
//! ATF 핫키와 같은 `[수정자+]* <KeyName>` 표기·**수정자 정확 일치** 규약을 쓴다. 매칭 시
//! 키를 소비하고 `pending_voice_toggle` 만 세운다(호스트가 `take_voice_toggle()` 로 드레인).
//! 호스트가 `set_voice_hotkeys` 로 켜지 않은 엔진(Windows 등)은 아무 것도 소비하지 않는다.

use super::InputEngine;
use crate::config::Config;
use crate::keycode::{KeyCode, ModifierState};

fn super_shift() -> ModifierState {
    ModifierState {
        super_key: true,
        shift: true,
        ..ModifierState::default()
    }
}

/// 음성 핫키를 켠 엔진 (데몬과 같은 경로).
/// 이 시험들은 글자 키 조합 `Super+Shift+A` 를 명시적으로 넣어 쓴다(기본값은 `Ctrl+Shift+Insert`).
fn sa_config() -> Config {
    let mut config = Config::default();
    config.engine.voice.toggle_keys = vec!["Super+Shift+A".to_string()];
    config
}

fn voice_engine(config: &Config) -> InputEngine {
    let mut engine = InputEngine::new(config);
    engine.set_voice_hotkeys(config);
    engine
}

#[test]
fn default_super_shift_a_consumes_and_signals_once() {
    let config = sa_config();
    let mut engine = voice_engine(&config);
    assert!(engine.is_voice_hotkey(KeyCode::A, super_shift()));

    let r = engine.press_key(KeyCode::A, super_shift(), &config);
    assert!(r.consumed, "음성 토글 키는 소비돼야 한다");
    assert!(engine.take_voice_toggle());
    // 드레인은 1회성.
    assert!(!engine.take_voice_toggle());
}

#[test]
fn super_shift_a_with_hanja_popup_open_toggles_voice_and_keeps_popup() {
    use crate::popup::PopupState;
    let config = sa_config();
    let mut engine = voice_engine(&config);
    engine.popup_state = Some(PopupState::new_hanja(
        "한",
        &[("漢".to_string(), "한".to_string()), ("韓".to_string(), "한".to_string())],
    ));
    engine.candidate_mode.hanja = true;
    engine.hanja_target = "한".to_string();

    let r = engine.press_key(KeyCode::A, super_shift(), &config);
    assert!(r.consumed);
    assert!(engine.take_voice_toggle(), "팝업이 열려 있어도 음성 토글");
    assert!(!r.commit_changed, "후보가 선택(확정)되면 안 된다");
    assert!(engine.candidate_mode.hanja && engine.popup_state.is_some(), "팝업은 그대로");

    // 맨 Enter 는 종전대로 팝업이 처리한다(선택) — 음성 신호 없음.
    let _ = engine.press_key(KeyCode::Enter, ModifierState::default(), &config);
    assert!(!engine.take_voice_toggle());
}

// 음성 입력 중 Esc = 중지 (Win+H UX)

fn bare() -> ModifierState {
    ModifierState::default()
}

#[test]
fn esc_while_voice_idle_passes_through_as_before() {
    let config = sa_config();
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
fn esc_with_hanja_popup_closes_popup_and_voice_keeps_running() {
    use crate::popup::PopupState;
    let config = sa_config();
    let mut engine = voice_engine(&config);
    engine.set_voice_active(true);
    engine.popup_state = Some(PopupState::new_hanja(
        "한",
        &[("漢".to_string(), "한".to_string()), ("韓".to_string(), "한".to_string())],
    ));
    engine.candidate_mode.hanja = true;
    engine.hanja_target = "한".to_string();

    let _ = engine.press_key(KeyCode::Escape, bare(), &config);
    assert!(!engine.take_voice_stop(), "팝업 Esc 는 음성을 멈추지 않는다");
    assert!(!engine.candidate_mode.hanja && engine.popup_state.is_none(), "팝업은 종전대로 닫힌다");
    // 팝업이 닫힌 뒤의 Esc 는 음성을 멈춘다.
    assert!(engine.press_key(KeyCode::Escape, bare(), &config).consumed);
    assert!(engine.take_voice_stop());
}

#[test]
fn esc_in_password_field_is_not_consumed() {
    use crate::config::ContentPurpose;
    let config = sa_config();
    let mut engine = voice_engine(&config);
    engine.set_voice_active(true);
    engine.set_content_purpose(ContentPurpose::Password);
    let r = engine.press_key(KeyCode::Escape, bare(), &config);
    assert!(!r.consumed, "비밀번호 칸에서는 Esc 를 먹지 않는다(토글과 같은 차단)");
    assert!(!engine.take_voice_stop());
}

// ── 음성 중 키 입력 → 멈춤 (`engine.voice.key_interrupt`) ──────────────────────────────────

/// 듣는 중으로 만든 엔진에 키를 눌러 (키 소비 여부, 중단 신호)를 돌려준다.
fn press_while_listening(keycode: KeyCode, modifier: ModifierState, config: &Config) -> (bool, bool) {
    let mut engine = voice_engine(config);
    engine.set_voice_active(true);
    let r = engine.press_key(keycode, modifier, config);
    let interrupted = engine.take_voice_interrupt();
    assert!(!engine.take_voice_interrupt(), "드레인은 1회성");
    (r.consumed, interrupted)
}

#[test]
fn interrupt_respects_configured_toggle_and_hanja_keys() {
    let mut config = sa_config();
    config.engine.toggle_keys = vec!["RightAlt".to_string(), "F9".to_string()];
    config.engine.hanja_keys = vec!["F10".to_string(), "RightControl".to_string()];
    for k in [KeyCode::F9, KeyCode::F10, KeyCode::RightAlt, KeyCode::RightControl] {
        let (_, i) = press_while_listening(k, bare(), &config);
        assert!(!i, "{k:?}: 설정된 한/영·한자 키는 무시");
    }
    // 토글키로 지정한 글자 키(예: Space)도 한/영 전환이므로 멈춤이 아니다.
    config.engine.toggle_keys = vec!["Space".to_string()];
    let (_, i) = press_while_listening(KeyCode::Space, bare(), &config);
    assert!(!i);
    let (_, i) = press_while_listening(KeyCode::A, bare(), &config);
    assert!(i, "그 밖의 글자 키는 여전히 멈춤");
}

// ── 프런트 힌트(우회 키·포인터) 로 본 멈춤 ────────────────────────────────────────────────

use super::{
    SURROUNDING_HINT_FIELD_FOCUS, SURROUNDING_HINT_KEY, SURROUNDING_HINT_POINTER_APP,
    SURROUNDING_HINT_POINTER_PLAIN, SURROUNDING_HINT_POINTER_SELECT, SURROUNDING_HINT_PRIMARY_CHANGED,
};

fn hint_interrupts(config: &Config, active: bool, kind: u32, keyval: u32, state: u32) -> bool {
    let mut engine = voice_engine(config);
    engine.set_voice_active(active);
    engine.surrounding_hint(kind, keyval, state);
    engine.take_voice_interrupt()
}

#[test]
fn hint_pointer_events_interrupt_only_while_listening() {
    let config = sa_config();
    // 앱 창 안 클릭(POINTER_APP)만 멈춤. PLAIN/SELECT 는 셸 화면 요소(막대·패널·팝업) 클릭도 와서 제외.
    let kind = SURROUNDING_HINT_POINTER_APP;
    assert!(hint_interrupts(&config, true, kind, 0, 0), "앱 창 안 클릭 = 멈춤");
    assert!(!hint_interrupts(&config, false, kind, 0, 0), "듣는 중 아니면 무시");
    for kind in [SURROUNDING_HINT_POINTER_PLAIN, SURROUNDING_HINT_POINTER_SELECT] {
        assert!(!hint_interrupts(&config, true, kind, 0, 0), "kind={kind}: 셸 요소 클릭 포함 → 세지 않음");
    }
    // 클릭이 아닌 힌트(포커스·PRIMARY 변화)는 멈춤이 아니다.
    for kind in [SURROUNDING_HINT_FIELD_FOCUS, SURROUNDING_HINT_PRIMARY_CHANGED] {
        assert!(!hint_interrupts(&config, true, kind, 0, 0), "kind={kind}");
    }
}

#[test]
fn hint_bypassed_keys_follow_the_same_table() {
    let config = sa_config();
    let ctrl_mask = 1 << 2;
    let super_mask = 1 << 6;
    // Ctrl/Super 조합(GNOME 이 우회시키는 키) = 멈춤 — F 키·알 수 없는 keysym 도 조합이면.
    assert!(hint_interrupts(&config, true, SURROUNDING_HINT_KEY, 0x63, ctrl_mask)); // Ctrl+C
    assert!(hint_interrupts(&config, true, SURROUNDING_HINT_KEY, 0xffc2, ctrl_mask)); // Ctrl+F5
    assert!(hint_interrupts(&config, true, SURROUNDING_HINT_KEY, 0xff09, 1 << 3)); // Alt+Tab
    assert!(hint_interrupts(&config, true, SURROUNDING_HINT_KEY, 0xff51, super_mask)); // Super+Left
    // 맨 방향키·글자·Space
    assert!(hint_interrupts(&config, true, SURROUNDING_HINT_KEY, 0xff51, 0));
    assert!(hint_interrupts(&config, true, SURROUNDING_HINT_KEY, 0x61, 0));
    assert!(hint_interrupts(&config, true, SURROUNDING_HINT_KEY, 0x20, 0));
    // 무시: 수정자 단독·Esc·한/영·한자·F 키·Insert·미디어 키
    for keyval in [0xffe1, 0xffe3, 0xffe9, 0xff1b, 0xff31, 0xff34, 0xffbe, 0xffc9, 0xff63, 0x1008_ff13, 0] {
        assert!(!hint_interrupts(&config, true, SURROUNDING_HINT_KEY, keyval, 0), "keyval=0x{keyval:x}");
    }
    // 듣는 중이 아니거나 continue 면 무시.
    assert!(!hint_interrupts(&config, false, SURROUNDING_HINT_KEY, 0x63, ctrl_mask));
    let mut cont = sa_config();
    cont.engine.voice.key_interrupt = crate::config::VoiceKeyInterrupt::Continue;
    assert!(!hint_interrupts(&cont, true, SURROUNDING_HINT_KEY, 0x63, ctrl_mask));
    assert!(!hint_interrupts(&cont, true, SURROUNDING_HINT_POINTER_APP, 0, 0));
}

// 화면 키보드를 켜고 끄는 단축키

#[test]
fn screen_keyboard_key_has_no_default_and_signals_once() {
    let mut config = Config::default();
    assert_eq!(config.engine.screen_keyboard_keys, [""; 0]);
    config.engine.screen_keyboard_keys = vec!["Super+Shift+A".to_string()];
    let mut engine = InputEngine::new(&config);
    engine.set_screen_keyboard_hotkeys(&config);
    assert!(engine.press_key(KeyCode::A, super_shift(), &config).consumed);
    assert!(engine.take_screen_keyboard_toggle() && !engine.take_screen_keyboard_toggle());
    assert!(!engine.take_voice_toggle());
}
