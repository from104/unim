//! Linux 창. Wayland 세션에서도 `XWayland` 로 뜬다 — Wayland 에는 "포커스를 받지 않고 늘 위에 있는 창"
//! 을 모든 데스크톱에서 만드는 길이 없다.

use i_slint_backend_winit::winit::monitor::MonitorHandle;
use i_slint_backend_winit::winit::platform::x11::{WindowAttributesExtX11, WindowType};
use i_slint_backend_winit::winit::raw_window_handle::{HasWindowHandle, RawWindowHandle};
use i_slint_backend_winit::winit::window::{Window, WindowAttributes};
use x11rb::connection::Connection;
use x11rb::properties::WmHints;
use x11rb::protocol::Event as XEvent;
use x11rb::protocol::xproto::{AtomEnum, ConnectionExt as _, GrabMode, ModMask, PropMode};
use x11rb::rust_connection::RustConnection;
use x11rb::wrapper::ConnectionExt as _;

use super::Rect;
use crate::settings::SwitchKey;

/// 창 관리자가 없는 셈인 `XWayland` 에서는 관리받지 않는 창으로 띄운다: 포커스를 받지 않고 전체 화면 위에도
/// 보인다. X11 세션에서는 그런 창이 다른 창에 덮일 수 있어 패널(dock) 종류로 띄운다.
#[must_use]
pub fn attributes(attrs: WindowAttributes) -> WindowAttributes {
    let attrs = attrs.with_active(false).with_name(crate::APP_ID, "unim-osk");
    if wayland_session() {
        // 종류를 적지 않으면 포커스를 주는 데스크톱이 있다. Mutter 는 첫 종류가 Dock 이면 눌러도 앞 창의
        // 포커스를 건드리지 않고, wlroots 계열은 Utility 가 들어 있으면 포커스를 주지 않는다.
        attrs.with_override_redirect(true).with_x11_window_type(vec![WindowType::Dock, WindowType::Utility])
    } else {
        attrs.with_x11_window_type(vec![WindowType::Dock])
    }
}

#[must_use]
pub fn wayland_session() -> bool {
    std::env::var_os("WAYLAND_DISPLAY").is_some()
}

fn window_id(window: &Window) -> Option<u32> {
    match window.window_handle().ok()?.as_raw() {
        RawWindowHandle::Xlib(h) => u32::try_from(h.window).ok(),
        RawWindowHandle::Xcb(h) => Some(h.window.get()),
        _ => None,
    }
}

fn atom(conn: &RustConnection, name: &str) -> Option<u32> {
    Some(conn.intern_atom(false, name.as_bytes()).ok()?.reply().ok()?.atom)
}

/// 창이 만들어진 뒤 한 번: 창 관리자에게 키보드 입력을 원하지 않는다고 알린다.
pub fn created(window: &Window) {
    let apply = || -> Option<()> {
        let id = window_id(window)?;
        let (conn, _) = x11rb::connect(None).ok()?;
        WmHints { input: Some(false), ..WmHints::new() }.set(&conn, id).ok()?;
        conn.sync().ok()
    };
    if apply().is_none() {
        eprintln!("[unim-osk] X11 창이 아니라 포커스를 받지 않게 할 수 없다");
    }
}

/// 창 바깥이 비치게 그릴 수 있는가 — 창을 합성하는 프로그램이 돌아야 한다. `XWayland` 는 늘 합성된다.
#[must_use]
pub fn blends() -> bool {
    let compositor = || -> Option<bool> {
        let (conn, screen) = x11rb::connect(None).ok()?;
        let name = atom(&conn, &format!("_NET_WM_CM_S{screen}"))?;
        Some(conn.get_selection_owner(name).ok()?.reply().ok()?.owner != x11rb::NONE)
    };
    wayland_session() || compositor().unwrap_or(false)
}

pub fn set_opacity(window: &Window, percent: u32, _pass: bool) {
    let apply = || -> Option<()> {
        let id = window_id(window)?;
        let (conn, _) = x11rb::connect(None).ok()?;
        let name = atom(&conn, "_NET_WM_WINDOW_OPACITY")?;
        let value = u32::try_from(u64::from(u32::MAX) * u64::from(percent.min(100)) / 100).ok()?;
        conn.change_property32(PropMode::REPLACE, id, name, AtomEnum::CARDINAL, &[value]).ok()?;
        conn.sync().ok()
    };
    let _ = apply();
}

/// 배율은 winit 이 X 설정에서 따라간다.
#[must_use]
pub fn monitor_scale(_window: &Window) -> Option<f32> {
    None
}

