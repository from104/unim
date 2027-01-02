//! 한글 조합, 자판, 글쇠 해석.
//!
//! - `hangul`: 자모와 음절, 두벌식·세벌식·숫자패드 조합기, 모아치기 결합
//! - `keystroke`: 자판 명세를 읽고 검사해 글쇠 표로 만든다. 내장 자판은 `keystroke/keymap/*.json`
//! - `keycode`: 플랫폼 글쇠 번호와 글자
//! - `layout`: 내장 자판 이름과 별칭
//!
//! 입력기 설정(`Config`), 한자, 자동 오타 교정, 팝업은 모른다. 그쪽은 이 크레이트를 부르는 `unim` 이 맡고,
//! `unim` 밖의 크레이트는 `unim::hangul` 처럼 `unim` 이 다시 내보낸 경로로 쓴다.

pub mod hangul;
pub mod keycode;
pub mod keystroke;
pub mod layout;
