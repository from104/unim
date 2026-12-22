//! UNIM 중앙 집중식 로깅 모듈
//!
//! `UNIM_DEVELOP=1` 환경 변수가 설정되면 모든 로그를 콘솔과 파일에 기록합니다.
//! 로그 형식: [YYYY/MM/DD HH:MM:SS] - [모듈] - 메세지
//!
//! 로그 파일은 `~/.unim-log/{session-tag}_{YYYY-MM-DD}_{progname}-{pid}.log` 로
//! 윈도우 세션·날짜·프로세스(앱) 단위로 분리 저장됩니다.
//! session-tag 우선순위: `XDG_SESSION_ID` > `WAYLAND_DISPLAY` > DISPLAY.
//! progname 은 `/proc/self/comm` 의 호스트 프로세스 이름 (GTK/Qt IM 모듈은
//! 호스트 앱 프로세스 안에서 동작하므로 자연스럽게 앱별 분리됨).

use std::fs::OpenOptions;
use std::io::Write;
use std::path::PathBuf;
use std::sync::OnceLock;

/// 개발 모드 상태 (한번만 체크)
static DEVELOP_MODE: OnceLock<bool> = OnceLock::new();

/// 개발 모드 체크
///
/// `UNIM_DEVELOP=1` 환경 변수가 설정되어 있으면 true를 반환합니다.
/// 이 값은 프로세스 수명 동안 캐시됩니다.
pub fn is_develop_mode() -> bool {
    *DEVELOP_MODE.get_or_init(|| {
        std::env::var("UNIM_DEVELOP")
            .is_ok_and(|v| v == "1")
    })
}

fn sanitize_tag(s: &str) -> String {
    s.chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
                c
            } else {
                '-'
            }
        })
        .collect()
}

/// 윈도우 세션 식별자 (파일명에 안전한 형태)
fn session_tag() -> String {
    fn nonempty(key: &str) -> Option<String> {
        std::env::var(key).ok().filter(|v| !v.is_empty())
    }

    if let Some(v) = nonempty("XDG_SESSION_ID") {
        return format!("xdg-{}", sanitize_tag(&v));
    }
    if let Some(v) = nonempty("WAYLAND_DISPLAY") {
        return format!("wl-{}", sanitize_tag(&v));
    }
    if let Some(v) = nonempty("DISPLAY") {
        return format!("x11-{}", sanitize_tag(&v));
    }
    "unknown".to_string()
}

/// 호스트 프로세스 이름 (GTK/Qt IM 모듈은 호스트 앱 안에서 동작).
/// `/proc/self/comm` → 실패 시 `current_exe()` basename → 실패 시 "unknown".
fn process_name() -> String {
    if let Ok(s) = std::fs::read_to_string("/proc/self/comm") {
        let trimmed = s.trim();
        if !trimmed.is_empty() {
            return sanitize_tag(trimmed);
        }
    }
    if let Ok(exe) = std::env::current_exe() {
        if let Some(name) = exe.file_name().and_then(|n| n.to_str()) {
            return sanitize_tag(name);
        }
    }
    "unknown".to_string()
}

/// 로그 폴더를 본인만 읽을 수 있게(0700) 만든다. 이미 있으면 권한을 좁힌다.
/// 로그에는 입력 흐름(특수 키·길이·앱 이름)이 남으므로 다른 계정이 읽지 못하게 한다.
fn ensure_private_dir(dir: &std::path::Path) {
    #[cfg(unix)]
    {
        use std::os::unix::fs::{DirBuilderExt, PermissionsExt};
        let _ = std::fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(dir);
        if let Ok(meta) = std::fs::metadata(dir) {
            if meta.permissions().mode() & 0o077 != 0 {
                let _ = std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700));
            }
        }
    }
    #[cfg(not(unix))]
    {
        let _ = std::fs::create_dir_all(dir);
    }
}

/// 로그용 키 표기. 글자를 만드는 키(인쇄 가능 keysym)는 값을 숨긴다 — 비밀번호 칸을
/// 못 알아본 앱에서도 로그로 입력을 복원할 수 없게. 특수 키·제어 문자는 진단을 위해 남긴다.
#[must_use]
pub fn key_for_log(keyval: u32) -> String {
    if keysym_is_printable(keyval) {
        "printable".to_string()
    } else {
        format!("{keyval:#x}")
    }
}

/// 글자를 만드는 keysym 인가: Latin-1 이상 일반 keysym, 숫자판 글자 키, 유니코드 keysym.
fn keysym_is_printable(keyval: u32) -> bool {
    (0x20..0xff00).contains(&keyval)
        || keyval == 0xff80 // KP_Space
        || (0xffaa..=0xffb9).contains(&keyval) // KP_Multiply..KP_9
        || keyval == 0xffbd // KP_Equal
        || (0x0100_0000..=0x0110_ffff).contains(&keyval)
}

/// 로그용 evdev 키코드 표기. 글자·숫자·기호·스페이스 줄의 키는 숨긴다(`key_for_log` 와 같은 이유).
#[must_use]
pub fn evdev_for_log(evdev: u32) -> String {
    let printable = matches!(evdev, 2..=13 | 16..=27 | 30..=41 | 43..=53 | 55 | 57 | 71..=83 | 86 | 96 | 98 | 117 | 121);
    if printable {
        "*".to_string()
    } else {
        evdev.to_string()
    }
}

/// 현재 세션·날짜·프로세스에 해당하는 로그 파일 경로.
#[must_use]
pub fn log_file_path() -> Option<PathBuf> {
    let home = dirs::home_dir()?;
    let log_dir = home.join(".unim-log");
    ensure_private_dir(&log_dir);
    let date = chrono::Local::now().format("%Y-%m-%d");
    let pid = std::process::id();
    Some(log_dir.join(format!(
        "{}_{}_{}-{}.log",
        session_tag(),
        date,
        process_name(),
        pid
    )))
}

/// 로그 출력 함수
///
/// 개발 모드가 활성화되면 로그를 콘솔(stderr)과 세션별 로그 파일에 기록합니다.
///
/// # Arguments
///
/// * `module` - 로그를 출력하는 모듈 이름 (예: "ENGINE", "DBUS", "XIM")
/// * `message` - 로그 메시지
pub fn log_message(module: &str, message: &str) {
    if !is_develop_mode() {
        return;
    }

    let timestamp = chrono::Local::now().format("%Y/%m/%d %H:%M:%S");
    let log_line = format!("[{timestamp}] - [{module}] - {message}");

    // 콘솔 출력
    eprintln!("{log_line}");

    // 파일 출력
    if let Some(log_path) = log_file_path() {
        let mut opts = OpenOptions::new();
        opts.create(true).append(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            opts.mode(0o600);
        }
        if let Ok(mut file) = opts.open(&log_path) {
            let _ = writeln!(file, "{log_line}");
        }
    }
}

/// 통합 로깅 매크로
///
/// `UNIM_DEVELOP=1` 환경 변수가 설정되면 로그를 출력합니다.
///
/// # Examples
///
/// ```no_run
/// use unim::unim_log;
///
/// let keycode = 42u16;
/// let new_mode = "Korean";
/// unim_log!("ENGINE", "키 입력 처리: keycode={:?}", keycode);
/// unim_log!("DBUS", "모드 변경: {:?}", new_mode);
/// ```
#[macro_export]
macro_rules! unim_log {
    ($module:expr, $($arg:tt)*) => {
        $crate::logging::log_message($module, &format!($($arg)*))
    };
}
