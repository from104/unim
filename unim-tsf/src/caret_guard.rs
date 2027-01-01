//! 앱의 글을 읽을 수 없는 칸에서 "캐럿이 옮겨졌을 수 있다" 를 알아채는 감시.
//!
//! CUAS(IMM32) 문서는 확정된 글을 보여 주지 않아 상용구 교체 전에 문서와 대조할 수 없다. 대신
//! 엔진이 기억한 꼬리를 믿는데, 그 기억은 캐럿이 그대로일 때만 맞다. 앱이 처리한 키는
//! `OnTestKeyDown` 이, 조합 중 클릭은 `OnCompositionTerminated` 가 알려 주지만 조합이 없을 때의
//! 클릭은 TSF 가 알려 주지 않는다. 그래서 키마다 직전 키 뒤에 포인터가 움직였는지, 버튼이
//! 눌렸는지, 포커스 창이 바뀌었는지 본다. 하나라도 그렇다면 꼬리를 버린다.
//!
//! 메시지 훅(`SetWindowsHookEx`)은 일부러 쓰지 않는다. 모든 앱에 실리는 서명 없는 DLL 이 훅 API 를
//! 가져오면 백신이 오탐하기 쉽다(Defender `*.B!ml` 오탐 이력, 문제 해결 문서 §4-W).
//! 훅이 꼭 필요한 일은 필요할 때만 불러오는 별도 DLL 에 둔다(`char_hook.rs`).
//! `GetAsyncKeyState` 의 "직전 호출 뒤 눌림" 비트는 다른 프로그램이 먼저 읽으면 사라질 수 있어
//! 포인터 이동과 함께 본다. 둘 다 놓치려면 포인터를 전혀 움직이지 않고 클릭해야 한다.

use std::cell::Cell;

use windows::Win32::Foundation::POINT;
use windows::Win32::System::SystemInformation::GetTickCount;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetAsyncKeyState, GetFocus, VK_LBUTTON, VK_MBUTTON, VK_RBUTTON, VK_XBUTTON1, VK_XBUTTON2,
};
use windows::Win32::UI::WindowsAndMessaging::{GetCursorPos, GetMessageTime};

use crate::snippet_gate::{
    is_excluded_legacy_class, pointer_moved, still_suspect, KeyPace, TailCheck,
};

thread_local! {
    /// 마지막 확인 뒤 버튼이 눌렸는가.
    static PRESSED: Cell<bool> = const { Cell::new(false) };
    /// 마지막 확인 때의 포인터 위치.
    static POINTER: Cell<Option<(i32, i32)>> = const { Cell::new(None) };
    /// 마지막 확인 때의 포커스 창.
    static FOCUS: Cell<isize> = const { Cell::new(0) };
    /// 마지막으로 이동을 알아챈 시각. 이보다 먼저 누른 키는 계속 의심한다.
    static NOTICED: Cell<Option<u32>> = const { Cell::new(None) };
    /// 이어 친 키의 간격(트리거 시간 제한).
    static PACE: Cell<KeyPace> = const { Cell::new(KeyPace::NEW) };
}

/// 마우스 버튼이 물리적으로 눌려 있는가. 지난 호출 뒤 눌렸던 것도 `take_moved` 가 보게 적어 둔다 —
/// 읽으면 사라지는 비트라 이 DLL 의 버튼 조회는 모두 이 함수를 거친다.
pub fn mouse_down_now() -> bool {
    let mut down = false;
    for vk in [VK_LBUTTON, VK_RBUTTON, VK_MBUTTON, VK_XBUTTON1, VK_XBUTTON2] {
        let state = unsafe { GetAsyncKeyState(i32::from(vk.0)) }.cast_unsigned();
        down |= state & 0x8000 != 0;
        if state & 0x8001 != 0 {
            PRESSED.with(|p| p.set(true));
        }
    }
    down
}