/// 창을 둘 수 있는 곳: `near` 가 있는 모니터(없으면 첫 모니터)에서 패널을 뺀 자리.
#[must_use]
pub fn work_area(window: &Window, near: Option<(i32, i32)>) -> Option<Rect> {
    let rect = |monitor: MonitorHandle| {
        let (at, size) = (monitor.position(), monitor.size());
        Some(Rect { x: at.x, y: at.y, w: i32::try_from(size.width).ok()?, h: i32::try_from(size.height).ok()? })
    };
    let m = near
        .and_then(|p| window.available_monitors().filter_map(rect).find(|r| r.contains(p)))
        .or_else(|| rect(window.primary_monitor()?))
        .or_else(|| rect(window.available_monitors().next()?))?;
    Some(desktop_work_area().map_or(m, |a| intersect(m, a)))
}

fn intersect(a: Rect, b: Rect) -> Rect {
    let (x, y) = (a.x.max(b.x), a.y.max(b.y));
    let common = Rect { x, y, w: (a.x + a.w).min(b.x + b.w) - x, h: (a.y + a.h).min(b.y + b.h) - y };
    if common.w > 0 && common.h > 0 { common } else { a }
}

fn desktop_work_area() -> Option<Rect> {
    let (conn, screen) = x11rb::connect(None).ok()?;
    let root = conn.setup().roots[screen].root;
    let name = atom(&conn, "_NET_WORKAREA")?;
    let reply = conn.get_property(false, root, name, AtomEnum::CARDINAL, 0, 4).ok()?.reply().ok()?;
    let area: Vec<i32> = reply.value32()?.filter_map(|n| i32::try_from(n).ok()).collect();
    match area[..] {
        [x, y, w, h] if w > 0 && h > 0 => Some(Rect { x, y, w, h }),
        _ => None,
    }
}

/// 스위치로 쓸 글쇠를 X11 에 등록하고, 눌릴 때마다 부른다. 등록한 동안 다른 앱은 그 글쇠를 받지 못한다.
/// 돌려준 값을 버리면 등록이 풀린다.
pub struct SwitchKeyGrab {
    conn: std::sync::Arc<RustConnection>,
    root: u32,
    code: u8,
    stop: std::sync::Arc<std::sync::atomic::AtomicBool>,
}

impl SwitchKeyGrab {
    pub fn new(_window: &Window, key: SwitchKey, on_press: impl Fn() + Send + 'static) -> Option<Self> {
        // X 글쇠 번호 = evdev + 8.
        let code = u8::try_from(key.evdev()? + 8).ok()?;
        if wayland_session() {
            return None;
        }
        let (conn, screen) = x11rb::connect(None).ok()?;
        let root = conn.setup().roots[screen].root;
        // 조합 없이 누른 것만 잡는다(CapsLock·NumLock 은 켜져 있어도 된다). 모든 조합을 한꺼번에 잡으면 창
        // 관리자가 Alt+Space 하나만 쓰고 있어도 통째로 거절된다.
        for locks in [ModMask::default(), ModMask::LOCK, ModMask::M2, ModMask::LOCK | ModMask::M2] {
            conn.grab_key(false, root, locks, code, GrabMode::ASYNC, GrabMode::ASYNC).ok()?.check().ok()?;
        }
        conn.flush().ok()?;
        let conn = std::sync::Arc::new(conn);
        let stop = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let (reader, stopped) = (conn.clone(), stop.clone());
        std::thread::spawn(move || {
            let mut last_release = 0;
            while let Ok(event) = reader.wait_for_event() {
                if stopped.load(std::sync::atomic::Ordering::Relaxed) {
                    return;
                }
                match event {
                    // 자동 반복은 뗌과 누름이 같은 시각으로 온다.
                    XEvent::KeyRelease(e) => last_release = e.time,
                    XEvent::KeyPress(e) if e.time != last_release => on_press(),
                    _ => {}
                }
            }
        });
        Some(Self { conn, root, code, stop })
    }
}

impl Drop for SwitchKeyGrab {
    fn drop(&mut self) {
        self.stop.store(true, std::sync::atomic::Ordering::Relaxed);
        let _ = self.conn.ungrab_key(self.code, self.root, ModMask::ANY);
        // 기다리는 스레드를 깨운다.
        if let Some(ping) = atom(&self.conn, "_UNIM_OSK_STOP")
            && let Ok(id) = self.conn.generate_id()
        {
            use x11rb::protocol::xproto::{ClientMessageEvent, CreateWindowAux, EventMask, WindowClass};
            let _ = self.conn.create_window(
                0,
                id,
                self.root,
                0,
                0,
                1,
                1,
                0,
                WindowClass::INPUT_ONLY,
                0,
                &CreateWindowAux::new(),
            );
            let _ =
                self.conn.send_event(false, id, EventMask::NO_EVENT, ClientMessageEvent::new(32, id, ping, [0_u32; 5]));
            let _ = self.conn.destroy_window(id);
        }
        let _ = self.conn.flush();
    }
}
