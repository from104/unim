//! 대상③ 커서 주변 단어(`HANJA_WORD_SPEC` v1.6 §2.4b·§2.8) 엔진 테스트 — 실제 사전.
//!
//! 기본 헬퍼는 능력 `REPLACE | SELECTION_RELIABLE`(0x3)과 신선한 surrounding 으로 시작한다.
//! 기대 순서는 리터럴이다(사전·정렬 규칙 결함이 동어반복으로 가려지지 않게).

use super::surrounding_word::{classify_sel_keysym, hint_key_log_name, SelFlagCause, SelKeyEffect};
use super::test_helpers::create_test_engine;
use super::{
    HanjaSource, InputEngine, InputResult, PopupAction,
    SURROUNDING_CAP_REPLACE, SURROUNDING_CAP_SELECTION_RELIABLE,
    SURROUNDING_HINT_POINTER_PLAIN,
    SURROUNDING_HINT_PRIMARY_CHANGED, SURROUNDING_HINT_SELECTION_UNKNOWN,
};
use crate::config::{Config, ContentPurpose};
use crate::keycode::{KeyCode, ModifierState};

const CAPS_RS: u32 = SURROUNDING_CAP_REPLACE | SURROUNDING_CAP_SELECTION_RELIABLE;
fn m() -> ModifierState {
    ModifierState::default()
}

fn shift() -> ModifierState {
    ModifierState { shift: true, ..Default::default() }
}

fn ctrl() -> ModifierState {
    ModifierState { control: true, ..Default::default() }
}

fn eng_caps(caps: u32, text: &str, cursor: u32) -> InputEngine {
    let mut e = create_test_engine();
    e.set_surrounding_word_caps(caps);
    e.set_surrounding_text(text.to_string(), cursor, cursor);
    e
}

fn eng(text: &str, cursor: u32) -> InputEngine {
    eng_caps(CAPS_RS, text, cursor)
}

fn key(e: &mut InputEngine, k: KeyCode, mods: ModifierState) -> InputResult {
    e.press_key(k, mods, &Config::default())
}

fn f9(e: &mut InputEngine) -> InputResult {
    key(e, KeyCode::F9, m())
}

fn is_sw(e: &InputEngine) -> bool {
    e.is_hanja_mode() && e.hanja_source() == HanjaSource::SurroundingWord
}

// 후보

#[test]
fn sw_cursor0() {
    let mut e = eng("국어교육", 0);
    assert_eq!(e.surrounding_word_resolve().unwrap_err().0, "cursor0");
    f9(&mut e);
    assert!(!e.is_hanja_mode());
    assert!(e.is_emoji_popup_active());
}

#[test]
fn sw_trailing_space() {
    let e = eng("국어교육 ", 5);
    assert_eq!(e.surrounding_word_resolve().unwrap_err().0, "norun");
}

#[test]
fn sw_nomatch() {
    let mut e = eng("뷁", 1);
    assert_eq!(e.surrounding_word_resolve().unwrap_err().0, "nomatch");
    f9(&mut e);
    assert!(!e.is_hanja_mode());
    assert!(e.is_emoji_popup_active());
}

// 재타·소진

#[test]
fn sw_exhaust_push_opens_emoji_no_commit() {
    let mut e = eng("국어교육", 4);
    for _ in 0..3 {
        f9(&mut e);
        assert!(is_sw(&e));
    }
    let r = f9(&mut e);
    assert_eq!(r, InputResult::consumed());
    assert!(!e.is_hanja_mode());
    assert!(e.is_emoji_popup_active());
    assert_eq!(e.commit_str(), "", "재커밋 없음");
    assert!(e.take_hanja_replacement().is_none());
    assert!(matches!(
        e.take_popup_action(),
        Some(PopupAction::ShowEmoji { .. })
    ));
}

// 확정·취소

#[test]
fn popup_reprocessed_flag_marks_close_and_reprocess_only() {
    let mut e = eng("국어교육", 4);
    f9(&mut e);
    assert!(e.is_hanja_mode());
    assert!(!e.popup_reprocessed());
    // Ctrl+한자키 = 팝업 미지원 키 → 닫고 재처리.
    key(&mut e, KeyCode::F9, ctrl());
    assert!(e.popup_reprocessed());
    // 다음 키에서 내려간다.
    key(&mut e, KeyCode::Escape, m());
    assert!(!e.popup_reprocessed());
}

// 우선순위

#[test]
fn sw_stale_selection_emoji() {
    let mut e = eng("대한민국", 0);
    e.set_surrounding_text("대한민국".to_string(), 4, 0);
    e.surrounding_hint(SURROUNDING_HINT_POINTER_PLAIN, 0, 0);
    assert!(e.surrounding_stale());
    f9(&mut e);
    assert!(!e.is_hanja_mode(), "낡은 선택 스냅샷은 대상② 로 쓰지 않는다");
    assert!(e.is_emoji_popup_active());
}

// 신선도

