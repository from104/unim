//! 숫자패드 팝업(`unim-osk.exe --pad`)을 띄운다.
//!
//! 설정에서 키패드 자판을 골랐고 팝업을 켜 두었으면 띄운다. 언제 보일지, 언제 끝날지는 그 프로세스가 스스로
//! 정한다(설정에서 끄면 끝난다). 이미 떠 있으면 새 프로세스가 바로 끝나므로 여기서는 설정이 바뀔 때만 띄운다.

use std::os::windows::io::AsRawHandle;
use std::os::windows::process::CommandExt;
use std::process::{Child, Command, Stdio};
use std::sync::{Mutex, PoisonError};
use std::time::{Duration, Instant, SystemTime};

use unim::config::Config;
use windows::Win32::Foundation::HANDLE;
use windows::Win32::System::JobObjects::AssignProcessToJobObject;

use crate::logln;
use crate::voice_proc::{kill_on_close_job, msi_running};

const CREATE_NO_WINDOW: u32 = 0x0800_0000;
const CHECK: Duration = Duration::from_secs(2);
/// 비정상으로 끝났으면 이만큼 뒤에 다시 띄운다.
const AGAIN: Duration = Duration::from_secs(60);

static CHILD: Mutex<Option<Child>> = Mutex::new(None);

pub fn start() {
    std::thread::spawn(|| {
        // 허브가 강제로 끝나도 팝업이 함께 끝나야, 다시 뜬 허브가 새 팝업을 자식으로 쥔다.
        let job = kill_on_close_job();
        let mut seen: Option<Option<SystemTime>> = None;
        let mut again: Option<Instant> = None;
        loop {
            let stamp = unim::paths::config_dir()
                .and_then(|d| std::fs::metadata(d.join("unim").join("config.json")).ok())
                .and_then(|m| m.modified().ok());
            // 설치 중에 띄우면 파일이 잠긴다. 끝난 뒤에 다시 본다.
            if crashed() {
                again = Some(Instant::now() + AGAIN);
            }
            let due = again.is_some_and(|at| Instant::now() >= at);
            if (due || seen != Some(stamp)) && !msi_running() {
                seen = Some(stamp);
                again = None;
                let korean = Config::load_from_default_path().engine.korean;
                if korean.keypad_popup && !korean.keypad_layout.is_empty() {
                    spawn(job);
                }
            }
            std::thread::sleep(CHECK);
        }
    });
}

/// 허브가 끝날 때 함께 끝낸다. 팝업은 누름과 뗌을 한 번에 보내므로 눌린 채 남는 글쇠가 없다.
pub fn shutdown() {
    if let Some(mut child) = CHILD.lock().unwrap_or_else(PoisonError::into_inner).take() {
        let _ = child.kill();
        let _ = child.wait();
    }
}

fn crashed() -> bool {
    let mut child = CHILD.lock().unwrap_or_else(PoisonError::into_inner);
    let Some(Ok(Some(status))) = child.as_mut().map(Child::try_wait) else { return false };
    *child = None;
    !status.success()
}

fn spawn(job: Option<HANDLE>) {
    let Some(exe) = std::env::current_exe().ok().and_then(|p| Some(p.parent()?.join("unim-osk.exe"))) else {
        return;
    };
    let mut cmd = Command::new(exe);
    // 작업 폴더를 설치 폴더로 두면 제거할 때 폴더가 남는다.
    if let Some(root) = std::env::var_os("SystemRoot") {
        cmd.current_dir(root);
    }
    let started = cmd
        .arg("--pad")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .creation_flags(CREATE_NO_WINDOW)
        .spawn();
    match started {
        // 먼저 띄운 것이 아직 돌면 새것은 스스로 바로 끝난다. 끝낼 때 필요한 것은 먼저 것이다.
        Ok(new) => {
            if let Some(job) = job {
                // SAFETY: 둘 다 살아 있는 핸들이다. job 은 허브가 끝날 때까지 닫지 않는다.
                unsafe {
                    let _ = AssignProcessToJobObject(job, HANDLE(new.as_raw_handle().cast()));
                }
            }
            let mut child = CHILD.lock().unwrap_or_else(PoisonError::into_inner);
            if !child.as_mut().is_some_and(|c| matches!(c.try_wait(), Ok(None))) {
                *child = Some(new);
            }
        }
        Err(e) => logln!("pad_proc: spawn failed ({e})"),
    }
}
