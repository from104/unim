//! 글쇠에 적을 글자를 고르고 놓는다. 크기는 글자키 48px 에서 잰 값이다.
//!
//! 칠 때는 지금 들어갈 글자 하나를 한가운데 크게 적고 나머지는 귀퉁이에 작게 둔다. 배열만 볼 때는 넷을 다 적는다.

use crate::app::BASE_KEY;
use crate::CellView;
use crate::labels::{Face, pad_a11y_name};
use crate::settings::LabelMode;

// `CellView.style`. 화면(osk.slint)과 짝을 맞춘다.
pub const KEY: i32 = 0;
pub const FN: i32 = 1;
pub const GO: i32 = 2;
pub const TOOL: i32 = 3;
pub const TOOL_NARROW: i32 = 4;
pub const SEGMENT: i32 = 5;
pub const NAV: i32 = 6;
pub const LABEL: i32 = 7;
pub const VALUE: i32 = 8;
pub const SWITCH: i32 = 9;
pub const STEP: i32 = 10;
/// 안내 문구에 가려 그리지 않는 단추.
pub const COVERED: i32 = 11;

/// 영문 글자인가(대문자는 Shift 의 뜻이 뻔해 따로 적지 않는다).
fn is_letter(f: &Face) -> bool {
    f.en_lower.chars().next().is_some_and(char::is_alphabetic) && f.en_upper == f.en_lower.to_uppercase()
}

/// 칠 때의 글쇠.
pub fn typed(f: &Face, korean: bool, shift: bool, labels: LabelMode) -> CellView {
    let has_ko = !(f.ko_lower.is_empty() && f.ko_upper.is_empty());
    let hangul = has_ko && labels != LabelMode::English && (korean || labels == LabelMode::Korean);
    let letter = is_letter(f);
    let (lower, upper) = if hangul { (&f.ko_lower, &f.ko_upper) } else { (&f.en_lower, &f.en_upper) };
    let shifted = shift && !upper.is_empty();
    let main = if shifted { upper } else { lower };
    // Shift 를 걸었으면 윗글자가 가운데로 온다. 영문 대문자는 귀퉁이에 적지 않는다.
    let corner = if shifted || (!hangul && letter) { "" } else { upper.as_str() };
    let left = match (hangul && labels == LabelMode::Both, letter) {
        (false, _) => "",
        (true, true) => &f.en_upper,
        (true, false) => &f.en_lower,
    };
    let bare = corner.is_empty() && left.is_empty();
    CellView {
        style: KEY,
        main: main.into(),
        role: if !hangul { 0 } else if shifted { f.ko_upper_role } else { f.ko_lower_role },
        latin: !hangul,
        size: if !hangul { 18.0 } else if bare { 22.0 } else { 20.0 },
        weight: if hangul { 600 } else { 500 },
        drop: if bare { 0.0 } else if hangul { 6.0 } else { 4.0 },
        left: left.into(),
        right: corner.into(),
        ..CellView::default()
    }
}

/// 배열만 볼 때의 글쇠: 왼쪽 위 영문, 오른쪽 아래 한글, 오른쪽 위 Shift 를 건 글자.
pub fn all(f: &Face, shift: bool) -> CellView {
    let has_ko = !(f.ko_lower.is_empty() && f.ko_upper.is_empty());
    if !has_ko {
        return typed(f, false, shift, LabelMode::Both);
    }
    let shifted = shift && !f.ko_upper.is_empty();
    let (main, corner) = if shifted { (&f.ko_upper, &f.ko_lower) } else { (&f.ko_lower, &f.ko_upper) };
    CellView {
        style: KEY,
        spread: true,
        main: main.into(),
        role: if shifted { f.ko_upper_role } else { f.ko_lower_role },
        size: 19.0,
        weight: 700,
        left: if is_letter(f) || (shift && !f.en_upper.is_empty()) { &f.en_upper } else { &f.en_lower }.into(),
        right: corner.into(),
        ..CellView::default()
    }
}

/// 키패드 자판의 글쇠: 첫 글자를 크게, 거듭 누르면 나오는 글자를 작게. 자모가 아닌 말은 통째로 가운데 적는다.
pub fn pad(label: Option<String>, digit: &str, size: f32) -> CellView {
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
        name: pad_a11y_name(&label, digit).into(),
        main: main.into(),
        rest: rest.into(),
        left: digit.into(),
        size: if count == 1 || split { size } else if label.is_ascii() { size * 0.8 } else { size * 0.6 },
        weight: 700,
        drop: 5.0,
        ..CellView::default()
    }
}

