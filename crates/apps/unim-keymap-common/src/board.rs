//! 키보드 그림이 함께 쓰는 106키 배치와 라벨 규칙.
//!
//! 키맵 스튜디오·타자 연습·화면 키보드가 같은 표를 쓴다. 크기 단위는 글자키 한 칸(1u)이고,
//! 글쇠는 evdev 번호로 적는다(운영체제 자판과 무관한 물리 자리).

use unim::keystroke::profile::LayoutProfile;

use crate::keyboard_widget::{cell_label_at, qwerty_position};

/// 특수키 이름 중 앱이 번역하는 것.
pub const SPECIAL_HANJA: &str = "@hanja";
pub const SPECIAL_HANGUL: &str = "@hangul";

/// 글쇠 하나. 글자키는 `ascii`(QWERTY 글자)가, 나머지는 `special`(이름)이 있다.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct BoardKey {
    pub evdev: u16,
    pub width: f32,
    pub ascii: Option<u8>,
    pub eng_lower: &'static str,
    pub eng_upper: &'static str,
    pub special: Option<&'static str>,
}

const fn k(evdev: u16, eng_lower: &'static str, eng_upper: &'static str) -> BoardKey {
    BoardKey { evdev, width: 1.0, ascii: Some(eng_lower.as_bytes()[0]), eng_lower, eng_upper, special: None }
}

const fn s(evdev: u16, name: &'static str, width: f32) -> BoardKey {
    BoardKey { evdev, width, ascii: None, eng_lower: "", eng_upper: "", special: Some(name) }
}

/// 글자판 다섯 줄. 줄마다 폭의 합이 15u 다.
pub const ROWS: [&[BoardKey]; 5] = [
    &[
        k(41, "`", "~"), k(2, "1", "!"), k(3, "2", "@"), k(4, "3", "#"), k(5, "4", "$"),
        k(6, "5", "%"), k(7, "6", "^"), k(8, "7", "&"), k(9, "8", "*"), k(10, "9", "("),
        k(11, "0", ")"), k(12, "-", "_"), k(13, "=", "+"), s(14, "Backspace", 2.0),
    ],
    &[
        s(15, "Tab", 1.5),
        k(16, "q", "Q"), k(17, "w", "W"), k(18, "e", "E"), k(19, "r", "R"), k(20, "t", "T"),
        k(21, "y", "Y"), k(22, "u", "U"), k(23, "i", "I"), k(24, "o", "O"), k(25, "p", "P"),
        k(26, "[", "{"), k(27, "]", "}"),
        BoardKey { width: 1.5, ..k(43, "\\", "|") },
    ],
    &[
        s(58, "Caps", 1.75),
        k(30, "a", "A"), k(31, "s", "S"), k(32, "d", "D"), k(33, "f", "F"), k(34, "g", "G"),
        k(35, "h", "H"), k(36, "j", "J"), k(37, "k", "K"), k(38, "l", "L"), k(39, ";", ":"),
        k(40, "'", "\""), s(28, "Enter", 2.25),
    ],
    &[
        s(42, "Shift", 2.25),
        k(44, "z", "Z"), k(45, "x", "X"), k(46, "c", "C"), k(47, "v", "V"), k(48, "b", "B"),
        k(49, "n", "N"), k(50, "m", "M"), k(51, ",", "<"), k(52, ".", ">"), k(53, "/", "?"),
        s(54, "Shift", 2.75),
    ],
    &[
        s(29, "Ctrl", 1.5), s(125, "Meta", 1.25), s(56, "Alt", 1.5), s(123, SPECIAL_HANJA, 1.25),
        s(57, "Space", 4.0),
        s(122, SPECIAL_HANGUL, 1.25), s(100, "Alt", 1.5), s(127, "Menu", 1.25), s(97, "Ctrl", 1.5),
    ],
];

/// QWERTY 글자로 글자키를 찾는다.
#[must_use]
pub fn char_key(ascii: u8) -> Option<&'static BoardKey> {
    ROWS.iter().flat_map(|r| r.iter()).find(|key| key.ascii == Some(ascii))
}

