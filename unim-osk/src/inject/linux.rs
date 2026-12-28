//! Linux 에서 글쇠를 보내는 길 넷. 세션에 맞는 하나를 고른다.
//!
//! - GNOME Wayland: 확장이 띄우고 표준 출력을 읽어 가상 키보드로 친다(둘만 쓰는 파이프).
//! - KDE Wayland: `org_kde_kwin_fake_input`. `.desktop` 의 `X-KDE-Wayland-Interfaces` 로 허용된다.
//! - wlroots 계열: `virtual-keyboard-v1`.
//! - X11 세션: XTEST.

use std::fs::File;
use std::io::Write;
use std::os::fd::{AsFd, FromRawFd, OwnedFd};

use wayland_client::globals::{GlobalListContents, registry_queue_init};
use wayland_client::protocol::{wl_keyboard, wl_registry, wl_seat};
use wayland_client::{Connection, Dispatch, EventQueue, Proxy, QueueHandle, WEnum, delegate_noop};
use wayland_protocols_misc::zwp_virtual_keyboard_v1::client::zwp_virtual_keyboard_manager_v1::ZwpVirtualKeyboardManagerV1 as Manager;
use wayland_protocols_misc::zwp_virtual_keyboard_v1::client::zwp_virtual_keyboard_v1::ZwpVirtualKeyboardV1 as VirtualKeyboard;
use wayland_protocols_plasma::fake_input::client::org_kde_kwin_fake_input::OrgKdeKwinFakeInput as FakeInput;
use wayland_protocols_plasma::keystate::client::org_kde_kwin_keystate::{self, OrgKdeKwinKeystate as KeyState};
use x11rb::connection::{Connection as _, RequestConnection as _};
use x11rb::protocol::xproto::{ConnectionExt as _, KeyButMask, KEY_PRESS_EVENT, KEY_RELEASE_EVENT};
use x11rb::protocol::xtest::{self, ConnectionExt as _};
use x11rb::rust_connection::RustConnection;

use super::KeySink;
use crate::core::KeyEvent;

pub fn open(pipe: bool) -> Result<Box<dyn KeySink>, &'static str> {
    if pipe {
        return Ok(Box::new(PipeSink { line: String::new() }));
    }
    if std::env::var_os("WAYLAND_DISPLAY").is_some() {
        return WaylandSink::open().map(|s| Box::new(s) as Box<dyn KeySink>);
    }
    XTestSink::open().map(|s| Box::new(s) as Box<dyn KeySink>).ok_or("route_none")
}

/// GNOME 확장에 한 줄로 넘긴다: `29+ 46+ 46- 29-`. 앞에 `num` 이 붙으면 확장이 `NumLock` 을 먼저 켠다.
struct PipeSink {
    line: String,
}

impl KeySink for PipeSink {
    fn key(&mut self, e: KeyEvent) -> Result<(), String> {
        use std::fmt::Write as _;
        let _ = write!(self.line, "{}{} ", e.code, if e.down { '+' } else { '-' });
        Ok(())
    }

    fn flush(&mut self) -> Result<(), String> {
        if self.line.is_empty() {
            return Ok(());
        }
        let line = std::mem::take(&mut self.line);
        let mut out = std::io::stdout().lock();
        writeln!(out, "{}", line.trim_end()).and_then(|()| out.flush()).map_err(|e| e.to_string())
    }

    fn num_lock(&mut self) -> Option<bool> {
        // 상태는 셸만 안다. 켜는 일까지 확장에 맡긴다.
        self.line.push_str("num ");
        None
    }

    fn paced(&self) -> bool {
        false
    }
}

struct XTestSink(RustConnection);

impl XTestSink {
    fn open() -> Option<Self> {
        let (conn, _) = x11rb::connect(None).ok()?;
        conn.extension_information(xtest::X11_EXTENSION_NAME).ok()??;
        let mut sink = Self(conn);
        sink.release_leftovers();
        Some(sink)
    }

    /// X 서버는 연결이 끊겨도 XTEST 로 누른 글쇠를 떼지 않는다. 앞서 「누른 채 두기」 도중 강제로 끝난
    /// 것이 있으면 여기서 뗀다. 실제 키보드로 누르고 있는 것은 다른 장치라 건드리지 않는다.
    fn release_leftovers(&mut self) {
        let Some(down) = self.0.query_keymap().ok().and_then(|c| c.reply().ok()) else { return };
        for m in crate::core::modifier::ORDER {
            let x = usize::from(m.code()) + 8;
            if down.keys[x / 8] & (1 << (x % 8)) != 0 {
                let _ = self.key(KeyEvent { code: m.code(), down: false });
            }
        }
        let _ = self.flush();
    }
}

