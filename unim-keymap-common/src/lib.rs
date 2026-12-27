//! UNIM 키맵 도구 공통 위젯·상태·직렬화 헬퍼.
//!
//! `unim-keymap-studio` (보기·편집)와 `unim-typing-practice` (타자 연습)가 함께
//! 쓰는 키 배치 규칙·`ProfileRegistry` 래퍼·JSON 저장 헬퍼를 제공한다.
//! 옛 GTK4 키보드 위젯(`keyboard_view`)은 `gtk` 기능을 켤 때만 빌드한다(Windows 빌드는 GTK 없음).
//!
//! GUI 라이브러리이므로 `unim-gui-common`(트레이/DBus)에는 의존하지 않고,
//! 동일한 `init_locale()` 헬퍼만 다시 노출한다 — 두 바이너리에서 한 줄로
//! 로케일을 맞출 수 있게.

rust_i18n::i18n!("locales", fallback = "en");

#[cfg(feature = "gtk")]
pub mod keyboard_view;
#[cfg(feature = "active-layout")]
pub mod active_layout;
pub mod board;
pub mod category;
pub mod fonts;
pub mod import;
pub mod keyboard_widget;
pub mod locale;
pub mod name_validator;
pub mod normalize;
pub mod serializable;
pub mod state;

#[cfg(feature = "gtk")]
pub use keyboard_view::KeyboardView;
pub use keyboard_widget::qwerty_position;
pub use locale::{detect_locale, init_locale};
pub use serializable::{
    is_safe_file_name, is_valid_profile_name, layout_user_dir, layout_user_path, save_profile_json,
    has_ignored_row1_hangul, inactive_rule_set_warning, unpack_lone_double_needs_rule_set,
    validate_profile, SaveError,
};
pub use state::SharedRegistry;
