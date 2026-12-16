//! `--log-file <경로>` — 표준 오류(stderr)를 파일로 돌린다(Windows 허브가 콘솔 없이 띄우므로 로그가 갈 곳이 없다).
//!
//! 시작할 때 1 MB 를 넘었으면 `<경로>.1` 로 돌리고(이전 `.1` 은 지움), 단축키 스레드의 2초 타이머가
//! 실행 중에도 크기를 보아 넘으면 같은 식으로 돌린다. 로그에는 인식한 글을 남기지 않는다(글자 수만 — 호출하는 쪽 규칙).

use std::ffi::OsString;
use std::os::windows::io::IntoRawHandle;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicIsize, Ordering};
use std::sync::OnceLock;

use windows::Win32::Foundation::{CloseHandle, HANDLE};
use windows::Win32::System::Console::{SetStdHandle, STD_ERROR_HANDLE};

/// 이 크기를 넘으면 돌린다.
const MAX_BYTES: u64 = 1024 * 1024;

static PATH: OnceLock<PathBuf> = OnceLock::new();
/// 지금 stderr 로 쓰는 파일 핸들(이전 것을 닫으려고 기억).
static CURRENT: AtomicIsize = AtomicIsize::new(0);

/// 돌린 파일 이름: `<경로>.1`.
pub fn rotated_name(path: &Path) -> PathBuf {
    let mut s: OsString = path.as_os_str().to_owned();
    s.push(".1");
    PathBuf::from(s)
}

fn rotate_if_big(path: &Path) {
    if std::fs::metadata(path)
        .map(|m| m.len() > MAX_BYTES)
        .unwrap_or(false)
    {
        let old = rotated_name(path);
        let _ = std::fs::remove_file(&old);
        let _ = std::fs::rename(path, old);
    }
}

/// `path` 를 열어(이어 쓰기) stderr 로 삼는다.
fn attach(path: &Path) -> Result<(), String> {
    let file = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)
        .map_err(|e| format!("로그 파일을 열지 못함 ({}): {e}", path.display()))?;
    let raw = file.into_raw_handle() as isize;
    // stderr 잠금을 쥔 채 바꾼다 — 쓰는 도중에 핸들이 닫히지 않게.
    let _g = std::io::stderr().lock();
    if let Err(e) = unsafe { SetStdHandle(STD_ERROR_HANDLE, HANDLE(raw as *mut _)) } {
        unsafe {
            let _ = CloseHandle(HANDLE(raw as *mut _));
        }
        return Err(format!("stderr 를 돌리지 못함: {e}"));
    }
    let prev = CURRENT.swap(raw, Ordering::SeqCst);
    if prev != 0 {
        unsafe {
            let _ = CloseHandle(HANDLE(prev as *mut _));
        }
    }
    Ok(())
}

pub fn init(path: &Path) -> Result<(), String> {
    if let Some(dir) = path.parent().filter(|d| !d.as_os_str().is_empty()) {
        let _ = std::fs::create_dir_all(dir);
    }
    rotate_if_big(path);
    attach(path)?;
    let _ = PATH.set(path.to_path_buf());
    Ok(())
}

/// 실행 중 크기를 보고 넘었으면 돌린다(단축키 스레드 타이머가 2초마다 부른다). 로그 파일이 없으면 아무것도 안 한다.
pub fn maybe_rotate() {
    let Some(path) = PATH.get() else { return };
    if std::fs::metadata(path)
        .map(|m| m.len() > MAX_BYTES)
        .unwrap_or(false)
    {
        rotate_if_big(path);
        let _ = attach(path);
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn rotated_name_appends_suffix() {
        let p = super::rotated_name(std::path::Path::new(r"C:\t\unim-voice.log"));
        assert!(p.to_string_lossy().ends_with("unim-voice.log.1"));
    }
}
