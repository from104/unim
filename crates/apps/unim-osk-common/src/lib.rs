//! 화면 키보드(`unim-osk`)와 숫자패드 창(`unim-osk-pad`)이 함께 쓰는 것.
//!
//! 글쇠 모양(`ui/cell.slint`·`legend`·`icons`), 글쇠판 배치(`core`), 포커스를 받지 않는 창(`window`), 글쇠
//! 보내기(`inject`), 앱 바깥과 잇기(`session`), 모습 설정(`settings`), 번역(`locales`)을 둔다. 번역 파일은 두 창도
//! 이 크레이트의 것을 읽는다.

pub mod core;
pub mod icons;
pub mod inject;
pub mod labels;
pub mod launch;
pub mod legend;
pub mod session;
pub mod settings;
pub mod window;

use std::sync::OnceLock;

rust_i18n::i18n!("locales", fallback = "en");

pub const APP_ID: &str = "io.github.from104.unim.ScreenKeyboard";

static PAD: OnceLock<()> = OnceLock::new();

/// 이 프로세스는 숫자패드 창이다. 버스 이름·창 이름이 달라지므로 다른 것보다 먼저 부른다.
pub fn set_pad() {
    let _ = PAD.set(());
}

/// 화면 키보드가 아니라 숫자패드 창으로 떴는가.
pub(crate) fn is_pad() -> bool {
    PAD.get().is_some()
}
