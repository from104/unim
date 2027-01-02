//! 숫자패드 글쇠에 적을 글자와 화면 읽기용 이름.

use rust_i18n::t;
use unim::config::{Config, KeypadArrangement};
use unim::keystroke::profile::keypad_english;
use unim::keystroke::profile::{KeypadProfile, PadPos, ProfileRegistry};
use unim_osk_common::labels::jamo_name;
use unim_osk_common::legend::CellView;

/// 설정에서 고른 키패드 자판(숫자패드로 치는 천지인·나랏글 등).
#[derive(Default)]
pub struct Keypad {
    profile: Option<KeypadProfile>,
    pub by_digit: bool,
}

impl Keypad {
    pub fn load(config: &Config) -> Self {
        let k = &config.engine.korean;
        Self {
            profile: ProfileRegistry::new().find_keypad(config.engine.keypad_layout()),
            by_digit: k.keypad_arrangement == KeypadArrangement::Digit,
        }
    }

    /// 숫자패드로 글자를 치는가.
    pub fn on(&self) -> bool {
        self.profile.is_some()
    }

    pub fn name(&self, korean: bool) -> Option<String> {
        if !korean {
            return Some(keypad_english::ENGLISH_KEYPAD_LABEL.to_string());
        }
        Some(self.profile.as_ref()?.display_name(&rust_i18n::locale()))
    }

    /// 고를 수 있는 한글 자판: (이름, 보이는 이름, 지금 쓰는가).
    pub fn choices(&self) -> Vec<(String, String, bool)> {
        let reg = ProfileRegistry::new();
        let now = self.profile.as_ref().map(|p| p.name.as_str());
        let shown = |n: String| {
            let label = reg.find_keypad(&n)?.display_name(&rust_i18n::locale());
            let chosen = now == Some(n.as_str());
            Some((n, label, chosen))
        };
        reg.keypad_names().into_iter().filter_map(shown).collect()
    }

    pub fn label(&self, row: u8, col: u8, korean: bool) -> Option<String> {
        if !korean {
            let label = keypad_english::label(PadPos { row, col });
            return Some(if label.is_empty() { t!("pad_space").into_owned() } else { label.to_string() });
        }
        self.profile.as_ref().map(|p| p.label(PadPos { row, col })).filter(|l| !l.is_empty())
    }
}

/// 키패드 자판의 글쇠: 첫 글자를 크게, 거듭 누르면 나오는 글자를 작게. 자모가 아닌 말은 통째로 가운데 적는다.
pub fn face(label: Option<String>, digit: &str, size: f32) -> CellView {
    let Some(label) = label else {
        return CellView {
            name: digit.into(),
            main: digit.into(),
            size: 20.0,
            weight: 600,
            ..CellView::default()
        };
    };
    let jamo = |c: char| ('ㄱ'..='ㆎ').contains(&c);
    let count = label.chars().count();
    let split = count > 1 && label.chars().all(jamo);
    let first = label.chars().next().map_or(0, char::len_utf8);
    let (main, rest) = label.split_at(if split { first } else { label.len() });
    CellView {
        name: a11y_name(&label, digit).into(),
        main: main.into(),
        rest: rest.into(),
        left: digit.into(),
        size: if count == 1 || split { size } else if label.is_ascii() { size * 0.8 } else { size * 0.6 },
        weight: 700,
        drop: 5.0,
        ..CellView::default()
    }
}

/// 키패드 글쇠의 읽는 이름: 「기역 키읔 쌍기역, 7」.
fn a11y_name(label: &str, digit: &str) -> String {
    let jamo = |c: char| ('ㄱ'..='ㆎ').contains(&c);
    let spoken = if label.chars().all(jamo) {
        let one = |c: char| if c == 'ㆍ' { t!("a11y_dot").into_owned() } else { jamo_name(&c.to_string(), 0) };
        label.chars().map(one).collect::<Vec<_>>().join(" ")
    } else {
        label.to_string()
    };
    format!("{spoken}, {digit}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_read_the_jamo_one_by_one() {
        rust_i18n::set_locale("ko");
        assert_eq!(a11y_name("ㄱㅋㄲ", "4"), "기역 키읔 쌍기역, 4");
        assert_eq!(a11y_name("획추가", "*"), "획추가, *");
    }

    #[test]
    fn keypad_layouts_to_choose_from() {
        let mut config = Config::default();
        assert!(Keypad::default().choices().iter().all(|c| !c.2));
        config.engine.set_keypad_layout("ko_pad_sky");
        let all = Keypad::load(&config).choices();
        let names: Vec<_> = all.iter().map(|c| (c.0.as_str(), c.2)).collect();
        assert_eq!(names, [("ko_pad_cheonjiin", false), ("ko_pad_naratgul", false), ("ko_pad_sky", true)]);
        let pad = Keypad::load(&config);
        assert_eq!(pad.label(0, 0, true).as_deref(), Some("ㄱㅋㄲ"));
        assert!(!Keypad::default().on() && Keypad::default().label(0, 0, true).is_none());
    }

    #[test]
    fn pad_labels_split_only_jamo() {
        let parts = |l: &str| {
            let v = face(Some(l.into()), "4", 24.0);
            (v.main.to_string(), v.rest.to_string())
        };
        assert_eq!(parts("ㄱㅋㄲ"), ("ㄱ".into(), "ㅋㄲ".into()));
        assert_eq!(parts("획추가"), ("획추가".into(), String::new()));
        assert_eq!(parts(".,?!"), (".,?!".into(), String::new()));
        assert_eq!(face(None, "4", 24.0).main, "4");
    }
}
