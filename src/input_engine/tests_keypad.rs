//! 숫자패드 글쇠와 키패드 자판의 엔진 연결 시험.

use super::InputEngine;
use crate::config::{Config, ContentPurpose, InputCategory, KeypadArrangement};
use crate::keycode::{KeyCode, ModifierState};

const NUM: ModifierState =
    ModifierState { shift: false, control: false, alt: false, super_key: false, caps_lock: false, num_lock: true };

fn config(name: &str) -> Config {
    let mut c = Config::default();
    c.engine.default_category = InputCategory::Korean;
    c.engine.korean.keypad_layout = name.into();
    c
}

struct T(InputEngine, Config);

impl T {
    fn new(name: &str) -> Self {
        Self::with(config(name))
    }

    fn with(c: Config) -> Self {
        let mut e = InputEngine::new(&c);
        e.set_input_category(InputCategory::Korean);
        Self(e, c)
    }

    /// 숫자패드 글쇠를 누른다: `0`~`9`, `*`, `.`, `+`, `-`, `/`, `E`(Enter).
    fn pad(&mut self, keys: &str) -> &mut Self {
        for c in keys.chars() {
            self.key(kp(c), NUM);
        }
        self
    }

    fn key(&mut self, k: KeyCode, m: ModifierState) -> super::InputResult {
        self.0.press_key(k, m, &self.1)
    }

    /// `확정|조합`
    fn shown(&self) -> String {
        format!("{}|{}", self.0.commit_buffer, self.0.preedit_cache)
    }
}

fn kp(c: char) -> KeyCode {
    match c {
        '*' => KeyCode::KpMultiply,
        '.' => KeyCode::KpDecimal,
        '+' => KeyCode::KpAdd,
        '-' => KeyCode::KpSubtract,
        '/' => KeyCode::KpDivide,
        'E' => KeyCode::KpEnter,
        d => KeyCode::from_name(&format!("Kp{d}")),
    }
}

#[test]
fn position_and_digit_arrangement() {
    // 천지인: ㄱ=둘째 줄 첫 칸, ㅣ·ㆍ=첫 줄. 자리 맞춤이면 숫자패드 4, 7·8.
    let mut t = T::new("ko_pad_cheonjiin");
    assert_eq!(t.pad("478").shown(), "|가");
    let mut c = config("ko_pad_cheonjiin");
    c.engine.korean.keypad_arrangement = KeypadArrangement::Digit;
    let mut t = T::with(c);
    assert_eq!(t.pad("412").shown(), "|가");
}

#[test]
fn off_or_without_numlock_passes_through() {
    let mut t = T::new("");
    assert!(!t.key(KeyCode::Kp4, NUM).consumed);
    let mut t = T::new("ko_pad_cheonjiin");
    assert!(!t.key(KeyCode::Kp4, ModifierState::default()).consumed);
    let ctrl = ModifierState { control: true, ..NUM };
    assert!(!t.key(KeyCode::KpAdd, ctrl).consumed);
    assert_eq!(t.shown(), "|");
}

#[test]
fn main_layout_and_keypad_do_not_mix() {
    let mut t = T::new("ko_pad_cheonjiin");
    t.key(KeyCode::R, NUM);
    assert_eq!(t.shown(), "|ㄱ");
    assert_eq!(t.pad("478").shown(), "ㄱ|가");
    t.key(KeyCode::S, NUM);
    assert_eq!(t.shown(), "ㄱ가|ㄴ");
}

#[test]
fn side_keys() {
    let mut t = T::new("ko_pad_cheonjiin");
    // + : 조합 중이면 확정, 아니면 공백.
    assert_eq!(t.pad("478+").shown(), "가|");
    assert_eq!(t.pad("+").shown(), "가 |");
    // - : 조합 중이면 마지막 누름을 되돌리고, 아니면 앱에 Backspace 를 부탁한다.
    assert_eq!(t.pad("478-").shown(), "가 |기");
    t.pad("--");
    assert_eq!(t.shown(), "가 |");
    assert!(!t.0.take_key_backspace());
    let r = t.key(KeyCode::KpSubtract, NUM);
    assert!(r.consumed);
    assert!(t.0.take_key_backspace());
    assert!(!t.0.take_key_backspace());
    // Enter : 확정하고 앱으로 넘긴다.
    t.pad("478");
    let r = t.key(KeyCode::KpEnter, NUM);
    assert!(!r.consumed);
    assert_eq!(t.shown(), "가 가|");
}

