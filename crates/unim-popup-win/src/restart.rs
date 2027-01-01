//! 언어 표시 메뉴의 「다시 시작」(`unim-popup-win.exe --restart`).
//!
//! 허브(이 프로그램)와 그 자식인 음성·숫자패드 팝업을 새로 띄운다. 앱 안에 올라간 `unim_tsf.dll` 은
//! 밖에서 바꿀 수 없으므로, 그 부분은 앱을 다시 켜야 한다고 알린다([`announce`]).
//!
//! 메뉴는 **포커스를 가진 앱** 안에서 돌아 권한이 제각각이다. 관리자 권한 앱에서 바로 띄우면 허브가
//! 관리자 권한으로 뜨므로, 그때는 앞선 허브만 끝내고 새 허브는 탐색기의 권한으로 띄운다.

use std::os::windows::process::CommandExt;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use windows::core::{w, PCWSTR, PWSTR};
use windows::Win32::Foundation::{CloseHandle, HANDLE};
use windows::Win32::Security::{
    DuplicateTokenEx, GetTokenInformation, SecurityImpersonation, TokenElevation, TokenPrimary, TOKEN_ADJUST_DEFAULT,
    TOKEN_ADJUST_SESSIONID, TOKEN_ASSIGN_PRIMARY, TOKEN_DUPLICATE, TOKEN_ELEVATION, TOKEN_QUERY,
};
use windows::Win32::System::Pipes::GetNamedPipeServerProcessId;
use windows::Win32::System::Threading::{
    CreateProcessWithTokenW, GetCurrentProcess, OpenMutexW, OpenProcess, OpenProcessToken, TerminateProcess,
    WaitForSingleObject, CREATE_PROCESS_LOGON_FLAGS, PROCESS_CREATION_FLAGS, PROCESS_INFORMATION,
    PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_SYNCHRONIZE, PROCESS_TERMINATE, STARTUPINFOW,
    SYNCHRONIZATION_ACCESS_RIGHTS,
};
use windows::Win32::UI::WindowsAndMessaging::{
    GetShellWindow, GetWindowThreadProcessId, MessageBoxW, MB_ICONWARNING, MB_OK, MB_SETFOREGROUND,
};

use crate::protocol::ToastPayload;
use crate::{connect_hub, logln, to_wide, toast, voice_hub, voice_proc, write_control, SINGLETON_MUTEX};

const CREATE_NO_WINDOW: u32 = 0x0800_0000;
/// 스스로 끝나기를 기다리는 시간. 넘기면 강제로 끝낸다(자식은 job 이 함께 끝낸다).
const STOP_TIMEOUT: Duration = Duration::from_secs(5);
const TOAST_MS: u32 = 6000;

/// 도는 허브를 끝낸다. 이 프로세스가 이어받아도 되면 `true`.
pub fn stop_running_hub() -> bool {
    if voice_proc::msi_running() {
        logln!("restart: installer is running — ignored");
        warn(
            "프로그램을 설치하는 중이라 UNIM 을 다시 시작하지 않았습니다. 설치가 끝난 뒤에 다시 해 주세요.",
            "A program is being installed, so UNIM was not restarted. Try again when the installation has finished.",
        );
        return false;
    }
    // 허브를 끝내기 전에, 보통 권한으로 이어받을 길부터 마련한다.
    let user = if elevated() {
        let Some(token) = shell_token() else {
            // 탐색기가 없으면 허브에 맡긴다. 끝내 버리면 다시 띄울 수 없다.
            if !running_hub().is_some_and(|hub| hub.send("restart")) {
                warn_failed();
            }
            return false;
        };
        // UAC 를 끈 PC 는 모두가 관리자 권한이라 낮출 것이 없다. 그대로 이어받는다.
        (!token_elevated(&token)).then_some(token)
    } else {
        None
    };
    if let Some(hub) = running_hub() {
        stop(&hub);
    }
    let free = wait_until_free();
    let Some(token) = user else { return free };
    if free && let Err(e) = spawn_as(token.0) {
        logln!("restart: spawn as shell user failed ({e})");
        warn_failed();
    }
    false
}

