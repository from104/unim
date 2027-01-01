//! 앱 바깥에서 오는 일: 보이기·숨기기 명령, 한/영 상태, 자판 변경, 화면 잠금, 게임패드.
//!
//! 바깥에서 받는 명령은 보이기·숨기기·바꾸기 셋뿐이다. 글쇠를 넣으라는 명령은 없다.

use std::cell::RefCell;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use crate::core::real_keys::Stroke;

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
    /// `NumLock` 이 켜지거나 꺼졌다(숫자패드 팝업만 본다).
    NumLock(bool),
    /// 실제 키보드의 글쇠(evdev 번호). 비밀번호 칸의 것은 오지 않는다.
    RealKey(u16, Stroke),
    /// 스위치(0 첫째, 1 둘째)를 눌렀다.
    Switch(u8),
    /// 글쇠를 보내는 길이 끊겼다.
    SendFailed,
    Quit,
}

/// `NumLock` 을 들여다보는 간격. 두 번 빠르게 눌러도 놓치지 않을 만큼 짧다.
const NUM_LOCK_POLL: Duration = Duration::from_millis(40);
/// 팝업이 뜰 일이 없을 때의 간격.
const NUM_LOCK_IDLE: Duration = Duration::from_millis(500);
static NUM_LOCK_MATTERS: AtomicBool = AtomicBool::new(false);

/// 지금 `NumLock` 을 촘촘히 봐야 하는가.
pub fn num_lock_matters(yes: bool) {
    NUM_LOCK_MATTERS.store(yes, Ordering::Relaxed);
}

/// `NumLock` 상태를 따라간다. 글쇠를 엿듣지 않고 켜짐·꺼짐만 읽는다.
pub fn watch_num_lock() {
    std::thread::spawn(|| {
        let Some(mut read) = num_lock_reader() else { return };
        let mut last = None;
        loop {
            let on = read();
            if on.is_some() && on != last {
                last = on;
                post(Event::NumLock(on == Some(true)));
            }
            std::thread::sleep(if NUM_LOCK_MATTERS.load(Ordering::Relaxed) { NUM_LOCK_POLL } else { NUM_LOCK_IDLE });
        }
    });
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

/// 설정 파일이 바뀐 때. 팝업은 화면 키보드의 설정(색·크기)도 따른다.
fn config_stamp() -> [Option<std::time::SystemTime>; 2] {
    let stamp = |name| {
        let path = unim::paths::config_dir()?.join("unim").join(name);
        std::fs::metadata(path).ok()?.modified().ok()
    };
    [stamp("config.json"), stamp("osk.json").filter(|_| crate::is_pad())]
}
