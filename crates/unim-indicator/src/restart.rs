//! 트레이 메뉴 「다시 시작」 — 데몬·팝업·음성·인디케이터를 모두 새로 띄운다.
//!
//! 새 판이 깔려 있으면 그 판이 뜬다. 데몬은 D-Bus 가 띄우게 한다(`bus_lost::hand_over` 와 같은 까닭:
//! 이름이 비는 순간 앱의 호출이 데몬을 띄울 수 있어, 띄우는 쪽이 하나여야 한다). XIM·Wayland 입력기는
//! 데몬의 자식이라 함께 바뀐다.

use std::path::{Path, PathBuf};
use std::time::Duration;

use nix::sys::signal::{kill, Signal};
use nix::unistd::Pid;
use unim::unim_log;
use zbus::fdo::DBusProxy;
use zbus::names::{BusName, WellKnownName};

const DAEMON: &str = "org.atit.unim.InputMethod";
const POPUP: &str = "org.atit.unim.PopupService";
const VOICE: &str = "org.atit.unim.Voice";

/// 끝나기를 기다리는 시간. 넘기면 강제로 끝낸다.
const STOP_TIMEOUT: Duration = Duration::from_secs(5);
const STEP: Duration = Duration::from_millis(100);

/// 모두 다시 시작한다. 성공하면 이 프로세스도 새로 시작하므로 돌아오지 않는다.
/// `korean` 은 지금 한/영 상태다. 새 데몬은 영문으로 시작하므로 한글이면 되돌린다.
pub fn run(korean: bool) -> zbus::Result<()> {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?
        .block_on(restart_services(korean))?;
    unim_log!("INDICATOR", "[Restart] 인디케이터를 다시 시작합니다");
    unim_dbus::bus_lost::restart_in_place(std::env::args_os().skip(1))
}

async fn restart_services(korean: bool) -> zbus::Result<()> {
    let connection = zbus::Connection::session().await?;
    let bus = DBusProxy::new(&connection).await?;
    // 음성은 다음에 켤 때 D-Bus 가 새로 띄운다.
    stop(&bus, VOICE).await;
    stop(&bus, POPUP).await;
    stop(&bus, DAEMON).await;
    bus.start_service_by_name(WellKnownName::try_from(DAEMON)?, 0).await?;
    if let Err(e) = bus.start_service_by_name(WellKnownName::try_from(POPUP)?, 0).await {
        // 데몬이 필요할 때 다시 띄운다.
        unim_log!("INDICATOR", "[Restart] 팝업 서비스 띄우기 실패: {}", e);
    }
    if korean {
        let path = "/org/atit/unim/InputMethod";
        let call = connection.call_method(Some(DAEMON), path, Some(DAEMON), "SetGlobalMode", &(true,));
        if !matches!(tokio::time::timeout(Duration::from_secs(1), call).await, Ok(Ok(_))) {
            unim_log!("INDICATOR", "[Restart] 한/영 상태를 옮기지 못함");
        }
    }
    restart_compositor_frontend();
    Ok(())
}

/// 버스 이름 `name` 을 가진 UNIM 프로세스를 끝내고 이름이 풀릴 때까지 기다린다.
async fn stop(bus: &DBusProxy<'_>, name: &'static str) {
    let Some(pid) = owner(bus, name).await else { return };
    let _ = kill(pid, Signal::SIGTERM);
    let mut waited = Duration::ZERO;
    while waited < STOP_TIMEOUT {
        tokio::time::sleep(STEP).await;
        waited += STEP;
        // 끝나자마자 누가 불러 새 프로세스가 이름을 이어받았을 수도 있다.
        if owner(bus, name).await != Some(pid) {
            return;
        }
    }
    unim_log!("INDICATOR", "[Restart] {} (PID {}) 이 끝나지 않아 강제로 끝냅니다", name, pid);
    let _ = kill(pid, Signal::SIGKILL);
    tokio::time::sleep(STEP * 2).await;
}

