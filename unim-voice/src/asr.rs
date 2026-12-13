//! 음성 인식기 — transcribe.cpp 래퍼(Cohere Transcribe 2.0 / Nano. `--model` 로는 다른 GGUF 도 올린다).
//!
//! 언어는 한국어 고정(자동 판별 모델이 외국어를 지어냈다). 결과가 이상하면(`postprocess::suspicion`)
//! 파이프라인이 그 구간을 버린다.
//! 모델을 올린 직후 0.5초 무음으로 한 번 돌려 예열한다 — Vulkan 첫 실행은 셰이더 컴파일로
//! 약 9초가 걸린다(실측). 무음 예열의 결과 텍스트는 버린다.

use std::path::Path;
use std::time::Instant;
use transcribe_cpp::{Backend, Model, ModelOptions, RunOptions, Session};

use crate::audio::SAMPLE_RATE;

/// 백엔드 선택(설정·CLI 값).
#[derive(Debug, Clone, Copy, PartialEq, Eq, clap::ValueEnum)]
pub enum BackendChoice {
    /// Vulkan 우선, 없으면 CPU.
    Auto,
    Vulkan,
    Cpu,
}

impl From<BackendChoice> for Backend {
    fn from(b: BackendChoice) -> Self {
        match b {
            BackendChoice::Auto => Backend::Auto,
            BackendChoice::Vulkan => Backend::Vulkan,
            BackendChoice::Cpu => Backend::Cpu,
        }
    }
}

/// 이 컴퓨터에서 쓸 수 있는 GPU 한 대 (`--list-devices` 출력 한 줄).
pub struct GpuDevice {
    pub kind: String,
    pub description: String,
    /// CPU 에 붙은 내장 그래픽(`Igpu`). 회사 PC UHD 630 실측에서 CPU 보다 약 2배 느렸다(2026-12-02).
    pub integrated: bool,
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

/// 한 번 인식한 결과.
pub struct Recognized {
    pub text: String,
    /// encode+decode 시간(ms) — 평가 보고서의 RTF 와 같은 기준(로드·예열 제외).
    pub compute_ms: f32,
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
    pub fn load(model_path: &Path, backend: BackendChoice) -> Result<Self, String> {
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
        let options = RunOptions { language: Some("ko".to_string()), ..Default::default() };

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

    /// 16 kHz mono f32 를 인식한다.
    pub fn recognize(&mut self, pcm: &[f32]) -> Result<Recognized, String> {
        Self::run(&mut self.session, &self.options, pcm)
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