/// 자판이 이 글쇠에 적어 둔 글자 (기본, Shift). 특수키면 빈 글자.
#[must_use]
pub fn profile_labels(profile: &LayoutProfile, key: &BoardKey) -> (String, String) {
    key.ascii.and_then(qwerty_position).map_or_else(Default::default, |(r, c)| {
        (
            cell_label_at(&profile.layout.lower, r, c).to_string(),
            cell_label_at(&profile.layout.upper, r, c).to_string(),
        )
    })
}

/// 자모 역할: 키캡에서 글자의 색과 자리를 정한다. 번호는 디자인 토큰의 분류 색 번호와 같다.
pub const ROLE_NONE: i32 = 0;
pub const ROLE_CHO: i32 = 1;
pub const ROLE_JUNG: i32 = 2;
pub const ROLE_JONG: i32 = 3;

const COMPAT_CHO: [char; 19] = [
    'ㄱ', 'ㄲ', 'ㄴ', 'ㄷ', 'ㄸ', 'ㄹ', 'ㅁ', 'ㅂ', 'ㅃ', 'ㅅ', 'ㅆ', 'ㅇ', 'ㅈ', 'ㅉ', 'ㅊ', 'ㅋ', 'ㅌ', 'ㅍ', 'ㅎ',
];

/// 자판 라벨 한 글자를 키캡에 그릴 글자와 자모 역할로 바꾼다(표시 전용).
///
/// 첫가끝 초성·중성(U+1100~)은 글꼴마다 모양이 달라 호환 자모로 바꿔 그린다. 종성(U+11A8~U+11C2)은
/// 받침 모양 글리프 그대로 그린다. 호환 자음은 초성, 호환 모음은 중성으로 본다(세벌식 자판은
/// 종성만 첫가끝으로 적는다). 자모가 아니면 [`ROLE_NONE`].
#[must_use]
pub fn jamo_display(label: &str) -> (String, i32) {
    let mut it = label.chars();
    let (Some(c), None) = (it.next(), it.next()) else {
        return (label.to_string(), ROLE_NONE);
    };
    let u = c as u32;
    match u {
        0x1100..=0x1112 => (
            COMPAT_CHO.get((u - 0x1100) as usize).copied().unwrap_or(c).to_string(),
            ROLE_CHO,
        ),
        0x1161..=0x1175 => (char::from_u32(u - 0x1161 + 0x314F).unwrap_or(c).to_string(), ROLE_JUNG),
        0x11A8..=0x11C2 => (label.to_string(), ROLE_JONG),
        0x3131..=0x314E => (label.to_string(), ROLE_CHO),
        0x314F..=0x3163 => (label.to_string(), ROLE_JUNG),
        _ => (label.to_string(), ROLE_NONE),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use unim::keycode::KeyCode;

    #[test]
    fn rows_are_15u_wide_and_match_the_engine_key_table() {
        for row in ROWS {
            let width: f32 = row.iter().map(|key| key.width).sum();
            assert!((width - 15.0).abs() < 1e-4, "{width}");
        }
        for key in ROWS.iter().flat_map(|r| r.iter()) {
            if let Some(a) = key.ascii {
                assert_eq!(KeyCode::from_evdev_keycode(key.evdev).to_char(), Some(char::from(a)));
            }
        }
    }

    #[test]
    fn jamo_roles_follow_code_points() {
        // 종성은 첫가끝 종성 글자 그대로(호환 자모로 바꾸지 않는다).
        for (label, shown, role) in [
            ("ᇂ", "ᇂ", ROLE_JONG),
            ("\u{11A8}", "\u{11A8}", ROLE_JONG),
            ("ㄹ", "ㄹ", ROLE_CHO),
            ("ㅕ", "ㅕ", ROLE_JUNG),
            ("ᄀ", "ㄱ", ROLE_CHO),
            ("ᅡ", "ㅏ", ROLE_JUNG),
            (";", ";", ROLE_NONE),
            ("", "", ROLE_NONE),
        ] {
            assert_eq!(jamo_display(label), (shown.to_string(), role), "{label}");
        }
    }
}