#[test]
fn slash_toggles_both_ways() {
    let mut t = T::new("ko_pad_cheonjiin");
    assert_eq!(t.pad("478/").shown(), "가|");
    assert_eq!(t.0.input_category, InputCategory::English);
    // 영문 모드에서 숫자는 숫자다.
    assert!(!t.key(KeyCode::Kp4, NUM).consumed);
    assert!(t.key(KeyCode::KpDivide, NUM).consumed);
    assert_eq!(t.0.input_category, InputCategory::Korean);
}

#[test]
fn password_field_gets_digits() {
    let mut t = T::new("ko_pad_cheonjiin");
    t.0.set_content_purpose(ContentPurpose::Password);
    for k in "0123456789*./+-E".chars() {
        assert!(!t.key(kp(k), NUM).consumed, "{k}");
        assert!(!t.0.take_key_backspace());
    }
    assert_eq!(t.shown(), "|");
}

#[test]
fn hanja_key_and_popup_digits() {
    let mut t = T::new("ko_pad_cheonjiin");
    t.pad("478*");
    assert!(t.0.is_hanja_mode());
    let want = t.0.get_hanja_candidates()[1].0.clone();
    t.pad("2");
    assert!(!t.0.is_hanja_mode());
    assert_eq!(t.shown(), format!("{want}|"));
}

#[test]
fn word_mode_keeps_the_word() {
    let mut t = T::new("ko_pad_cheonjiin");
    t.0.set_word_mode(true);
    // 가 나 다: ㄴ=5, ㄷ=6
    assert_eq!(t.pad("478578678").shown(), "|가나다");
    assert_eq!(t.pad("+").shown(), "가나다|");
}

#[test]
fn settings_survive_layout_change() {
    let mut t = T::new("ko_pad_naratgul");
    t.0.set_korean_layout("ko_3bul_390".into());
    assert_eq!(t.0.keypad_layout().map(|p| p.name.clone()).as_deref(), Some("ko_pad_naratgul"));
    t.1.engine.korean.keypad_layout = String::new();
    t.0.rebuild_korean_context(&t.1);
    assert!(t.0.keypad_layout().is_none());
}

#[test]
fn unknown_layout_name_is_off() {
    let mut t = T::new("no_such_pad");
    assert!(!t.key(KeyCode::Kp4, NUM).consumed);
}

#[test]
fn symbol_popup_keeps_the_held_syllable() {
    // `만ㅅ` 은 두 음절을 함께 조합 중이다. 기호를 골라도, 취소해도 앞 음절이 남는다.
    let mut t = T::new("ko_pad_cheonjiin");
    assert_eq!(t.pad("007852").shown(), "|만ㅅ");
    t.pad("*");
    assert_eq!(t.0.get_special_char_target(), "ㅅ");
    t.pad("/");
    assert_eq!(t.shown(), "만ㅅ|");
    let mut t = T::new("ko_pad_cheonjiin");
    t.pad("007852*1");
    let shown = t.shown();
    assert!(shown.starts_with('만') && !shown.contains('ㅅ') && shown.chars().count() == 3, "{shown}");
}

#[test]
fn symbol_popup_keeps_the_word_on_the_main_layout() {
    let mut t = T::new("");
    t.0.set_word_mode(true);
    let off = ModifierState::default();
    for k in [KeyCode::R, KeyCode::K, KeyCode::S, KeyCode::T] {
        t.key(k, off);
    }
    assert_eq!(t.shown(), "|간ㅅ");
    t.key(KeyCode::F9, off);
    assert_eq!(t.0.get_special_char_target(), "ㅅ");
    t.key(KeyCode::Escape, off);
    assert_eq!(t.shown(), "간ㅅ|");
}

