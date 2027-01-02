//! Linux: D-Bus 이름 하나로 단일 인스턴스를 지키고, 데몬과 화면 잠금 신호를 따라간다.

use std::io::BufRead;
use std::sync::{Condvar, Mutex, Once, OnceLock, PoisonError};
use std::time::Duration;

use unim_dbus::{BUS_NAME, INPUT_METHOD_PATH};
use zbus::blocking::{Connection, MessageIterator, Proxy, connection};
use zbus::fdo::RequestNameFlags;

use super::{Command, Event, post};
use crate::core::real_keys::Stroke;

const NAME: &str = "org.atit.unim.ScreenKeyboard";
const PATH: &str = "/org/atit/unim/ScreenKeyboard";
/// 숫자패드 팝업은 다른 프로세스라 이름도 따로 쓴다.
const PAD_NAME: &str = "org.atit.unim.KeypadPopup";
const PAD_PATH: &str = "/org/atit/unim/KeypadPopup";
const IM_INTERFACE: &str = "org.atit.unim.InputMethod";

fn name() -> &'static str {
    if crate::is_pad() { PAD_NAME } else { NAME }
}

fn path() -> &'static str {
    if crate::is_pad() { PAD_PATH } else { PATH }
}

struct Service;

#[zbus::interface(name = "org.atit.unim.ScreenKeyboard")]
#[allow(clippy::unused_self, reason = "zbus 인터페이스 메서드의 모양이다")]
impl Service {
    fn show(&self) {
        post(Event::Command(Command::Show));
    }
    fn hide(&self) {
        post(Event::Command(Command::Hide));
    }
    fn toggle(&self) {
        post(Event::Command(Command::Toggle));
    }
}

fn method(c: Command) -> &'static str {
    match c {
        Command::Show => "Show",
        Command::Hide => "Hide",
        Command::Toggle => "Toggle",
    }
}

fn call(conn: &Connection, dest: &str, c: Command) -> bool {
    conn.call_method(Some(dest), path(), Some(NAME), method(c), &()).is_ok()
}

/// 이미 떠 있는 화면 키보드에 명령을 넘긴다. 떠 있는 것이 없으면 거짓.
#[must_use]
pub fn send_to_running(c: Command) -> bool {
    Connection::session().is_ok_and(|conn| has_owner(&conn, name()) && call(&conn, name(), c))
}

/// 이미 떠 있는가.
#[must_use]
pub fn is_running() -> bool {
    Connection::session().is_ok_and(|conn| has_owner(&conn, name()))
}

fn has_owner(conn: &Connection, name: &str) -> bool {
    let Ok(dbus) = zbus::blocking::fdo::DBusProxy::new(conn) else {
        return false;
    };
    name.try_into().is_ok_and(|n| dbus.name_has_owner(n).unwrap_or(false))
}

/// GNOME Wayland 에서는 확장이 우리를 띄워야 글쇠를 보낼 수 있다. 확장에 부탁하고 결과를 돌려준다.
#[must_use]
pub fn ask_gnome_extension(c: Command) -> bool {
    Connection::session().is_ok_and(|conn| call(&conn, "org.gnome.Shell", c))
}

/// 확장에 숨은 채로 기다려 달라고 부탁한다(로그인할 때 저절로 띄우기).
#[must_use]
pub fn ask_gnome_extension_to_wait() -> bool {
    Connection::session()
        .is_ok_and(|conn| conn.call_method(Some("org.gnome.Shell"), path(), Some(NAME), "Wait", &()).is_ok())
}

/// 확장에 창이 보이는지 알린다. 잠금이 풀린 뒤 보이던 창만 다시 띄우는 데 쓴다.
pub fn report_visible(visible: bool) {
    use std::io::Write;
    let mut out = std::io::stdout().lock();
    let _ = writeln!(out, "{}", if visible { "shown" } else { "hidden" }).and_then(|()| out.flush());
}