fn stop(hub: &Hub) {
    logln!("restart: stopping hub pid={}", hub.pid);
    // 핸들을 먼저 쥐어, 기다리는 사이 PID 가 다른 프로세스에 다시 쓰여도 엉뚱한 것을 끝내지 않는다.
    // SAFETY: 연 핸들은 Owned 가 닫는다.
    let process = unsafe { OpenProcess(PROCESS_SYNCHRONIZE | PROCESS_TERMINATE, false, hub.pid) }.map(Owned);
    hub.send("shutdown");
    // 열지 못했으면 이미 끝났거나 손댈 수 없는 프로세스다. 부른 쪽이 이름이 풀리기만 기다린다.
    let Ok(process) = process else { return };
    let timeout = u32::try_from(STOP_TIMEOUT.as_millis()).unwrap_or(u32::MAX);
    // SAFETY: 바로 위에서 연 핸들이다.
    unsafe {
        if WaitForSingleObject(process.0, timeout).0 != 0 {
            logln!("restart: hub did not stop — terminating");
            let _ = TerminateProcess(process.0, 1);
            let _ = WaitForSingleObject(process.0, 1000);
        }
    }
}

/// 허브가 받은 `restart` — 제 권한으로 새 허브를 띄운다. 새 허브가 이 프로세스를 끝낸다.
/// 그 사이 거듭 온 요청은 버린다.
pub fn spawn_successor() {
    static LAST: Mutex<Option<Instant>> = Mutex::new(None);
    let mut last = LAST.lock().unwrap();
    if last.is_some_and(|t| t.elapsed() < STOP_TIMEOUT * 2) {
        return;
    }
    *last = Some(Instant::now());
    let result = std::env::current_exe().and_then(|exe| {
        let mut cmd = std::process::Command::new(exe);
        // 작업 폴더를 설치 폴더로 두면 제거할 때 폴더가 남는다.
        if let Some(root) = std::env::var_os("SystemRoot") {
            cmd.current_dir(root);
        }
        cmd.arg("--restart").creation_flags(CREATE_NO_WINDOW).spawn()
    });
    if let Err(e) = result {
        logln!("restart: spawn failed ({e})");
    }
}

/// 다시 시작했음을 알린다.
pub fn announce() {
    let (title, body) = if unim_windows_common::help::ui_language_is_korean() {
        ("UNIM 을 다시 시작했습니다", "열려 있는 앱의 한글 입력까지 새로 시작하려면 그 앱을 껐다 켜세요.")
    } else {
        ("UNIM has been restarted", "To restart Hangul input in an open app too, close and reopen that app.")
    };
    toast::show(
        &ToastPayload {
            kind: "restarted".to_owned(),
            key_hash: 0,
            title: title.to_owned(),
            body: body.to_owned(),
            duration_ms: TOAST_MS,
            corner: "auto".to_owned(),
            flags: 0,
        },
        0,
    );
}

/// 도는 허브와 이어진 파이프. PID 를 확인한 바로 그 연결로 명령을 보낸다. 끊고 다시 붙으면 허브가
/// 다음 연결을 받을 준비를 하는 사이라 놓칠 수 있다.
struct Hub {
    pipe: Owned,
    pid: u32,
}

impl Hub {
    fn send(&self, cmd: &str) -> bool {
        write_control(self.pipe.0, cmd)
    }
}

/// 화면 스레드가 멈춰 있어도 파이프는 받는다.
fn running_hub() -> Option<Hub> {
    let pipe = Owned(connect_hub().ok()?);
    let mut pid = 0;
    // SAFETY: 바로 위에서 연 파이프다.
    unsafe { GetNamedPipeServerProcessId(pipe.0, &raw mut pid) }.ok()?;
    // 파이프 이름은 누구나 먼저 만들 수 있다. 우리 프로그램일 때만 끝낸다.
    let ours = voice_hub::process_image_path(pid)
        .is_some_and(|p| p.rsplit('\\').next().is_some_and(|n| n.eq_ignore_ascii_case("unim-popup-win.exe")));
    (ours && pid != std::process::id()).then_some(Hub { pipe, pid })
}

