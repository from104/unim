//! 글쇠와 도구 단추에 그리는 그림. 24×24 칸에 선으로 그리는 SVG 경로다.

use crate::core::board::Tool;

pub const BACK: &str = "M9 6h11v12H9l-6-6z M12.5 9.8l4.5 4.4 M17 9.8l-4.5 4.4";
pub const ENTER: &str = "M19 6v6a2 2 0 0 1-2 2H5 M9 10l-4 4 4 4";
pub const SHIFT: &str = "M12 4l8 8h-4.5v7h-7v-7H4z";
pub const TAB: &str = "M4 12h12 M12 7.5l4.5 4.5-4.5 4.5 M20 6v12";
pub const CAPS: &str = "M12 4l8 8h-4.5v3h-7v-3H4z M8.5 19h7";
pub const UP: &str = "M12 19V5 M6 11l6-6 6 6";
pub const DOWN: &str = "M12 5v14 M6 13l6 6 6-6";
pub const LEFT: &str = "M19 12H5 M11 6l-6 6 6 6";
pub const RIGHT: &str = "M5 12h14 M13 6l6 6-6 6";
pub const WIN: &str = "M4 4h7v7H4z M13 4h7v7h-7z M4 13h7v7H4z M13 13h7v7h-7z";
pub const MINUS: &str = "M6 12h12";
pub const PLUS: &str = "M6 12h12 M12 6v12";
pub const KEYS: &str = "M15 18l-6-6 6-6";
pub const CHEVRON: &str = "M6 9l6 6 6-6";
pub const CLOSE: &str = "M6 6l12 12 M18 6L6 18";
/// 숨긴 숫자패드 팝업의 단추.
pub const PAD: &str = "M5 4h14v16H5z M9 8v.01 M12 8v.01 M15 8v.01 M9 12v.01 M12 12v.01 M15 12v.01 M9 16h6";
pub const GRIP: &str = "M9 6v.01 M15 6v.01 M9 12v.01 M15 12v.01 M9 18v.01 M15 18v.01";

/// 글쇠 이름 대신 그림을 그리는 글쇠(evdev 번호).
#[must_use]
pub fn key(code: u16) -> &'static str {
    match code {
        14 => BACK,
        15 => TAB,
        28 | 96 => ENTER,
        58 => CAPS,
        103 => UP,
        105 => LEFT,
        106 => RIGHT,
        108 => DOWN,
        _ => "",
    }
}

#[must_use]
pub fn tool(t: Tool) -> &'static str {
    match t {
        Tool::Move => GRIP,
        Tool::NextBoard => "M3 7h18v11H3z M7 11v.01 M12 11v.01 M17 11v.01 M8 14.5h8",
        Tool::ViewOnly => {
            "M2.5 12S6 5.5 12 5.5 21.5 12 21.5 12 18 18.5 12 18.5 2.5 12 2.5 12z M12 9.2a2.8 2.8 0 1 0 0 5.6 2.8 2.8 0 0 0 0-5.6"
        }
        Tool::Turn => "M19 12a7 7 0 1 1-2-4.900 M17.5 3v4.500H13",
        Tool::Fade => "M12 4a8 8 0 1 0 0 16z M15.5 5v14 M19 8.5v7",
        Tool::PassThrough => "M5 4l6 15 2.2-6L19 11z M16 16l4 4",
        Tool::RestDwell => "M9 5v14 M15 5v14",
        Tool::Settings => {
            "M4 7h9 M17 7h3 M4 17h3 M11 17h9 M15 4.8a2.2 2.2 0 1 0 0 4.4 2.2 2.2 0 0 0 0-4.4 M9 14.8a2.2 2.2 0 1 0 0 4.4 2.2 2.2 0 0 0 0-4.4"
        }
        Tool::Hide => CLOSE,
    }
}
