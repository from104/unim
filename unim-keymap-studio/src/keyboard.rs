//! 자판 탭의 106키 배치와 키 칸 라벨.
//!
//! 배치·라벨 규칙은 `unim_keymap_common::keyboard_view`(GTK 위젯)와 같다.
//! 키 한 칸은 4-corner 라벨: 좌상 영문 upper / 좌하 영문 lower / 우상 한글 upper / 우하 한글 lower.

use unim::keystroke::profile::LayoutProfile;
use unim_keymap_common::keyboard_widget::cell_label_at;
use unim_keymap_common::qwerty_position;

/// 1u 키 픽셀 크기.
pub const UNIT: f32 = 46.0;
pub const ROW_HEIGHT: f32 = 54.0;
/// 키 사이 간격(px).
pub const KEY_GAP: f32 = 5.0;
/// 행 폭(15u)과 5행 높이.
pub const BOARD_WIDTH: f32 = 15.0 * UNIT;
pub const BOARD_HEIGHT: f32 = 5.0 * ROW_HEIGHT;

/// 특수키 이름 중 번역 대상.
pub const SPECIAL_HANJA: &str = "@hanja";
pub const SPECIAL_HANGUL: &str = "@hangul";

struct KeyDef {
    eng_lower: &'static str,
    eng_upper: &'static str,
    width: f32,
    ascii: Option<u8>,
    special: Option<&'static str>,
}

const fn k(eng_lower: &'static str, eng_upper: &'static str, ascii: u8) -> KeyDef {
    KeyDef {
        eng_lower,
        eng_upper,
        width: 1.0,
        ascii: Some(ascii),
        special: None,
    }
}

const fn s(name: &'static str, width: f32) -> KeyDef {
    KeyDef {
        eng_lower: "",
        eng_upper: "",
        width,
        ascii: None,
        special: Some(name),
    }
}

fn layout() -> [Vec<KeyDef>; 5] {
    [
        vec![
            k("`", "~", b'`'),
            k("1", "!", b'1'),
            k("2", "@", b'2'),
            k("3", "#", b'3'),
            k("4", "$", b'4'),
            k("5", "%", b'5'),
            k("6", "^", b'6'),
            k("7", "&", b'7'),
            k("8", "*", b'8'),
            k("9", "(", b'9'),
            k("0", ")", b'0'),
            k("-", "_", b'-'),
            k("=", "+", b'='),
            s("Backspace", 2.0),
        ],
        vec![
            s("Tab", 1.5),
            k("q", "Q", b'q'),
            k("w", "W", b'w'),
            k("e", "E", b'e'),
            k("r", "R", b'r'),
            k("t", "T", b't'),
            k("y", "Y", b'y'),
            k("u", "U", b'u'),
            k("i", "I", b'i'),
            k("o", "O", b'o'),
            k("p", "P", b'p'),
            k("[", "{", b'['),
            k("]", "}", b']'),
            KeyDef {
                eng_lower: "\\",
                eng_upper: "|",
                width: 1.5,
                ascii: Some(b'\\'),
                special: None,
            },
        ],
        vec![
            s("Caps", 1.75),
            k("a", "A", b'a'),
            k("s", "S", b's'),
            k("d", "D", b'd'),
            k("f", "F", b'f'),
            k("g", "G", b'g'),
            k("h", "H", b'h'),
            k("j", "J", b'j'),
            k("k", "K", b'k'),
            k("l", "L", b'l'),
            k(";", ":", b';'),
            k("'", "\"", b'\''),
            s("Enter", 2.25),
        ],
        vec![
            s("Shift", 2.25),
            k("z", "Z", b'z'),
            k("x", "X", b'x'),
            k("c", "C", b'c'),
            k("v", "V", b'v'),
            k("b", "B", b'b'),
            k("n", "N", b'n'),
            k("m", "M", b'm'),
            k(",", "<", b','),
            k(".", ">", b'.'),
            k("/", "?", b'/'),
            s("Shift", 2.75),
        ],
        vec![
            s("Ctrl", 1.5),
            s("Meta", 1.25),
            s("Alt", 1.5),
            s(SPECIAL_HANJA, 1.25),
            s("Space", 4.0),
            s(SPECIAL_HANGUL, 1.25),
            s("Alt", 1.5),
            s("Menu", 1.25),
            s("Ctrl", 1.5),
        ],
    ]
}

