//! 한글 입력 라이브러리. 글쇠를 받아 조합 중인 글자와 확정된 글자를 낸다.
//!
//! ```
//! use unim_hangul::HangulInput;
//!
//! let mut input = HangulInput::new("ko_2bulstd").unwrap();
//! for key in "gksrmf".chars() {
//!     input.press(key);
//! }
//! assert_eq!(input.take_commit(), "한");
//! assert_eq!(input.preedit(), "글");
//! assert_eq!(input.flush(), "글");
//! ```
//!
//! - [`HangulInput`]: 자판 하나를 골라 쓰는 입력 문맥. 대부분은 이것만 쓰면 된다
//! - [`text`]: 음절과 자모 사이 변환, 음절 경계
//! - [`hangul`]: 자모와 음절, 두벌식·세벌식·숫자패드 조합기, 모아치기 결합
//! - [`keystroke`]: 자판 명세를 읽고 검사해 글쇠 표로 만든다. 내장 자판은 `keystroke/keymap/*.json`
//! - [`keycode`]: 플랫폼 글쇠 번호와 글자
//! - [`layout`]: 내장 자판 이름과 별칭
//!
//! 입력기 설정(`Config`), 한자, 자동 오타 교정, 팝업은 모른다. 그쪽은 이 크레이트를 부르는 `unim` 이 맡고,
//! UNIM 의 다른 크레이트는 `unim::hangul` 처럼 `unim` 이 다시 내보낸 경로로 쓴다.

pub mod hangul;
pub mod input;
pub mod keycode;
pub mod keystroke;
pub mod layout;
pub mod text;

pub use input::{HangulInput, InputOptions, LayoutError};

#[cfg(feature = "unim")]
pub(crate) use unim_env::unim_log;

/// 단독으로 쓸 때는 로그를 남기지 않는다.
#[cfg(not(feature = "unim"))]
macro_rules! unim_log {
    ($module:expr, $($arg:tt)*) => {
        if false {
            let _ = ($module, format!($($arg)*));
        }
    };
}
#[cfg(not(feature = "unim"))]
pub(crate) use unim_log;
