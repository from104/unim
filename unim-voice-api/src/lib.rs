//! 음성 인식 쪽(unim-asr 의 엔진 등록 목록·파이프라인)과 인식 엔진 사이의 약속.
//!
//! 엔진 크레이트는 이 크레이트에만 기댄다. 파이프라인·설정·다른 엔진을 알지 못한다.
//! 엔진 하나는 [`Engine`] 을 구현한 `static` 값 하나로 드러나고, unim-asr 의 등록 목록에
//! 한 줄로 들어간다. 엔진이 하는 일은 셋이다.
//! - 이 파일(과 카탈로그가 준 모델 종류)을 올릴 수 있는가 ([`Engine::claims`])
//! - 올리기 ([`Engine::load`]) → [`SpeechEngine`]
//! - 이 엔진이 쓸 수 있는 연산 장치 ([`Engine::gpu_devices`])
//!
//! 소리는 16 kHz mono f32 다([`SAMPLE_RATE`]). 엔진은 말 구간 하나를 통째로 받는다
//! ([`SpeechEngine::recognize`]). 소리를 받는 대로 글을 내는 엔진이 들어오면 이 trait 에 기본 구현이 있는
//! 메서드를 더한다 — 지금 엔진들은 고치지 않아도 된다.

use std::path::Path;

/// 엔진이 받는 소리의 표본률(Hz). 한 채널, f32.
pub const SAMPLE_RATE: u32 = 16_000;

/// 한 번 인식한 결과.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Recognized {
    pub text: String,
    /// 계산 시간(ms) — 로드·예열 제외. RTF 계산에 쓴다.
    pub compute_ms: f32,
}

/// 연산 장치 선호. 엔진이 해석한다(GPU 를 모르는 엔진은 셋 다 CPU 로 돈다).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DevicePref {
    /// GPU 가 있으면 GPU, 없으면 CPU.
    Auto,
    Gpu,
    Cpu,
}

/// 엔진이 쓸 수 있는 GPU 한 대.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GpuDevice {
    /// 엔진이 붙인 종류 이름(예 `Vulkan0`)
    pub kind: String,
    pub description: String,
    /// CPU 에 붙은 내장 그래픽
    pub integrated: bool,
}

/// 모델 올리기 요청.
#[derive(Debug, Clone, Copy)]
pub struct LoadRequest<'a> {
    /// 모델의 주 파일. 여러 파일 모델은 같은 폴더에 나머지가 있다.
    pub path: &'a Path,
    /// 카탈로그 항목이 적어 둔 모델 종류(엔진만 해석하는 값). 카탈로그 밖 파일이면 `None`.
    pub kind: Option<&'a str>,
    /// 언어 힌트(ISO 639-1, 예 `ko`). 쓰지 않는 엔진은 무시한다.
    pub language: &'a str,
    pub device: DevicePref,
}

/// 올라간 모델이 할 수 있는 것. 모르는 엔진은 빈 값(아무것도 못 함)이다.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ModelCaps {
    /// 숫자 변환(ITN)을 켜고 끌 수 있다.
    pub itn: bool,
    /// 언어를 주지 않으면 스스로 판별한다.
    pub lang_detect: bool,
    /// 알아듣는 언어(ISO 639-1). 비어 있으면 모른다.
    pub languages: Vec<String>,
}

/// 실행마다 바꿀 수 있는 인식 옵션. 모델을 다시 올리지 않고 바꾼다.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RunPrefs {
    /// 언어(ISO 639-1). `None` 은 모델이 판별한다(판별을 못 하는 모델은 올릴 때의 언어를 그대로 쓴다).
    pub language: Option<String>,
    /// 숫자 변환. `None` 은 모델 기본값. 스위치가 없는 모델은 무시한다.
    pub itn: Option<bool>,
}

impl Default for RunPrefs {
    fn default() -> Self {
        Self { language: Some("ko".to_string()), itn: None }
    }
}

