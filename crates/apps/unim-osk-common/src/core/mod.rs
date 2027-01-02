//! 화면·운영체제와 떨어진 순수 부분. 시간은 모두 부르는 쪽이 넘기는 밀리초다.

pub mod board;
pub mod modifier;
pub mod pointer;
pub mod real_keys;
pub mod scan;

/// 단조 시계의 밀리초.
pub type Ms = u64;

/// 누름을 알리는 강조·번쩍임이 남는 시간.
pub const FLASH_MS: Ms = 120;
/// 이보다 많이 움직이면 누름이 아니라 끌기다(논리 픽셀).
pub const DRAG_START: f32 = 8.0;

/// 보낼 글쇠 하나(evdev 번호).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct KeyEvent {
    pub code: u16,
    pub down: bool,
}

/// 한 번에 이어서 보내는 글쇠 묶음.
pub type KeyBurst = Vec<KeyEvent>;

#[must_use]
pub fn down(code: u16) -> KeyEvent {
    KeyEvent { code, down: true }
}

#[must_use]
pub fn up(code: u16) -> KeyEvent {
    KeyEvent { code, down: false }
}