impl KeySink for XTestSink {
    fn num_lock(&mut self) -> Option<bool> {
        let root = self.0.setup().roots.first()?.root;
        let state = self.0.query_pointer(root).ok()?.reply().ok()?.mask;
        Some(state.contains(KeyButMask::MOD2))
    }

    fn key(&mut self, e: KeyEvent) -> Result<(), String> {
        let kind = if e.down { KEY_PRESS_EVENT } else { KEY_RELEASE_EVENT };
        // X 글쇠 번호 = evdev + 8.
        let code = u8::try_from(e.code + 8).map_err(|e| e.to_string())?;
        self.0
            .xtest_fake_input(kind, code, x11rb::CURRENT_TIME, x11rb::NONE, 0, 0, 0)
            .map(|_| ())
            .map_err(|e| e.to_string())
    }

    fn flush(&mut self) -> Result<(), String> {
        self.0.flush().map_err(|e| e.to_string())
    }
}

#[derive(Default)]
struct State {
    keymap: Option<(OwnedFd, u32)>,
    num_lock: Option<bool>,
}

impl Dispatch<wl_registry::WlRegistry, GlobalListContents> for State {
    fn event(
        _: &mut Self,
        _: &wl_registry::WlRegistry,
        _: wl_registry::Event,
        _: &GlobalListContents,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}

impl Dispatch<wl_keyboard::WlKeyboard, ()> for State {
    fn event(
        state: &mut Self,
        _: &wl_keyboard::WlKeyboard,
        event: wl_keyboard::Event,
        (): &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if let wl_keyboard::Event::Keymap { format: WEnum::Value(wl_keyboard::KeymapFormat::XkbV1), fd, size } = event
            && size > 1
        {
            state.keymap = Some((fd, size));
        }
    }
}

impl Dispatch<KeyState, ()> for State {
    fn event(
        state: &mut Self,
        _: &KeyState,
        event: org_kde_kwin_keystate::Event,
        (): &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        // 글쇠 1 = NumLock, 상태 0 = 꺼짐(kde keystate.xml).
        if let org_kde_kwin_keystate::Event::StateChanged { key: 1, state: s } = event {
            state.num_lock = Some(s != 0);
        }
    }
}

delegate_noop!(State: ignore wl_seat::WlSeat);
delegate_noop!(State: ignore Manager);
delegate_noop!(State: ignore VirtualKeyboard);
delegate_noop!(State: ignore FakeInput);

enum Device {
    /// 둘째는 `NumLock` 을 묻는 길. 허용되지 않았으면 없다.
    Kwin(FakeInput, Option<KeyState>),
    Virtual { keyboard: VirtualKeyboard, depressed: u32, locked: u32 },
}

struct WaylandSink {
    conn: Connection,
    queue: EventQueue<State>,
    state: State,
    device: Device,
    start: std::time::Instant,
}

impl WaylandSink {
    fn open() -> Result<Self, &'static str> {
        const NONE: &str = "route_none";
        let conn = Connection::connect_to_env().map_err(|_| NONE)?;
        let (globals, mut queue) = registry_queue_init::<State>(&conn).map_err(|_| NONE)?;
        let qh = queue.handle();
        let mut state = State::default();
        // keyboard_key 는 4판부터.
        let device = if let Ok(fake) = globals.bind::<FakeInput, _, _>(&qh, 4..=5, ()) {
            fake.authenticate("UNIM".into(), "On-screen keyboard".into());
            Device::Kwin(fake, globals.bind::<KeyState, _, _>(&qh, 1..=5, ()).ok())
        } else if let Ok(manager) = globals.bind::<Manager, _, _>(&qh, 1..=1, ()) {
            let seat: wl_seat::WlSeat = globals.bind(&qh, 1..=7, ()).map_err(|_| NONE)?;
            let physical = seat.get_keyboard(&qh, ());
            queue.roundtrip(&mut state).map_err(|_| NONE)?;
            let (fd, size) = state.keymap.take().or_else(default_keymap).ok_or(NONE)?;
            let keyboard = manager.create_virtual_keyboard(&seat, &qh, ());
            keyboard.keymap(wl_keyboard::KeymapFormat::XkbV1 as u32, fd.as_fd(), size);
            if physical.version() >= 3 {
                physical.release();
            }
            Device::Virtual { keyboard, depressed: 0, locked: 0 }
        } else {
            // KWin 은 둘 다 알리지 않으면 .desktop 허용이 없는 것이다(설치하지 않고 띄운 경우).
            let kde = std::env::var("XDG_CURRENT_DESKTOP").is_ok_and(|d| d.contains("KDE"));
            return Err(if kde { "route_kde" } else { NONE });
        };
        queue.roundtrip(&mut state).map_err(|_| NONE)?;
        Ok(Self { conn, queue, state, device, start: std::time::Instant::now() })
    }
}

