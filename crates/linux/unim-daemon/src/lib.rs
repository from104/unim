//! UNIM 데몬 프로세스
//!
//! `DBus` 기반 입력 서비스를 제공하고 프론트엔드 모듈들을 관리합니다.

// jemalloc: glibc ptmalloc의 멀티 스레드 arena 증식(64MB 단위 mmap 누적)을 회피해
// 장시간 실행 시 RSS가 수 GB까지 치솟는 문제를 방지. Linux/glibc 타겟에서만 활성화.
#[cfg(all(target_os = "linux", not(target_env = "musl")))]
#[global_allocator]
static GLOBAL: tikv_jemallocator::Jemalloc = tikv_jemallocator::Jemalloc;

use clap::Parser;
use std::fs;
use std::io::{Read, Write};
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;
use unim::unim_log;

use tokio::sync::mpsc;
use zbus::Connection;

use unim_dbus::bus_lost::{self, BusLost};
use unim_dbus::engine_worker::spawn_engine_worker;
use unim_dbus::service::InputMethodService;
use unim_dbus::{BUS_NAME, INPUT_METHOD_PATH};

mod detach;
mod migration;

/// UNIM 입력기 데몬
#[derive(Parser, Debug)]
#[command(name = "unim-daemon", version, about = "UNIM 입력기 데몬")]
struct Args {
    /// 데몬화 없이 포그라운드에서 실행
    #[arg(short = 'n', long)]
    no_daemon: bool,

    /// 기존 데몬을 강제 종료하고 교체 실행
    #[arg(short = 'r', long)]
    replace: bool,

    /// 기존 데몬 실행 여부 확인 (실행 중이면 exit 0, 아니면 exit 1)
    #[arg(long)]
    check: bool,
}
/// 프론트엔드 모듈 종류
#[derive(Clone, Copy, Debug)]
enum Module {
    Xim,
    Wayland,
}

impl Module {
    fn binary_name(self) -> &'static str {
        match self {
            Module::Xim => "unim-xim",
            Module::Wayland => "unim-wayland",
        }
    }

    fn resolve_path(self) -> PathBuf {
        let name = self.binary_name();

        // 1. 환경 변수 (UNIM_XIM_PATH 등)
        let env_var = format!("UNIM_{}_PATH", name.replace('-', "_").to_uppercase());
        if let Ok(path) = std::env::var(&env_var) {
            let p = PathBuf::from(&path);
            if p.exists() {
                return p;
            }
        }

        // 2. 현재 실행 파일 기준 탐색
        if let Ok(exe_path) = std::env::current_exe()
            && let Some(exe_dir) = exe_path.parent() {
                // 같은 디렉토리 (주로 libexec)
                let sibling_path = exe_dir.join(name);
                if sibling_path.exists() {
                    return sibling_path;
                }
            }

        // 3. 빌드 디렉토리 (개발용)
        if std::env::var("UNIM_DEVELOP").is_ok()
            && let Ok(cwd) = std::env::current_dir() {
                let dev_paths = [
                    cwd.join("target/release").join(name),
                    cwd.join("target/debug").join(name),
                    cwd.join("../../../target/release").join(name),
                    cwd.join("../../../target/debug").join(name),
                ];
                for p in dev_paths {
                    if p.exists() {
                        return p;
                    }
                }
            }

        // 4. 시스템 표준 경로
        let system_paths = [
            PathBuf::from("/usr/local/libexec").join(name),
            PathBuf::from("/usr/libexec").join(name),
            PathBuf::from("/usr/local/bin").join(name),
            PathBuf::from("/usr/bin").join(name),
        ];
        for p in system_paths {
            if p.exists() {
                return p;
            }
        }

        // 5. PATH
        match which::which(name) {
            Ok(p) => p,
            Err(_) => PathBuf::from(name),
        }
    }

    fn description(self) -> &'static str {
        match self {
            Module::Xim => "XIM 서버",
            Module::Wayland => "Wayland IM",
        }
    }
}

/// 필요한 모듈을 감지합니다.
fn detect_required_modules() -> Vec<Module> {
    let mut modules = Vec::new();

    // X11 감지 (DISPLAY 환경 변수)
    if std::env::var("DISPLAY").is_ok() {
        modules.push(Module::Xim);
        unim_log!("DAEMON", "X11 환경 감지 - XIM 서버 추가");
    }

    // Wayland 감지 (WAYLAND_DISPLAY 환경 변수)
    if std::env::var("WAYLAND_DISPLAY").is_ok() {
        modules.push(Module::Wayland);
        unim_log!("DAEMON", "Wayland 환경 감지 - Wayland IM 추가");
    }

    modules
}

/// Flatpak IM 환경변수 override 처리 여부를 기록하는 가드 파일 경로
/// (`~/.config/unim/.flatpak-im-env-configured`). 매 데몬 기동마다 override 를
/// 재적용하지 않고 최초 1회만 시도하기 위함 (FUNC-LINUX-V02).
/// `unim-daemon/src/migration.rs` 의 `.migrated-v2` 가드 파일과 같은 디렉토리·패턴.
fn flatpak_im_env_guard_path() -> Option<PathBuf> {
    dirs::config_dir().map(|d| d.join("unim").join(".flatpak-im-env-configured"))
}

/// 가드 파일을 생성한다 (부모 디렉토리 없으면 생성).
fn write_guard_file(path: &PathBuf) -> std::io::Result<()> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    fs::File::create(path)?;
    Ok(())
}