/// 마지막 확인 뒤 캐럿이 옮겨졌을 수 있는가. 값은 비운다. 확인할 수 없으면 옮겨진 것으로 본다.
pub fn take_moved() -> bool {
    mouse_down_now();
    let pressed = PRESSED.with(|p| p.replace(false));
    let focus = unsafe { GetFocus() }.0 as isize;
    let refocused = FOCUS.with(|f| f.replace(focus)) != focus;
    let mut pt = POINT::default();
    let now = unsafe { GetCursorPos(&raw mut pt) }.is_ok().then_some((pt.x, pt.y));
    let moved = pointer_moved(POINTER.with(|p| p.replace(now)), now);
    if pressed || refocused || moved {
        NOTICED.with(|n| n.set(Some(unsafe { GetTickCount() })));
        return true;
    }
    let key_ms = unsafe { GetMessageTime() }.cast_unsigned();
    let suspect = NOTICED.with(Cell::get).is_some_and(|at| {
        still_suspect(key_ms, unsafe { GetTickCount() }, at, foreground_is_terminal())
    });
    if !suspect {
        NOTICED.with(|n| n.set(None));
    }
    suspect
}

/// 상용구 교체 전 확인 방법. 글을 보여 주지 않는 CUAS 문서에서만 기억한 꼬리를 믿는다.
pub fn tail_check(known_cuas: bool) -> TailCheck {
    if known_cuas && !is_excluded_legacy_class(&crate::reconvert::window_class(unsafe { GetFocus() })) {
        TailCheck::TrustHidden
    } else {
        TailCheck::Document
    }
}

/// 앞 창이 터미널인가(`snippet_gate::is_terminal_class`).
pub fn foreground_is_terminal() -> bool {
    use windows::Win32::UI::WindowsAndMessaging::GetForegroundWindow;
    crate::snippet_gate::is_terminal_class(&crate::reconvert::window_class(unsafe { GetForegroundWindow() }))
}

/// 처리할 키(수정자 제외)의 시각을 적는다. 터미널은 메시지 시각이 하나 늦을 수 있어 처리한 시각을 쓴다.
/// 다른 앱은 누른 시각을 쓴다 — 앱이 멈췄다 밀린 키를 한꺼번에 처리해도 실제 간격으로 잰다.
pub fn note_key() {
    let now = if foreground_is_terminal() {
        unsafe { GetTickCount() }
    } else {
        unsafe { GetMessageTime() }.cast_unsigned()
    };
    PACE.with(|p| p.set(p.get().next(now)));
}

/// 지금 처리하는 글쇠를 가리키는 표. 한 글쇠가 `OnTestKeyDown`·`OnKeyDown` 으로 여러 번 와도 같다.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct KeyStamp {
    /// 메시지 시각. 15ms 안팎으로 뭉쳐 서로 다른 글쇠가 같을 수 있다.
    pub time: u32,
    /// 지금까지 뗀 글쇠 수. 시각이 같은 두 글쇠를 가른다.
    pub releases: u32,
    /// 누르고 있어 저절로 반복된 글쇠인가
    pub repeated: bool,
}

thread_local! {
    static KEY: Cell<KeyStamp> = const { Cell::new(KeyStamp { time: 0, releases: 0, repeated: false }) };
}

/// 글쇠를 눌렀다.
pub fn note_key_down(repeated: bool) {
    KEY.with(|k| k.set(KeyStamp { repeated, ..k.get() }));
}

/// 글쇠를 뗐다.
pub fn note_key_up() {
    KEY.with(|k| k.set(KeyStamp { releases: k.get().releases.wrapping_add(1), ..k.get() }));
}

pub fn key_stamp() -> KeyStamp {
    KeyStamp { time: unsafe { GetMessageTime() }.cast_unsigned(), ..KEY.with(Cell::get) }
}

/// 방금 친 트리거 `chars` 글자가 시간 제한 안에 이어졌는가.
pub fn trigger_in_time(chars: usize) -> bool {
    PACE.with(|p| p.get().trigger_in_time(chars))
}