/// XKB 조합 비트(기본 배열의 실제 조합: Shift 0, Lock 1, Control 2, Mod1 3, Mod2 4, Mod4 6).
fn modifier_bit(code: u16) -> u32 {
    match code {
        42 | 54 => 1,
        29 | 97 => 1 << 2,
        56 | 100 => 1 << 3,
        125 | 126 => 1 << 6,
        _ => 0,
    }
}

fn lock_bit(code: u16) -> u32 {
    match code {
        58 => 1 << 1,
        69 => 1 << 4,
        _ => 0,
    }
}

impl KeySink for WaylandSink {
    fn num_lock(&mut self) -> Option<bool> {
        match &self.device {
            Device::Kwin(_, keys) => {
                keys.as_ref()?.fetchStates();
                self.queue.roundtrip(&mut self.state).ok()?;
                self.state.num_lock
            }
            // 가상 키보드의 잠금 상태는 우리가 알린 그대로다.
            Device::Virtual { locked, .. } => Some(locked & lock_bit(69) != 0),
        }
    }

    fn key(&mut self, e: KeyEvent) -> Result<(), String> {
        let code = u32::from(e.code);
        match &mut self.device {
            Device::Kwin(fake, _) => fake.keyboard_key(code, u32::from(e.down)),
            Device::Virtual { keyboard, depressed, locked } => {
                let time = u32::try_from(self.start.elapsed().as_millis() & 0xFFFF_FFFF).unwrap_or(0);
                keyboard.key(time, code, u32::from(e.down));
                // 이 프로토콜은 조합 상태를 보내는 쪽이 직접 알려야 한다.
                let (bit, lock) = (modifier_bit(e.code), lock_bit(e.code));
                if e.down {
                    *depressed |= bit;
                    *locked ^= lock;
                } else {
                    *depressed &= !bit;
                }
                if bit | lock != 0 {
                    keyboard.modifiers(*depressed, 0, *locked, 0);
                }
            }
        }
        Ok(())
    }

    fn flush(&mut self) -> Result<(), String> {
        // 받은 이벤트를 비우고(쌓이면 연결이 끊긴다) 보낸 것을 밀어낸다.
        if let Some(guard) = self.queue.prepare_read() {
            // 읽을 것이 없으면 WouldBlock 이 온다.
            let _ = guard.read();
        }
        self.queue.dispatch_pending(&mut self.state).map_err(|e| e.to_string())?;
        self.conn.flush().map_err(|e| e.to_string())
    }
}

/// 자리(seat)에 키맵이 없을 때(실제 키보드가 없는 기기) 직접 만든다. 배열은 `XKB_DEFAULT_*` 를 따르고
/// 없으면 us 다.
fn default_keymap() -> Option<(OwnedFd, u32)> {
    use xkbcommon::xkb;
    let ctx = xkb::Context::new(xkb::CONTEXT_NO_FLAGS);
    let map = xkb::Keymap::new_from_names(&ctx, "", "", "", "", None, xkb::KEYMAP_COMPILE_NO_FLAGS)?;
    let mut text = map.get_as_string(xkb::KEYMAP_FORMAT_TEXT_V1).into_bytes();
    text.push(0);
    // SAFETY: 이름은 NUL 로 끝나는 상수이고, 돌려받은 fd 는 우리만 갖는다.
    let fd = unsafe {
        let raw = libc::memfd_create(c"unim-osk-keymap".as_ptr(), libc::MFD_CLOEXEC);
        (raw >= 0).then(|| OwnedFd::from_raw_fd(raw))?
    };
    let mut file = File::from(fd);
    file.write_all(&text).ok()?;
    Some((file.into(), u32::try_from(text.len()).ok()?))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 실제 키보드가 없는 자리에서도 키맵을 만들어 넘길 수 있다.
    #[test]
    fn a_keymap_can_be_built_without_a_keyboard() {
        let Some((_, size)) = default_keymap() else {
            // xkb 자료가 없는 시험 환경.
            return;
        };
        assert!(size > 1000);
    }
}