/// 이 세션이 GNOME Wayland 인가.
#[must_use]
pub fn gnome_wayland() -> bool {
    std::env::var_os("WAYLAND_DISPLAY").is_some()
        && std::env::var("XDG_CURRENT_DESKTOP").is_ok_and(|d| d.split(':').any(|p| p == "GNOME"))
}

/// 살아 있는 동안 이름을 쥐고 있는다.
pub struct Instance {
    _conn: Connection,
}

/// 이름을 쥔 연결. 데몬은 이 연결에만 글쇠를 알려 준다.
static OWNER: OnceLock<Connection> = OnceLock::new();
/// 글쇠를 받고 싶은가.
static KEYS: (Mutex<bool>, Condvar) = (Mutex::new(false), Condvar::new());
/// 부탁을 받아 준 데몬의 연결. 다른 프로그램이 꾸며 보낸 글쇠에 속지 않게 한다.
static DAEMON: Mutex<Option<String>> = Mutex::new(None);
/// 데몬은 10초 동안 다시 부탁하지 않으면 그만 보낸다. 데몬이 다시 떠도 이만큼 뒤에는 이어진다.
const ASK_AGAIN: Duration = Duration::from_secs(4);

/// 창이 떠 있는 동안 실제로 누른 글쇠를 받는다([`Event::RealKey`]).
pub fn watch_keys(on: bool) {
    static STARTED: Once = Once::new();
    let mut wanted = KEYS.0.lock().unwrap_or_else(PoisonError::into_inner);
    if std::mem::replace(&mut *wanted, on) != on {
        KEYS.1.notify_all();
    }
    if on && let Some(conn) = OWNER.get() {
        STARTED.call_once(|| {
            std::thread::spawn(|| ask_for_keys(conn));
            std::thread::spawn(|| read_keys(conn));
        });
    }
}

fn ask_for_keys(conn: &Connection) {
    let mut asked = false;
    let mut wanted = KEYS.0.lock().unwrap_or_else(PoisonError::into_inner);
    loop {
        let on = *wanted;
        drop(wanted);
        if on || asked {
            // 옛 데몬에는 이 메서드가 없다. 그러면 비추지 않을 뿐이다.
            let reply = conn.call_method(Some(BUS_NAME), INPUT_METHOD_PATH, Some(IM_INTERFACE), "WatchKeys", &on);
            let daemon = reply.ok().and_then(|r| Some(r.header().sender()?.to_string()));
            *DAEMON.lock().unwrap_or_else(PoisonError::into_inner) = daemon;
        }
        asked = on;
        wanted = KEYS.0.lock().unwrap_or_else(PoisonError::into_inner);
        while *wanted == on {
            let (guard, late) = KEYS.1.wait_timeout(wanted, ASK_AGAIN).unwrap_or_else(PoisonError::into_inner);
            wanted = guard;
            if on && late.timed_out() {
                break;
            }
        }
    }
}

fn read_keys(conn: &Connection) {
    /// 앱에 따라 조합 글쇠의 눌림은 오지 않는다. 함께 온 상태에서 읽는다.
    const MODIFIERS: [(u32, [u16; 2]); 4] = [(1, [42, 54]), (4, [29, 97]), (8, [56, 100]), (64, [125, 126])];
    // 상태만으로는 왼쪽인지 오른쪽인지 모른다. 마지막에 온 쪽으로 본다.
    let mut last = MODIFIERS.map(|(_, sides)| sides[0]);
    for m in MessageIterator::from(conn).flatten() {
        let header = m.header();
        if m.message_type() != zbus::message::Type::Signal
            || header.interface().is_none_or(|i| i.as_str() != IM_INTERFACE)
            || header.member().is_none_or(|n| n.as_str() != "KeyPressed")
        {
            continue;
        }
        let sender = header.sender().map(zbus::names::UniqueName::as_str);
        if sender.is_none() || sender != DAEMON.lock().unwrap_or_else(PoisonError::into_inner).as_deref() {
            continue;
        }
        let Ok((code, state)) = m.body().deserialize::<(u32, u32)>() else { continue };
        let Ok(code) = u16::try_from(code) else { continue };
        post(Event::RealKey(code, Stroke::Tap));
        for ((bit, sides), last) in MODIFIERS.iter().zip(&mut last) {
            if sides.contains(&code) {
                *last = code;
            } else if state & bit != 0 {
                post(Event::RealKey(*last, Stroke::Tap));
            }
        }
    }
}

