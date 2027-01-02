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
    // 영문은 따로 켜지 않아도 된다.
    assert_eq!(t.pad("4/").shown(), "가g|");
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
fn backspace_in_the_symbol_popup_removes_only_the_initial() {
    // 호스트는 소비 여부와 바뀐 것을 보고 팝업을 닫고 조합을 지운다. 아무 일도 없었다고 답하면
    // Windows 에서 팝업이 남고 되돌린 초성이 다음 글쇠에 섞였다(메모장).
    let off = ModifierState::default();
    for (keys, left) in [(&[KeyCode::R][..], "|"), (&[KeyCode::R, KeyCode::K, KeyCode::S, KeyCode::T][..], "간|")] {
        let mut t = T::new("");
        for &k in keys {
            t.key(k, off);
        }
        t.key(KeyCode::F9, off);
        assert!(t.0.popup_state().is_some());
        while t.0.take_popup_action().is_some() {}
        let r = t.key(KeyCode::Backspace, off);
        assert!(r.consumed && r.preedit_changed, "{r:?}");
        assert_eq!(t.shown(), left);
        assert!(matches!(t.0.take_popup_action(), Some(super::PopupAction::HidePopup)));
        assert_eq!(t.0.korean_context.has_word_text(), keys.len() > 1);
    }
}

#[test]
fn ctrl_backspace_in_the_symbol_popup_is_left_to_the_app() {
    let mut t = T::new("");
    t.key(KeyCode::R, ModifierState::default());
    t.key(KeyCode::F9, ModifierState::default());
    let r = t.key(KeyCode::Backspace, ModifierState { control: true, ..Default::default() });
    assert!(!r.consumed && r.commit_changed, "{r:?}");
    assert_eq!(t.shown(), "ㄱ|");
}