/// 낱말로 적은 글쇠의 글자를 칸(폭은 글자키 배수)에 맞춘다. 넘치면 띄어쓰기에서 줄을 나누고, 그래도 넘치면 줄인다.
pub fn fit(v: &mut CellView, width: f32, scale: f32) {
    if v.style != FN || v.main.is_empty() {
        return;
    }
    let room = width * BASE_KEY - 10.0;
    let one = |c: char| match c {
        'm' | 'w' | 'M' | 'W' => 0.86,
        'A'..='Z' => 0.66,
        c if c.is_ascii() => 0.56,
        _ => 0.93,
    };
    let wide = |t: &str| t.chars().map(one).sum::<f32>() * v.size * scale;
    if wide(&v.main) <= room {
        return;
    }
    let longest = v.main.split(' ').map(wide).fold(0.0, f32::max);
    v.size *= (room / longest).min(1.0);
    v.main = v.main.replace(' ', "\n").into();
}

#[cfg(test)]
mod tests {
    use super::*;

    fn face(en: (&str, &str), ko: (&str, &str)) -> Face {
        Face {
            en_lower: en.0.into(),
            en_upper: en.1.into(),
            ko_lower: ko.0.into(),
            ko_upper: ko.1.into(),
            ..Face::default()
        }
    }

    /// 가운데의 큰 글자는 지금 누르면 들어갈 글자다.
    #[test]
    fn the_big_letter_is_the_one_that_will_be_typed() {
        let r = face(("r", "R"), ("ㄱ", "ㄲ"));
        let one = face(("1", "!"), ("", ""));
        let k = face(("k", "K"), ("ㅏ", ""));
        let cases = [
            (&r, true, false, LabelMode::Both, ["ㄱ", "R", "ㄲ"]),
            (&r, true, true, LabelMode::Both, ["ㄲ", "R", ""]),
            (&r, false, false, LabelMode::Both, ["r", "", ""]),
            (&r, false, true, LabelMode::Both, ["R", "", ""]),
            (&r, true, false, LabelMode::Korean, ["ㄱ", "", "ㄲ"]),
            (&r, true, false, LabelMode::English, ["r", "", ""]),
            (&k, true, true, LabelMode::Both, ["ㅏ", "K", ""]),
            (&one, true, false, LabelMode::Both, ["1", "", "!"]),
            (&one, true, true, LabelMode::Both, ["!", "", ""]),
        ];
        for (f, korean, shift, labels, want) in cases {
            let v = typed(f, korean, shift, labels);
            assert_eq!([v.main.as_str(), v.left.as_str(), v.right.as_str()], want, "{f:?} {korean} {shift}");
        }
        let v = all(&r, false);
        assert_eq!([v.main.as_str(), v.left.as_str(), v.right.as_str()], ["ㄱ", "R", "ㄲ"]);
    }

    #[test]
    fn words_never_break_in_the_middle() {
        let fitted = |text: &str, width, scale| {
            let mut v = CellView { style: FN, size: 13.0, main: text.into(), ..CellView::default() };
            fit(&mut v, width, scale);
            (v.main.to_string(), v.size)
        };
        assert_eq!(fitted("Pause", 1.0, 1.0), ("Pause".into(), 13.0));
        assert_eq!(fitted("다음 글자", 1.5, 1.0), ("다음 글자".into(), 13.0));
        assert_eq!(fitted("다음 글자", 1.5, 1.5), ("다음\n글자".into(), 13.0));
        let (text, size) = fitted("Pause", 1.0, 1.5);
        assert!(text == "Pause" && size < 13.0 && size * 1.5 > 13.0, "{size}");
    }

    #[test]
    fn pad_labels_split_only_jamo() {
        let parts = |l: &str| {
            let v = pad(Some(l.into()), "4", 24.0);
            (v.main.to_string(), v.rest.to_string())
        };
        assert_eq!(parts("ㄱㅋㄲ"), ("ㄱ".into(), "ㅋㄲ".into()));
        assert_eq!(parts("획추가"), ("획추가".into(), String::new()));
        assert_eq!(parts(".,?!"), (".,?!".into(), String::new()));
        assert_eq!(pad(None, "4", 24.0).main, "4");
    }
}
