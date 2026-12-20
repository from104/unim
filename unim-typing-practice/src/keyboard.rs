//! 키보드 그림(106키) 모델 — 키 배치·라벨·히트맵 단계.
//!
//! GTK 판 키보드 위젯(옛 `unim_keymap_common::keyboard_view::KeyboardView`)의 배치·라벨·히트맵 규칙을 그대로
//! 옮겼다. 그리기는 ui/app.slint 의 `KeyboardPicture` 가 한다. 키는 winit 물리 키 코드로
//! 찾으므로 OS 자판 배열과 무관하게 같은 자리가 반짝인다.

use std::collections::HashMap;

use i_slint_backend_winit::winit::keyboard::KeyCode;
use unim::keystroke::profile::LayoutProfile;
use unim::keystroke::profile::LayoutRows;

/// 한 셀의 시도/오타 통계 — 히트맵 입력.
#[derive(Debug, Default, Clone, Copy)]
pub struct KeyStat {
    pub attempts: u32,
    pub errors: u32,
}

/// LayoutRows 의 한 행에서 col 번째 라벨 (없으면 빈 문자열).
fn cell_label_at(rows: &LayoutRows, row: u8, col: u8) -> &str {
    let row_slice: &Vec<String> = match row {
        0 => &rows.row1,
        1 => &rows.row2,
        2 => &rows.row3,
        3 => &rows.row4,
        _ => return "",
    };
    row_slice.get(col as usize).map(|s| s.as_str()).unwrap_or("")
}

use crate::practice_engine::qwerty_position;
use crate::KeyCell;

// 자판 카드가 창 본문 폭(924px)을 채운다: 그림 폭 892px ÷ 15u.
const UNIT: f32 = 892.0 / 15.0;
const ROW_HEIGHT: f32 = 54.0;
const KEY_GAP: f32 = 5.0;
const HEAT_LEVELS: usize = 5;

struct KeyDef {
    code: Option<KeyCode>,
    eng_lower: &'static str,
    eng_upper: &'static str,
    width: f32,
    ascii: Option<u8>,
    special: Option<&'static str>,
}

const fn ch(code: KeyCode, lower: &'static str, upper: &'static str, ascii: u8) -> KeyDef {
    KeyDef { code: Some(code), eng_lower: lower, eng_upper: upper, width: 1.0, ascii: Some(ascii), special: None }
}

const fn sp(code: Option<KeyCode>, width: f32, name: &'static str) -> KeyDef {
    KeyDef { code, eng_lower: "", eng_upper: "", width, ascii: None, special: Some(name) }
}

