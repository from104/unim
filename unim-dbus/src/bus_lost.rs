//! 세션 버스 연결이 끊긴 뒤의 뒤처리 — 다시 시작할지, 그냥 끝낼지.
//!
//! zbus 5.19.1 전의 판(6 은 6.9.0 전)은 규격 밖 메시지 하나로 수신을 멈춘다(RUSTSEC-2026-0724). 소켓은 열려 있어
//! 버스 이름은 그대로 쥔 채 아무 호출에도 답하지 않으므로, 밖에서는 "떠 있는데 먹통"으로 보인다.
//! 연결을 지켜보다가 수신이 멈추면 프로세스를 새로 시작한다. 지금 쓰는 판은 고쳐졌지만
//! 다른 이유로 연결이 끊기는 경우를 위해 남겨 둔다.
//!
//! 로그아웃처럼 버스 자체가 없어진 때는 다시 시작하지 않는다.

use std::time::Duration;

use unim::unim_log;
use zbus::fdo::DBusProxy;
use zbus::names::{BusName, WellKnownName};
use zbus::Connection;

/// 끊긴 뒤 버스를 다시 확인하기까지 두는 틈. 버스가 내려가는 중인지 가릴 시간을 주고, 같은 메시지가
/// 되풀이돼도 재시작이 초당 한 번을 넘지 않게 한다.
const SETTLE: Duration = Duration::from_secs(1);
/// 버스에 새로 붙어 보는 최대 시간.
const PROBE_TIMEOUT: Duration = Duration::from_secs(3);
/// 새 프로세스가 버스 이름을 잡기를 기다리는 최대 시간.
const ACTIVATE_TIMEOUT: Duration = Duration::from_secs(30);
/// 끊긴 연결을 닫는 최대 시간. 닫지 못해도 프로세스가 끝나면 소켓은 닫힌다.
const CLOSE_TIMEOUT: Duration = Duration::from_secs(1);

/// 연결이 끊긴 까닭.
#[derive(Debug)]
pub enum BusLost {
    /// 버스는 살아 있고 우리 연결만 끊겼다 — 다시 시작한다. 새로 연 연결을 함께 준다.
    ConnectionOnly(Connection),
    /// 버스에 다시 붙을 수 없다(로그아웃 등) — 다시 시작하지 않고 끝낸다.
    BusGone,
}

/// `connection` 이 끊길 때까지 기다렸다가 버스가 살아 있는지 가린다.
pub async fn wait(connection: &Connection) -> BusLost {
    connection.closed().await;
    tokio::time::sleep(SETTLE).await;
    match tokio::time::timeout(PROBE_TIMEOUT, Connection::session()).await {
        Ok(Ok(fresh)) => BusLost::ConnectionOnly(fresh),
        Ok(Err(_)) | Err(_) => BusLost::BusGone,
    }
}

/// 끊긴 연결 `old` 의 버스 이름을 놓고, 버스에 `name` 서비스를 새로 띄우게 한다.
///
/// 스스로 새 프로세스를 띄우지 않고 버스에 맡기는 까닭: 이름이 비는 순간 앱의 호출이 버스 활성화로
/// 데몬을 띄울 수 있어, 둘이 함께 뜨는 일을 막으려면 띄우는 쪽이 하나여야 한다.
///
/// 버스가 띄우기를 맡았으면 `true`. `false` 면 서비스 파일이 없는 설치처럼 버스가 거절한 때이니
/// 부른 쪽이 [`restart_in_place`] 로 직접 다시 시작한다. 답이 늦을 때는 새 프로세스가 아직 뜨는
/// 중일 수 있어 `true` 로 본다 — 여기서 직접 띄우면 데몬이 둘이 된다.
pub async fn hand_over(old: Connection, fresh: &Connection, name: &'static str) -> bool {
    match tokio::time::timeout(CLOSE_TIMEOUT, old.close()).await {
        Ok(Ok(())) => {}
        Ok(Err(e)) => unim_log!("DBUS", "[BusLost] 끊긴 연결 닫기 실패: {}", e),
        Err(_) => unim_log!("DBUS", "[BusLost] 끊긴 연결 닫기 응답 없음"),
    }
    match tokio::time::timeout(ACTIVATE_TIMEOUT, activate(fresh, name)).await {
        Ok(Ok(())) => true,
        Ok(Err(e)) => {
            unim_log!("DBUS", "[BusLost] {} 활성화 실패: {}", name, e);
            has_owner(fresh, name).await
        }
        Err(_) => {
            unim_log!("DBUS", "[BusLost] {} 활성화 응답 없음", name);
            true
        }
    }
}

async fn activate(fresh: &Connection, name: &'static str) -> zbus::Result<()> {
    let bus = DBusProxy::new(fresh).await?;
    bus.start_service_by_name(WellKnownName::try_from(name)?, 0).await?;
    Ok(())
}

async fn has_owner(fresh: &Connection, name: &'static str) -> bool {
    let (Ok(bus), Ok(name)) = (DBusProxy::new(fresh).await, BusName::try_from(name)) else {
        return false;
    };
    matches!(
        tokio::time::timeout(PROBE_TIMEOUT, bus.name_has_owner(name)).await,
        Ok(Ok(true))
    )
}

/// 같은 실행 파일로 이 프로세스를 갈아 끼운다(PID·부모·환경 유지). 열린 소켓과 잠금 파일은 모두
/// close-on-exec 라 새 프로세스로 넘어가지 않는다. 실패하면 오류 코드로 끝난다.
#[cfg(unix)]
pub fn restart_in_place<I, S>(args: I) -> !
where
    I: IntoIterator<Item = S>,
    S: AsRef<std::ffi::OsStr>,
{
    use std::os::unix::process::CommandExt;
    let error = match std::env::current_exe() {
        Ok(exe) => std::process::Command::new(installed_path(&exe)).args(args).exec(),
        Err(e) => e,
    };
    unim_log!("DBUS", "[BusLost] 다시 시작 실패: {}", error);
    std::process::exit(1);
}

/// 실행 중에 패키지가 바뀌면 커널이 옛 경로 뒤에 ` (deleted)` 를 붙인다. 그때는 같은 자리의 새 파일을 쓴다.
#[cfg(unix)]
fn installed_path(exe: &std::path::Path) -> std::path::PathBuf {
    exe.to_str()
        .and_then(|p| p.strip_suffix(" (deleted)"))
        .map_or_else(|| exe.to_path_buf(), std::path::PathBuf::from)
}

/// 도우미 프로세스(XIM·팝업)용: `connection` 이 끊기면 제자리에서 다시 시작하고, 버스가 없어졌으면
/// 끝낸다. 돌아오지 않는다.
#[cfg(unix)]
pub async fn restart_when_lost(connection: &Connection, tag: &'static str) -> ! {
    match wait(connection).await {
        BusLost::ConnectionOnly(_) => {
            unim_log!(tag, "[BusLost] D-Bus 연결이 끊겨 다시 시작합니다");
            restart_in_place(std::env::args_os().skip(1));
        }
        BusLost::BusGone => {
            unim_log!(tag, "[BusLost] 세션 버스가 없어져 끝냅니다");
            std::process::exit(0);
        }
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::installed_path;
    use std::path::Path;

    #[test]
    fn replaced_binary_resolves_to_the_new_file() {
        assert_eq!(installed_path(Path::new("/usr/libexec/unim-xim (deleted)")), Path::new("/usr/libexec/unim-xim"));
        assert_eq!(installed_path(Path::new("/usr/libexec/unim-xim")), Path::new("/usr/libexec/unim-xim"));
    }
}
