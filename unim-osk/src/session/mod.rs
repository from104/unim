//! 앱 바깥에서 오는 일: 보이기·숨기기 명령, 한/영 상태, 자판 변경, 화면 잠금, 게임패드.
//!
//! 바깥에서 받는 명령은 보이기·숨기기·바꾸기 셋뿐이다. 글쇠를 넣으라는 명령은 없다.

use std::cell::RefCell;

pub mod gamepad;

#[cfg(target_os = "linux")]
mod linux;
#[cfg(windows)]
mod win32;

#[cfg(target_os = "linux")]
pub use linux::*;
#[cfg(windows)]
pub use win32::*;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Command {
    Show,
    Hide,
    Toggle,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Event {
    Command(Command),
    /// 전역 한/영 상태(참 = 한글).
    Mode(bool),
    /// 자판이나 설정이 바뀌었을 수 있다.
    ConfigChanged,
    /// 글을 넣을 칸이 있는가. Windows 에는 알려 주는 쪽이 없다.
    #[cfg_attr(windows, allow(dead_code))]
    Target(bool),
    /// 화면이 잠겼다 — 눌러 둔 글쇠를 뗀다.
    Lock,
    Unlock,
    /// 스위치(0 첫째, 1 둘째)를 눌렀다.
    Switch(u8),
    /// 글쇠를 보내는 길이 끊겼다.
    SendFailed,
    Quit,
}

/// 사건 하나를 처리하는 쪽(앱).
type Handler = Box<dyn Fn(Event)>;

thread_local! {
    static HANDLER: RefCell<Option<Handler>> = const { RefCell::new(None) };
}

/// 화면 스레드에서 한 번 부른다.
pub fn set_handler(f: impl Fn(Event) + 'static) {
    HANDLER.set(Some(Box::new(f)));
}

/// 어느 스레드에서든 화면 스레드로 넘긴다.
pub fn post(event: Event) {
    let _ = slint::invoke_from_event_loop(move || {
        HANDLER.with_borrow(|h| {
            if let Some(h) = h {
                h(event);
            }
        });
    });
}
