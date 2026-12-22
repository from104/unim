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
fn consumed_in_both_korean_and_english_modes() {
    let config = sa_config();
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
    let config = sa_config();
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
    let config = sa_config();
    let mut engine = InputEngine::new(&config); // set_voice_hotkeys 미호출 (Windows 등)
    assert!(!engine.is_voice_hotkey(KeyCode::A, super_shift()));
    let r = engine.press_key(KeyCode::A, super_shift(), &config);
    assert!(!r.consumed);
    assert!(!engine.take_voice_toggle());
}

#[test]
fn custom_keys_and_empty_list() {
    let mut config = sa_config();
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
    let mut config = sa_config();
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
    let config = sa_config();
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
    let config = sa_config();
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

// ─────────────────────────────────────────────
// 음성 입력 중 Esc = 중지 (Win+H UX)
// ─────────────────────────────────────────────

fn bare() -> ModifierState {
    ModifierState::default()
}

#[test]
fn esc_while_voice_active_is_consumed_and_signals_stop_in_both_modes() {
    let config = sa_config();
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
fn esc_with_modifiers_passes_through_even_when_active() {
    let config = sa_config();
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
    let config = sa_config();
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

#[test]
fn host_that_never_sets_voice_active_is_unaffected() {
    let config = sa_config();
    let mut engine = InputEngine::new(&config); // Windows 등
    let r = engine.press_key(KeyCode::Escape, bare(), &config);
    assert!(!r.consumed);
    assert!(!engine.take_voice_stop());
}

// ── 음성 중 키 입력 → 멈춤 (`engine.voice.key_interrupt`) ──────────────────────────────────

fn ctrl() -> ModifierState {
    ModifierState { control: true, ..ModifierState::default() }
}

fn shift_only() -> ModifierState {
    ModifierState { shift: true, ..ModifierState::default() }
}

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
fn interrupt_keys_signal_and_are_not_consumed_by_the_signal() {
    let config = sa_config();
    let keys = [
        KeyCode::A, KeyCode::Z, KeyCode::Num0, KeyCode::Num5, KeyCode::Minus, KeyCode::Slash,
        KeyCode::Space, KeyCode::Backspace, KeyCode::Delete, KeyCode::Enter, KeyCode::Tab,
        KeyCode::Left, KeyCode::Right, KeyCode::Up, KeyCode::Down, KeyCode::Home, KeyCode::End,
        KeyCode::PageUp, KeyCode::PageDown,
    ];
    for k in keys {
        let (_, interrupted) = press_while_listening(k, bare(), &config);
        assert!(interrupted, "{k:?}: 멈춤 신호");
        let (_, interrupted) = press_while_listening(k, shift_only(), &config);
        assert!(interrupted, "Shift+{k:?}: 멈춤 신호");
    }
    // 신호를 세운 키는 평소 처리 — 한글 모드의 글자 키는 조합으로 들어가 소비된다(앱으로 가는 글 유지).
    let mut engine = voice_engine(&config);
    engine.set_input_category(InputCategory::Korean);
    engine.set_voice_active(true);
    let r = engine.press_key(KeyCode::R, bare(), &config);
    assert!(engine.take_voice_interrupt());
    assert!(r.consumed && r.preedit_changed, "조합이 끊기지 않는다");
    assert!(!engine.take_voice_stop(), "Esc 중지 신호와 섞이지 않는다");
    // 영문 모드의 글자 키는 그대로 앱으로(소비하지 않음).
    let mut engine = voice_engine(&config);
    engine.set_input_category(InputCategory::English);
    engine.set_voice_active(true);
    let r = engine.press_key(KeyCode::Enter, bare(), &config);
    assert!(engine.take_voice_interrupt());
    assert!(!r.consumed, "Enter 는 앱으로 통과");
}

#[test]
fn interrupt_ctrl_alt_super_combos_signal() {
    let config = sa_config();
    let alt = ModifierState { alt: true, ..ModifierState::default() };
    let sup = ModifierState { super_key: true, ..ModifierState::default() };
    for m in [ctrl(), alt, sup] {
        for k in [KeyCode::C, KeyCode::V, KeyCode::Tab, KeyCode::F4, KeyCode::Space] {
            let (_, interrupted) = press_while_listening(k, m, &config);
            assert!(interrupted, "{m:?}+{k:?}: 조합 단축키는 멈춤");
        }
    }
    // 토글 단축키(여기선 Super+Shift+A) 는 멈춤이 아니라 토글이다.
    let (consumed, interrupted) = press_while_listening(KeyCode::A, super_shift(), &config);
    assert!(consumed && !interrupted, "음성 토글 단축키는 멈춤 신호가 아니다");
    let mut engine = voice_engine(&config);
    engine.set_voice_active(true);
    engine.press_key(KeyCode::A, super_shift(), &config);
    assert!(engine.take_voice_toggle());
}

#[test]
fn interrupt_ignored_keys_do_not_signal() {
    let config = sa_config();
    let ignored = [
        KeyCode::LeftShift, KeyCode::RightShift, KeyCode::LeftControl, KeyCode::RightControl,
        KeyCode::LeftAlt, KeyCode::RightAlt, KeyCode::LeftSuper, KeyCode::RightSuper,
        KeyCode::Korean, KeyCode::Hanja, KeyCode::F1, KeyCode::F5, KeyCode::F12,
        KeyCode::CapsLock, KeyCode::Insert, KeyCode::Unknown,
    ];
    for k in ignored {
        let (_, interrupted) = press_while_listening(k, bare(), &config);
        assert!(!interrupted, "{k:?}: 무시");
    }
    // 수정자를 누른 채 수정자 키 / 수정자 조합의 한/영·한자 도 무시.
    let (_, i) = press_while_listening(KeyCode::LeftControl, ctrl(), &config);
    assert!(!i);
    let (_, i) = press_while_listening(KeyCode::Korean, ctrl(), &config);
    assert!(!i);
}

#[test]
fn interrupt_escape_keeps_existing_stop_behaviour() {
    let config = sa_config();
    let mut engine = voice_engine(&config);
    engine.set_voice_active(true);
    let r = engine.press_key(KeyCode::Escape, bare(), &config);
    assert!(r.consumed);
    assert!(engine.take_voice_stop());
    assert!(!engine.take_voice_interrupt(), "Esc 는 중단(버림)이 아니라 중지(유지)");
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

#[test]
fn interrupt_off_when_inactive_or_continue_or_unset() {
    let config = sa_config();
    // 듣는 중이 아니면(호스트가 알리지 않았거나 false) 신호 없음.
    let mut engine = voice_engine(&config);
    engine.press_key(KeyCode::A, bare(), &config);
    assert!(!engine.take_voice_interrupt());
    engine.set_voice_active(true);
    engine.set_voice_active(false);
    engine.press_key(KeyCode::A, bare(), &config);
    assert!(!engine.take_voice_interrupt());
    // continue 면 키를 쳐도 계속 듣는다.
    let mut cont = sa_config();
    cont.engine.voice.key_interrupt = crate::config::VoiceKeyInterrupt::Continue;
    for k in [KeyCode::A, KeyCode::Enter, KeyCode::Left] {
        let (_, i) = press_while_listening(k, bare(), &cont);
        assert!(!i, "{k:?}: continue 에서는 신호 없음");
    }
    let (_, i) = press_while_listening(KeyCode::C, ctrl(), &cont);
    assert!(!i);
}

#[test]
fn interrupt_also_signals_while_composing_or_popup_open() {
    let config = sa_config();
    let mut engine = voice_engine(&config);
    engine.set_input_category(InputCategory::Korean);
    engine.press_key(KeyCode::R, bare(), &config); // 조합 시작(듣는 중 아님)
    engine.set_voice_active(true);
    engine.press_key(KeyCode::K, bare(), &config); // 조합 중 글자 → 멈춤, 조합은 계속
    assert!(engine.take_voice_interrupt());
    // 조합 중 Esc 는 조합 쪽이 우선(음성 중지도 중단도 아님).
    engine.press_key(KeyCode::Escape, bare(), &config);
    assert!(!engine.take_voice_stop());
    assert!(!engine.take_voice_interrupt());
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

/// 모든 플랫폼 공통 기본값 `Ctrl+Shift+Insert` — 리눅스 evdev 키코드(110)로 들어와도 매칭하고,
/// 붙여넣기(Shift+Insert)·복사(Ctrl+Insert)·Ctrl+Shift+V 같은 이웃 조합은 소비하지 않는다.
#[test]
fn default_ctrl_shift_insert_matches_linux_evdev_exactly() {
    let config = Config::default();
    let mut engine = InputEngine::new(&config);
    engine.set_voice_hotkeys(&config);

    let code = KeyCode::from_evdev_keycode(110);
    assert_eq!(code, KeyCode::Insert);
    let ctrl_shift = ModifierState {
        control: true,
        shift: true,
        ..ModifierState::default()
    };
    assert!(engine.is_voice_hotkey(code, ctrl_shift));
    let r = engine.press_key(code, ctrl_shift, &config);
    assert!(r.consumed, "토글 키는 소비돼 앱에 붙여넣기로 새지 않아야 한다");
    assert!(engine.take_voice_toggle());

    for (m, name) in [
        (ModifierState { shift: true, ..ModifierState::default() }, "Shift+Insert"),
        (ModifierState { control: true, ..ModifierState::default() }, "Ctrl+Insert"),
        (ModifierState::default(), "Insert"),
        (ModifierState { control: true, shift: true, alt: true, ..ModifierState::default() }, "Ctrl+Alt+Shift+Insert"),
        (ModifierState { control: true, shift: true, super_key: true, ..ModifierState::default() }, "Ctrl+Super+Shift+Insert"),
    ] {
        assert!(!engine.is_voice_hotkey(code, m), "{name} 은 토글이 아니다");
        let r = engine.press_key(code, m, &config);
        assert!(!r.consumed, "{name} 은 앱으로 통과");
        assert!(!engine.take_voice_toggle(), "{name}");
    }
    // 이웃 글자 키(Ctrl+Shift+V)도 통과.
    assert!(!engine.is_voice_hotkey(KeyCode::V, ctrl_shift));
}