fn layout() -> Vec<Vec<KeyDef>> {
    use KeyCode as K;
    vec![
        vec![
            ch(K::Backquote, "`", "~", b'`'),
            ch(K::Digit1, "1", "!", b'1'),
            ch(K::Digit2, "2", "@", b'2'),
            ch(K::Digit3, "3", "#", b'3'),
            ch(K::Digit4, "4", "$", b'4'),
            ch(K::Digit5, "5", "%", b'5'),
            ch(K::Digit6, "6", "^", b'6'),
            ch(K::Digit7, "7", "&", b'7'),
            ch(K::Digit8, "8", "*", b'8'),
            ch(K::Digit9, "9", "(", b'9'),
            ch(K::Digit0, "0", ")", b'0'),
            ch(K::Minus, "-", "_", b'-'),
            ch(K::Equal, "=", "+", b'='),
            sp(Some(K::Backspace), 2.0, "Backspace"),
        ],
        vec![
            sp(Some(K::Tab), 1.5, "Tab"),
            ch(K::KeyQ, "q", "Q", b'q'),
            ch(K::KeyW, "w", "W", b'w'),
            ch(K::KeyE, "e", "E", b'e'),
            ch(K::KeyR, "r", "R", b'r'),
            ch(K::KeyT, "t", "T", b't'),
            ch(K::KeyY, "y", "Y", b'y'),
            ch(K::KeyU, "u", "U", b'u'),
            ch(K::KeyI, "i", "I", b'i'),
            ch(K::KeyO, "o", "O", b'o'),
            ch(K::KeyP, "p", "P", b'p'),
            ch(K::BracketLeft, "[", "{", b'['),
            ch(K::BracketRight, "]", "}", b']'),
            KeyDef { width: 1.5, ..ch(K::Backslash, "\\", "|", b'\\') },
        ],
        vec![
            sp(Some(K::CapsLock), 1.75, "Caps"),
            ch(K::KeyA, "a", "A", b'a'),
            ch(K::KeyS, "s", "S", b's'),
            ch(K::KeyD, "d", "D", b'd'),
            ch(K::KeyF, "f", "F", b'f'),
            ch(K::KeyG, "g", "G", b'g'),
            ch(K::KeyH, "h", "H", b'h'),
            ch(K::KeyJ, "j", "J", b'j'),
            ch(K::KeyK, "k", "K", b'k'),
            ch(K::KeyL, "l", "L", b'l'),
            ch(K::Semicolon, ";", ":", b';'),
            ch(K::Quote, "'", "\"", b'\''),
            sp(Some(K::Enter), 2.25, "Enter"),
        ],
        vec![
            sp(Some(K::ShiftLeft), 2.25, "Shift"),
            ch(K::KeyZ, "z", "Z", b'z'),
            ch(K::KeyX, "x", "X", b'x'),
            ch(K::KeyC, "c", "C", b'c'),
            ch(K::KeyV, "v", "V", b'v'),
            ch(K::KeyB, "b", "B", b'b'),
            ch(K::KeyN, "n", "N", b'n'),
            ch(K::KeyM, "m", "M", b'm'),
            ch(K::Comma, ",", "<", b','),
            ch(K::Period, ".", ">", b'.'),
            ch(K::Slash, "/", "?", b'/'),
            sp(Some(K::ShiftRight), 2.75, "Shift"),
        ],
        vec![
            sp(Some(K::ControlLeft), 1.5, "Ctrl"),
            sp(Some(K::SuperLeft), 1.25, "Meta"),
            sp(Some(K::AltLeft), 1.5, "Alt"),
            sp(Some(K::Lang2), 1.25, "@hanja"),
            sp(Some(K::Space), 4.0, "Space"),
            sp(Some(K::Lang1), 1.25, "@hangul"),
            sp(Some(K::AltRight), 1.5, "Alt"),
            sp(Some(K::ContextMenu), 1.25, "Menu"),
            sp(Some(K::ControlRight), 1.5, "Ctrl"),
        ],
    ]
}

/// 그림 하나 — 모델 행과 물리 키·(행, 열) 칸 찾기표.
pub struct Keyboard {
    pub cells: Vec<KeyCell>,
    base_a11y: Vec<slint::SharedString>,
    by_code: HashMap<KeyCode, usize>,
    by_cell: HashMap<(u8, u8), usize>,
}

impl Keyboard {
    pub fn new(ko: Option<&LayoutProfile>, en: Option<&LayoutProfile>) -> Self {
        let mut cells = Vec::new();
        let mut by_code = HashMap::new();
        let mut by_cell = HashMap::new();
        for (r, row) in layout().iter().enumerate() {
            let mut x = 0.0_f32;
            let y = r as f32 * ROW_HEIGHT;
            for key in row {
                let idx = cells.len();
                cells.push(build_cell(key, ko, en, x, y));
                if let Some(code) = key.code {
                    by_code.insert(code, idx);
                }
                if let Some(pos) = key.ascii.and_then(qwerty_position) {
                    by_cell.insert(pos, idx);
                }
                x += key.width * UNIT;
            }
        }
        let base_a11y = cells.iter().map(|c| c.a11y.clone()).collect();
        Self { cells, base_a11y, by_code, by_cell }
    }

    /// 물리 키의 칸 번호.
    pub fn index_of(&self, code: KeyCode) -> Option<usize> {
        self.by_code.get(&code).copied()
    }