/// flatpak 사용자 전역 override 에 지정 환경변수 키가 이미 설정돼 있는지 확인한다.
/// 이미 있다면 다른 입력기(fcitx5/ibus 등)가 설정해 둔 값일 수 있으므로 덮어쓰지
/// 않기 위한 선행 확인이다.
fn flatpak_env_override_exists(key: &str) -> bool {
    let output = Command::new("flatpak")
        .args(["override", "--user", "--show"])
        .output();
    match output {
        Ok(out) if out.status.success() => {
            let text = String::from_utf8_lossy(&out.stdout);
            let prefix = format!("{key}=");
            text.lines().any(|line| line.trim_start().starts_with(&prefix))
        }
        _ => false,
    }
}

/// Wayland 세션에서 Flatpak 앱의 IM 환경변수를 비운다.
///
/// Flatpak 샌드박스 안에는 UNIM IM 모듈이 없다. 호스트의 `QT_IM_MODULE=unim` 이
/// 그대로 들어가면 Qt 는 플러그인을 못 찾아 입력기 없이 뜬다(격리 `KWin` 실측: Qt6 에서
/// 한글 불가). 비워 두면 GTK·Qt 모두 Wayland text-input 으로 가고, 그 뒤는 컴포지터별
/// 입력기 경로가 받는다 — GNOME 은 확장, wlroots 계열은 input-method-v2, `KWin` 은
/// input-method-v1(`unim-wayland`). 그래서 GNOME 에 한정하지 않는다.
///
/// FUNC-LINUX-V02: 이전엔 매 기동마다 무조건 override 해 사용자 전역
/// `~/.local/share/flatpak/overrides/global` 을 조용히 덮어썼다(다른 입력기가
/// 설정해 둔 값도 포함). 이제 (1) 최초 1회만 시도하고(가드 파일), (2) 시도 전
/// 기존 override 값이 있으면 건드리지 않는다. 되돌리기(제거 시 원복)는
/// `debian/*.prerm`(A11 소유) 쪽 작업이라 이 파일에서는 처리하지 않는다.
fn configure_flatpak_im_env() {
    // Wayland 세션에서만 (X11 세션의 샌드박스 GTK 는 XIM 으로 간다)
    if std::env::var("WAYLAND_DISPLAY").is_err() {
        return;
    }

    // flatpak 명령어 존재 확인
    let flatpak_exists = Command::new("which")
        .arg("flatpak")
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .is_ok_and(|s| s.success());

    if !flatpak_exists {
        return;
    }

    // 최초 1회 가드: 이미 처리(성공이든 스킵이든)했다면 매 기동마다 다시
    // 확인·override 하지 않는다.
    let guard_path = flatpak_im_env_guard_path();
    if let Some(guard) = &guard_path
        && guard.exists() {
            return;
        }

    // 기존 override 가 있으면(다른 입력기가 설정했을 수 있음) 덮어쓰지 않는다.
    if flatpak_env_override_exists("QT_IM_MODULE") || flatpak_env_override_exists("GTK_IM_MODULE")
    {
        unim_log!(
            "DAEMON",
            "[Flatpak] 기존 QT_IM_MODULE/GTK_IM_MODULE override 발견 — 덮어쓰지 않고 건너뜁니다"
        );
        if let Some(guard) = &guard_path {
            let _ = write_guard_file(guard);
        }
        return;
    }

    unim_log!(
        "DAEMON",
        "[Flatpak] Wayland 감지 — Flatpak IM 환경변수 설정 시작 (최초 1회)"
    );

    // flatpak override --user --env=QT_IM_MODULE= --env=GTK_IM_MODULE=
    match Command::new("flatpak")
        .args([
            "override",
            "--user",
            "--env=QT_IM_MODULE=",
            "--env=GTK_IM_MODULE=",
        ])
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .output()
    {
        Ok(output) if output.status.success() => {
            unim_log!(
                "DAEMON",
                "[Flatpak] IM 환경변수 override 완료 (QT_IM_MODULE=, GTK_IM_MODULE= → text-input-v3 경로 사용)"
            );
            if let Some(guard) = &guard_path {
                let _ = write_guard_file(guard);
            }
        }
        Ok(output) => {
            let stderr = String::from_utf8_lossy(&output.stderr);
            unim_log!(
                "DAEMON",
                "[Flatpak] override 실패 (비치명적, 다음 기동에 재시도): {}",
                stderr.trim()
            );
            // 가드 미생성 — 실패는 다음 기동에서 재시도한다.
        }
        Err(e) => {
            unim_log!(
                "DAEMON",
                "[Flatpak] override 실행 오류 (비치명적, 다음 기동에 재시도): {}",
                e
            );
            // 가드 미생성 — 실패는 다음 기동에서 재시도한다.
        }
    }
}

/// 모듈 프로세스를 시작합니다.
///
/// (M-06 조치 중 "`start_module` 전 동일 바이너리 기존 인스턴스 확인"은 의도적으로
/// 넣지 않았다: `kill_existing_daemon` 은 SIGTERM 전송 후 200ms 만 대기하므로,
/// 그 창 안에서 새 인스턴스가 뜨면 구 인스턴스의 자식이 아직 안 죽었을 뿐인데
/// "이미 실행 중"으로 오판해 새 자식을 아예 안 띄우게 된다 — 구 자식이 이후
/// 실제로 죽으면 프론트엔드가 영구 부재로 남는, 원래 증상보다 나쁜 회귀다.
/// SIGTERM 합류만으로 정리 경로가 정상 실행되므로 이 부분은 생략한다.)
fn start_module(module: Module) -> Option<(String, Child)> {
    start_child(module.binary_name(), module.description(), Command::new(module.resolve_path()))
}

