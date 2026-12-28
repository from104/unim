//! 음성 인식 엔진을 별도 프로그램으로 띄워 쓴다.
//!
//! 엔진 프로그램은 표준 입력으로 요청을 받고 표준 출력으로 답한다. 이름 있는 소켓이나 포트를 열지 않으므로
//! 다른 프로그램이 끼어들 자리가 없고, Linux·Windows·macOS 가 같은 코드를 쓴다.
//!
//! - [`wire`]: 프레임 모양과 메시지
//! - [`ProcessEngine`]: 서비스 쪽. [`unim_voice_api::Engine`] 을 구현해 붙박이 엔진과 똑같이 쓴다.
//! - [`serve`]: 엔진 쪽. 아무 [`unim_voice_api::Engine`] 이나 프로그램으로 만든다.
//!
//! 규약과 안전 규칙은 `docs/dev/architecture/voice-engine-process.md`.

#[cfg(windows)]
mod contain;
mod host;
#[cfg(feature = "sandbox")]
mod sandbox;
mod serve;
pub mod wire;

pub use host::{Limits, ProcessEngine};
#[cfg(feature = "sandbox")]
pub use sandbox::lock_down;
pub use serve::serve;