/// 화면에 그릴 키 한 칸.
#[derive(Debug, Clone, PartialEq)]
pub struct KeyCapData {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
    /// 특수키 이름(가운데 라벨). 글자키면 빈 문자열.
    pub special: String,
    pub eng_upper: String,
    pub eng_lower: String,
    pub han_upper: String,
    pub han_lower: String,
    /// 오른쪽 위·아래 글자의 분류(ROLE_*). 키캡에서 글자 색과 높이를 정한다.
    pub han_upper_role: i32,
    pub han_lower_role: i32,
    /// 글자키의 QWERTY 논리 좌표. 특수키는 (-1, -1).
    pub row: i32,
    pub col: i32,
}

/// 키 칸 목록. `ko` 가 있으면 한글 라벨을, `en` 이 있으면 영문 라벨을 그 자판에서 가져온다.
#[allow(clippy::many_single_char_names, reason = "좌표·크기(x·y·w·h)와 짧은 수식 변수는 관례 이름이 더 읽기 쉽다")]
pub fn key_caps(ko: Option<&LayoutProfile>, en: Option<&LayoutProfile>) -> Vec<KeyCapData> {
    let mut out = Vec::new();
    for (r_idx, row) in layout().iter().enumerate() {
        let mut x = 0.0f32;
        let y = unim_num::usize_to_f32(r_idx) * ROW_HEIGHT;
        for key in row {
            let w = key.width * UNIT - KEY_GAP;
            let h = ROW_HEIGHT - KEY_GAP;
            let pos = key.ascii.and_then(qwerty_position);
            let (eng_lower, eng_upper) = match (en, pos) {
                (Some(p), Some((r, c))) => (
                    cell_label_at(&p.layout.lower, r, c).to_string(),
                    cell_label_at(&p.layout.upper, r, c).to_string(),
                ),
                _ => (key.eng_lower.to_string(), key.eng_upper.to_string()),
            };
            let (han_lower, han_upper) = match (ko, pos) {
                (Some(p), Some((r, c))) => (
                    cell_label_at(&p.layout.lower, r, c).to_string(),
                    cell_label_at(&p.layout.upper, r, c).to_string(),
                ),
                _ => (String::new(), String::new()),
            };
            let (row, col) = pos.map_or((-1, -1), |(r, c)| (i32::from(r), i32::from(c)));
            let (han_lower, han_lower_role) = display_label(&han_lower, &eng_lower);
            let (han_upper, han_upper_role) = display_label(&han_upper, &eng_upper);
            let (han_upper, han_upper_role) =
                hide_repeated_upper(han_upper, han_upper_role, &han_lower, han_lower_role);
            out.push(KeyCapData {
                x: x + KEY_GAP * 0.5,
                y: y + KEY_GAP * 0.5,
                w,
                h,
                special: key.special.unwrap_or("").to_string(),
                eng_upper,
                eng_lower,
                han_upper,
                han_lower,
                han_upper_role,
                han_lower_role,
                row,
                col,
            });
            x += key.width * UNIT;
        }
    }
    out
}

/// 물리 키(QWERTY 기준) 이름. 영문 자판 편집의 "이 키" 안내에 쓴다.
pub fn physical_label(row: i32, col: i32) -> String {
    physical_label_in(&key_caps(None, None), row, col)
}

/// 이미 만든 키 칸 목록에서 물리 키 이름을 찾는다(여러 키를 연달아 찾을 때 매번 새로 만들지 않게).
pub fn physical_label_in(caps: &[KeyCapData], row: i32, col: i32) -> String {
    caps.iter()
        .find(|c| c.row == row && c.col == col)
        .map(|c| c.eng_lower.clone())
        .unwrap_or_default()
}

