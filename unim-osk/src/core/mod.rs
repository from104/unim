//! 화면·운영체제와 떨어진 순수 부분. 시간은 모두 부르는 쪽이 넘기는 밀리초다.

pub mod board;
pub mod modifier;
pub mod num_lock;
pub mod pointer;
pub mod real_keys;
pub mod scan;

/// 단조 시계의 밀리초.
pub type Ms = u64;

/// 보낼 글쇠 하나(evdev 번호).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct KeyEvent {
    pub code: u16,
    pub down: bool,
}

/// 한 번에 이어서 보내는 글쇠 묶음.
pub type KeyBurst = Vec<KeyEvent>;

pub fn down(code: u16) -> KeyEvent {
    KeyEvent { code, down: true }
}

pub fn up(code: u16) -> KeyEvent {
    KeyEvent { code, down: false }
}
