//! 데몬화: 터미널에서 떨어져 배경 프로세스가 된다.
//!
//! 두 번 fork 하고(가운데 프로세스가 `setsid` 로 새 세션을 만든다) 표준 입출력을 `/dev/null` 로 돌린 뒤
//! PID 파일을 잠그고 쓴다. 유지가 끊긴 `daemonize` 크레이트를 대신하며 순서와 결과는 같다.

use std::fs::{File, OpenOptions};
use std::io::{self, Seek, Write};
use std::os::fd::AsRawFd;
use std::path::Path;

/// 데몬이 만드는 파일의 권한 마스크(그룹 쓰기와 남의 접근을 막는다).
const UMASK: libc::mode_t = 0o027;

/// 배경 프로세스로 갈라진다. 부모는 여기서 끝나고, 돌아오는 것은 데몬이 된 손자 프로세스뿐이다.
///
/// 돌려주는 [`File`] 은 잠긴 PID 파일이다. 프로세스가 끝날 때까지 쥐고 있어야 둘째 데몬이 뜨지 못한다.
///
/// **스레드를 만들기 전에** 불러야 한다. fork 한 자식에는 부른 스레드만 남는다.
///
/// # Errors
///
/// fork·세션 분리·PID 파일 잠금이 실패하면 `io::Error` 를 돌려준다. 다른 데몬이 PID 파일을 쥐고 있으면
/// [`io::ErrorKind::WouldBlock`] 이다.
pub fn detach(pid_file: &Path) -> io::Result<File> {
    if let Some(child) = fork()? {
        // 가운데 프로세스가 끝날 때까지 기다렸다가 그 종료 코드로 끝난다.
        std::process::exit(wait_exit_code(child)?);
    }
    // 누구나 쓰는 /tmp 대신 루트 — 상대 경로 탐색이 남의 파일을 집지 않게.
    std::env::set_current_dir("/")?;
    // SAFETY: 인자 없는 시스템 호출이다. fork 직후라 프로세스 그룹 대표가 아니어서 실패하지 않는다.
    check(unsafe { libc::setsid() })?;
    // SAFETY: 실패하지 않는 시스템 호출이다.
    unsafe { libc::umask(UMASK) };
    if fork()?.is_some() {
        // 세션 대표는 끝난다 — 손자는 제어 터미널을 다시 얻을 수 없다.
        std::process::exit(0);
    }
    let lock = lock_pid_file(pid_file)?;
    silence_standard_streams()?;
    write_pid(lock)
}

/// 시스템 호출 결과가 -1 이면 `errno` 를 오류로 바꾼다.
fn check(ret: libc::c_int) -> io::Result<libc::c_int> {
    if ret == -1 {
        Err(io::Error::last_os_error())
    } else {
        Ok(ret)
    }
}

/// 부모에는 자식 PID 를, 자식에는 `None` 을 돌려준다.
fn fork() -> io::Result<Option<libc::pid_t>> {
    // SAFETY: 부르는 쪽이 스레드를 만들기 전이라(위 `detach` 문서) 자식에서 잠긴 자원이 남지 않는다.
    let pid = check(unsafe { libc::fork() })?;
    Ok((pid != 0).then_some(pid))
}

/// 자식이 끝나기를 기다려 종료 코드를 돌려준다. 시그널로 죽었으면 1.
fn wait_exit_code(child: libc::pid_t) -> io::Result<i32> {
    let mut status = 0;
    loop {
        // SAFETY: `status` 는 이 호출 동안 살아 있는 지역 변수다.
        match check(unsafe { libc::waitpid(child, &raw mut status, 0) }) {
            Ok(_) => break,
            Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
            Err(e) => return Err(e),
        }
    }
    Ok(if libc::WIFEXITED(status) { libc::WEXITSTATUS(status) } else { 1 })
}

/// PID 파일을 열어 잠근다. 잠그기 전에는 내용을 지우지 않는다(다른 데몬의 PID 일 수 있다).
fn lock_pid_file(path: &Path) -> io::Result<File> {
    let file = OpenOptions::new().write(true).create(true).truncate(false).open(path)?;
    file.try_lock()?;
    Ok(file)
}

/// 잠근 PID 파일에 자기 PID 를 쓴다.
fn write_pid(mut file: File) -> io::Result<File> {
    file.set_len(0)?;
    file.rewind()?;
    writeln!(file, "{}", std::process::id())?;
    Ok(file)
}

/// 표준 입력·출력·오류를 `/dev/null` 로 돌린다.
fn silence_standard_streams() -> io::Result<()> {
    let null = OpenOptions::new().read(true).write(true).open("/dev/null")?;
    for fd in [libc::STDIN_FILENO, libc::STDOUT_FILENO, libc::STDERR_FILENO] {
        // SAFETY: `null` 은 열려 있고, 표준 디스크립터를 덮어쓰는 것이 목적이다.
        check(unsafe { libc::dup2(null.as_raw_fd(), fd) })?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pid_file_lock_is_exclusive_and_keeps_owner_pid() {
        let path = std::env::temp_dir().join(format!("unim-detach-{}.pid", std::process::id()));
        std::fs::write(&path, "999999999999\n").unwrap();
        let held = write_pid(lock_pid_file(&path).unwrap()).unwrap();
        let me = format!("{}\n", std::process::id());
        assert_eq!(std::fs::read_to_string(&path).unwrap(), me, "옛 내용이 남지 않는다");

        let err = lock_pid_file(&path).expect_err("쥐고 있는 동안은 둘째가 잠그지 못한다");
        assert_eq!(err.kind(), io::ErrorKind::WouldBlock);
        assert_eq!(std::fs::read_to_string(&path).unwrap(), me, "실패한 쪽이 PID 를 지우지 않는다");

        drop(held);
        assert!(lock_pid_file(&path).is_ok());
        let _ = std::fs::remove_file(&path);
    }
}