    /// 히트맵(오류율 기준) 칠하기. 빈 표를 주면 지운다.
    pub fn set_heatmap(&mut self, stats: &HashMap<(u8, u8), KeyStat>) {
        let max_rate = stats.values().map(rate_of).fold(0.0_f64, f64::max);
        for (c, a) in self.cells.iter_mut().zip(&self.base_a11y) {
            c.heat = 0;
            c.badge = Default::default();
            c.a11y = a.clone();
        }
        for (pos, &idx) in &self.by_cell {
            let Some(stat) = stats.get(pos) else { continue };
            let Some(level) = heat_level(stat, max_rate) else { continue };
            let cell = &mut self.cells[idx];
            cell.heat = level as i32;
            cell.badge = format!("{:.0}%", rate_of(stat) * 100.0).into();
            let base = cell.a11y.to_string();
            let desc = rust_i18n::t!(
                "heatmap_cell_a11y",
                errors = stat.errors,
                attempts = stat.attempts
            );
            cell.a11y = format!("{base}, {desc}").into();
        }
    }
}

fn rate_of(s: &KeyStat) -> f64 {
    if s.attempts == 0 {
        0.0
    } else {
        (s.errors as f64 / s.attempts as f64).min(1.0)
    }
}

/// 오류율을 가장 높은 키 대비 5단계로 나눈다(오류 0이면 칠하지 않음).
fn heat_level(s: &KeyStat, max_rate: f64) -> Option<usize> {
    if s.errors == 0 || max_rate <= 0.0 {
        return None;
    }
    let ratio = rate_of(s) / max_rate;
    Some(((ratio * HEAT_LEVELS as f64).ceil() as usize).clamp(1, HEAT_LEVELS))
}

fn build_cell(
    key: &KeyDef,
    ko: Option<&LayoutProfile>,
    en: Option<&LayoutProfile>,
    x: f32,
    y: f32,
) -> KeyCell {
    let mut cell = KeyCell {
        x: x + KEY_GAP * 0.5,
        y: y + KEY_GAP * 0.5,
        w: key.width * UNIT - KEY_GAP,
        h: ROW_HEIGHT - KEY_GAP,
        ..Default::default()
    };
    if let Some(name) = key.special {
        let text = match name {
            "@hanja" => rust_i18n::t!("kbv_key_hanja").to_string(),
            "@hangul" => rust_i18n::t!("kbv_key_hangul").to_string(),
            other => other.to_string(),
        };
        cell.a11y = text.clone().into();
        cell.special = text.into();
        return cell;
    }
    let pos = key.ascii.and_then(qwerty_position);
    let (el, eu) = match (en, pos) {
        (Some(p), Some((r, c))) => (
            cell_label_at(&p.layout.lower, r, c).to_string(),
            cell_label_at(&p.layout.upper, r, c).to_string(),
        ),
        _ => (key.eng_lower.to_string(), key.eng_upper.to_string()),
    };
    let (hl, hu) = match (ko, pos) {
        (Some(p), Some((r, c))) => (
            cell_label_at(&p.layout.lower, r, c).to_string(),
            cell_label_at(&p.layout.upper, r, c).to_string(),
        ),
        _ => (String::new(), String::new()),
    };
    let eng = if eu.is_empty() { el.clone() } else { format!("{el} / {eu}") };
    cell.a11y = if hl.is_empty() && hu.is_empty() {
        eng.into()
    } else {
        let han = if hu.is_empty() { hl.clone() } else { format!("{hl} / {hu}") };
        format!("{eng}, {han}").into()
    };
    let (mut hl, mut hl_role) = jamo_display(&hl);
    let (mut hu, mut hu_role) = jamo_display(&hu);
    // 한글 쪽 라벨이 영문 쪽과 같은 기호면(숫자줄 Shift 등) 한 번만 그린다.
    if hu == eu {
        (hu, hu_role) = (String::new(), ROLE_NONE);
    }
    if hl == el {
        (hl, hl_role) = (String::new(), ROLE_NONE);
    }
    cell.el = el.into();
    cell.eu = eu.into();
    cell.hl = hl.into();
    cell.hu = hu.into();
    cell.hl_role = hl_role;
    cell.hu_role = hu_role;
    cell
}

/// 자모 역할: 키캡에서 글자를 놓는 높이를 정한다(초성은 위, 종성은 받침처럼 아래).
pub const ROLE_NONE: i32 = 0;
pub const ROLE_CHO: i32 = 1;
pub const ROLE_JUNG: i32 = 2;
pub const ROLE_JONG: i32 = 3;

