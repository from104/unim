//! 인식 엔진 — 모델 파일을 올려 16 kHz mono f32 를 글로 바꾸는 추론 라이브러리를 한 trait 뒤에 둔다.
//!
//! 엔진 id·이름·확장자와 모델 카탈로그는 코어 `unim::voice_models` 가 정한다. 이 모듈은 그 id 로
//! 구현을 고른다. 엔진을 늘릴 때는 하위 모듈 하나(+ cargo feature)와 [`load`]·[`compiled`]의 갈래를
//! 더하고, 코어의 `ENGINES`·`VoiceEngine` 에 같은 id 를 넣는다.
//!
//! 파이프라인(`pipeline.rs`)과 상주 서비스(`serve.rs`)는 [`SpeechEngine`] 만 본다.

use std::path::Path;

use unim::config::{VoiceEngine, VoiceModel};
use unim::voice_models;

#[cfg(feature = "sherpa")]
pub mod sherpa_onnx;
pub mod transcribe_cpp;

/// 한 번 인식한 결과.
pub struct Recognized {
    pub text: String,
    /// encode+decode 시간(ms) — 평가 보고서의 RTF 와 같은 기준(로드·예열 제외).
    pub compute_ms: f32,
}

/// 올라간 모델 하나.
pub trait SpeechEngine {
    /// 16 kHz mono f32 를 인식한다.
    fn recognize(&mut self, pcm: &[f32]) -> Result<Recognized, String>;
    /// 실제로 올라간 연산 장치 이름(로그용).
    fn backend_name(&self) -> String;
}

/// 연산 장치 선택(설정·CLI 값). 엔진마다 뜻은 같다: GPU 우선 / GPU / CPU.
#[derive(Debug, Clone, Copy, PartialEq, Eq, clap::ValueEnum)]
pub enum BackendChoice {
    /// GPU(Vulkan) 우선, 없으면 CPU.
    Auto,
    Vulkan,
    Cpu,
}

/// 이 컴퓨터에서 쓸 수 있는 GPU 한 대 (`--list-devices` 출력 한 줄).
pub struct GpuDevice {
    pub kind: String,
    pub description: String,
    /// CPU 에 붙은 내장 그래픽(`Igpu`). 회사 PC UHD 630 실측에서 CPU 보다 약 2배 느렸다(2026-12-02).
    pub integrated: bool,
}

/// 이 빌드에 들어 있는 엔진.
pub fn compiled() -> &'static [VoiceEngine] {
    #[cfg(feature = "sherpa")]
    {
        &[VoiceEngine::TranscribeCpp, VoiceEngine::SherpaOnnx]
    }
    #[cfg(not(feature = "sherpa"))]
    {
        &[VoiceEngine::TranscribeCpp]
    }
}

/// 엔진 라이브러리의 진단 로그를 끈다(stdout·stderr 를 깨끗이 둔다).
pub fn quiet_logs() {
    transcribe_cpp::quiet_logs();
}

/// 이 빌드의 엔진들이 볼 수 있는 GPU. 소프트웨어 렌더러는 빠진다.
pub fn gpu_devices() -> Vec<GpuDevice> {
    transcribe_cpp::gpu_devices()
}

/// 모델 파일을 올릴 엔진과 언어 힌트 — 카탈로그 파일이면 그 항목, 아니면 확장자(언어는 한국어).
fn plan_for(path: &Path) -> Result<(VoiceEngine, &'static str), String> {
    let name = path.file_name().and_then(|n| n.to_str()).unwrap_or_default();
    // `./encoder…` 처럼 상대 경로면 상위 폴더 이름을 알 수 없다 — 절대 경로로 한 번 더 본다.
    let abs = std::fs::canonicalize(path).ok();
    if let Some(e) = voice_models::entry_for_path(path).or_else(|| abs.as_deref().and_then(voice_models::entry_for_path)) {
        return Ok((e.engine, e.language));
    }
    // 카탈로그 밖의 sherpa-onnx 모델(`--model` 로 다른 폴더의 encoder·model 파일을 준 경우).
    // 모델 폴더 훑기(`local_models`)는 이 규칙을 쓰지 않는다 — 거기서는 확장자로만 엔진을 정한다.
    if kind_of(abs.as_deref().unwrap_or(path)).is_some() {
        return Ok((VoiceEngine::SherpaOnnx, "ko"));
    }
    let engine = voice_models::engine_for_file(name)
        .ok_or_else(|| format!("이 모델 파일을 올릴 엔진이 없다({})", path.display()))?;
    let lang = VoiceModel::local(name).map(|m| voice_models::model_language(&m)).unwrap_or("ko");
    Ok((engine, lang))
}