/// 영문 자판을 편집할 때의 키 칸. 왼쪽은 물리 키(QWERTY), 오른쪽은 편집 중인 자판의 글자다.
/// 물리 키와 같은 글자는 오른쪽에서 뺀다.
pub fn key_caps_editing_english(en: &LayoutProfile) -> Vec<KeyCapData> {
    let mut caps = key_caps(None, None);
    for cap in caps.iter_mut().filter(|c| c.row >= 0) {
        let (r, c) = (u8::try_from(cap.row).unwrap_or(u8::MAX), u8::try_from(cap.col).unwrap_or(u8::MAX));
        let lower = cell_label_at(&en.layout.lower, r, c).to_string();
        let upper = cell_label_at(&en.layout.upper, r, c).to_string();
        (cap.han_lower, cap.han_lower_role) = display_label_editing(&lower, &cap.eng_lower);
        (cap.han_upper, cap.han_upper_role) = display_label_editing(&upper, &cap.eng_upper);
        (cap.han_upper, cap.han_upper_role) = hide_repeated_upper(
            std::mem::take(&mut cap.han_upper),
            cap.han_upper_role,
            &cap.han_lower,
            cap.han_lower_role,
        );
    }
    caps
}

/// 오른쪽 위 글자가 아래 글자와 (글자도 분류도) 같으면 위를 비운다(두벌식 ㅁ/ㅁ 처럼 Shift 가 같은 키).
/// 표시 전용이다. 자판에 저장된 라벨은 바뀌지 않는다.
pub fn hide_repeated_upper(upper: String, upper_role: i32, lower: &str, lower_role: i32) -> (String, i32) {
    if !upper.is_empty() && upper == lower && upper_role == lower_role {
        (String::new(), ROLE_NONE)
    } else {
        (upper, upper_role)
    }
}

/// 자모 역할: 키캡에서 글자를 놓는 높이와 색을 정한다(초성은 위, 종성은 받침처럼 아래).
/// 번호는 디자인 토큰의 분류 색 번호와 같다(1 초성, 2 중성, 3 종성, 4 영문, 5 숫자·기호).
pub const ROLE_NONE: i32 = 0;
pub const ROLE_CHO: i32 = 1;
pub const ROLE_JUNG: i32 = 2;
pub const ROLE_JONG: i32 = 3;
pub const ROLE_EN: i32 = 4;
pub const ROLE_SYM: i32 = 5;

const COMPAT_CHO: [char; 19] = [
    'ㄱ', 'ㄲ', 'ㄴ', 'ㄷ', 'ㄸ', 'ㄹ', 'ㅁ', 'ㅂ', 'ㅃ', 'ㅅ', 'ㅆ', 'ㅇ', 'ㅈ', 'ㅉ', 'ㅊ', 'ㅋ', 'ㅌ', 'ㅍ', 'ㅎ',
];

/// 영문 자판 편집용: 비워 둔 칸은 "∅" 로 보여 물리 키와 같은 칸과 구분한다.
fn display_label_editing(label: &str, eng: &str) -> (String, i32) {
    if label.is_empty() {
        return ("∅".into(), ROLE_SYM);
    }
    display_label(label, eng)
}

/// 키캡 오른쪽에 그릴 글자와 분류. 물리 키(`eng`)와 같은 글자면 그리지 않는다.
/// 첫가끝 자모(U+1100~)는 글꼴마다 모양이 달라 호환 자모로 바꿔 그린다. 화면 표시 전용이며
/// 편집 칸의 값(저장되는 라벨)은 바꾸지 않는다.
fn display_label(label: &str, eng: &str) -> (String, i32) {
    let (text, role) = jamo_display(label);
    if text.is_empty() || text == eng {
        return (String::new(), ROLE_NONE);
    }
    if role != ROLE_NONE {
        return (text, role);
    }
    let mut it = text.chars();
    let role = match (it.next(), it.next()) {
        (Some(c), None) if c.is_ascii_alphabetic() => ROLE_EN,
        _ => ROLE_SYM,
    };
    (text, role)
}

/// 화면에 그릴 자모 글자. 첫가끝 초성·중성(U+1100~)은 호환 자모로 바꾸고, 종성(U+11A8~)은 그대로 둔다(표시 전용).
pub fn display_jamo(label: &str) -> String {
    jamo_display(label).0
}