fn start_child(name: &str, description: &str, mut command: Command) -> Option<(String, Child)> {
    let path = std::path::PathBuf::from(command.get_program());
    command
        .stdin(Stdio::null())
        .stdout(Stdio::inherit())
        .stderr(Stdio::inherit());

    // 부모(unim-daemon)가 SIGKILL 등으로 비정상 종료돼도 자식이 고아로 남지
    // 않도록, 부모 사망 시 커널이 자식에게 SIGTERM 을 전달하게 한다
    // (PR_SET_PDEATHSIG). 정상 종료 경로(SIGINT/SIGTERM → 위 select! 이후
    // 명시적 process.kill())는 이 시그널과 무관하게 그대로 동작한다.
    #[cfg(target_os = "linux")]
    {
        use std::os::unix::process::CommandExt;
        unsafe {
            command.pre_exec(|| {
                if libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGTERM as libc::c_ulong) != 0 {
                    return Err(std::io::Error::last_os_error());
                }
                Ok(())
            });
        }
    }

    match command.spawn() {
        Ok(child) => {
            unim_log!("DAEMON", "{} ({:?}) 시작됨", description, path);
            Some((name.to_string(), child))
        }
        Err(err) => {
            unim_log!(
                "DAEMON",
                "{} ({:?}) 시작 실패: {}",
                description,
                path,
                err
            );
            None
        }
    }
}

/// 숫자패드 팝업(`unim-osk --pad`)을 띄우는 때를 안다. 언제 보이고 끝날지는 그 프로세스가 스스로 정하고(설정에서
/// 끄면 끝난다), 이미 떠 있으면 새 프로세스가 바로 끝난다. 그래서 설정 파일이 바뀔 때만 본다.
#[derive(Default)]
struct PadPopup {
    seen: Option<std::time::SystemTime>,
    /// 이때까지는 설정이 바뀔 때만 띄운다. 꾸러미가 아직 없거나 비정상으로 끝났으면 잠시 뒤 다시 해 본다.
    again: Option<std::time::Instant>,
    started: bool,
}

impl PadPopup {
    fn start_if_wanted(&mut self) -> Option<(String, Child)> {
        let stamp = unim::paths::config_dir()
            .and_then(|d| std::fs::metadata(d.join("unim").join("config.json")).ok())
            .and_then(|m| m.modified().ok());
        let due = self.again.is_some_and(|at| std::time::Instant::now() >= at);
        if self.started && self.seen == stamp && !due {
            return None;
        }
        (self.started, self.seen, self.again) = (true, stamp, None);
        if !unim::config::Config::load_from_default_path().engine.keypad_popup_wanted() {
            return None;
        }
        // 따로 설치하는 꾸러미라 없을 수 있다.
        let beside = std::env::current_exe().ok().and_then(|e| Some(e.parent()?.to_path_buf()));
        let path = std::env::var_os("PATH").unwrap_or_default();
        let found = beside
            .into_iter()
            .chain(std::env::split_paths(&path).filter(|d| d.is_absolute()))
            .map(|d| d.join("unim-osk"))
            .find(|p| p.is_file());
        let Some(program) = found else {
            self.retry_later();
            return None;
        };
        let mut command = Command::new(program);
        command.arg("--pad");
        start_child(Self::NAME, "숫자패드 팝업", command)
    }

    const NAME: &str = "unim-osk";

    fn retry_later(&mut self) {
        self.again = Some(std::time::Instant::now() + std::time::Duration::from_secs(60));
    }
}

/// popup-service 를 `DBus` 자동활성 trigger 한다. fire-and-forget.
///
/// `org.freedesktop.DBus.StartServiceByName` 은 dbus-daemon 표준 API 로,
/// 지정된 well-known name 의 service 를 activatable list 에서 찾아 spawn 한다.
/// 이미 떠 있으면 `AlreadyRunning` 반환, no-op. 부팅 직후 popup-service 가
/// 활성화되어 트레이/팝업이 즉시 준비됨. KDE 등 GNOME extension 외 환경 필수.
///
/// 이전엔 `call_method(... Peer.Ping ...)` 패턴을 썼으나 destination 라우팅이
/// 자기 자신(InputMethod) 으로 fallback 되어 `PopupService` 활성 트리거 실패함.
/// 표준 `StartServiceByName` 으로 destination 모호성 제거.
fn spawn_popup_service_kickstart(conn: &Connection) {
    let conn = conn.clone();
    tokio::spawn(async move {
        let dbus_proxy = match zbus::fdo::DBusProxy::new(&conn).await {
            Ok(p) => p,
            Err(e) => {
                unim_log!("DAEMON", "[Popup] DBusProxy 생성 실패 (비치명적): {}", e);
                return;
            }
        };
        let name = match zbus::names::WellKnownName::try_from("org.atit.unim.PopupService") {
            Ok(n) => n,
            Err(e) => {
                unim_log!("DAEMON", "[Popup] WellKnownName 파싱 실패: {}", e);
                return;
            }
        };
        match dbus_proxy.start_service_by_name(name, 0).await {
            Ok(reply) => unim_log!(
                "DAEMON",
                "[Popup] popup-service StartServiceByName 성공: reply={:?}",
                reply
            ),
            Err(e) => unim_log!(
                "DAEMON",
                "[Popup] popup-service 자동활성 실패 (비치명적, lazy activation fallback): {}",
                e
            ),
        }
    });
}

