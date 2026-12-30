//! 음성 인식 엔진·모델 카탈로그·설치 상태 — unim-voice·CLI·설정 앱이 함께 읽는다.
//!
//! 카탈로그와 폴더를 인자로 받는 함수는 `unim-asr` 크레이트에 있고 여기서 그대로 다시 내보낸다
//! ([`unim_asr::catalog`]). 이 모듈에는 UNIM 의 모델 폴더 규칙(사용자·시스템·exe 옆)과 그 규칙을 쓰는
//! 함수만 둔다 — 다른 앱은 이 규칙을 쓰지 않는다.

use std::io;
use std::path::{Path, PathBuf};

pub use unim_asr::catalog::*;
pub use unim_asr::keywords;

use crate::config::VoiceModel;

/// 사용자 모델 폴더 — Linux `~/.local/share/unim/models`, Windows `%LOCALAPPDATA%\unim\models`
/// (로밍에 수백 MB 가 실리지 않게 로컬).
#[must_use]
pub fn user_dir() -> Option<PathBuf> {
    #[cfg(windows)]
    let data = dirs::data_local_dir();
    #[cfg(not(windows))]
    let data = dirs::data_dir();
    data.map(|d| d.join("unim").join("models"))
}

/// 시스템(읽기 전용) 모델 폴더들 — 받기·지우기 대상이 아니다.
#[must_use]
pub fn system_dirs() -> Vec<PathBuf> {
    #[cfg(not(windows))]
    {
        vec![PathBuf::from("/usr/share/unim/models")]
    }
    #[cfg(windows)]
    {
        Vec::new()
    }
}

/// 찾아볼 모든 폴더(우선순위 순): 사용자 → 시스템 → (Windows) exe 옆 `models\`.
#[must_use]
pub fn search_dirs() -> Vec<PathBuf> {
    let mut v: Vec<PathBuf> = user_dir().into_iter().collect();
    v.extend(system_dirs());
    #[cfg(windows)]
    if let Some(d) = std::env::current_exe().ok().and_then(|p| p.parent().map(|d| d.join("models"))) {
        v.push(d);
    }
    v
}

/// 기본 폴더들로 본 설치 상태.
#[must_use]
pub fn install_state_default(m: &VoiceModel) -> InstallState {
    install_state(m, &search_dirs())
}

/// 어느 모델이든 하나라도 설치돼 있는가(카탈로그·직접 넣은 파일) — "모델이 없다" 안내 판정용.
#[must_use]
pub fn any_model_installed() -> bool {
    any_model_installed_in(&search_dirs())
}

/// UNIM 사용자 폴더([`user_dir`])의 모델 파일과 `.part` 를 지운다. 지운 게 있으면 `true`.
/// 카탈로그에 없는 모델(`Auto`·직접 넣은 `local:` 파일)은 거부한다 — 시스템 폴더는 건드리지 않는다.
/// `busy(part)` 가 `true` 인 `.part`(다른 프로세스가 받는 중)가 하나라도 있으면 아무것도 지우지 않고
/// `ErrorKind::WouldBlock` 으로 거절한다. 잠금 검사는 코어에 의존성을 늘리지 않으려고 부르는 쪽이 넘긴다
/// (`unim_gui_common::voice_model_download::remove_model`).
///
/// # Errors
///
/// 파일·입출력이 실패하면 `io::Error` 를 돌려준다.
pub fn remove_user_copy(m: &VoiceModel, busy: &dyn Fn(&Path) -> bool) -> io::Result<bool> {
    match user_dir() {
        Some(d) => remove_user_copy_in(m, &d, busy),
        None => Ok(false),
    }
}
