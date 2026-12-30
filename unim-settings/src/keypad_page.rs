//! 「자판」: 숫자패드로 쓰는 키패드 자판(천지인·나랏글·스카이)과 영문 배열

use std::cell::RefCell;

use slint::{ComponentHandle, SharedString};
use unim::config::{EngineConfig, KeypadArrangement};
use unim::keystroke::profile::keypad_english;
use unim::keystroke::profile::{PadPos, ProfileRegistry};

use super::{SettingsWindow, Tr, string_model};

/// 자동 확정 시간의 고를 값(밀리초). 설정 파일에 다른 값이 있으면 뒤에 덧붙인다.
const TIMEOUTS: [u16; 6] = [0, 500, 1000, 1500, 2000, 3000];

thread_local! {
    /// 콤보 차례의 자판 이름(첫 칸은 끔 = 빈 글)과 시간.
    static CHOICES: RefCell<(Vec<String>, Vec<u16>)> = const { RefCell::new((Vec::new(), Vec::new())) };
}

fn index_of<T: PartialEq>(all: &[T], v: &T) -> i32 {
    all.iter().position(|x| x == v).and_then(|i| i32::try_from(i).ok()).unwrap_or(0)
}

fn pick<T: Clone>(all: &[T], index: i32) -> Option<T> {
    usize::try_from(index).ok().and_then(|i| all.get(i)).cloned()
}

/// 카드의 목록과 지금 값을 채운다.
pub(super) fn push_keypad_to_ui(ui: &SettingsWindow, e: &EngineConfig) {
    // 단축키로 꺼 두었으면 한글·영문 모두 꺼진 것으로 보인다. 골라 둔 자판은 설정에 남는다.
    let (k, layout) = (&e.korean, e.keypad_layout().to_string());
    let tr = ui.global::<Tr>();
    let reg = ProfileRegistry::new();
    let mut names = vec![String::new()];
    names.extend(reg.keypad_names());
    // 지금 고른 자판의 파일이 없어졌어도 목록에 남겨, 다른 값을 저장할 때 설정이 바뀌지 않게 한다.
    if !names.contains(&layout) {
        names.push(layout.clone());
    }
    let mut times = TIMEOUTS.to_vec();
    if !times.contains(&k.keypad_repeat_timeout_ms) {
        times.push(k.keypad_repeat_timeout_ms);
    }
    ui.set_keypad_options(string_model(
        names
            .iter()
            .map(|n| {
                if n.is_empty() {
                    return tr.get_keypad_off();
                }
                match reg.find_keypad(n).map(|p| p.display_name("ko")) {
                    Some(d) if d != *n => format!("{d} ({n})").into(),
                    _ => n.as_str().into(),
                }
            })
            .collect(),
    ));
    ui.set_keypad_arrangement_options(string_model(
        KeypadArrangement::all()
            .iter()
            .map(|a| match a {
                KeypadArrangement::Position => tr.get_keypad_by_position(),
                KeypadArrangement::Digit => tr.get_keypad_by_digit(),
            })
            .collect(),
    ));
    ui.set_keypad_repeat_options(string_model(
        times
            .iter()
            .map(|ms| match ms {
                0 => tr.get_keypad_repeat_off(),
                ms => tr.invoke_keypad_seconds(format!("{}", f32::from(*ms) / 1000.0).into()),
            })
            .collect(),
    ));
    ui.set_keypad_index(index_of(&names, &layout));
    ui.set_keypad_arrangement_index(index_of(KeypadArrangement::all(), &k.keypad_arrangement));
    ui.set_keypad_repeat_index(index_of(&times, &k.keypad_repeat_timeout_ms));
    ui.set_english_keypad(e.english_keypad());
    ui.set_keypad_popup(k.keypad_popup);
    ui.set_keypad_popup_opacity(k.keypad_popup_opacity.into());
    CHOICES.with(|c| *c.borrow_mut() = (names, times));
    push_figure(ui, &reg, e);
}

/// 숫자패드 그림의 글(위에서 아래로, 왼쪽에서 오른쪽으로 12칸).
fn push_figure(ui: &SettingsWindow, reg: &ProfileRegistry, e: &EngineConfig) {
    let labels: Vec<SharedString> = reg
        .find_keypad(e.keypad_layout())
        .map(|p| figure_positions(e.korean.keypad_arrangement).map(|pos| p.label(pos).into()).collect())
        .unwrap_or_default();
    ui.set_keypad_figure(string_model(labels));
    let tr = ui.global::<Tr>();
    let latin = |pos| match keypad_english::label(pos) {
        "" => tr.get_keypad_space(),
        l => l.into(),
    };
    ui.set_english_keypad_figure(string_model(figure_positions(e.korean.keypad_arrangement).map(latin).collect()));
}

/// 숫자패드에 보이는 차례(7·8·9, 4·5·6, 1·2·3, 0·.·*)로 늘어놓은 자판의 자리.
fn figure_positions(a: KeypadArrangement) -> impl Iterator<Item = PadPos> {
    PadPos::all().map(move |p| match (p.row, p.col, a) {
        (3, col, _) => PadPos { row: 3, col: (col + 1) % 3 },
        (row, col, KeypadArrangement::Position) => PadPos { row, col },
        (row, col, KeypadArrangement::Digit) => PadPos { row: 2 - row, col },
    })
}

/// 화면에서 고른 값을 설정에 옮긴다.
pub(super) fn pull_keypad_from_ui(ui: &SettingsWindow, e: &mut EngineConfig) {
    CHOICES.with(|c| {
        let (names, times) = &*c.borrow();
        // 꺼 둔 것을 하나만 켜도 나머지는 화면에 보이던 대로(꺼진 채로) 둔다.
        let layout = pick(names, ui.get_keypad_index()).unwrap_or_else(|| e.keypad_layout().to_string());
        let latin = ui.get_english_keypad();
        if layout != e.keypad_layout() || latin != e.english_keypad() {
            e.set_keypad_layout(&layout);
            e.set_english_keypad(latin);
        }
        if let Some(ms) = pick(times, ui.get_keypad_repeat_index()) {
            e.korean.keypad_repeat_timeout_ms = ms;
        }
    });
    let k = &mut e.korean;
    if let Some(a) = pick(KeypadArrangement::all(), ui.get_keypad_arrangement_index()) {
        k.keypad_arrangement = a;
    }
    k.keypad_popup = ui.get_keypad_popup();
    k.keypad_popup_opacity = u8::try_from(unim_num::f32_to_i32(ui.get_keypad_popup_opacity().round())).unwrap_or(100).clamp(50, 100);
    push_figure(ui, &ProfileRegistry::new(), e);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn figure_follows_the_numeric_keypad() {
        let reg = ProfileRegistry::with_user_dir(std::env::temp_dir().join("unim-no-such-dir"));
        let p = reg.find_keypad("ko_pad_cheonjiin").unwrap();
        let row = |a, from: usize| -> Vec<String> {
            figure_positions(a).skip(from).take(3).map(|x| p.label(x)).collect()
        };
        assert_eq!(row(KeypadArrangement::Position, 0), ["ㅣ", "ㆍ", "ㅡ"]);
        assert_eq!(row(KeypadArrangement::Digit, 6), ["ㅣ", "ㆍ", "ㅡ"]);
        // 아랫줄은 0, ., * 차례다.
        assert_eq!(row(KeypadArrangement::Position, 9), ["ㅇㅁ", ".,?!", "漢"]);
    }
}
