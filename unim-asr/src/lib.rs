//! 음성 인식 공용 크레이트 — 엔진 id·모델 id 형, 모델 카탈로그, 엔진 등록 목록, 소리 게이트·VAD·후처리,
//! 모델 내려받기.
//!
//! UNIM 설정·D-Bus·IME 에 기대지 않는다. unim-voice(IME 상주 서비스)가 이 크레이트 위에 서고, 코어 `unim` 은
//! 형과 카탈로그를 `unim::config`·`unim::voice_models` 로 다시 내보낸다. 모델 폴더 위치 규칙은 부르는 쪽이
//! 정해 넘긴다 — UNIM 의 규칙(`~/.local/share/unim/models` 등)은 코어 `voice_models` 에 있다.
//!
//! 기능: 기본은 형·카탈로그만. `engine`(등록 목록·게이트·VAD·리샘플·후처리·파이프라인), `transcribe-cpp`·`sherpa`
//! (엔진), `vulkan`·`dynamic-backends`(transcribe.cpp 빌드 방식), `download`(받기), `capture`(마이크 목록·녹음 프로그램 넘김, Linux 용).

pub mod catalog;
pub mod keywords;
mod types;

pub use types::{Punctuation, VoiceBackend, VoiceEngine, VoiceLanguage, VoiceModel, VoiceModelOptions};

#[cfg(feature = "engine")]
pub mod audio;
#[cfg(feature = "engine")]
pub mod engine;
#[cfg(feature = "engine")]
pub mod pipeline;
#[cfg(feature = "engine")]
pub mod postprocess;
#[cfg(feature = "engine")]
pub mod resample;
#[cfg(feature = "engine")]
pub mod vad;

#[cfg(feature = "download")]
pub mod download;

#[cfg(feature = "capture")]
pub mod capture;