/// 올라간 모델 하나.
pub trait SpeechEngine {
    /// 한 구간(16 kHz mono f32)을 인식한다.
    fn recognize(&mut self, pcm: &[f32]) -> Result<Recognized, String>;
    /// 실제로 올라간 연산 장치 이름(로그용).
    fn backend_name(&self) -> String;
    /// 이 모델이 할 수 있는 것.
    fn capabilities(&self) -> ModelCaps {
        ModelCaps::default()
    }
    /// 다음 구간부터 쓸 옵션. 모델이 못 하는 옵션은 무시하고, 무시한 까닭을 돌려준다(로그용).
    fn set_prefs(&mut self, _prefs: &RunPrefs) -> Vec<String> {
        Vec::new()
    }
}

/// 인식 엔진 하나. 구현은 엔진 크레이트의 `static` 값이다.
pub trait Engine: Sync {
    /// 설정·카탈로그가 쓰는 엔진 id(소문자, 예 `transcribe-cpp`). 한 번 정하면 바꾸지 않는다.
    fn id(&self) -> &'static str;
    /// 카탈로그 밖 파일(`--model`·`local:`)을 이 엔진이 올릴 수 있는가. `kind` 는 카탈로그가 준 값.
    fn claims(&self, path: &Path, kind: Option<&str>) -> bool;
    /// 모델을 올리고 예열까지 마친다.
    fn load(&self, req: &LoadRequest) -> Result<Box<dyn SpeechEngine>, String>;
    /// 이 엔진이 쓸 수 있는 GPU. GPU 를 쓰지 않는 엔진은 빈 목록.
    fn gpu_devices(&self) -> Vec<GpuDevice> {
        Vec::new()
    }
    /// 엔진 라이브러리의 진단 출력을 끈다.
    fn quiet_logs(&self) {}
}

/// 등록 목록에서 id 로 엔진을 찾는다.
pub fn find<'a>(engines: &[&'a dyn Engine], id: &str) -> Option<&'a dyn Engine> {
    engines.iter().copied().find(|e| e.id() == id)
}

/// 이 경로를 맡겠다는 첫 엔진.
pub fn claimant<'a>(engines: &[&'a dyn Engine], path: &Path, kind: Option<&str>) -> Option<&'a dyn Engine> {
    engines.iter().copied().find(|e| e.claims(path, kind))
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Echo;
    struct EchoModel;
    impl SpeechEngine for EchoModel {
        fn recognize(&mut self, pcm: &[f32]) -> Result<Recognized, String> {
            Ok(Recognized { text: pcm.len().to_string(), compute_ms: 0.0 })
        }
        fn backend_name(&self) -> String {
            "echo".into()
        }
    }
    impl Engine for Echo {
        fn id(&self) -> &'static str {
            "echo"
        }
        fn claims(&self, path: &Path, _kind: Option<&str>) -> bool {
            path.extension().is_some_and(|x| x == "echo")
        }
        fn load(&self, _req: &LoadRequest) -> Result<Box<dyn SpeechEngine>, String> {
            Ok(Box::new(EchoModel))
        }
    }
    static ECHO: Echo = Echo;

    #[test]
    fn find_and_claim() {
        let list: [&dyn Engine; 1] = [&ECHO];
        assert!(find(&list, "echo").is_some());
        assert!(find(&list, "other").is_none());
        assert!(claimant(&list, Path::new("/m/a.echo"), None).is_some());
        assert!(claimant(&list, Path::new("/m/a.gguf"), None).is_none());
        let req = LoadRequest { path: Path::new("/m/a.echo"), kind: None, language: "ko", device: DevicePref::Cpu };
        let mut m = ECHO.load(&req).unwrap();
        assert_eq!(m.recognize(&[0.0; 3]).unwrap().text, "3");
        assert!(ECHO.gpu_devices().is_empty());
    }
}
