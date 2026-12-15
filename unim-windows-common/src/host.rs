//! 입력기 DLL 이 올라간 호스트 프로세스 정보.

use std::sync::OnceLock;

/// 호스트 프로세스 실행 파일 이름(소문자, 예 `kakaotalk.exe`). 프로세스 상수라 1회만 구한다.
/// DLL 은 자신이 로드된 프로세스에서 동작하므로 `current_exe` 가 곧 호스트 exe 다.
pub fn exe_basename() -> Option<&'static str> {
    static CACHE: OnceLock<Option<String>> = OnceLock::new();
    CACHE
        .get_or_init(|| {
            std::env::current_exe().ok().and_then(|p| {
                p.file_name()
                    .and_then(|n| n.to_str())
                    .map(str::to_lowercase)
            })
        })
        .as_deref()
}