#[test]
fn a_passing_key_that_closes_the_symbol_popup_reports_the_restored_initial() {
    let off = ModifierState::default();
    let mut t = T::new("");
    t.key(KeyCode::R, off);
    t.key(KeyCode::F9, off);
    let r = t.key(KeyCode::Delete, off);
    assert!(!r.consumed && r.commit_changed && r.preedit_changed, "{r:?}");
    assert_eq!(t.shown(), "ㄱ|");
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
    assert!(t.key(KeyCode::F11, combo).consumed);
    assert_eq!(t.shown(), "ㄱ|");
    assert_eq!(t.0.take_atf_toggle(), Some(AtfToggleKind::Keypad));
    // 누르고 있어 되풀이된 글쇠는 시간 창을 벗어나도 다시 뒤집지 않는다.
    t.0.last_atf_hotkey = None;
    t.0.set_voice_key_repeat(true);
    assert!(t.key(KeyCode::F11, combo).consumed);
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

/// 숫자패드를 켠 영문 모드.
fn english() -> T {
    let mut t = T::new("ko_pad_cheonjiin");
    t.0.set_input_category(InputCategory::English);
    t
}

#[test]
fn english_multi_tap() {
    let mut t = english();
    // 자리 맞춤: 8=abc, 9=def, 4=ghi, 5=jkl, 6=mno. 차례 끝에는 글쇠의 숫자가 온다.
    assert_eq!(t.pad("8").shown(), "|a");
    assert_eq!(t.pad("88").shown(), "|c");
    assert_eq!(t.pad("8").shown(), "|8");
    assert_eq!(t.pad("8").shown(), "|a");
    // 다른 글쇠는 앞 글자를 확정하고, `+` 는 같은 글쇠의 다음 글자를 시작하게 한다.
    assert_eq!(t.pad("6").shown(), "a|m");
    assert_eq!(t.pad("+").shown(), "am|");
    assert_eq!(t.pad("6").shown(), "am|m");
    assert_eq!(t.pad("0").shown(), "amm| ");
    assert_eq!(t.pad(".").shown(), "amm |.");
    // 숫자 맞춤이면 2=abc.
    let mut c = t.1.clone();
    c.engine.korean.keypad_arrangement = KeypadArrangement::Digit;
    let mut t = T::with(c);
    t.0.set_input_category(InputCategory::English);
    assert_eq!(t.pad("2").shown(), "|a");
    assert_eq!(t.pad("1").shown(), "a|'");
}

#[test]
fn english_case_and_erase() {
    let mut t = english();
    assert_eq!(t.pad("*").shown(), "|");
    assert_eq!(t.pad("8*").shown(), "|A");
    assert_eq!(t.pad("8").shown(), "|B");
    assert_eq!(t.pad("*").shown(), "|b");
    // 지우기는 글자를 통째로 지우고, 글자가 없으면 앱에 Backspace 를 부탁한다.
    assert_eq!(t.pad("-").shown(), "|");
    assert!(!t.0.take_key_backspace());
    t.pad("-");
    assert!(t.0.take_key_backspace());
    t.key(kp('8'), ModifierState { caps_lock: true, ..NUM });
    assert_eq!(t.shown(), "|A");
}

#[test]
fn english_letter_is_kept_when_another_key_comes() {
    let ctrl = ModifierState { control: true, ..NUM };
    for (key, m, want, eaten) in [
        (KeyCode::X, NUM, "ax|", true),
        (KeyCode::Space, NUM, "a |", true),
        (KeyCode::Enter, NUM, "a|", false),
        (KeyCode::KpEnter, NUM, "a|", false),
        (KeyCode::Left, NUM, "a|", false),
        (KeyCode::C, ctrl, "a|", false),
        (KeyCode::Korean, NUM, "a|", true),
        (KeyCode::F9, NUM, "a|", true),
        (KeyCode::Backspace, NUM, "|", true),
    ] {
        let mut t = english();
        let r = t.pad("8").key(key, m);
        assert_eq!((t.shown().as_str(), r.consumed), (want, eaten), "{key:?}");
    }
}

#[test]
fn slash_moves_between_hangul_and_english_pads() {
    let mut t = T::new("ko_pad_cheonjiin");
    assert_eq!(t.pad("478/8/478").shown(), "가a|가");
}

#[test]
fn english_pad_yields_to_password_and_timeout() {
    let mut t = english();
    t.0.set_content_purpose(ContentPurpose::Password);
    assert!(!t.key(KeyCode::Kp8, NUM).consumed);
    // 치던 글자는 같은 칸이 비밀번호 칸으로 바뀌면 버린다.
    let mut t = english();
    t.pad("8");
    t.0.set_content_purpose(ContentPurpose::Password);
    t.key(KeyCode::X, NUM);
    assert_eq!(t.shown(), "x|");
    // 음성을 듣는 중이어도 글자를 치던 Esc 는 앱으로 간다. 다음 Esc 가 음성을 멈춘다.
    let mut t = english();
    t.0.set_voice_active(true);
    assert!(!t.pad("8").key(KeyCode::Escape, NUM).consumed);
    assert_eq!(t.shown(), "a|");
    assert!(t.key(KeyCode::Escape, NUM).consumed);
    let mut t = english();
    t.1.engine.korean.keypad_repeat_timeout_ms = 500;
    t.0.rebuild_korean_context(&t.1);
    t.pad("8");
    std::thread::sleep(std::time::Duration::from_millis(520));
    assert_eq!(t.pad("8").shown(), "a|a");
}

/// 약어와 `..` 를 숫자패드로 치고 `0` 을 누르면, 그 키로 확정된 `..` 가 상용구를 펼치고 빈칸이 뒤에 붙는다.
#[test]
fn english_space_expands_snippet() {
    use crate::input_engine::SnippetReplaceKind;
    use crate::snippet::{Snippet, SnippetIndex};
    let typed = |last: &str| {
        let mut t = english();
        let entry = Snippet { abbr: "ad".into(), text: "주소".into(), created_at: 0, updated_at: 0 };
        t.0.set_snippet_index(std::sync::Arc::new(SnippetIndex::from_snippets(&[entry])));
        t.0.set_snippet_enabled(true);
        t.0.set_snippet_replace_capable(true);
        // 칸 맨 앞임을 알린다.
        t.0.set_surrounding_text(String::new(), 0, 0);
        for c in "89+.+.".chars().chain(last.chars()) {
            assert!(t.0.take_snippet_replacement().is_none());
            t.0.commit_buffer.clear();
            t.key(kp(c), NUM);
        }
        t
    };
    let mut t = typed("+");
    let r = t.0.take_snippet_replacement().expect("`+`");
    assert_eq!((r.delete_text.as_str(), r.insert.as_str()), ("ad.", "주소"));

    let mut t = typed("0");
    let r = t.0.take_snippet_replacement().expect("`0`");
    assert_eq!((r.kind, r.delete_text.as_str(), r.insert.as_str()), (SnippetReplaceKind::Expand, "ad.", "주소 "));
    assert_eq!(t.0.preedit_str(), "", "빈칸은 넣은 글에 들어 있다");
    assert_eq!(t.0.commit_str(), ". ", "교체가 거부되면 이 글이 그대로 들어간다");
    assert!(!t.0.korean_context.is_composing());
    // 되돌리면 빈칸까지 친 그대로다.
    t.0.commit_buffer.clear();
    t.key(KeyCode::Backspace, ModifierState { shift: true, ..NUM });
    let r = t.0.take_snippet_replacement().expect("되돌리기");
    assert_eq!((r.delete_text.as_str(), r.insert.as_str()), ("주소 ", "ad.. "));

    // 상용구가 아니면 빈칸은 평소처럼 조합으로 남는다.
    let mut t = english();
    assert_eq!(t.pad("8.0").shown(), "a.| ");
}
