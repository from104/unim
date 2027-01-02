//! 글쇠의 모습과 글자 맞추기. 크기는 글자키 48px 에서 잰 값이다.

use slint::SharedString;

/// 글자키 한 칸의 본디 크기(논리 픽셀).
pub const BASE_KEY: f32 = 48.0;

/// 글쇠 하나의 모습. `ui/cell.slint` 의 `CellView` 와 칸이 같다. Slint 는 크레이트마다 타입을 따로 만들므로 여기서
/// 한 벌을 두고, 창은 [`slint_cell!`](crate::slint_cell) 로 자기 타입에 옮긴다.
#[allow(clippy::struct_excessive_bools, reason = "화면의 구조체를 그대로 옮긴 것이다")]
#[derive(Debug, Clone, Default, PartialEq)]
pub struct CellView {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
    pub style: i32,
    pub main: SharedString,
    pub rest: SharedString,
    pub latin: bool,
    pub size: f32,
    pub weight: i32,
    pub drop: f32,
    pub dim: bool,
    pub role: i32,
    pub left: SharedString,
    pub right: SharedString,
    pub spread: bool,
    pub sub: SharedString,
    pub icon: SharedString,
    pub split: i32,
    pub pressed: bool,
    pub active: bool,
    pub lit: bool,
    pub name: SharedString,
}

/// 창 크레이트의 Slint `CellView` 로 옮기는 `From` 을 만든다. 칸이 하나라도 어긋나면 컴파일되지 않는다.
#[macro_export]
macro_rules! slint_cell {
    ($target:ty) => {
        impl From<$crate::legend::CellView> for $target {
            fn from(v: $crate::legend::CellView) -> Self {
                let $crate::legend::CellView {
                    x, y, w, h, style, main, rest, latin, size, weight, drop, dim,
                    role, left, right, spread, sub, icon, split, pressed, active, lit, name,
                } = v;
                Self {
                    x, y, w, h, style, main, rest, latin, size, weight, drop, dim,
                    role, left, right, spread, sub, icon, split, pressed, active, lit, name,
                }
            }
        }
    };
}

// `CellView.style`. 화면(cell.slint)과 짝을 맞춘다.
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

/// 글의 대강의 폭(논리 픽셀). 단추의 폭을 정하는 데만 쓴다.
#[must_use]
pub fn text_width(text: &str, size: f32) -> f32 {
    text.chars().map(|c| if c.is_ascii() { if c == ' ' { 0.3 } else { 0.6 } } else { 0.93 }).sum::<f32>() * size
}

#[cfg(test)]
mod tests {
    use super::*;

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
}
