//! `DBus` 서비스 구현 (서버 측)
//!
//! `org.atit.unim.InputMethod` 및 `org.atit.unim.InputContext` 서비스를 구현합니다.
//!
//! # 아키텍처 노트
//!
//! `InputEngine`은 `Send + Sync`를 구현하지 않으므로 (`HangulComposer` trait object),
//! 엔진은 별도의 전용 스레드에서 실행하고 채널을 통해 통신합니다.

use unim::unim_log;
// Popup DBus payload 타입은 `unim-popup-types` crate 가 단일 SoT 로 소유한다.
// daemon · popup-service · 추후 GNOME ext 가 동일하게 import.
pub use unim_popup_types::{
    popup_render_flags, EmojiShowPayload, HanjaCandidateResponse, PopupNavigatePayload,
    PopupRenderPayload, SpecialCharResponse,
};

mod types;
mod frontends;
mod input_method;
mod defer_gate;
pub(crate) mod popup_trust;
mod popup_emit;
mod input_context;

pub use types::{DeferOutcome, DeferredPopup, EmojiShowPayloadTuple, EngineRequest, EngineResponse, ExternalCommitPrep, ReplaceSurrounding, SelectHanjaOutcome, ToggleHanjaBookmarkResult};
pub(crate) use frontends::FrontendMap;
pub use input_method::InputMethodService;
pub use input_context::InputContextHandler;

/// 팝업 중계 서비스의 버스 이름. 팝업 메서드를 팝업 소유 컨텍스트로 대신 호출하므로
/// 컨텍스트 소유자가 아니어도 허용한다.
/// `SetConfig` 이 설정 파일 잠금을 기다리는 시간.
const CONFIG_LOCK_WAIT: std::time::Duration = std::time::Duration::from_secs(2);

/// `SetConfigJson` 입력 크기 상한.
const MAX_CONFIG_JSON_BYTES: usize = 1024 * 1024;

/// `SetConfig` 로 들어온 키 목록 중 엔진이 버릴 표기를 데몬 로그에 남긴다.
///
/// 반환값을 바꾸지 않는다(D-Bus API 호환 유지) — 차단이 아니라 진단이 목적이며,
/// 정책은 CLI·설정앱과 동일한 "저장은 하되 경고" 다. 엔진 쪽 파싱 로그
/// (`InputEngine::parse_switch_keys` 등)는 살아있는 컨텍스트가 리로드될 때만 찍히므로
/// (컨텍스트 0개면 로그가 전혀 안 남는다) 이 지점이 유일한 즉시 진단 창구가 되는
/// 경우가 있다. GNOME 확장·레거시 GTK 설정앱의 유일한 쓰기 창구이기도 하다.
///
/// 판정 술어(`is_valid`)는 반드시 **엔진이 그 필드를 실제로 파싱하는 함수**를 넘긴다 —
/// 전환키/한자키는 `InputEngine::parse_switch_key`, ATF 3종은
/// `InputEngine::parse_atf_hotkey`, 자동 영문은 `InputEngine::is_valid_auto_english_key`.
pub(crate) fn warn_invalid_keys(field: &str, keys: &[String], is_valid: impl Fn(&str) -> bool) {
    for name in keys {
        if !is_valid(name) {
            unim_log!(
                "DBUS",
                "[DBus] SetConfig {}: '{}' 은 엔진이 버리는 표기 — 무시됨",
                field,
                name
            );
        }
    }
}

/// 목록의 **모든** 항목이 파서에서 거부되는지 — 필수 키 목록이 통째로 비는 저장을 차단.
///
/// CLI `all_keys_invalid` 와 동일 정책: 부분 무효는 `warn_invalid_keys` 경고 후 저장,
/// 전 항목 무효는 엔진 파서가 전부 걸러 빈 목록 저장과 결과가 같아지므로(예:
/// `toggle_keys` 전무효 → 한/영 전환 불능) 명시적 빈 목록과 동일하게 `InvalidArgs` 반려.
/// ATF 토글 3종은 빈 목록이 정상 옵트아웃이므로 적용하지 않는다.
pub(crate) fn all_keys_invalid(keys: &[String], is_valid: impl Fn(&str) -> bool) -> bool {
    !keys.is_empty() && keys.iter().all(|k| !is_valid(k))
}
