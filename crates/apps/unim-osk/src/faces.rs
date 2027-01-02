//! 글쇠에 적을 글자를 고르고 놓는다. 크기는 글자키 48px 에서 잰 값이다.
//!
//! 칠 때는 지금 들어갈 글자 하나를 한가운데 크게 적고 나머지는 귀퉁이에 작게 둔다. 배열만 볼 때는 넷을 다 적는다.

use unim_osk_common::legend::{CellView, KEY};
use unim_osk_common::settings::LabelMode;

use crate::labels::Face;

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
}