/// 이름의 주인이 UNIM 프로그램이면 그 PID.
async fn owner(bus: &DBusProxy<'_>, name: &'static str) -> Option<Pid> {
    let pid = bus.get_connection_unix_process_id(BusName::try_from(name).ok()?).await.ok()?;
    let exe = std::fs::read_link(format!("/proc/{pid}/exe")).ok()?;
    is_unim(&exe).then(|| i32::try_from(pid).ok().map(Pid::from_raw))?
}

fn is_unim(exe: &Path) -> bool {
    exe.file_name().and_then(|n| n.to_str()).is_some_and(|n| n.starts_with("unim-"))
}

/// `KWin` 이 직접 띄운 Wayland 입력기는 데몬의 자식이 아니라서 옛 데몬의 입력 칸을 쥔 채 남는다.
/// `KWin` 은 신호로 죽은 입력기를 새로 띄운다(`unim-frontends/wayland/src/dbus_client.rs`).
fn restart_compositor_frontend() {
    let bus = std::env::var("DBUS_SESSION_BUS_ADDRESS").ok();
    for pid in compositor_frontends(Path::new("/proc"), bus.as_deref()) {
        unim_log!("INDICATOR", "[Restart] 합성기가 띄운 Wayland 입력기(PID {}) 다시 시작", pid);
        let _ = kill(pid, Signal::SIGTERM);
    }
}

fn compositor_frontends(proc_dir: &Path, bus: Option<&str>) -> Vec<Pid> {
    let Ok(entries) = std::fs::read_dir(proc_dir) else { return Vec::new() };
    entries
        .filter_map(|e| Some(e.ok()?.path()))
        .filter(|dir| is_compositor_frontend(dir, bus))
        .filter_map(|dir: PathBuf| dir.file_name()?.to_str()?.parse().ok().map(Pid::from_raw))
        .collect()
}

/// 다른 사용자의 환경은 읽을 수 없으므로 우리 것만 남는다. 다른 세션 버스의 것은 건드리지 않는다.
fn is_compositor_frontend(dir: &Path, bus: Option<&str>) -> bool {
    if !std::fs::read_to_string(dir.join("comm")).is_ok_and(|c| c.trim() == "unim-wayland") {
        return false;
    }
    let Ok(environ) = std::fs::read(dir.join("environ")) else { return false };
    let var = |key: &str| {
        environ
            .split(|&b| b == 0)
            .find_map(|kv| kv.strip_prefix(key.as_bytes())?.strip_prefix(b"="))
    };
    var("WAYLAND_SOCKET").is_some_and(|v| !v.is_empty()) && var("DBUS_SESSION_BUS_ADDRESS") == bus.map(str::as_bytes)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_compositors_own_frontend_on_this_bus_is_restarted() {
        let root = std::env::temp_dir().join(format!("unim-restart-{}", std::process::id()));
        for (pid, comm, env) in [
            ("11", "unim-wayland", "WAYLAND_SOCKET=5\0DBUS_SESSION_BUS_ADDRESS=a\0"),
            ("12", "unim-wayland", "DBUS_SESSION_BUS_ADDRESS=a\0"), // 데몬의 자식
            ("13", "unim-wayland", "WAYLAND_SOCKET=5\0DBUS_SESSION_BUS_ADDRESS=b\0"),
            ("14", "kwin_wayland", "WAYLAND_SOCKET=5\0DBUS_SESSION_BUS_ADDRESS=a\0"),
        ] {
            let dir = root.join(pid);
            std::fs::create_dir_all(&dir).unwrap();
            std::fs::write(dir.join("comm"), format!("{comm}\n")).unwrap();
            std::fs::write(dir.join("environ"), env).unwrap();
        }
        let found = compositor_frontends(&root, Some("a"));
        std::fs::remove_dir_all(&root).unwrap();
        assert_eq!(found, [Pid::from_raw(11)]);
        assert!(is_unim(Path::new("/usr/libexec/unim-daemon (deleted)")));
        assert!(!is_unim(Path::new("/usr/bin/python3.12")));
    }
}