const COMPAT_CHO: [char; 19] = [
    'ㄱ', 'ㄲ', 'ㄴ', 'ㄷ', 'ㄸ', 'ㄹ', 'ㅁ', 'ㅂ', 'ㅃ', 'ㅅ', 'ㅆ', 'ㅇ', 'ㅈ', 'ㅉ', 'ㅊ', 'ㅋ', 'ㅌ', 'ㅍ', 'ㅎ',
];
const COMPAT_JONG: [char; 27] = [
    'ㄱ', 'ㄲ', 'ㄳ', 'ㄴ', 'ㄵ', 'ㄶ', 'ㄷ', 'ㄹ', 'ㄺ', 'ㄻ', 'ㄼ', 'ㄽ', 'ㄾ', 'ㄿ', 'ㅀ', 'ㅁ', 'ㅂ', 'ㅄ', 'ㅅ',
    'ㅆ', 'ㅇ', 'ㅈ', 'ㅊ', 'ㅋ', 'ㅌ', 'ㅍ', 'ㅎ',
];

/// 자판 라벨 한 글자를 키캡에 그릴 글자와 자모 역할로 바꾼다.
/// 첫가끝 자모(U+1100~)는 글꼴마다 모양이 달라 호환 자모로 바꿔 그리고, 역할은 코드 범위로 정한다.
/// 호환 자음은 초성, 호환 모음은 중성으로 본다(세벌식 자판은 종성만 첫가끝으로 적는다).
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
        0x11A8..=0x11C2 => (conv(&COMPAT_JONG, 0x11A8).to_string(), ROLE_JONG),
        0x3131..=0x314E => (label.to_string(), ROLE_CHO),
        0x314F..=0x3163 => (label.to_string(), ROLE_JUNG),
        _ => (label.to_string(), ROLE_NONE),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn st(attempts: u32, errors: u32) -> KeyStat {
        KeyStat { attempts, errors }
    }

    #[test]
    fn layout_has_106_keys_and_letter_cells() {
        let kb = Keyboard::new(None, None);
        assert_eq!(kb.cells.len(), 14 + 14 + 13 + 12 + 9);
        assert!(kb.index_of(KeyCode::KeyQ).is_some());
        assert_eq!(kb.by_cell.len(), 13 + 13 + 11 + 10);
        // 한 줄 폭은 15u 를 넘지 않는다.
        for c in &kb.cells {
            assert!(c.x + c.w <= 15.0 * UNIT);
        }
    }

    #[test]
    fn jamo_roles_follow_code_points() {
        assert_eq!(jamo_display("ᇂ"), ("ㅎ".to_string(), ROLE_JONG));
        assert_eq!(jamo_display("ᆬ"), ("ㄵ".to_string(), ROLE_JONG));
        assert_eq!(jamo_display("ㄹ"), ("ㄹ".to_string(), ROLE_CHO));
        assert_eq!(jamo_display("ㅕ"), ("ㅕ".to_string(), ROLE_JUNG));
        assert_eq!(jamo_display("ᄀ"), ("ㄱ".to_string(), ROLE_CHO));
        assert_eq!(jamo_display(";"), (";".to_string(), ROLE_NONE));
        assert_eq!(jamo_display(""), (String::new(), ROLE_NONE));
    }

    #[test]
    fn rate_mode_surfaces_rarely_pressed_but_error_prone_keys() {
        // 1회 시도 1회 오류(100%)가 100회 시도 10회 오류(10%)보다 진하다.
        assert_eq!(heat_level(&st(1, 1), 1.0), Some(5));
        assert_eq!(heat_level(&st(100, 10), 1.0), Some(1));
        assert_eq!(heat_level(&st(10, 0), 1.0), None);
    }

    #[test]
    fn heatmap_marks_cells_and_clears() {
        let mut kb = Keyboard::new(None, None);
        let pos = qwerty_position(b'a').unwrap();
        let mut stats = HashMap::new();
        stats.insert(pos, st(4, 2));
        kb.set_heatmap(&stats);
        let idx = kb.index_of(KeyCode::KeyA).unwrap();
        assert_eq!(kb.cells[idx].heat, 5);
        assert_eq!(kb.cells[idx].badge.as_str(), "50%");
        kb.set_heatmap(&HashMap::new());
        assert_eq!(kb.cells[idx].heat, 0);
    }
}
