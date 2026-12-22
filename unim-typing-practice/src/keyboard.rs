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

/// `LayoutRows` 의 한 행에서 col 번째 라벨 (없으면 빈 문자열).
fn cell_label_at(rows: &LayoutRows, row: u8, col: u8) -> &str {
    let row_slice: &Vec<String> = match row {
        0 => &rows.row1,
        1 => &rows.row2,
        2 => &rows.row3,
        3 => &rows.row4,
        _ => return "",
    };
    row_slice.get(col as usize).map_or("", std::string::String::as_str)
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
            let y = unim_num::usize_to_f32(r) * ROW_HEIGHT;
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
        let max_rate = stats.values().map(|s| rate_of(*s)).fold(0.0_f64, f64::max);
        for (c, a) in self.cells.iter_mut().zip(&self.base_a11y) {
            c.heat = 0;
            c.badge = slint::SharedString::default();
            c.a11y = a.clone();
        }
        for (pos, &idx) in &self.by_cell {
            let Some(stat) = stats.get(pos) else { continue };
            let Some(level) = heat_level(*stat, max_rate) else { continue };
            let cell = &mut self.cells[idx];
            cell.heat = i32::try_from(level).unwrap_or(i32::MAX);
            cell.badge = format!("{:.0}%", rate_of(*stat) * 100.0).into();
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

impl Keyboard {
    /// 오류 수가 가장 많은 키(같으면 오류율이 높은 키)의 라벨과 오류 수. 오류가 없으면 `None`.
    /// 라벨은 영문 기본 글자, 없으면 한글 기본 글자.
    pub fn worst_key(&self, stats: &HashMap<(u8, u8), KeyStat>) -> Option<(String, u32)> {
        self.by_cell
            .iter()
            .filter_map(|(pos, &idx)| {
                let stat = stats.get(pos)?;
                (stat.errors > 0).then(|| (stat.errors, rate_of(*stat), idx))
            })
            .max_by(|a, b| a.0.cmp(&b.0).then(a.1.total_cmp(&b.1)).then(b.2.cmp(&a.2)))
            .map(|(errors, _, idx)| {
                let cell = &self.cells[idx];
                (worst_label(cell), errors)
            })
    }
}

/// 위 칸 라벨이 아래 칸과 같아 비워야 하는가.
fn same_layer_label(lower: &str, upper: &str) -> bool {
    !upper.is_empty() && upper == lower
}

/// 키 이름: 영문 라벨, 한글 라벨이 따로 있으면 "f(ㄹ)" 처럼 함께, 둘 다 비면 Shift 층 라벨.
fn worst_label(cell: &KeyCell) -> String {
    let pick = |lower: &slint::SharedString, upper: &slint::SharedString| {
        if lower.is_empty() { upper.to_string() } else { lower.to_string() }
    };
    let en = pick(&cell.el, &cell.eu);
    let ko = pick(&cell.hl, &cell.hu);
    if ko.is_empty() || ko == en {
        en
    } else if en.is_empty() {
        ko
    } else {
        format!("{en}({ko})")
    }
}

fn rate_of(s: KeyStat) -> f64 {
    if s.attempts == 0 {
        0.0
    } else {
        (f64::from(s.errors) / f64::from(s.attempts)).min(1.0)
    }
}

/// 오류율을 가장 높은 키 대비 5단계로 나눈다(오류 0이면 칠하지 않음).
fn heat_level(s: KeyStat, max_rate: f64) -> Option<usize> {
    if s.errors == 0 || max_rate <= 0.0 {
        return None;
    }
    let ratio = rate_of(s) / max_rate;
    Some(unim_num::f64_to_usize((ratio * unim_num::usize_to_f64(HEAT_LEVELS)).ceil()).clamp(1, HEAT_LEVELS))
}

/// 손가락 기준 돌기가 있는 물리 키(QWERTY 위치 F·J). 한글 두벌식의 ㄹ·ㅓ 자리이기도 하며,
/// 영문 자판이 Dvorak 등으로 바뀌어도 물리 위치는 그대로다.
fn is_home_bump(key: &KeyDef) -> bool {
    matches!(key.ascii, Some(b'f' | b'j'))
}

#[allow(clippy::many_single_char_names, reason = "좌표·크기(x·y·w·h)와 짧은 수식 변수는 관례 이름이 더 읽기 쉽다")]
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
        home: is_home_bump(key),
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
    let (mut hl, mut lower_role) = jamo_display(&hl);
    let (mut hu, mut upper_role) = jamo_display(&hu);
    // 한글 쪽 라벨이 영문 쪽과 같은 기호면(숫자줄 Shift 등) 한 번만 그린다.
    if hu == eu {
        (hu, upper_role) = (String::new(), ROLE_NONE);
    }
    if hl == el {
        (hl, lower_role) = (String::new(), ROLE_NONE);
    }
    // 한글 위·아래 칸이 같은 글자면(두벌식 ㅁ/ㅁ 등) 위 칸은 비운다(표시만).
    if same_layer_label(&hl, &hu) {
        (hu, upper_role) = (String::new(), ROLE_NONE);
    }
    cell.el = el.into();
    cell.eu = eu.into();
    cell.hl = hl.into();
    cell.hu = hu.into();
    cell.hl_role = lower_role;
    cell.hu_role = upper_role;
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
/// 자판 라벨 한 글자를 키캡에 그릴 글자와 자모 역할로 바꾼다.
/// 첫가끝 초성·중성(U+1100~)은 글꼴마다 모양이 달라 호환 자모로 바꿔 그린다. 종성(U+11A8~U+11C2)은 받침 모양 그대로 그린다. 역할은 코드 범위로 정한다.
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
        // 종성은 호환 자모로 바꾸지 않고 첫가끝 종성 글자(받침 모양 글리프) 그대로 그린다.
        0x11A8..=0x11C2 => (label.to_string(), ROLE_JONG),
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
    fn home_bump_only_on_physical_f_and_j() {
        let kb = Keyboard::new(None, None);
        let homes: Vec<&str> = kb.cells.iter().filter(|c| c.home).map(|c| c.el.as_str()).collect();
        assert_eq!(homes, ["f", "j"]);
        // 특수 키(Shift·Space 등)에는 돌기가 없다.
        assert!(kb.cells.iter().filter(|c| !c.special.is_empty()).all(|c| !c.home));
    }

    #[test]
    fn jamo_roles_follow_code_points() {
        // 종성은 첫가끝 종성 글자 그대로(호환 자모로 바꾸지 않는다).
        assert_eq!(jamo_display("ᇂ"), ("ᇂ".to_string(), ROLE_JONG));
        assert_eq!(jamo_display("ᆬ"), ("ᆬ".to_string(), ROLE_JONG));
        assert_eq!(jamo_display("\u{11A8}"), ("\u{11A8}".to_string(), ROLE_JONG));
        assert_eq!(jamo_display("\u{11C2}"), ("\u{11C2}".to_string(), ROLE_JONG));
        assert_eq!(jamo_display("ㄹ"), ("ㄹ".to_string(), ROLE_CHO));
        assert_eq!(jamo_display("ㅕ"), ("ㅕ".to_string(), ROLE_JUNG));
        assert_eq!(jamo_display("ᄀ"), ("ㄱ".to_string(), ROLE_CHO));
        assert_eq!(jamo_display(";"), (";".to_string(), ROLE_NONE));
        assert_eq!(jamo_display(""), (String::new(), ROLE_NONE));
    }

    #[test]
    fn rate_mode_surfaces_rarely_pressed_but_error_prone_keys() {
        // 1회 시도 1회 오류(100%)가 100회 시도 10회 오류(10%)보다 진하다.
        assert_eq!(heat_level(st(1, 1), 1.0), Some(5));
        assert_eq!(heat_level(st(100, 10), 1.0), Some(1));
        assert_eq!(heat_level(st(10, 0), 1.0), None);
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

    #[test]
    fn worst_key_picks_most_errors() {
        let kb = Keyboard::new(None, None);
        let mut stats = HashMap::new();
        stats.insert(qwerty_position(b'a').unwrap(), st(100, 10));
        stats.insert(qwerty_position(b's').unwrap(), st(2, 1));
        stats.insert(qwerty_position(b'd').unwrap(), st(5, 0));
        // 많이 틀린 키는 오류 횟수가 기준(오류율이 더 높은 s 가 아니라 a).
        assert_eq!(kb.worst_key(&stats), Some(("a".to_string(), 10)));
        assert_eq!(kb.worst_key(&HashMap::new()), None);
    }

    #[test]
    fn worst_key_breaks_ties_by_rate_then_position() {
        let kb = Keyboard::new(None, None);
        let mut stats = HashMap::new();
        stats.insert(qwerty_position(b'a').unwrap(), st(100, 5));
        stats.insert(qwerty_position(b's').unwrap(), st(10, 5));
        assert_eq!(kb.worst_key(&stats), Some(("s".to_string(), 5)), "오류 수가 같으면 오류율이 높은 키");
    }

    #[test]
    fn upper_label_blank_only_when_same_as_lower() {
        assert!(same_layer_label("ㅁ", "ㅁ"), "두벌식 ㅁ/ㅁ");
        assert!(!same_layer_label("ㅂ", "ㅃ"));
        assert!(!same_layer_label("ㅁ", ""), "이미 빈 위 칸");
        assert!(!same_layer_label("", "ㅃ"));
    }

    #[test]
    fn worst_label_shows_both_layers_and_falls_back() {
        let mut c = KeyCell {
            el: "f".into(),
            hl: "ㄹ".into(),
            ..Default::default()
        };
        assert_eq!(worst_label(&c), "f(ㄹ)");
        c.hl = "f".into();
        assert_eq!(worst_label(&c), "f", "한글 라벨이 영문과 같으면 한 번만");
        c.el = "".into();
        c.eu = "F".into();
        c.hl = "".into();
        assert_eq!(worst_label(&c), "F", "기본 층이 비면 Shift 층 라벨");
        c.eu = "".into();
        c.hu = "ㅃ".into();
        assert_eq!(worst_label(&c), "ㅃ");
    }
}
