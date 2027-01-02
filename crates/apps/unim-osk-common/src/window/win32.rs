//! Windows 창. `WS_EX_NOACTIVATE` 와 `MA_NOACTIVATE` 로 누를 때도 앞 창의 포커스를 빼앗지 않는다.

use std::cell::RefCell;

use i_slint_backend_winit::winit::platform::windows::WindowAttributesExtWindows;
use i_slint_backend_winit::winit::raw_window_handle::{HasWindowHandle, RawWindowHandle};
use i_slint_backend_winit::winit::window::{Window, WindowAttributes};
use windows::Win32::Foundation::{COLORREF, HWND, LPARAM, LRESULT, POINT, WPARAM};
use windows::Win32::Graphics::Gdi::{
    GetMonitorInfoW, MONITOR_DEFAULTTONEAREST, MONITOR_DEFAULTTOPRIMARY, MONITORINFO, MonitorFromPoint,
    MonitorFromWindow,
};
use windows::Win32::System::RemoteDesktop::{NOTIFY_FOR_THIS_SESSION, WTSRegisterSessionNotification};
use windows::Win32::UI::HiDpi::{GetDpiForMonitor, MDT_EFFECTIVE_DPI};
use windows::Win32::UI::Input::KeyboardAndMouse::{HOT_KEY_MODIFIERS, MOD_NOREPEAT, RegisterHotKey, UnregisterHotKey};
use windows::Win32::UI::Shell::{DefSubclassProc, SetWindowSubclass};
use windows::Win32::UI::WindowsAndMessaging::{
    GWL_EXSTYLE, GWL_STYLE, GetWindowLongPtrW, HWND_TOPMOST, LWA_ALPHA, MA_NOACTIVATE, STYLESTRUCT,
    SWP_FRAMECHANGED, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SetLayeredWindowAttributes, SetWindowLongPtrW,
    SetWindowPos, WM_HOTKEY, WM_MOUSEACTIVATE, WM_STYLECHANGING, WM_WTSSESSION_CHANGE, WS_CAPTION, WS_EX_APPWINDOW,
    WS_EX_LAYERED, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_MAXIMIZEBOX, WS_MINIMIZEBOX, WS_POPUP,
    WS_SYSMENU, WS_THICKFRAME, WTS_SESSION_LOCK, WTS_SESSION_UNLOCK,
};

use super::Rect;
use crate::session::{self, Event};
use crate::settings::SwitchKey;

/// 다른 인스턴스가 이 창을 찾는 이름.
#[must_use]
pub fn class_name() -> &'static str {
    if crate::is_pad() { "UnimKeypadPopup" } else { "UnimScreenKeyboard" }
}
const HOTKEY_ID: i32 = 1;

thread_local! {
    static ON_HOTKEY: RefCell<Option<Box<dyn Fn()>>> = const { RefCell::new(None) };
}

#[must_use]
pub fn attributes(attrs: WindowAttributes) -> WindowAttributes {
    attrs.with_active(false).with_skip_taskbar(true).with_class_name(class_name())
}

fn hwnd(window: &Window) -> Option<HWND> {
    match window.window_handle().ok()?.as_raw() {
        RawWindowHandle::Win32(h) => Some(HWND(h.hwnd.get() as *mut core::ffi::c_void)),
        _ => None,
    }
}

const KEEP: u32 = WS_EX_NOACTIVATE.0 | WS_EX_TOPMOST.0 | WS_EX_TOOLWINDOW.0;

/// 제목 줄·테두리 스타일. 남아 있으면 DWM 이 그린 틀과 닫기 단추가 투명한 자리로 비친다.
const FRAME: u32 = WS_CAPTION.0 | WS_SYSMENU.0 | WS_THICKFRAME.0 | WS_MINIMIZEBOX.0 | WS_MAXIMIZEBOX.0;

/// winit 은 창 상태가 바뀔 때마다 스타일을 통째로 다시 쓴다. 그때마다 우리 것을 지킨다.
unsafe extern "system" fn subclass(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
    _id: usize,
    _data: usize,
) -> LRESULT {
    match msg {
        WM_MOUSEACTIVATE => return LRESULT(isize::try_from(MA_NOACTIVATE).unwrap_or(3)),
        WM_STYLECHANGING if i32::try_from(wparam.0.cast_signed()) == Ok(GWL_EXSTYLE.0) => {
            // SAFETY: 이 메시지의 lparam 은 STYLESTRUCT 를 가리킨다.
            let style = unsafe { &mut *(lparam.0 as *mut STYLESTRUCT) };
            // SAFETY: 살아 있는 창의 조회.
            let layered =
                unsafe { GetWindowLongPtrW(hwnd, GWL_EXSTYLE) } & isize::try_from(WS_EX_LAYERED.0).unwrap_or(0);
            style.styleNew = (style.styleNew | KEEP) & !WS_EX_APPWINDOW.0;
            if layered != 0 {
                style.styleNew |= WS_EX_LAYERED.0;
            }
            return LRESULT(0);
        }
        WM_STYLECHANGING if i32::try_from(wparam.0.cast_signed()) == Ok(GWL_STYLE.0) => {
            // SAFETY: 이 메시지의 lparam 은 STYLESTRUCT 를 가리킨다.
            let style = unsafe { &mut *(lparam.0 as *mut STYLESTRUCT) };
            style.styleNew = (style.styleNew & !FRAME) | WS_POPUP.0;
            return LRESULT(0);
        }
        WM_HOTKEY => {
            ON_HOTKEY.with_borrow(|f| {
                if let Some(f) = f {
                    f();
                }
            });
            return LRESULT(0);
        }
        WM_WTSSESSION_CHANGE if u32::try_from(wparam.0) == Ok(WTS_SESSION_LOCK) => session::post(Event::Lock),
        WM_WTSSESSION_CHANGE if u32::try_from(wparam.0) == Ok(WTS_SESSION_UNLOCK) => session::post(Event::Unlock),
        _ if msg == session::command_message() => {
            session::remote_command(wparam.0);
            return LRESULT(0);
        }
        _ if msg == session::real_key_message() => {
            session::real_key(wparam.0);
            return LRESULT(0);
        }
        _ => {}
    }
    // SAFETY: 받은 인자를 그대로 넘긴다.
    unsafe { DefSubclassProc(hwnd, msg, wparam, lparam) }
}