#[test]
fn sw_focus_in_resets() {
    let mut e = eng("국어교육", 4);
    e.surrounding_hint(SURROUNDING_HINT_SELECTION_UNKNOWN, 0, 0);
    e.start_hanja_conversion();
    e.cancel_hanja();
    e.surrounding_word_focus_in();
    assert!(e.surrounding_stale());
    assert!(e.selection_possible());
    assert_eq!(e.selection.flag_cause, SelFlagCause::FocusIn);
    assert!(!e.selection.unknown_once);
    assert!(!e.surrounding_state.word_exhausted);
    assert_eq!(e.surrounding_word_caps(), CAPS_RS, "능력은 유지");
}

// 거부 플래그

#[test]
fn sw_flag_clear_popup_confirm() {
    let mut e = eng_caps(CAPS_RS, "국어교육", 4);
    e.surrounding_hint(SURROUNDING_HINT_PRIMARY_CHANGED, 0, 0);
    f9(&mut e);
    key(&mut e, KeyCode::Num1, m());
    assert!(!e.selection_possible());
}

#[test]
fn sw_reliable_ignores_flag() {
    let mut e = eng_caps(CAPS_RS, "국어교육", 4);
    key(&mut e, KeyCode::Right, shift());
    assert!(e.selection_possible());
    e.set_surrounding_text("국어교육".to_string(), 4, 4);
    f9(&mut e);
    assert!(is_sw(&e));
}

// 비밀번호·로그

#[test]
fn sw_password_no_target3() {
    let mut e = eng("국어교육", 4);
    e.set_content_purpose(ContentPurpose::Password);
    assert_eq!(e.surrounding_word_resolve().unwrap_err().0, "sensitive");
    f9(&mut e);
    assert!(!e.is_hanja_mode());
    // 비밀번호 진입으로 열려 있던 대상③ 팝업은 재커밋 없이 닫힌다.
    let mut e = eng("국어교육", 4);
    f9(&mut e);
    assert!(is_sw(&e));
    e.set_content_purpose(ContentPurpose::Password);
    assert!(!e.is_hanja_mode());
    assert_eq!(e.surrounding_word_span(), None);
    assert_eq!(e.commit_str(), "");
}

#[test]
fn sw_hint_keysym_classification() {
    let cases: &[(u32, u32, bool, SelKeyEffect)] = &[
        (0xffe1, 0, true, SelKeyEffect::Keep),
        (0xffee, 0, true, SelKeyEffect::Keep),
        (0xff53, 0, false, SelKeyEffect::Clear), // Right
        (0xff53, 1, false, SelKeyEffect::Set(SelFlagCause::ShiftNav)),
        (0xff53, 1 | 4, false, SelKeyEffect::Set(SelFlagCause::ShiftNav)),
        (0xff53, 4, false, SelKeyEffect::Clear), // Ctrl+Right
        (0xff53, 8, false, SelKeyEffect::Keep),  // Alt+Right
        (0xff98, 1, false, SelKeyEffect::Set(SelFlagCause::ShiftNav)), // KP_Right
        (0xff50, 1, false, SelKeyEffect::Set(SelFlagCause::ShiftNav)), // Home
        (0xff56, 0, false, SelKeyEffect::Clear), // Page_Down
        (0xff0d, 0, false, SelKeyEffect::Clear), // Return
        (0xff09, 0, false, SelKeyEffect::Clear), // Tab
        (0xfe20, 1, false, SelKeyEffect::Clear), // ISO_Left_Tab
        (0xff08, 0, false, SelKeyEffect::Clear), // BackSpace
        (0xffff, 0, false, SelKeyEffect::Clear), // Delete
        (0x61, 4, false, SelKeyEffect::Set(SelFlagCause::CtrlA)),
        (0x41, 4, false, SelKeyEffect::Set(SelFlagCause::CtrlA)),
        (0x78, 4, false, SelKeyEffect::Clear), // Ctrl+x
        (0x56, 4, false, SelKeyEffect::Clear), // Ctrl+V
        (0x7a, 4, false, SelKeyEffect::Clear),
        (0x79, 4, false, SelKeyEffect::Clear),
        (0x63, 4, false, SelKeyEffect::Keep), // Ctrl+c
        (0x61, 0, false, SelKeyEffect::Clear), // 글자 입력은 선택을 대체
        (0xff1b, 0, false, SelKeyEffect::Keep), // Escape
    ];
    for &(keyval, state, is_mod, effect) in cases {
        assert_eq!(
            classify_sel_keysym(keyval, state),
            (is_mod, effect),
            "keyval=0x{keyval:x} state=0x{state:x}"
        );
    }
}

#[test]
fn sw_hint_log_name_masks_chars() {
    assert_eq!(hint_key_log_name(0xff51), "left");
    assert_eq!(hint_key_log_name(0xff50), "home");
    assert_eq!(hint_key_log_name(0xff0d), "enter");
    assert_eq!(hint_key_log_name(0xff08), "backspace");
    assert_eq!(hint_key_log_name(0x61), "char");
    assert_eq!(hint_key_log_name(0xac00), "char");
    assert_eq!(hint_key_log_name(0x0100_c8fd), "char");
}