/// 우리 객체가 호출에 답할 때까지 기다린다. zbus 는 호출을 받는 태스크를 띄우기만 하고 돌아오는데, 그 태스크가
/// 듣기 전에 온 호출은 답 없이 버려진다. 우리 자신을 불러 보아 확인한다.
async fn wait_until_serving(connection: &Connection) {
    let me = connection.unique_name().cloned();
    for _ in 0..20 {
        let ping = connection.call_method(me.clone(), INPUT_METHOD_PATH, Some("org.freedesktop.DBus.Peer"), "Ping", &());
        if let Ok(Ok(_)) = tokio::time::timeout(Duration::from_millis(100), ping).await {
            return;
        }
    }
    unim_log!("DAEMON", "[DBus] 자기 호출에 답이 없음 — 그대로 시작합니다");
}

/// `DBus` 서비스를 시작합니다.
async fn start_dbus_service(
    engine_tx: mpsc::Sender<unim_dbus::service::EngineRequest>,
    notify_tx: mpsc::Sender<unim_dbus::notify_task::NotifyOut>,
    notify_rx: mpsc::Receiver<unim_dbus::notify_task::NotifyOut>,
) -> zbus::Result<Connection> {
    // DBus 프록시를 통해 이름 요청 (교체 허용 플래그 사용)
    use zbus::fdo::{DBusProxy, RequestNameFlags, RequestNameReply};

    let config = unim::config::Config::load_from_default_path();

    // 세션 버스에 먼저 연결
    let connection = Connection::session().await?;

    // 서비스 객체 등록 — 버스 이름보다 먼저 한다. 이름을 얻고 객체가 없는 틈에 온 호출은 zbus 가
    // 답 없이 버려, D-Bus 활성화로 데몬을 깨운 쪽(트레이 등)이 첫 호출에서 영영 기다린다.
    // 알림 전담 태스크·프런트엔드 등록자 감시는 서비스가 소유한 등록 목록을 공유해야 하므로 여기서 연결한다.
    let service = InputMethodService::new(config, engine_tx.clone(), connection.clone())
        .with_notify(notify_tx, notify_rx);
    // IBus 호환 레이어의 컨텍스트도 같은 소유자 레지스트리로 회수한다.
    let context_registry = service.context_registry();
    connection
        .object_server()
        .at(INPUT_METHOD_PATH, service)
        .await?;
    unim_log!("DAEMON", "[DBus] 서비스 등록: {}", INPUT_METHOD_PATH);
    wait_until_serving(&connection).await;

    let dbus_proxy = DBusProxy::new(&connection).await?;
    let flags = RequestNameFlags::ReplaceExisting | RequestNameFlags::AllowReplacement;

    let mut reply = dbus_proxy
        .request_name(BUS_NAME.try_into().unwrap(), flags)
        .await?;

    if reply == RequestNameReply::Exists {
        unim_log!(
            "DAEMON",
            "DBus 이름 '{}'이(가) 이미 사용 중입니다. 기존 프로세스 종료를 시도합니다.",
            BUS_NAME
        );
        let pid_file = get_pid_file_path();
        kill_existing_daemon(&pid_file);

        // 프로세스가 종료될 때까지 잠시 대기 후 재시도
        tokio::time::sleep(Duration::from_millis(500)).await;

        reply = dbus_proxy
            .request_name(BUS_NAME.try_into().unwrap(), flags)
            .await?;
    }

    match reply {
        RequestNameReply::PrimaryOwner => {
            unim_log!("DAEMON", "[DBus] 버스 이름 등록 성공: {}", BUS_NAME);
        }
        RequestNameReply::AlreadyOwner => {
            unim_log!("DAEMON", "[DBus] 이미 버스 이름의 소유자입니다");
        }
        RequestNameReply::InQueue => {
            unim_log!("DAEMON", "[DBus] 버스 이름 대기열에 추가되었습니다");
        }
        RequestNameReply::Exists => {
            unim_log!(
                "DAEMON",
                "[DBus] 버스 이름 등록 실패: 이미 다른 프로세스가 소유 중입니다."
            );
            return Err(zbus::Error::Failure("Name already taken".to_string()));
        }
    }

    // IBus 호환 레이어 시작 (Flatpak/Snap 앱 지원)
    match unim_dbus::ibus_compat::start_ibus_compat(engine_tx, &connection, context_registry).await {
        Ok(()) => {
            unim_log!("DAEMON", "[IBus Compat] IBus 호환 레이어 활성화됨");
        }
        Err(e) => {
            unim_log!(
                "DAEMON",
                "[IBus Compat] 시작 실패 (비치명적, 네이티브 모듈은 정상 동작): {}",
                e
            );
        }
    }

    Ok(connection)
}