/// 단일 인스턴스 이름을 얻고 명령을 받기 시작한다.
///
/// # Errors
/// 이름을 얻지 못했을 때. `true` 는 이미 다른 인스턴스가 있다는 뜻이다.
pub fn start() -> Result<Instance, bool> {
    let build = || -> zbus::Result<Connection> { connection::Builder::session()?.serve_at(path(), Service)?.build() };
    let conn = build().map_err(|_| false)?;
    match conn.request_name_with_flags(name(), RequestNameFlags::DoNotQueue.into()) {
        Ok(_) => {
            let _ = OWNER.set(conn.clone());
            Ok(Instance { _conn: conn })
        }
        Err(zbus::Error::NameTaken) => Err(true),
        Err(_) => Err(false),
    }
}

/// 데몬·화면 잠금 신호를 따라가는 스레드들을 띄운다.
pub fn watch() {
    std::thread::spawn(|| {
        let Ok(conn) = Connection::session() else {
            return;
        };
        let Ok(rule) = rule(IM_INTERFACE, None) else {
            return;
        };
        let Ok(messages) = MessageIterator::for_match_rule(rule, &conn, Some(32)) else {
            return;
        };
        // 구독한 뒤에 읽어야 그 사이 바뀐 값을 놓치지 않는다.
        read_state(&conn);
        std::thread::spawn(read_target);
        for m in messages.flatten() {
            let header = m.header();
            let flag = || m.body().deserialize::<bool>().ok();
            match header.member().map(|m| m.as_str().to_string()).as_deref() {
                Some("GlobalModeChanged") => {
                    if let Some(korean) = flag() {
                        post(Event::Mode(korean));
                    }
                }
                Some("InputTargetChanged") => {
                    if let Some(ready) = flag() {
                        post(Event::Target(ready));
                    }
                }
                Some("ConfigChanged" | "ConfigChangedJson") => post(Event::ConfigChanged),
                _ => {}
            }
        }
    });
    // 설정 앱과 `unim-cli` 는 설정 파일을 바로 고치고, 데몬은 그때 신호를 보내지 않는다.
    std::thread::spawn(|| {
        let mut seen = None;
        loop {
            let stamp = super::config_stamp();
            if seen != Some(stamp) {
                seen = Some(stamp);
                post(Event::ConfigChanged);
            }
            std::thread::sleep(std::time::Duration::from_secs(1));
        }
    });
    // 데몬이 (다시) 떴을 때 상태를 다시 읽는다.
    std::thread::spawn(|| {
        let Ok(conn) = Connection::session() else {
            return;
        };
        let Ok(dbus) = zbus::blocking::fdo::DBusProxy::new(&conn) else {
            return;
        };
        let Ok(changes) = dbus.receive_name_owner_changed_with_args(&[(0, BUS_NAME)]) else {
            return;
        };
        for c in changes {
            if c.args().is_ok_and(|a| a.new_owner().is_some()) {
                read_state(&conn);
                post(Event::ConfigChanged);
            }
        }
    });
    for interface in ["org.freedesktop.ScreenSaver", "org.gnome.ScreenSaver"] {
        std::thread::spawn(move || {
            let Ok(conn) = Connection::session() else {
                return;
            };
            let Ok(rule) = rule(interface, Some("ActiveChanged")) else {
                return;
            };
            let Ok(messages) = MessageIterator::for_match_rule(rule, &conn, Some(8)) else {
                return;
            };
            for m in messages.flatten() {
                let locked = m.body().deserialize::<bool>().unwrap_or(false);
                post(if locked { Event::Lock } else { Event::Unlock });
            }
        });
    }
    // swaylock 처럼 ScreenSaver 신호를 내지 않는 잠금은 logind 의 신호로 안다.
    for (member, event) in [("Lock", Event::Lock), ("Unlock", Event::Unlock)] {
        std::thread::spawn(move || {
            let Ok(conn) = Connection::system() else {
                return;
            };
            let Ok(rule) = rule("org.freedesktop.login1.Session", Some(member)) else {
                return;
            };
            let Ok(messages) = MessageIterator::for_match_rule(rule, &conn, Some(8)) else {
                return;
            };
            for _ in messages.flatten() {
                post(event);
            }
        });
    }
}

