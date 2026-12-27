//! 키보드 그림(106키) 모델 — 키 배치·라벨·히트맵 단계.
//!
//! GTK 판 키보드 위젯(옛 `unim_keymap_common::keyboard_view::KeyboardView`)의 배치·라벨·히트맵 규칙을 그대로
//! 옮겼다. 그리기는 ui/app.slint 의 `KeyboardPicture` 가 한다. 키는 winit 물리 키 코드로
//! 찾으므로 OS 자판 배열과 무관하게 같은 자리가 반짝인다.

use std::collections::HashMap;

use i_slint_backend_winit::winit::keyboard::KeyCode;
use unim::keystroke::profile::LayoutProfile;
use unim_keymap_common::board::{self, jamo_display, BoardKey, ROLE_NONE};

/// 한 셀의 시도/오타 통계 — 히트맵 입력.
#[derive(Debug, Default, Clone, Copy)]
pub struct KeyStat {
    pub attempts: u32,
    pub errors: u32,
}

use crate::practice_engine::qwerty_position;
use crate::KeyCell;

// 자판 카드가 창 본문 폭(924px)을 채운다: 그림 폭 892px ÷ 15u.
const UNIT: f32 = 892.0 / 15.0;
const ROW_HEIGHT: f32 = 54.0;
const KEY_GAP: f32 = 5.0;
const HEAT_LEVELS: usize = 5;

/// winit 물리 키의 evdev 번호(공용 배치표의 글쇠 번호). 그림에 없는 키는 `None`.
fn evdev_of(code: KeyCode) -> Option<u16> {
    use KeyCode as K;
    Some(match code {
        K::Backquote => 41,
        K::Digit1 => 2,
        K::Digit2 => 3,
        K::Digit3 => 4,
        K::Digit4 => 5,
        K::Digit5 => 6,
        K::Digit6 => 7,
        K::Digit7 => 8,
        K::Digit8 => 9,
        K::Digit9 => 10,
        K::Digit0 => 11,
        K::Minus => 12,
        K::Equal => 13,
        K::KeyQ => 16,
        K::KeyW => 17,
        K::KeyE => 18,
        K::KeyR => 19,
        K::KeyT => 20,
        K::KeyY => 21,
        K::KeyU => 22,
        K::KeyI => 23,
        K::KeyO => 24,
        K::KeyP => 25,
        K::BracketLeft => 26,
        K::BracketRight => 27,
        K::Backslash => 43,
        K::KeyA => 30,
        K::KeyS => 31,
        K::KeyD => 32,
        K::KeyF => 33,
        K::KeyG => 34,
        K::KeyH => 35,
        K::KeyJ => 36,
        K::KeyK => 37,
        K::KeyL => 38,
        K::Semicolon => 39,
        K::Quote => 40,
        K::KeyZ => 44,
        K::KeyX => 45,
        K::KeyC => 46,
        K::KeyV => 47,
        K::KeyB => 48,
        K::KeyN => 49,
        K::KeyM => 50,
        K::Comma => 51,
        K::Period => 52,
        K::Slash => 53,
        K::Backspace => 14,
        K::Tab => 15,
        K::CapsLock => 58,
        K::Enter => 28,
        K::ShiftLeft => 42,
        K::ShiftRight => 54,
        K::ControlLeft => 29,
        K::SuperLeft => 125,
        K::AltLeft => 56,
        K::Lang2 => 123,
        K::Space => 57,
        K::Lang1 => 122,
        K::AltRight => 100,
        K::ContextMenu => 127,
        K::ControlRight => 97,
        _ => return None,
    })
}

/// 그림 하나 — 모델 행과 물리 키·(행, 열) 칸 찾기표.
pub struct Keyboard {
    pub cells: Vec<KeyCell>,
    base_a11y: Vec<slint::SharedString>,
    by_code: HashMap<u16, usize>,
    by_cell: HashMap<(u8, u8), usize>,
}

impl Keyboard {
    pub fn new(ko: Option<&LayoutProfile>, en: Option<&LayoutProfile>) -> Self {
        let mut cells = Vec::new();
        let mut by_code = HashMap::new();
        let mut by_cell = HashMap::new();
        for (r, row) in board::ROWS.iter().enumerate() {
            let mut x = 0.0_f32;
            let y = unim_num::usize_to_f32(r) * ROW_HEIGHT;
            for key in *row {
                let idx = cells.len();
                cells.push(build_cell(key, ko, en, x, y));
                by_code.insert(key.evdev, idx);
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
        self.by_code.get(&evdev_of(code)?).copied()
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
fn is_home_bump(key: &BoardKey) -> bool {
    matches!(key.ascii, Some(b'f' | b'j'))
}

#[allow(clippy::many_single_char_names, reason = "좌표·크기(x·y·w·h)와 짧은 수식 변수는 관례 이름이 더 읽기 쉽다")]
fn build_cell(
    key: &BoardKey,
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
            board::SPECIAL_HANJA => rust_i18n::t!("kbv_key_hanja").to_string(),
            board::SPECIAL_HANGUL => rust_i18n::t!("kbv_key_hangul").to_string(),
            other => other.to_string(),
        };
        cell.a11y = text.clone().into();
        cell.special = text.into();
        return cell;
    }
    let pos = key.ascii.and_then(qwerty_position);
    let (el, eu) = match en {
        Some(p) if pos.is_some() => board::profile_labels(p, key),
        _ => (key.eng_lower.to_string(), key.eng_upper.to_string()),
    };
    let (hl, hu) = ko.map(|p| board::profile_labels(p, key)).unwrap_or_default();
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

#[cfg(test)]
mod tests {
    use super::*;

    fn st(attempts: u32, errors: u32) -> KeyStat {
        KeyStat { attempts, errors }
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