pub fn created(window: &Window) {
    let Some(h) = hwnd(window) else { return };
    // SAFETY: 방금 만든 우리 창이고, 부른 스레드가 그 창의 스레드다.
    unsafe {
        let _ = SetWindowSubclass(h, Some(subclass), 1, 0);
        // 스타일 값은 위의 WM_STYLECHANGING 이 채운다.
        SetWindowLongPtrW(h, GWL_EXSTYLE, GetWindowLongPtrW(h, GWL_EXSTYLE));
        SetWindowLongPtrW(h, GWL_STYLE, GetWindowLongPtrW(h, GWL_STYLE));
        let _ = SetWindowPos(
            h,
            Some(HWND_TOPMOST),
            0,
            0,
            0,
            0,
            SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_FRAMECHANGED,
        );
        let _ = WTSRegisterSessionNotification(h, NOTIFY_FOR_THIS_SESSION);
    }
}

/// 창 바깥이 비치게 그릴 수 있는가. DWM 은 늘 합성한다.
#[must_use]
pub fn blends() -> bool {
    true
}

/// `pass` 는 누름을 아래 창으로 보내는 중인가 — 그러려면 불투명해도 레이어드 창이어야 하고, 레이어드 창은
/// 불투명도를 정해 줘야 그려진다.
pub fn set_opacity(window: &Window, percent: u32, pass: bool) {
    let Some(h) = hwnd(window) else { return };
    let alpha = u8::try_from(255 * percent.min(100) / 100).unwrap_or(255);
    // SAFETY: 살아 있는 우리 창.
    unsafe {
        let ex = GetWindowLongPtrW(h, GWL_EXSTYLE);
        let layered = isize::try_from(WS_EX_LAYERED.0).unwrap_or(0);
        if percent >= 100 && !pass && ex & layered == 0 {
            return;
        }
        SetWindowLongPtrW(h, GWL_EXSTYLE, ex | layered);
        let _ = SetLayeredWindowAttributes(h, COLORREF(0), alpha, LWA_ALPHA);
    }
}

/// 창을 둘 수 있는 곳. `near` 가 있으면 그 점이 있는(없으면 가장 가까운) 모니터, 없으면 창이 있는 모니터.
#[must_use]
pub fn work_area(window: &Window, near: Option<(i32, i32)>) -> Option<Rect> {
    let mut info = MONITORINFO { cbSize: unim_num::size_u32::<MONITORINFO>(), ..Default::default() };
    // SAFETY: 크기를 채운 구조체를 넘긴다.
    unsafe {
        let monitor = match near {
            Some((x, y)) => MonitorFromPoint(POINT { x, y }, MONITOR_DEFAULTTONEAREST),
            None => MonitorFromWindow(hwnd(window)?, MONITOR_DEFAULTTOPRIMARY),
        };
        GetMonitorInfoW(monitor, &raw mut info).ok().ok()?;
    }
    let r = info.rcWork;
    Some(Rect { x: r.left, y: r.top, w: r.right - r.left, h: r.bottom - r.top })
}

/// 창이 있는 모니터의 지금 배율.
#[must_use]
pub fn monitor_scale(window: &Window) -> Option<f32> {
    let (mut x, mut y) = (0, 0);
    // SAFETY: 살아 있는 우리 창과 DWORD 버퍼 둘을 넘긴다.
    unsafe {
        let monitor = MonitorFromWindow(hwnd(window)?, MONITOR_DEFAULTTOPRIMARY);
        GetDpiForMonitor(monitor, MDT_EFFECTIVE_DPI, &raw mut x, &raw mut y).ok()?;
    }
    Some(unim_num::u32_to_f32(x) / 96.0)
}

/// 스위치로 쓸 글쇠를 전역 단축키로 등록한다. 버리면 풀린다.
pub struct SwitchKeyGrab(HWND);

impl SwitchKeyGrab {
    pub fn new(window: &Window, key: SwitchKey, on_press: impl Fn() + Send + 'static) -> Option<Self> {
        let vk = match key {
            SwitchKey::Off => return None,
            SwitchKey::Pause => 0x13,
            SwitchKey::ScrollLock => 0x91,
            SwitchKey::F12 => 0x7B,
            SwitchKey::Space => 0x20,
        };
        let h = hwnd(window)?;
        // SAFETY: 우리 창에 등록하고 Drop 에서 푼다.
        unsafe { RegisterHotKey(Some(h), HOTKEY_ID, HOT_KEY_MODIFIERS(MOD_NOREPEAT.0), vk) }.ok()?;
        ON_HOTKEY.set(Some(Box::new(on_press)));
        Some(Self(h))
    }
}

impl Drop for SwitchKeyGrab {
    fn drop(&mut self) {
        // SAFETY: 우리가 등록한 단축키.
        unsafe {
            let _ = UnregisterHotKey(Some(self.0), HOTKEY_ID);
        }
        ON_HOTKEY.set(None);
    }
}