/// 첫가끝 자모(U+1100~)면 그 역할(초성·중성·종성)을 돌려준다. 호환 자모로 바꿔 그리면 초성 ㄱ 과
/// 종성 ㄱ 이 같아 보이므로, 글로 설명할 때 구분하는 데 쓴다.
pub fn conjoining_role(label: &str) -> Option<i32> {
    let mut it = label.chars();
    let (Some(c), None) = (it.next(), it.next()) else { return None };
    match c as u32 {
        0x1100..=0x1112 => Some(ROLE_CHO),
        0x1161..=0x1175 => Some(ROLE_JUNG),
        0x11A8..=0x11C2 => Some(ROLE_JONG),
        _ => None,
    }
}

/// 자판 라벨 한 글자를 키캡에 그릴 글자와 자모 역할로 바꾼다. 호환 자음은 초성, 호환 모음은
/// 중성으로 본다(세벌식 자판은 종성만 첫가끝으로 적는다). 자모가 아니면 `ROLE_NONE`.
fn jamo_display(label: &str) -> (String, i32) {
    let mut it = label.chars();
    let (Some(c), None) = (it.next(), it.next()) else {
        return (label.to_string(), ROLE_NONE);
    };
    let u = c as u32;
    let conv = |table: &[char], base: u32| table.get((u - base) as usize).copied().unwrap_or(c);
    match u {
        0x1100..=0x1112 => (conv(&COMPAT_CHO, 0x1100).to_string(), ROLE_CHO),
        0x1161..=0x1175 => (char::from_u32(u - 0x1161 + 0x314F).unwrap_or(c).to_string(), ROLE_JUNG),
        // 종성은 호환 자모로 바꾸지 않고 첫가끝 종성 글자를 그대로 그린다(글꼴의 받침 글리프).
        0x11A8..=0x11C2 => (label.to_string(), ROLE_JONG),
        0x3131..=0x314E => (label.to_string(), ROLE_CHO),
        0x314F..=0x3163 => (label.to_string(), ROLE_JUNG),
        _ => (label.to_string(), ROLE_NONE),
    }
}