fn rule(interface: &'static str, member: Option<&'static str>) -> zbus::Result<zbus::MatchRule<'static>> {
    let mut b = zbus::MatchRule::builder().msg_type(zbus::message::Type::Signal).interface(interface)?;
    if interface == IM_INTERFACE {
        // 다른 프로그램이 꾸며 낸 상태에 속지 않게 데몬이 보낸 것만 받는다(버스가 거른다).
        b = b.sender(BUS_NAME)?.path(INPUT_METHOD_PATH)?;
    }
    Ok(match member {
        Some(m) => b.member(m)?.build(),
        None => b.build(),
    })
}

/// 우리가 뜨기 전에 이미 입력 칸에 있었으면 알린다. 막 뜬 데몬은 잠깐 "있음"으로 답하므로 그 뒤에 묻는다.
fn read_target() {
    std::thread::sleep(std::time::Duration::from_millis(600));
    let Ok(conn) = Connection::session() else {
        return;
    };
    let Ok(proxy) = Proxy::new(&conn, BUS_NAME, INPUT_METHOD_PATH, IM_INTERFACE) else {
        return;
    };
    if let Ok(ready) = proxy.call::<_, _, bool>("InputTargetReady", &()) {
        post(Event::Target(ready));
    }
}

fn read_state(conn: &Connection) {
    let Ok(proxy) = Proxy::new(conn, BUS_NAME, INPUT_METHOD_PATH, IM_INTERFACE) else {
        return;
    };
    if let Ok(korean) = proxy.call::<_, _, bool>("GetGlobalMode", &()) {
        post(Event::Mode(korean));
    }
}

/// GNOME 확장이 끝나면(표준 입력이 닫힘) 함께 끝난다. 확장이 메뉴에서 보내는 명령도 여기로 온다.
pub fn watch_stdin() {
    std::thread::spawn(|| {
        for line in std::io::stdin().lock().lines().map_while(Result::ok) {
            match line.trim() {
                "show" => post(Event::Command(Command::Show)),
                "hide" => post(Event::Command(Command::Hide)),
                "toggle" => post(Event::Command(Command::Toggle)),
                other => {
                    if let Some((code, stroke)) = real_key(other) {
                        post(Event::RealKey(code, stroke));
                    }
                }
            }
        }
        post(Event::Quit);
    });
}

/// 확장이 알려 준 실제 글쇠: `key 30+`(누름), `key 30-`(뗌).
fn real_key(line: &str) -> Option<(u16, Stroke)> {
    let key = line.strip_prefix("key ")?;
    let (code, stroke) = match key.strip_suffix('+') {
        Some(code) => (code, Stroke::Down),
        None => (key.strip_suffix('-')?, Stroke::Up),
    };
    Some((code.parse().ok()?, stroke))
}

/// 켜짐·꺼짐만 읽는 길. X11 은 서버에 묻고, Wayland 는 키보드 표시등을 읽는다(앱에 알려 주는 공통 규약이
/// 없다). 표시등이 없으면 `None` — 켜진 것으로 치고 `NumLock` 두 번은 쓸 수 없다.
#[must_use]
pub fn num_lock_reader() -> Option<Box<dyn FnMut() -> Option<bool>>> {
    use x11rb::connection::Connection as _;
    use x11rb::protocol::xproto::{ConnectionExt as _, KeyButMask};

    if std::env::var_os("WAYLAND_DISPLAY").is_some() {
        return Some(Box::new(|| {
            let lights = std::fs::read_dir("/sys/class/leds").ok()?.flatten();
            let mut seen = None;
            for light in lights.filter(|l| l.file_name().to_string_lossy().ends_with("::numlock")) {
                let Ok(value) = std::fs::read_to_string(light.path().join("brightness")) else { continue };
                seen = Some(seen == Some(true) || value.trim() != "0");
            }
            seen
        }));
    }
    let (conn, screen) = x11rb::connect(None).ok()?;
    let root = conn.setup().roots.get(screen)?.root;
    Some(Box::new(move || Some(conn.query_pointer(root).ok()?.reply().ok()?.mask.contains(KeyButMask::MOD2))))
}

