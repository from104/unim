//! 상주 음성 프로세스(`unim-voice.exe --serve`) 감독 — 허브가 띄우고 지킨다(계획 §3, R10, R12).
//!
//! - 음성 입력이 설치돼 있고(`HKLM\SOFTWARE\atit.org\UNIM\Voice\InstallDir`, 64비트 보기) 인식 모델이
//!   하나라도 있으면 `<InstallDir>\unim-voice.exe --serve --log-file %TEMP%\unim-voice.log` 를 `CREATE_NO_WINDOW` 로 띄운다.
//!   둘 중 하나라도 없으면 5초마다 다시 본다(모델을 받으면 재로그인 없이 시작, 제거하면 키가 사라져 다시 안 띄움).
//!   음성은 본 MSI 에 늘 들어 있으므로, 모델을 받지 않은 사용자에게는 막대·단축키·프로세스가 없어야 한다.
//!   도는 중에 마지막 모델이 지워지면 자식을 끝내고 다시 기다린다.
//! - 자식 pid 를 기억한다 — 파이프 연결의 커널 pid 가 이것과 같을 때만 `role=voice` 로 인정(pipe 신원 규칙).
//! - 예상치 않은 종료는 1s→5s→30s 로 간격을 늘려 다시 띄우고, 5번 연속 실패하면 멈추고 토스트
//!   ([`crate::voice_logic::RestartPolicy`]).
//! - **Windows Installer 가 도는 동안(`Global\_MSIExecute` 뮤텍스)에는 띄우지 않는다** — MSI 의
//!   `util:CloseApplication` 으로 닫힌 exe 를 되살리면 파일이 잠긴다. 그 사이의 종료는 실패로 세지 않는다.
//! - 허브가 끝나면 자식도 끝난다: 작업 객체(`KILL_ON_JOB_CLOSE`) + 종료 시 명시적 종료.

use std::os::windows::io::AsRawHandle;
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, ExitStatus, Stdio};
use std::sync::atomic::{AtomicBool, AtomicIsize, AtomicU32, Ordering};
use std::time::{Duration, Instant};

use windows::core::{w, PCWSTR};
use windows::Win32::Foundation::{CloseHandle, HANDLE};
use windows::Win32::Storage::FileSystem::SYNCHRONIZE;
use windows::Win32::System::JobObjects::{
    AssignProcessToJobObject, CreateJobObjectW, JobObjectExtendedLimitInformation,
    SetInformationJobObject, TerminateJobObject, JOBOBJECT_EXTENDED_LIMIT_INFORMATION,
    JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
};
use windows::Win32::System::Registry::{
    RegGetValueW, HKEY_LOCAL_MACHINE, RRF_RT_REG_SZ, RRF_SUBKEY_WOW6464KEY,
};
use windows::Win32::System::Threading::{OpenMutexW, SYNCHRONIZATION_ACCESS_RIGHTS};

use crate::logln;
use crate::pipe_server::{wake_ui, Incoming, IncomingQueue};
use crate::voice_logic::{RestartDecision, RestartPolicy};

const CREATE_NO_WINDOW: u32 = 0x0800_0000;
const EXE_NAME: &str = "unim-voice.exe";

/// 허브 내부 사건(감독 스레드 → UI 스레드).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HubEvent {
    /// 5번 연속 실패해 더 띄우지 않는다.
    VoiceGaveUp,
    /// 음성을 쓸 수 있는지([`is_installed`])가 바뀜(작은 막대 표시 판단용).
    InstallChanged,
}

static CHILD_PID: AtomicU32 = AtomicU32::new(0);
static INSTALLED: AtomicBool = AtomicBool::new(false);
static STOP: AtomicBool = AtomicBool::new(false);
static JOB: AtomicIsize = AtomicIsize::new(0);

/// 지금 띄워 둔 자식 pid(없으면 0).
pub fn child_pid() -> u32 {
    CHILD_PID.load(Ordering::SeqCst)
}

/// 음성 입력을 쓸 수 있는가 — 설치돼 있고 받아 둔 모델이 있다(감독 스레드가 5초마다 갱신).
pub fn is_installed() -> bool {
    INSTALLED.load(Ordering::SeqCst)
}

/// 설치 폴더(레지스트리 `InstallDir`).
pub fn install_dir() -> Option<PathBuf> {
    let mut buf = vec![0u16; 1024];
    let mut size = u32::try_from(buf.len() * 2).unwrap_or(u32::MAX);
    let r = unsafe {
        RegGetValueW(
            HKEY_LOCAL_MACHINE,
            w!(r"SOFTWARE\atit.org\UNIM\Voice"),
            w!("InstallDir"),
            RRF_RT_REG_SZ | RRF_SUBKEY_WOW6464KEY,
            None,
            Some(buf.as_mut_ptr().cast::<core::ffi::c_void>()),
            Some(&raw mut size),
        )
    };
    if r.is_err() {
        return None;
    }
    let len = (size as usize / 2).min(buf.len());
    let s = String::from_utf16_lossy(&buf[..len]);
    let s = s.trim_end_matches('\0').trim();
    if s.is_empty() {
        None
    } else {
        Some(PathBuf::from(s))
    }
}

