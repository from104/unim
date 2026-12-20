//! transcribe.cpp 엔진 — GGUF 모델(Cohere Transcribe·Qwen3-ASR·Whisper 등 이 라이브러리가 아는 구조)을 올린다.
//!
//! `unim-voice-api` 에만 기댄다. 언어는 요청의 힌트로 고정한다(자동 판별 모델이 외국어를 지어냈다).
//! 설정이 언어를 비우면(`RunPrefs.language = None`) 판별할 수 있는 모델에서만 판별에 맡긴다.
//! 모델을 올린 직후 0.5초 무음으로 한 번 돌려 예열한다 — Vulkan 첫 실행은 셰이더 컴파일로
//! 약 9초가 걸린다(실측). 무음 예열의 결과 텍스트는 버린다.

use std::path::Path;
use std::time::Instant;

use transcribe_cpp::{Backend, Feature, Itn, Model, ModelOptions, RunOptions, Session};
use unim_voice_api::{
    DevicePref, Engine, GpuDevice, LoadRequest, ModelCaps, Recognized, RunPrefs, SpeechEngine, SAMPLE_RATE,
};

/// 엔진 id(설정 값 `engine.voice.engine`)
pub const ID: &str = "transcribe-cpp";

/// 등록 목록에 넣는 값.
pub static ENGINE: TranscribeCpp = TranscribeCpp;

pub struct TranscribeCpp;

impl Engine for TranscribeCpp {
    fn id(&self) -> &'static str {
        ID
    }
    /// GGUF 파일(`.gguf`, 대소문자 무시).
    fn claims(&self, path: &Path, _kind: Option<&str>) -> bool {
        path.extension().and_then(|x| x.to_str()).is_some_and(|x| x.eq_ignore_ascii_case("gguf"))
    }
    fn load(&self, req: &LoadRequest) -> Result<Box<dyn SpeechEngine>, String> {
        Ok(Box::new(Asr::load(req.path, req.device, req.language)?))
    }
    fn gpu_devices(&self) -> Vec<GpuDevice> {
        gpu_devices()
    }
    fn quiet_logs(&self) {
        transcribe_cpp::disable_logging();
    }
}

fn backend_of(d: DevicePref) -> Backend {
    match d {
        DevicePref::Auto => Backend::Auto,
        DevicePref::Gpu => Backend::Vulkan,
        DevicePref::Cpu => Backend::Cpu,
    }
}

/// 백엔드를 초기화하고 GPU(`Gpu`·`Igpu`)만 돌려준다. 소프트웨어 Vulkan(lavapipe 등)은
/// CPU 형으로 보고돼 자연히 빠진다. 이 빌드에 Vulkan 이 없으면 항상 빈 목록이다.
fn gpu_devices() -> Vec<GpuDevice> {
    if transcribe_cpp::init_backends_default().is_err() {
        return Vec::new();
    }
    transcribe_cpp::devices()
        .into_iter()
        .filter(|d| matches!(d.device_type, transcribe_cpp::DeviceType::Gpu | transcribe_cpp::DeviceType::Igpu))
        .map(|d| GpuDevice {
            integrated: matches!(d.device_type, transcribe_cpp::DeviceType::Igpu),
            kind: d.kind,
            description: d.description,
        })
        .collect()
}

struct Asr {
    // 세션이 쓰는 동안 모델 핸들을 살려 둔다.
    _model: Model,
    session: Session,
    options: RunOptions,
    /// 실제로 올라간 백엔드 이름(로그용)
    backend_name: String,
    caps: ModelCaps,
    /// 올릴 때 받은 언어 — 판별을 못 하는 모델에 언어를 비우라고 하면 이 값을 쓴다.
    load_language: String,
}

impl Asr {
    /// 모델을 올리고 예열까지 마친다.
    fn load(model_path: &Path, device: DevicePref, language: &str) -> Result<Self, String> {
        transcribe_cpp::init_backends_default().map_err(|e| format!("백엔드 초기화 실패: {e}"))?;
        // GPU 를 못 박았는데 이 컴퓨터에 GPU 가 없으면 실패하지 않고 CPU 로 내려간다.
        let device = if device == DevicePref::Gpu && gpu_devices().is_empty() {
            eprintln!("unim-voice: 경고: GPU 를 찾지 못해 CPU 로 받아씁니다");
            DevicePref::Cpu
        } else {
            device
        };
        let mopts = ModelOptions { backend: backend_of(device), ..Default::default() };
        let model = Model::load_with(model_path, &mopts)
            .map_err(|e| format!("모델 로드 실패({}): {e}", model_path.display()))?;
        let backend_name = model.backend().to_string();
        let session = model.session().map_err(|e| format!("세션 생성 실패: {e}"))?;

        eprintln!("unim-voice: 모델 구조 {}", model.arch());
        let options = RunOptions { language: Some(language.to_string()), ..Default::default() };
        let caps = match model.capabilities() {
            Ok(c) => ModelCaps {
                itn: model.supports(Feature::Itn),
                lang_detect: c.supports_language_detect,
                languages: c.languages,
            },
            Err(_) => ModelCaps::default(),
        };

        let mut asr = Self { _model: model, session, options, backend_name, caps, load_language: language.to_string() };
        let silence = vec![0.0f32; SAMPLE_RATE as usize / 2];
        asr.session.run(&silence, &asr.options).map_err(|e| format!("예열 실패: {e}"))?;
        Ok(asr)
    }
}

impl SpeechEngine for Asr {
    fn recognize(&mut self, pcm: &[f32]) -> Result<Recognized, String> {
        let t0 = Instant::now();
        let r = self.session.run(pcm, &self.options).map_err(|e| format!("인식 실패: {e}"))?;
        let mut compute_ms = r.timings.encode_ms + r.timings.decode_ms;
        if compute_ms <= 0.0 {
            compute_ms = t0.elapsed().as_secs_f32() * 1000.0;
        }
        Ok(Recognized { text: r.text, compute_ms })
    }
    fn backend_name(&self) -> String {
        self.backend_name.clone()
    }
    fn capabilities(&self) -> ModelCaps {
        self.caps.clone()
    }
    fn set_prefs(&mut self, prefs: &RunPrefs) -> Vec<String> {
        let mut ignored = Vec::new();
        self.options.language = match &prefs.language {
            None if self.caps.lang_detect => None,
            None => {
                ignored.push(format!("언어 판별을 못 하는 모델이라 {} 로 둔다", self.load_language));
                Some(self.load_language.clone())
            }
            Some(l) if self.caps.languages.is_empty() || self.caps.languages.iter().any(|x| x == l) => Some(l.clone()),
            Some(l) => {
                ignored.push(format!("모델이 모르는 언어 {l} 라 {} 로 둔다", self.load_language));
                Some(self.load_language.clone())
            }
        };
        self.options.itn = match prefs.itn {
            Some(on) if self.caps.itn => if on { Itn::On } else { Itn::Off },
            Some(_) => {
                ignored.push("숫자 변환 스위치가 없는 모델".to_string());
                Itn::Default
            }
            None => Itn::Default,
        };
        ignored
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn claims_gguf_only() {
        assert!(ENGINE.claims(Path::new("/m/a.gguf"), None));
        assert!(ENGINE.claims(Path::new("/m/a.GGUF"), None));
        assert!(!ENGINE.claims(Path::new("/m/a.onnx"), None));
        assert!(!ENGINE.claims(Path::new("/m/gguf"), None));
    }
}