/// 숫자패드용 키패드 자판을 바꾼다. 데몬이 저장하고 모두에게 알린다.
#[must_use]
pub fn set_keypad_layout(name: &str) -> bool {
    Connection::session()
        .and_then(|conn| {
            conn.call_method(
                Some(BUS_NAME),
                INPUT_METHOD_PATH,
                Some(IM_INTERFACE),
                "SetConfig",
                &("korean_keypad_layout", name),
            )
        })
        .is_ok()
}

/// 접근성 관련 시스템 설정: (고대비, 글자 배율).
pub fn system_look() -> (bool, f32) {
    let read = |namespace: &str, key: &str| -> Option<zbus::zvariant::OwnedValue> {
        let conn = Connection::session().ok()?;
        let reply = conn
            .call_method(
                Some("org.freedesktop.portal.Desktop"),
                "/org/freedesktop/portal/desktop",
                Some("org.freedesktop.portal.Settings"),
                "ReadOne",
                &(namespace, key),
            )
            .ok()?;
        reply.body().deserialize().ok()
    };
    let contrast =
        read("org.freedesktop.appearance", "contrast").and_then(|v| u32::try_from(v).ok()).is_some_and(|v| v == 1);
    let text = read("org.gnome.desktop.interface", "text-scaling-factor")
        .and_then(|v| f64::try_from(v).ok())
        .map_or(1.0, unim_num::f64_to_f32);
    (contrast, text)
}

const AUTOSTART: &str = "io.github.from104.unim.ScreenKeyboard.desktop";

/// 로그인할 때 저절로 띄우기를 켜거나 끈다.
///
/// # Errors
/// 자동 시작 등록을 고치지 못했을 때.
pub fn set_autostart(on: bool, background: bool) -> std::io::Result<()> {
    let dir = dirs_config().ok_or_else(|| std::io::Error::other("no config directory"))?.join("autostart");
    let file = dir.join(AUTOSTART);
    if !on {
        return match std::fs::remove_file(&file) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e),
            _ => Ok(()),
        };
    }
    // 데스크톱 항목 규격의 따옴표 안 규칙. `%` 는 자리 표시라 둘로 적고, 역빗금은 문자열 규칙으로 한 번 더 겹친다.
    let mut exe = String::new();
    for c in std::env::current_exe()?.display().to_string().chars() {
        match c {
            '\\' => exe.push_str(r"\\\\"),
            '"' | '`' | '$' => exe.extend([r"\\", c.to_string().as_str()]),
            '%' => exe.push_str("%%"),
            c => exe.push(c),
        }
    }
    let arg = if background { "--background" } else { "--show" };
    let text = format!(
        "[Desktop Entry]\nType=Application\nName=UNIM\nExec=\"{exe}\" {arg}\nIcon=io.github.from104.unim.ScreenKeyboard\nNoDisplay=true\nX-GNOME-Autostart-Delay=3\n"
    );
    unim::atomic_io::atomic_write(&file, text)
}

fn dirs_config() -> Option<std::path::PathBuf> {
    std::env::var_os("XDG_CONFIG_HOME")
        .filter(|v| !v.is_empty())
        .map(std::path::PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|h| std::path::PathBuf::from(h).join(".config")))
}

/// UNIM 설정 앱을 띄운다.
pub fn open_unim_settings() {
    if let Ok(mut child) = std::process::Command::new("unim-settings")
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .spawn()
    {
        std::thread::spawn(move || {
            let _ = child.wait();
        });
    }
}

pub fn play_click(wav: Vec<u8>) {
    unim_dbus::beep::play(wav);
}