/// 방향키 포커스 이동. 이동하지 않으면 None.
///
/// `qwerty_position` 은 backslash(`\`)를 논리 (0,13)에 두지만 화면에서는 Tab 행 오른쪽
/// 끝이다. 아래 예외로 화면상 인접 방향에 맞춘다.
pub fn move_focus(r: i32, c: i32, dr: i32, dc: i32) -> Option<(i32, i32)> {
    const ROW_LENS: [i32; 4] = [14, 12, 11, 10];

    match (r, c, dr, dc) {
        // `=` 에서 →: 오른쪽은 Backspace(특수키). `\` 에서 ↑: 윗줄 없음.
        (0, 12, 0, 1) | (0, 13, -1, 0) => return None,
        // `\` 에서 ↓: 바로 아래 행의 오른쪽 끝은 `'`.
        (0, 13, 1, 0) => return Some((2, 10)),
        // `\` 에서 ←: 바로 왼쪽은 `]`.
        (0, 13, 0, -1) => return Some((1, 11)),
        // `]` 에서 ↑: 바로 위는 `=`.
        (1, 11, -1, 0) => return Some((0, 12)),
        // `]` 에서 →: 바로 오른쪽은 `\`.
        (1, 11, 0, 1) => return Some((0, 13)),
        _ => {}
    }
    let new_r = (r + dr).clamp(0, i32::try_from(ROW_LENS.len()).unwrap_or(i32::MAX) - 1);
    let max_c = ROW_LENS[usize::try_from(new_r).unwrap_or(usize::MAX)] - 1;
    let new_c = (c + dc).clamp(0, max_c);
    Some((new_r, new_c))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rows_are_fifteen_units() {
        let caps = key_caps(None, None);
        assert_eq!(caps.len(), 14 + 14 + 13 + 12 + 9);
        let letters = caps.iter().filter(|c| c.row >= 0).count();
        assert_eq!(letters, 14 + 12 + 11 + 10);
        // 각 행의 마지막 키 오른쪽 끝 = 15u.
        for y in 0..5 {
            let last = caps
                .iter()
                .rfind(|c| (c.y - (unim_num::i32_to_f32(y) * ROW_HEIGHT + KEY_GAP * 0.5)).abs() < 0.01)
                .unwrap();
            assert!((last.x + last.w + KEY_GAP * 0.5 - BOARD_WIDTH).abs() < 0.01);
        }
    }

    #[test]
    fn backslash_is_logical_row0() {
        let caps = key_caps(None, None);
        let bs = caps.iter().find(|c| c.eng_lower == "\\").unwrap();
        assert_eq!((bs.row, bs.col), (0, 13));
    }

    #[test]
    fn focus_moves_follow_screen() {
        assert_eq!(move_focus(0, 12, 0, 1), None);
        assert_eq!(move_focus(0, 13, 1, 0), Some((2, 10)));
        assert_eq!(move_focus(1, 11, 0, 1), Some((0, 13)));
        assert_eq!(move_focus(0, 5, 1, 0), Some((1, 5)));
        assert_eq!(move_focus(2, 10, 1, 0), Some((3, 9)));
        assert_eq!(move_focus(3, 0, 1, 0), Some((3, 0)));
    }

    #[test]
    fn repeated_upper_is_hidden_only_when_same_text_and_role() {
        let (u, r) = hide_repeated_upper("ㅁ".into(), ROLE_CHO, "ㅁ", ROLE_CHO);
        assert_eq!((u.as_str(), r), ("", ROLE_NONE));
        // 글자는 같아도 분류가 다르면(초성 ㄴ / 종성 ㄴ) 둘 다 그린다.
        let (u, r) = hide_repeated_upper("ㄴ".into(), ROLE_CHO, "ㄴ", ROLE_JONG);
        assert_eq!((u.as_str(), r), ("ㄴ", ROLE_CHO));
        // 다르면 그대로, 이미 비었으면 그대로.
        assert_eq!(hide_repeated_upper("ㅃ".into(), ROLE_CHO, "ㅂ", ROLE_CHO).0, "ㅃ");
        assert_eq!(hide_repeated_upper(String::new(), ROLE_NONE, "", ROLE_NONE).0, "");
    }

    #[test]
    fn two_beolsik_keys_with_same_shift_show_one_label() {
        use unim::keystroke::profile::load_builtin_profile;
        let p = load_builtin_profile("ko_2bulstd").unwrap();
        let caps = key_caps(Some(&p), None);
        // 두벌식 표준에서 Shift 가 없는 글쇠는 위가 비고, 쌍자음 키(ㅂ/ㅃ)는 위 글자가 남는다.
        let same: Vec<_> = caps.iter().filter(|c| c.row == 2 && c.col <= 6).collect();
        assert!(same.iter().all(|c| c.han_upper.is_empty() || c.han_upper != c.han_lower));
        let q = caps.iter().find(|c| c.row == 1 && c.col == 0).unwrap();
        assert_eq!((q.han_lower.as_str(), q.han_upper.as_str()), ("ㅂ", "ㅃ"));
        let a = caps.iter().find(|c| c.row == 2 && c.col == 0).unwrap();
        assert_eq!(a.han_lower, "ㅁ");
        assert_eq!(a.han_upper, "", "ㅁ/ㅁ 은 위를 비운다");
    }

    #[test]
    fn display_label_roles() {
        // 종성은 첫가끝 글자 그대로(호환 자모로 바꾸지 않는다). 초성·중성은 호환 자모로 바꿔 그린다.
        assert_eq!(display_label("ᇂ", "x"), ("ᇂ".to_string(), ROLE_JONG));
        assert_eq!(display_label("ᄒ", "x"), ("ㅎ".to_string(), ROLE_CHO));
        assert_eq!(display_label("ᅡ", "x"), ("ㅏ".to_string(), ROLE_JUNG));
        assert_eq!(display_label("ㅕ", "x"), ("ㅕ".to_string(), ROLE_JUNG));
        assert_eq!(display_label("ㄹ", "x"), ("ㄹ".to_string(), ROLE_CHO));
        assert_eq!(display_label("h", "j"), ("h".to_string(), ROLE_EN));
        assert_eq!(display_label(";", "j"), (";".to_string(), ROLE_SYM));
        // 물리 키와 같은 글자·빈 글자는 그리지 않는다.
        assert_eq!(display_label("4", "4"), (String::new(), ROLE_NONE));
        assert_eq!(display_label("", "4"), (String::new(), ROLE_NONE));
    }
}