/// 기존에 실행 중인 unim-daemon 프로세스를 찾아 종료합니다.
fn kill_existing_daemon(pid_file: &PathBuf) {
    let my_pid = std::process::id();

    // 1. PID 파일에서 읽은 PID 먼저 시도
    if let Some(pid) = read_pid_file(pid_file)
        && pid != my_pid && is_process_running(pid) {
            unim_log!(
                "DAEMON",
                "PID 파일에서 기존 데몬 감지 (PID: {}), 종료 시도",
                pid
            );
            let _ = Command::new("kill").arg(pid.to_string()).status();
            std::thread::sleep(Duration::from_millis(200));
        }

    // 2. pgrep으로 모든 unim-daemon 프로세스 PID 조회 (폴백)
    // `-f`(전체 커맨드라인 매치) 대신 `-x`(comm 정확 매치)를 쓴다. `-f` 는
    // `tail -f .../unim-daemon.log`, `journalctl -u unim-daemon`, 에디터로
    // 이 소스를 열어둔 프로세스까지 커맨드라인에 "unim-daemon" 문자열이
    // 포함된다는 이유만으로 오살상한다(FUNC-LINUX-V03). comm 은 15자로
    // truncate 되지만 "unim-daemon" 은 11자라 안전하게 정확 매치된다.
    let output = Command::new("pgrep")
        .arg("-x")
        .arg("-u")
        .arg(unsafe { libc::getuid() }.to_string())
        .arg("unim-daemon")
        .output();

    if let Ok(out) = output {
        let pids_str = String::from_utf8_lossy(&out.stdout);
        for pid_line in pids_str.lines() {
            if let Ok(pid) = pid_line.trim().parse::<u32>() {
                // 자기 자신과 다른 세션 버스의 데몬(시험용 dbus-run-session 등)은 제외 —
                // PID 파일을 버스마다 따로 두는 이유와 같다.
                if pid != my_pid && !on_other_session_bus(pid) {
                    unim_log!(
                        "DAEMON",
                        "기존 unim-daemon 프로세스 종료 시도 (PID: {})",
                        pid
                    );
                    // SIGTERM 전송
                    let _ = Command::new("kill").arg(pid.to_string()).status();
                }
            }
        }
    }
}

/// PID 파일 경로 반환 — 세션 버스마다 따로.
///
/// 데몬은 D-Bus 활성화(`-n --replace`)로 뜨는데, `--replace` 는 PID 파일의 데몬을 SIGTERM 으로
/// 끈다. 파일이 `$XDG_RUNTIME_DIR` 에 하나뿐이면 **다른 세션 버스**(dbus-run-session 으로 띄운
/// 시험용 셸·헤드리스 합성기 안의 GTK 앱이 활성화한 데몬)가 실제 데스크톱의 데몬을 끈다
/// (2026-12-01·02 실측 두 번). 그래서 기본 버스(`$XDG_RUNTIME_DIR/bus`)는 예전 이름을 그대로 쓰고,
/// 다른 버스는 주소 해시를 붙인 이름을 쓴다.
fn get_pid_file_path() -> PathBuf {
    // XDG_RUNTIME_DIR 이 없을 때 공용 /tmp 로 가면 다른 사용자가 PID 파일을 심어
    // `--replace` 가 엉뚱한 PID 를 kill 하게 만들 수 있다 → 본인 캐시 폴더로.
    let run_dir = dirs::runtime_dir()
        .or_else(|| dirs::cache_dir().map(|d| d.join("unim")))
        .unwrap_or_else(|| PathBuf::from("/tmp"));
    let _ = std::fs::create_dir_all(&run_dir);
    let bus = std::env::var("DBUS_SESSION_BUS_ADDRESS").ok();
    run_dir.join(pid_file_name(bus.as_deref(), &run_dir))
}

/// 버스 주소 → PID 파일 이름. 주소가 없거나 기본 버스면 `unim-daemon.pid`.
fn pid_file_name(bus: Option<&str>, run_dir: &std::path::Path) -> String {
    // `,guid=…` 같은 꼬리는 버리고 주소 본체만 본다.
    let addr = bus.map_or("", |b| b.split(',').next().unwrap_or("").trim());
    let default_bus = format!("unix:path={}", run_dir.join("bus").display());
    if addr.is_empty() || addr == default_bus {
        return "unim-daemon.pid".to_string();
    }
    // FNV-1a 64 — 빌드가 바뀌어도 같은 주소는 같은 이름(교체 때 옛 데몬을 찾는다).
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for b in addr.bytes() {
        h ^= u64::from(b);
        h = h.wrapping_mul(0x0100_0000_01b3);
    }
    format!("unim-daemon-{h:016x}.pid")
}

/// PID 파일에서 PID 읽기
fn read_pid_file(path: &PathBuf) -> Option<u32> {
    let mut file = fs::File::open(path).ok()?;
    let mut contents = String::new();
    file.read_to_string(&mut contents).ok()?;
    contents.trim().parse().ok()
}

/// PID 파일 쓰기
fn write_pid_file(path: &PathBuf) -> std::io::Result<()> {
    let mut file = fs::File::create(path)?;
    write!(file, "{}", std::process::id())?;
    Ok(())
}

/// PID 파일 무조건 삭제 (stale 파일 정리 등 "이 파일은 확실히 죽은 프로세스의 것"인
/// 경우 전용). 종료 경로에서는 대신 [`remove_own_pid_file`] 을 쓸 것 — 자기 것인지
/// 확인 없이 지우면 아래 레이스가 생긴다.
fn remove_pid_file(path: &PathBuf) {
    if path.exists() {
        let _ = fs::remove_file(path);
    }
}