#[test]
fn minus_in_the_symbol_popup_removes_only_the_initial() {
    // 팝업을 닫으며 되돌린 초성만 지운다. 앱에 이미 있는 글에는 Backspace 를 보내지 않는다.
    let mut t = T::new("ko_pad_cheonjiin");
    t.pad("4*");
    assert_eq!(t.0.get_special_char_target(), "ㄱ");
    let r = t.key(KeyCode::KpSubtract, NUM);
    assert!(r.consumed);
    assert_eq!(t.shown(), "|");
    assert!(!t.0.take_key_backspace());
    let mut t = T::new("ko_pad_cheonjiin");
    t.pad("007852*-");
    assert_eq!(t.shown(), "만|");
    assert!(!t.0.take_key_backspace());
}

#[test]
fn first_key_after_a_sticky_alt_toggle_is_kept() {
    // 고정 키를 켜고 오른쪽 Alt 로 한글로 바꾸면 다음 글쇠에 Alt 비트가 남아 온다.
    let mut c = config("ko_pad_cheonjiin");
    c.engine.default_category = InputCategory::English;
    let mut e = InputEngine::new(&c);
    e.set_input_category(InputCategory::English);
    let mut t = T(e, c);
    t.key(KeyCode::RightAlt, NUM);
    assert_eq!(t.0.input_category, InputCategory::Korean);
    let latched = ModifierState { alt: true, ..NUM };
    assert!(t.0.wants_keypad(KeyCode::Kp4, latched));
    t.key(KeyCode::Kp4, latched);
    assert_eq!(t.shown(), "|ㄱ");
    assert!(!t.key(KeyCode::Kp4, latched).consumed);
}

#[test]
fn pad_hanja_key_counts_as_the_hanja_key() {
    let t = T::new("ko_pad_cheonjiin");
    assert!(t.0.is_hanja_press(KeyCode::KpMultiply, NUM));
    assert!(t.0.is_hanja_press(KeyCode::F9, NUM));
    assert!(!t.0.is_hanja_press(KeyCode::KpMultiply, ModifierState::default()));
    // 앞서 확정한 글까지 보고 낱말을 찾는 것도 한자 키와 같다.
    let mut a = T::new("ko_pad_cheonjiin");
    let mut b = T::new("ko_pad_cheonjiin");
    a.pad("4785+478*");
    b.pad("4785+478").key(KeyCode::F9, NUM);
    assert_eq!(a.0.get_hanja_target(), b.0.get_hanja_target());
    assert_eq!(a.0.get_hanja_candidates(), b.0.get_hanja_candidates());
}

#[test]
fn the_shortcut_turns_the_keypad_on_and_off() {
    use crate::input_engine::AtfToggleKind;
    let combo = ModifierState { control: true, shift: true, ..NUM };
    let mut t = T::new("ko_pad_cheonjiin");
    // 치던 글은 확정한다. 그래야 호스트가 곧바로 자판을 바꾼다.
    t.pad("4");
    assert!(t.key(KeyCode::K, combo).consumed);
    assert_eq!(t.shown(), "ㄱ|");
    assert_eq!(t.0.take_atf_toggle(), Some(AtfToggleKind::Keypad));
    // 누르고 있어 되풀이된 글쇠는 시간 창을 벗어나도 다시 뒤집지 않는다.
    t.0.last_atf_hotkey = None;
    t.0.set_voice_key_repeat(true);
    assert!(t.key(KeyCode::K, combo).consumed);
    assert_eq!(t.0.take_atf_toggle(), None);
    t.0.set_voice_key_repeat(false);

    let e = &mut t.1.engine;
    assert!(!e.toggle_keypad());
    assert_eq!((e.keypad_layout(), e.korean.keypad_layout.as_str()), ("", "ko_pad_cheonjiin"));
    e.set_keypad_layout("ko_pad_sky");
    assert_eq!(e.keypad_layout(), "ko_pad_sky", "고르면 다시 켜진다");
    // 고른 적이 없으면 천지인으로 켠다.
    let mut fresh = Config::default().engine;
    assert!(fresh.toggle_keypad());
    assert_eq!(fresh.keypad_layout(), "ko_pad_cheonjiin");
}
