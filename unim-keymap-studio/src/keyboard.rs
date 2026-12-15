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
    /// 글자키의 QWERTY 논리 좌표. 특수키는 (-1, -1).
    pub row: i32,
    pub col: i32,
}

/// 키 칸 목록. `ko` 가 있으면 한글 라벨을, `en` 이 있으면 영문 라벨을 그 자판에서 가져온다.
pub fn key_caps(ko: Option<&LayoutProfile>, en: Option<&LayoutProfile>) -> Vec<KeyCapData> {
    let mut out = Vec::new();
    for (r_idx, row) in layout().iter().enumerate() {
        let mut x = 0.0f32;
        let y = r_idx as f32 * ROW_HEIGHT;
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
            let (row, col) = pos.map(|(r, c)| (r as i32, c as i32)).unwrap_or((-1, -1));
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
                row,
                col,
            });
            x += key.width * UNIT;
        }
    }
    out
}

/// 방향키 포커스 이동. 이동하지 않으면 None.
///
/// `qwerty_position` 은 backslash(`\`)를 논리 (0,13)에 두지만 화면에서는 Tab 행 오른쪽
/// 끝이다. 아래 예외로 화면상 인접 방향에 맞춘다.
pub fn move_focus(r: i32, c: i32, dr: i32, dc: i32) -> Option<(i32, i32)> {
    match (r, c, dr, dc) {
        // `=` 에서 →: 오른쪽은 Backspace(특수키).
        (0, 12, 0, 1) => return None,
        // `\` 에서 ↓: 바로 아래 행의 오른쪽 끝은 `'`.
        (0, 13, 1, 0) => return Some((2, 10)),
        // `\` 에서 ←: 바로 왼쪽은 `]`.
        (0, 13, 0, -1) => return Some((1, 11)),
        // `\` 에서 ↑: 윗줄 없음.
        (0, 13, -1, 0) => return None,
        // `]` 에서 ↑: 바로 위는 `=`.
        (1, 11, -1, 0) => return Some((0, 12)),
        // `]` 에서 →: 바로 오른쪽은 `\`.
        (1, 11, 0, 1) => return Some((0, 13)),
        _ => {}
    }
    const ROW_LENS: [i32; 4] = [14, 12, 11, 10];
    let new_r = (r + dr).clamp(0, ROW_LENS.len() as i32 - 1);
    let max_c = ROW_LENS[new_r as usize] - 1;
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
                .filter(|c| (c.y - (y as f32 * ROW_HEIGHT + KEY_GAP * 0.5)).abs() < 0.01)
                .last()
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
}