/// 종료 시 자신의 PID 파일만 골라 삭제한다.
///
/// SIGTERM 을 받아 종료하는 시점(M-06)에는 `kill_existing_daemon` 이 SIGTERM 을
/// 보낸 뒤 단 200ms 만 대기하고 새 인스턴스가 같은 경로에 자신의 PID 를 이미
/// 덮어썼을 수 있다(`--replace`, D-Bus 재활성화 경로). 파일 내용을 확인하지 않고
/// 지우면 방금 시작된 새 인스턴스의 PID 파일이 사라져 다음 종료·중복 기동 검사가
/// 깨진다. 파일 내용이 자기 PID 와 일치할 때만 삭제한다.
fn remove_own_pid_file(path: &PathBuf) {
    match read_pid_file(path) {
        Some(pid) if pid == std::process::id() => remove_pid_file(path),
        Some(_) => {
            // 이미 다른(새) 인스턴스가 자신의 PID 로 덮어썼다 — 건드리지 않는다.
        }
        None => {
            // 파일이 없거나 파싱 불가 — 우리가 쓴 흔적이 없으므로 best-effort 정리.
            remove_pid_file(path);
        }
    }
}

/// 프로세스가 실행 중인지 확인 (kill -0 사용)
fn is_process_running(pid: u32) -> bool {
    // /proc/{pid} 가 있고 그 프로세스가 unim-daemon 일 때만 "실행 중" 으로 본다 (Linux 전용).
    // PID 는 재사용되므로 이름을 보지 않으면 `--replace` 가 무관한 프로세스를 kill 할 수 있다.
    // 본인 UID 인지도 본다 — 공용 /tmp 폴백 PID 파일에 다른 사용자가 자기 데몬 PID 를 심을 수 있다.
    use std::os::unix::fs::MetadataExt;
    let mine = std::fs::metadata(format!("/proc/{pid}"))
        .is_ok_and(|m| m.uid() == unsafe { libc::getuid() });
    mine && std::fs::read_to_string(format!("/proc/{pid}/comm"))
        .is_ok_and(|comm| comm.trim() == "unim-daemon")
}

/// `pid` 가 다른 세션 버스에 붙은 데몬인가. 환경의 `DBUS_SESSION_BUS_ADDRESS` 가 둘 다
/// 보이고 서로 다를 때만 참 — 모르면 거짓(예전처럼 끈다).
fn on_other_session_bus(pid: u32) -> bool {
    let Ok(mine) = std::env::var("DBUS_SESSION_BUS_ADDRESS") else {
        return false;
    };
    let Ok(environ) = std::fs::read(format!("/proc/{pid}/environ")) else {
        return false;
    };
    environ
        .split(|&b| b == 0)
        .find_map(|kv| kv.strip_prefix(b"DBUS_SESSION_BUS_ADDRESS="))
        .is_some_and(|theirs| theirs != mine.as_bytes())
}

/// 기존 데몬 실행 여부 확인
fn check_existing_daemon(pid_file: &PathBuf) -> Option<u32> {
    if let Some(pid) = read_pid_file(pid_file) {
        if is_process_running(pid) {
            return Some(pid);
        }
        // stale PID 파일 정리
        unim_log!("DAEMON", "Stale PID 파일 발견 (PID: {}), 삭제합니다", pid);
        remove_pid_file(pid_file);
    }
    None
}

/// 진입점. 데몬화(fork)는 반드시 tokio 런타임을 만들기 **전**에 한다 —
/// 런타임 스레드가 뜬 뒤 fork 하면 자식에는 호출 스레드만 남아 워커가 사라지고 교착한다.
///
/// # Panics
///
/// tokio 런타임을 만들지 못하면 멈춘다.
pub fn main() {
    // 로거 초기화
    env_logger::Builder::from_env(env_logger::Env::default().default_filter_or("info")).init();

    // CLI 인수 파싱
    let args = Args::parse();

    // PID 파일 경로
    let pid_file = get_pid_file_path();

    // --check 모드: 기존 데몬 실행 여부만 확인
    if args.check {
        if let Some(pid) = check_existing_daemon(&pid_file) {
            unim_log!("DAEMON", "unim-daemon이 실행 중입니다 (PID: {})", pid);
            std::process::exit(0);
        }
        unim_log!("DAEMON", "unim-daemon이 실행 중이지 않습니다");
        std::process::exit(1);
    }

    unim_log!("DAEMON", "UNIM 데몬 시작...");

    // 기존 데몬 확인
    if let Some(existing_pid) = check_existing_daemon(&pid_file) {
        if args.replace {
            unim_log!(
                "DAEMON",
                "기존 데몬 (PID: {}) 강제 종료 후 교체합니다",
                existing_pid
            );
            kill_existing_daemon(&pid_file);
            // 프로세스 종료 대기
            std::thread::sleep(Duration::from_millis(500));
        } else {
            unim_log!("DAEMON",
                "unim-daemon이 이미 실행 중입니다 (PID: {}). --replace 옵션으로 강제 교체할 수 있습니다.",
                existing_pid
            );
            std::process::exit(1);
        }
    }

    // GSettings → config.json 1회성 마이그레이션 (v2)
    // 가드 파일(.migrated-v2) 기반으로 첫 기동 시에만 동작.
    // DBus/엔진 초기화 전에 실행해 이관된 값이 엔진에 바로 반영되도록 한다.
    migration::migrate_v2();

    // 데몬화. 잠긴 PID 파일은 끝날 때까지 쥔다(둘째 데몬 방지).
    let _pid_lock = if args.no_daemon {
        // 포그라운드 모드에서는 수동으로 PID 파일 작성
        if let Err(err) = write_pid_file(&pid_file) {
            unim_log!("DAEMON", "PID 파일 작성 실패: {}", err);
        }
        None
    } else {
        match detach::detach(&pid_file) {
            Ok(lock) => {
                unim_log!("DAEMON", "데몬화 성공");
                Some(lock)
            }
            Err(err) => {
                unim_log!("DAEMON", "데몬화 실패: {}", err);
                std::process::exit(1);
            }
        }
    };

    // 종료 플래그
    tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .expect("tokio 런타임 생성 실패")
        .block_on(run(pid_file));
}