/// 인식 모델이 하나라도 있는가 — `unim-voice.exe` 가 찾는 폴더(사용자 폴더와 exe 옆 `models\`)를 본다.
fn has_model(dir: &Path) -> bool {
    let mut dirs: Vec<PathBuf> = unim::voice_models::user_dir().into_iter().collect();
    dirs.push(dir.join("models"));
    unim::voice_models::any_model_installed_in(&dirs)
}

/// `<InstallDir>\unim-voice.exe`.
pub fn exe_path() -> Option<PathBuf> {
    install_dir().map(|d| d.join(EXE_NAME))
}

/// Windows Installer 가 실행 중인가(`Global\_MSIExecute` 뮤텍스가 열리면 참).
pub fn msi_running() -> bool {
    unsafe {
        match OpenMutexW(
            SYNCHRONIZATION_ACCESS_RIGHTS(SYNCHRONIZE.0),
            false,
            w!(r"Global\_MSIExecute"),
        ) {
            Ok(h) => {
                let _ = CloseHandle(h);
                true
            }
            Err(_) => false,
        }
    }
}

/// 닫히면 안에 든 프로세스를 끝내는 job. 허브가 어떻게 끝나든 자식이 남지 않는다.
pub fn kill_on_close_job() -> Option<HANDLE> {
    unsafe {
        let job = CreateJobObjectW(None, PCWSTR::null()).ok()?;
        let mut info = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
        info.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
        let r = SetInformationJobObject(
            job,
            JobObjectExtendedLimitInformation,
            (&raw const info).cast::<core::ffi::c_void>(),
            unim_num::size_u32::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>(),
        );
        if r.is_err() {
            let _ = CloseHandle(job);
            return None;
        }
        Some(job)
    }
}

/// 중단 신호를 보며 최대 `d` 쉰다. 중단되면 true.
fn sleep_or_stop(d: Duration) -> bool {
    let end = Instant::now() + d;
    while Instant::now() < end {
        if STOP.load(Ordering::SeqCst) {
            return true;
        }
        std::thread::sleep(
            Duration::from_millis(100).min(end.saturating_duration_since(Instant::now())),
        );
    }
    STOP.load(Ordering::SeqCst)
}

fn push_event(queue: &IncomingQueue, hwnd_raw: isize, ev: HubEvent) {
    if let Ok(mut q) = queue.lock() {
        q.push_back(Incoming::Hub(ev));
    }
    wake_ui(hwnd_raw);
}

/// 감독 스레드를 1회 기동한다.
pub fn start(queue: IncomingQueue, hwnd_raw: isize) {
    std::thread::spawn(move || supervise(&queue, hwnd_raw));
}

/// 허브 종료 시 호출 — 자식을 끝낸다.
pub fn shutdown() {
    STOP.store(true, Ordering::SeqCst);
    let job = JOB.load(Ordering::SeqCst);
    if job != 0 {
        unsafe {
            let _ = TerminateJobObject(HANDLE(job as *mut _), 1);
        }
    }
}

/// 음성 프로세스를 창 없이 띄운다.
///
/// 작업 폴더를 설치 폴더로 두면 제거할 때 프로세스가 `voice` 폴더를 붙들어 빈 폴더가 남는다(win11 실측,
/// MSI 오류 2911). DLL 은 exe 옆에서 찾으므로 Windows 폴더로 둔다. ggml 은 작업 폴더에서도 DLL 을 찾으니
/// 사용자가 쓸 수 있는 폴더(`%TEMP%` 등)로 바꾸지 않는다.
fn spawn_voice(exe: &Path) -> std::io::Result<Child> {
    let log = std::env::temp_dir().join("unim-voice.log");
    let mut cmd = Command::new(exe);
    if let Some(root) = std::env::var_os("SystemRoot") {
        cmd.current_dir(root);
    }
    cmd.arg("--serve")
        .arg("--log-file")
        .arg(&log)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .creation_flags(CREATE_NO_WINDOW)
        .spawn()
}

/// 자식 프로세스를 기다린 결과.
enum ChildEnd {
    /// 스스로 끝났다(상태를 못 읽었으면 `None`).
    Exited(Option<ExitStatus>),
    /// 허브가 멈추며 끝냈다.
    Stopped,
    /// 마지막 모델이 지워져 끝냈다.
    NoModel,
}