/// 앞선 허브의 싱글턴 뮤텍스가 풀리기를 기다린다. 그새 앱이 새 허브를 띄웠으면 `false`.
fn wait_until_free() -> bool {
    let name = to_wide(SINGLETON_MUTEX);
    let until = Instant::now() + STOP_TIMEOUT;
    loop {
        // SAFETY: name 은 널로 끝난다. 열린 핸들은 바로 닫는다.
        let held = unsafe {
            OpenMutexW(SYNCHRONIZATION_ACCESS_RIGHTS(0x0010_0000), false, PCWSTR(name.as_ptr()))
                .map(|h| drop(CloseHandle(h)))
                .is_ok()
        };
        if !held {
            return true;
        }
        if Instant::now() >= until {
            logln!("restart: another hub is already running");
            return false;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
}

fn elevated() -> bool {
    let mut token = HANDLE::default();
    // SAFETY: 이 프로세스의 가상 핸들은 닫지 않아도 되고, 연 토큰은 Owned 가 닫는다.
    unsafe { OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &raw mut token) }.is_ok()
        && token_elevated(&Owned(token))
}

fn token_elevated(token: &Owned) -> bool {
    let mut elevation = TOKEN_ELEVATION::default();
    let mut len = 0;
    // SAFETY: 버퍼는 TOKEN_ELEVATION 크기다.
    let read = unsafe {
        GetTokenInformation(
            token.0,
            TokenElevation,
            Some((&raw mut elevation).cast()),
            unim_num::size_u32::<TOKEN_ELEVATION>(),
            &raw mut len,
        )
    };
    read.is_ok() && elevation.TokenIsElevated != 0
}

/// 로그인한 사용자의 보통 권한 토큰(탐색기의 것).
fn shell_token() -> Option<Owned> {
    let mut pid = 0;
    let mut token = HANDLE::default();
    let mut primary = HANDLE::default();
    // SAFETY: 연 핸들은 모두 Owned 가 닫는다.
    unsafe {
        GetWindowThreadProcessId(GetShellWindow(), Some(&raw mut pid));
        if pid == 0 {
            return None;
        }
        let process = Owned(OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid).ok()?);
        OpenProcessToken(process.0, TOKEN_DUPLICATE, &raw mut token).ok()?;
        let token = Owned(token);
        let access = TOKEN_QUERY | TOKEN_DUPLICATE | TOKEN_ASSIGN_PRIMARY | TOKEN_ADJUST_DEFAULT | TOKEN_ADJUST_SESSIONID;
        DuplicateTokenEx(token.0, access, None, SecurityImpersonation, TokenPrimary, &raw mut primary).ok()?;
    }
    Some(Owned(primary))
}

/// 이 프로그램을 `token` 의 권한으로 `--restart` 로 띄운다.
fn spawn_as(token: HANDLE) -> Result<(), String> {
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    let exe = exe.to_string_lossy();
    let mut command = to_wide(&format!("\"{exe}\" --restart"));
    let exe = to_wide(&exe);
    let dir = to_wide(&std::env::var("SystemRoot").unwrap_or_else(|_| "C:\\".to_owned()));
    let startup = STARTUPINFOW { cb: unim_num::size_u32::<STARTUPINFOW>(), ..Default::default() };
    let mut info = PROCESS_INFORMATION::default();
    // SAFETY: 문자열은 모두 널로 끝나고 호출 동안 살아 있다. 받은 핸들은 Owned 가 닫는다.
    unsafe {
        CreateProcessWithTokenW(
            token,
            CREATE_PROCESS_LOGON_FLAGS(0),
            PCWSTR(exe.as_ptr()),
            Some(PWSTR(command.as_mut_ptr())),
            PROCESS_CREATION_FLAGS(CREATE_NO_WINDOW),
            None,
            PCWSTR(dir.as_ptr()),
            &raw const startup,
            &raw mut info,
        )
        .map_err(|e| e.to_string())?;
        drop((Owned(info.hProcess), Owned(info.hThread)));
    }
    Ok(())
}

fn warn_failed() {
    warn(
        "UNIM 을 다시 시작하지 못했습니다. 다른 앱에서 다시 해 보거나, 로그아웃했다가 다시 로그인해 주세요.",
        "UNIM could not be restarted. Try again from another app, or sign out and back in.",
    );
}

fn warn(ko: &str, en: &str) {
    let body = to_wide(if unim_windows_common::help::ui_language_is_korean() { ko } else { en });
    // SAFETY: body 는 널로 끝나고 호출 동안 살아 있다.
    unsafe {
        MessageBoxW(None, PCWSTR(body.as_ptr()), w!("UNIM"), MB_OK | MB_ICONWARNING | MB_SETFOREGROUND);
    }
}

/// 드롭할 때 닫는 핸들.
struct Owned(HANDLE);

impl Drop for Owned {
    fn drop(&mut self) {
        // SAFETY: 이 값만이 핸들의 주인이다.
        unsafe {
            let _ = CloseHandle(self.0);
        }
    }
}