/// 데몬 본체 (데몬화 뒤 tokio 런타임 위에서 돈다).
async fn run(pid_file: PathBuf) {
    let config = unim::config::Config::load_from_default_path();
    unim_log!("DAEMON", "설정 로드 완료");

    let running = Arc::new(AtomicBool::new(true));
    let r = running.clone();

    // 종료 시 PID 파일 정리를 위한 클론
    let pid_file_cleanup = pid_file.clone();

    // 엔진 워커 시작
    // 상황 알림 채널(워커 → 알림 전담 태스크, NOTIFY_SPEC §3.2). 워커는 try_send 만 한다.
    let (notify_tx, notify_rx) =
        tokio::sync::mpsc::channel(unim_dbus::notify_task::NOTIFY_QUEUE_CAP);
    let engine_tx = spawn_engine_worker(config, notify_tx.clone());
    unim_log!("DAEMON", "엔진 워커 시작됨");

    // DBus 서비스 시작
    let connection = match start_dbus_service(engine_tx, notify_tx, notify_rx).await {
        Ok(conn) => {
            unim_log!("DAEMON", "[DBus] 서비스 시작 성공");
            conn
        }
        Err(err) => {
            unim_log!("DAEMON", "[DBus] 서비스 시작 실패: {}", err);
            remove_own_pid_file(&pid_file);
            std::process::exit(1);
        }
    };

    // popup-service 자동 활성화 kickstart.
    // GNOME extension 외 환경(KDE/XFCE/X11 등)에서는 popup-service 가 트레이/팝업의
    // 표시 책임을 진다. lazy DBus 자동활성에 맡기면 사용자가 첫 한자/이모지 키를
    // 누를 때까지 spawn 되지 않아 트레이도 안 뜨고 popup 응답도 지연된다.
    // org.freedesktop.DBus.Peer.Ping 은 모든 service 가 자동 구현하는 no-op 메서드.
    // 실패해도 lazy activation fallback 이 유효하므로 비치명적.
    spawn_popup_service_kickstart(&connection);

    spawn_memory_trim();

    // Flatpak 앱 IM 환경변수 설정 (Wayland 세션)
    configure_flatpak_im_env();

    // 필요한 모듈 감지 및 시작
    let modules = detect_required_modules();

    if modules.is_empty() {
        unim_log!(
            "DAEMON",
            "감지된 디스플레이 서버가 없습니다 (DBus 서비스만 실행)"
        );
    }

    let mut processes: Vec<(String, Child)> = modules
        .iter()
        .filter_map(|module: &Module| start_module(*module))
        .collect();

    unim_log!(
        "DAEMON",
        "{}개 프론트엔드 실행 중, DBus 서비스 활성",
        processes.len()
    );

    let shutdown_signal = async move {
        wait_shutdown_signal().await;
        r.store(false, Ordering::SeqCst);
    };

    let mut pad_popup = PadPopup::default();

    // 프로세스 모니터링 태스크
    let monitor_task = async {
        loop {
            if !running.load(Ordering::SeqCst) {
                break;
            }

            // 프로세스 상태 확인
            processes.retain_mut(|(name, process)| match process.try_wait() {
                Ok(Some(status)) => {
                    unim_log!("DAEMON", "{} 종료: {}", name, status);
                    if name == PadPopup::NAME && !status.success() {
                        pad_popup.retry_later();
                    }
                    false
                }
                Ok(None) => true,
                Err(err) => {
                    unim_log!("DAEMON", "{} 상태 확인 오류: {}", name, err);
                    false
                }
            });

            processes.extend(pad_popup.start_if_wanted());

            tokio::time::sleep(tokio::time::Duration::from_secs(1)).await;
        }
    };

    // 동시 실행: 종료 시그널, 모니터링, D-Bus 연결 감시
    let lost = tokio::select! {
        () = shutdown_signal => None,
        () = monitor_task => None,
        lost = bus_lost::wait(&connection) => Some(lost),
    };

    // 정리 - 남은 프로세스 종료
    for (name, mut process) in processes {
        unim_log!("DAEMON", "{} 종료 중...", name);
        if let Err(err) = process.kill() {
            unim_log!("DAEMON", "{} 종료 실패: {}", name, err);
        }
        // 제자리에서 다시 시작하면(exec) 새 데몬은 이 자식을 모른다. 여기서 거두지 않으면 좀비로 남는다.
        let _ = process.wait();
    }

    // IBus 호환 레이어 정리 (주소 파일 삭제)
    // `remove_address_file()` (unim-dbus/src/ibus_compat/address.rs) 는 파일에
    // 기록된 IBUS_DAEMON_PID 가 자신의 PID 와 일치할 때만 삭제한다 —
    // `remove_own_pid_file` 과 동일한 자기-소유 검증이라 --replace/D-Bus 재활성화
    // 레이스(새 인스턴스가 먼저 쓴 파일을 구 인스턴스가 지우는 것)로부터 안전하다.
    unim_dbus::ibus_compat::stop_ibus_compat();

    // PID 파일 정리 (자기 것일 때만 — 위 remove_own_pid_file 주석 참조)
    remove_own_pid_file(&pid_file_cleanup);

    match lost {
        Some(BusLost::ConnectionOnly(fresh)) => {
            unim_log!("DAEMON", "[DBus] 연결이 끊겨 데몬을 다시 시작합니다");
            // tokio 는 한 번 건 신호 처리기를 되돌리지 않는다. 넘겨주는 동안에도 듣지 않으면 로그아웃의
            // SIGTERM 이 무시된다.
            let done = tokio::select! {
                done = bus_lost::hand_over(connection, &fresh, BUS_NAME) => done,
                () = wait_shutdown_signal() => true,
            };
            if !done {
                // 이미 터미널에서 떨어져 나왔거나 포그라운드였으므로 다시 데몬화하지 않는다.
                bus_lost::restart_in_place(["-n"]);
            }
        }
        Some(BusLost::BusGone) => unim_log!("DAEMON", "[DBus] 세션 버스가 없어져 끝냅니다"),
        None => {}
    }

    unim_log!("DAEMON", "UNIM 데몬 종료");
}

