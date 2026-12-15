//! transcribe.cpp 엔진 — GGUF 모델(Cohere Transcribe·Qwen3-ASR·Whisper 등 이 라이브러리가 아는 구조)을 올린다.
//!
//! 언어는 카탈로그 항목의 힌트로 고정한다(자동 판별 모델이 외국어를 지어냈다). 결과가 이상하면(`postprocess::suspicion`)
//! 파이프라인이 그 구간을 버린다.
//! 모델을 올린 직후 0.5초 무음으로 한 번 돌려 예열한다 — Vulkan 첫 실행은 셰이더 컴파일로
//! 약 9초가 걸린다(실측). 무음 예열의 결과 텍스트는 버린다.

use std::path::Path;
use std::time::Instant;
use transcribe_cpp::{Backend, Model, ModelOptions, RunOptions, Session};

use super::{BackendChoice, GpuDevice, Recognized, SpeechEngine};
use crate::audio::SAMPLE_RATE;

impl From<BackendChoice> for Backend {
    fn from(b: BackendChoice) -> Self {
        match b {
            BackendChoice::Auto => Backend::Auto,
            BackendChoice::Vulkan => Backend::Vulkan,
            BackendChoice::Cpu => Backend::Cpu,
        }
    }
}

/// 라이브러리 진단 로그를 끈다.
pub fn quiet_logs() {
    transcribe_cpp::disable_logging();
}

/// 백엔드를 초기화하고 GPU(`Gpu`·`Igpu`)만 돌려준다. 소프트웨어 Vulkan(lavapipe 등)은
/// CPU 형으로 보고돼 자연히 빠진다. 이 빌드에 Vulkan 이 없으면 항상 빈 목록이다.
pub fn gpu_devices() -> Vec<GpuDevice> {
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

pub struct Asr {
    // 세션이 쓰는 동안 모델 핸들을 살려 둔다.
    _model: Model,
    session: Session,
    options: RunOptions,
    /// 실제로 올라간 백엔드 이름(로그용).
    pub backend_name: String,
}

impl Asr {
    /// 모델을 올리고 예열까지 마친다.
    pub fn load(model_path: &Path, backend: BackendChoice, language: &str) -> Result<Self, String> {
        transcribe_cpp::init_backends_default().map_err(|e| format!("백엔드 초기화 실패: {e}"))?;
        // GPU 를 못 박았는데 이 컴퓨터에 GPU 가 없으면 실패하지 않고 CPU 로 내려간다.
        let backend = if backend == BackendChoice::Vulkan && gpu_devices().is_empty() {
            eprintln!("unim-voice: 경고: GPU 를 찾지 못해 CPU 로 받아씁니다");
            BackendChoice::Cpu
        } else {
            backend
        };
        let mopts = ModelOptions { backend: backend.into(), ..Default::default() };
        let model = Model::load_with(model_path, &mopts)
            .map_err(|e| format!("모델 로드 실패({}): {e}", model_path.display()))?;
        let backend_name = model.backend().to_string();
        let session = model.session().map_err(|e| format!("세션 생성 실패: {e}"))?;

        eprintln!("unim-voice: 모델 구조 {}", model.arch());
        let options = RunOptions { language: Some(language.to_string()), ..Default::default() };

        let mut asr = Self { _model: model, session, options, backend_name };
        asr.warm_up()?;
        Ok(asr)
    }

    fn warm_up(&mut self) -> Result<(), String> {
        let silence = vec![0.0f32; SAMPLE_RATE as usize / 2];
        self.session
            .run(&silence, &self.options)
            .map(|_| ())
            .map_err(|e| format!("예열 실패: {e}"))
    }


    fn run(session: &mut Session, options: &RunOptions, pcm: &[f32]) -> Result<Recognized, String> {
        let t0 = Instant::now();
        let r = session.run(pcm, options).map_err(|e| format!("인식 실패: {e}"))?;
        let mut compute_ms = r.timings.encode_ms + r.timings.decode_ms;
        if compute_ms <= 0.0 {
            compute_ms = t0.elapsed().as_secs_f32() * 1000.0;
        }
        Ok(Recognized { text: r.text, compute_ms })
    }
}

impl SpeechEngine for Asr {
    fn recognize(&mut self, pcm: &[f32]) -> Result<Recognized, String> {
        Self::run(&mut self.session, &self.options, pcm)
    }
    fn backend_name(&self) -> String {
        self.backend_name.clone()
    }
}