/// 도는 자식을 두고 모델이 남아 있는지 다시 보는 간격.
const MODEL_CHECK: Duration = Duration::from_secs(5);

/// 자식이 끝나거나, 허브가 멈추거나, 마지막 모델이 지워질 때까지 기다린다.
fn wait_child(child: &mut Child, dir: &Path) -> ChildEnd {
    let mut checked = Instant::now();
    loop {
        match child.try_wait() {
            Ok(Some(s)) => return ChildEnd::Exited(Some(s)),
            Ok(None) => {}
            Err(e) => {
                logln!("voice_proc: try_wait failed ({e})");
                return ChildEnd::Exited(None);
            }
        }
        if STOP.load(Ordering::SeqCst) {
            let _ = child.kill();
            let _ = child.wait();
            return ChildEnd::Stopped;
        }
        if checked.elapsed() >= MODEL_CHECK {
            checked = Instant::now();
            if !has_model(dir) {
                let _ = child.kill();
                let _ = child.wait();
                return ChildEnd::NoModel;
            }
        }
        std::thread::sleep(Duration::from_millis(500));
    }
}

fn supervise(queue: &IncomingQueue, hwnd_raw: isize) {
    let job = kill_on_close_job();
    JOB.store(job.map_or(0, |j| j.0 as isize), Ordering::SeqCst);
    if job.is_none() {
        logln!("voice_proc: job object failed — child won't auto-die with hub");
    }
    let mut policy = RestartPolicy::default();
    let mut gave_up = false;
    let mut last_installed: Option<bool> = None;
    loop {
        if STOP.load(Ordering::SeqCst) {
            return;
        }
        let dir = install_dir().filter(|d| has_model(d));
        let installed = dir.is_some();
        INSTALLED.store(installed, Ordering::SeqCst);
        if last_installed != Some(installed) {
            last_installed = Some(installed);
            logln!("voice_proc: usable={installed} (installed + model)");
            push_event(queue, hwnd_raw, HubEvent::InstallChanged);
        }
        let Some(dir) = dir else {
            // 제거됐거나 모델이 없음 — 다음 설치에서 다시 시작할 수 있게 실패 기록을 지운다.
            gave_up = false;
            policy.reset();
            if sleep_or_stop(Duration::from_secs(5)) {
                return;
            }
            continue;
        };
        if gave_up {
            if sleep_or_stop(Duration::from_secs(5)) {
                return;
            }
            continue;
        }
        let exe = dir.join(EXE_NAME);
        // 설치 프로그램이 도는 동안·파일이 아직 없을 때는 띄우지 않는다.
        if msi_running() || !exe.exists() {
            if sleep_or_stop(Duration::from_secs(2)) {
                return;
            }
            continue;
        }

        let mut child = match spawn_voice(&exe) {
            Ok(c) => c,
            Err(e) => {
                logln!("voice_proc: spawn failed ({e})");
                match policy.on_unexpected_exit(Duration::ZERO) {
                    RestartDecision::After(d) => {
                        if sleep_or_stop(d) {
                            return;
                        }
                    }
                    RestartDecision::GiveUp => {
                        gave_up = true;
                        push_event(queue, hwnd_raw, HubEvent::VoiceGaveUp);
                    }
                }
                continue;
            }
        };
        let pid = child.id();
        CHILD_PID.store(pid, Ordering::SeqCst);
        if let Some(j) = job {
            unsafe {
                let _ = AssignProcessToJobObject(j, HANDLE(child.as_raw_handle().cast()));
            }
        }
        logln!("voice_proc: spawned pid={pid} exe={}", exe.display());
        let started = Instant::now();
        let ended = wait_child(&mut child, &dir);
        CHILD_PID.store(0, Ordering::SeqCst);
        let status = match ended {
            ChildEnd::Exited(status) => status,
            ChildEnd::Stopped => return,
            ChildEnd::NoModel => {
                logln!("voice_proc: last model removed — stopped pid={pid}");
                continue;
            }
        };
        logln!(
            "voice_proc: child exited status={status:?} after {:?}",
            started.elapsed()
        );
        // 설치·제거 중이거나 파일·키·모델이 사라졌다면 예상된 종료다.
        if msi_running() || install_dir().is_none() || !exe.exists() || !has_model(&dir) {
            policy.reset();
            continue;
        }
        match policy.on_unexpected_exit(started.elapsed()) {
            RestartDecision::After(d) => {
                logln!("voice_proc: restart in {d:?}");
                if sleep_or_stop(d) {
                    return;
                }
            }
            RestartDecision::GiveUp => {
                logln!("voice_proc: 5 consecutive failures — giving up");
                gave_up = true;
                push_event(queue, hwnd_raw, HubEvent::VoiceGaveUp);
            }
        }
    }
}