/// 메모리 회수 주기 태스크: C 라이브러리(zbus 등) glibc malloc 영역의 여유 청크를
/// OS에 반환한다. jemalloc은 background thread로 자체 회수하므로 여기서는 glibc
/// 영역만 담당. 60초 간격은 장시간 실행 데몬에 충분히 자주다.
fn spawn_memory_trim() {
    tokio::spawn(async {
        let mut ticker = tokio::time::interval(Duration::from_secs(60));
        ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        ticker.tick().await; // 첫 tick 즉시 반환 소비
        loop {
            ticker.tick().await;
            #[cfg(all(target_os = "linux", not(target_env = "musl")))]
            // malloc_trim은 glibc 전용 — 다른 libc는 no-op 심볼이 없을 수 있으니 cfg로 제한.
            unsafe {
                libc::malloc_trim(0);
            }
        }
    });
}

/// 종료 시그널 핸들러 (tokio) — SIGINT(Ctrl+C)와 SIGTERM 을 동일하게 처리한다.
/// prerm 의 `pkill`(기본 SIGTERM), systemd stop, `--replace`/D-Bus 재활성화 경로의
/// `kill_existing_daemon` 이 모두 SIGTERM 을 보내는데, 기존엔 SIGINT 만 잡아서
/// 이 정리 코드(:634-638 자식 kill, ibus 주소 파일 삭제, PID 파일 삭제)가 전혀
/// 실행되지 않았다(M-06). 그 결과 고아 프론트엔드·잔존 PID/주소 파일이 누적됐다.
async fn wait_shutdown_signal() {
    #[cfg(unix)]
    {
        use tokio::signal::unix::{signal, SignalKind};
        match signal(SignalKind::terminate()) {
            Ok(mut sigterm) => {
                tokio::select! {
                    _ = tokio::signal::ctrl_c() => {
                        unim_log!("DAEMON", "종료 시그널 수신 (SIGINT)");
                    }
                    _ = sigterm.recv() => {
                        unim_log!("DAEMON", "종료 시그널 수신 (SIGTERM)");
                    }
                }
            }
            Err(err) => {
                // SIGTERM 핸들러 등록 실패 시 기존 동작(SIGINT 단독)으로 폴백.
                unim_log!(
                    "DAEMON",
                    "SIGTERM 핸들러 등록 실패, SIGINT 만 처리합니다: {}",
                    err
                );
                tokio::signal::ctrl_c().await.ok();
                unim_log!("DAEMON", "종료 시그널 수신 (SIGINT)");
            }
        }
    }
    #[cfg(not(unix))]
    {
        tokio::signal::ctrl_c().await.ok();
        unim_log!("DAEMON", "종료 시그널 수신");
    }
}

#[cfg(test)]
mod tests {
    use super::pid_file_name;
    use std::path::Path;

    #[test]
    fn default_bus_keeps_legacy_pid_name() {
        let run = Path::new("/run/user/1000");
        assert_eq!(pid_file_name(None, run), "unim-daemon.pid");
        assert_eq!(pid_file_name(Some(""), run), "unim-daemon.pid");
        assert_eq!(pid_file_name(Some("unix:path=/run/user/1000/bus"), run), "unim-daemon.pid");
        assert_eq!(
            pid_file_name(Some("unix:path=/run/user/1000/bus,guid=abc"), run),
            "unim-daemon.pid"
        );
    }

    #[test]
    fn other_bus_gets_its_own_stable_pid_name() {
        let run = Path::new("/run/user/1000");
        let a = pid_file_name(Some("unix:path=/tmp/dbus-CaBpYymR6O,guid=1"), run);
        let a2 = pid_file_name(Some("unix:path=/tmp/dbus-CaBpYymR6O,guid=2"), run);
        let b = pid_file_name(Some("unix:path=/tmp/dbus-OtherBus"), run);
        assert_ne!(a, "unim-daemon.pid");
        assert!(a.starts_with("unim-daemon-"));
        assert_eq!(std::path::Path::new(&a).extension().and_then(|e| e.to_str()), Some("pid"));
        assert_eq!(a, a2, "guid 꼬리는 무시");
        assert_ne!(a, b);
    }
}