/// sherpa-onnx 모델 구조.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Kind {
    Transducer,
    Dolphin,
    Omnilingual,
}

/// 주 파일 이름과 그 폴더 이름으로 모델 구조를 정한다. 모르는 모양이면 `None`.
pub(crate) fn kind_of(main: &Path) -> Option<Kind> {
    let name = main.file_name()?.to_str()?;
    if !name.ends_with(".onnx") {
        return None;
    }
    if name.starts_with("encoder") {
        return Some(Kind::Transducer);
    }
    if !name.starts_with("model") {
        return None;
    }
    let dir = main.parent()?.file_name()?.to_str()?.to_ascii_lowercase();
    if dir.contains("dolphin") {
        Some(Kind::Dolphin)
    } else if dir.contains("omnilingual") {
        Some(Kind::Omnilingual)
    } else {
        None
    }
}

/// 모델 파일을 그 엔진으로 올리고 예열까지 마친다.
pub fn load(path: &Path, backend: BackendChoice) -> Result<Box<dyn SpeechEngine>, String> {
    let (engine, language) = plan_for(path)?;
    if !compiled().contains(&engine) {
        return Err(format!("이 빌드에는 {} 엔진이 없다", engine.as_str()));
    }
    match engine {
        VoiceEngine::TranscribeCpp => Ok(Box::new(transcribe_cpp::Asr::load(path, backend, language)?)),
        #[cfg(feature = "sherpa")]
        VoiceEngine::SherpaOnnx => Ok(Box::new(sherpa_onnx::Sherpa::load(path, backend, language)?)),
        #[cfg(not(feature = "sherpa"))]
        VoiceEngine::SherpaOnnx => Err("이 빌드에는 sherpa-onnx 엔진이 없다".to_string()),
        VoiceEngine::Auto => Err("엔진을 정하지 못했다".to_string()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plan_uses_catalog_then_extension() {
        for e in &voice_models::CATALOG {
            let p = voice_models::entry_dir(e, Path::new("/m")).join(e.file);
            assert_eq!(plan_for(&p).unwrap(), (e.engine, e.language));
        }
        assert_eq!(plan_for(Path::new("/x/my.GGUF")).unwrap(), (VoiceEngine::TranscribeCpp, "ko"));
        assert!(plan_for(Path::new("/x/model.bin")).is_err());
    }

    #[test]
    fn kind_from_file_and_folder_name() {
        let k = |p: &str| kind_of(Path::new(p));
        assert_eq!(k("/m/zip/encoder-epoch-99-avg-1.int8.onnx"), Some(Kind::Transducer));
        assert_eq!(k("/m/dolphin-small-ctc-multi-lang-int8-2025-04-02/model.int8.onnx"), Some(Kind::Dolphin));
        assert_eq!(k("/m/omnilingual-asr-300m-ctc-int8-2025-11-12/model.int8.onnx"), Some(Kind::Omnilingual));
        assert_eq!(k("/m/other/model.int8.onnx"), None);
        assert_eq!(k("/m/dolphin/tokens.txt"), None);
        assert_eq!(k("/m/dolphin/weights.onnx"), None);
    }

    #[test]
    fn sherpa_catalog_folders_name_their_kind() {
        let base = Path::new("/m");
        for e in voice_models::CATALOG.iter().filter(|e| e.engine == VoiceEngine::SherpaOnnx) {
            let main = voice_models::entry_dir(e, base).join(e.file);
            assert!(kind_of(&main).is_some(), "{}: 구조를 모른다", e.id);
        }
    }

    #[test]
    fn plan_for_loose_sherpa_encoder() {
        let p = Path::new("/tmp/my-zip/encoder-epoch-99-avg-1.int8.onnx");
        assert_eq!(plan_for(p).unwrap().0, VoiceEngine::SherpaOnnx);
        let p = Path::new("/tmp/my-dolphin-small/model.int8.onnx");
        assert_eq!(plan_for(p).unwrap().0, VoiceEngine::SherpaOnnx);
        assert!(plan_for(Path::new("/tmp/x/model.onnx")).is_err());
    }

    #[test]
    fn sherpa_compiled_only_with_feature() {
        assert!(compiled().contains(&VoiceEngine::TranscribeCpp));
        assert_eq!(compiled().contains(&VoiceEngine::SherpaOnnx), cfg!(feature = "sherpa"));
        if !cfg!(feature = "sherpa") {
            let e = voice_models::CATALOG.iter().find(|e| e.engine == VoiceEngine::SherpaOnnx).unwrap();
            let p = voice_models::entry_dir(e, Path::new("/m")).join(e.file);
            assert!(load(&p, BackendChoice::Cpu).err().unwrap().contains("sherpa-onnx"));
        }
    }
}
