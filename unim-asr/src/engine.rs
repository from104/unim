//! 인식 엔진 등록 목록 — 엔진 구현은 크레이트마다 따로 있고(`unim-voice-engines/*`) `unim-voice-api` 에만 기댄다.
//!
//! 엔진 id·이름과 모델 카탈로그는 [`crate::catalog`] 가 정한다(코어 `unim::voice_models` 가 다시 내보내
//! 설정 앱·CLI 가 엔진을 링크하지 않고 읽는 데이터). 이 모듈은 켜진 엔진을 [`registry`] 에 한 줄씩 넣고, 모델 파일을 맡을 엔진을 고른다.
//! 엔진을 늘릴 때: 엔진 크레이트 하나 + 아래 등록 한 줄(+ cargo feature) + `catalog` 의 `ENGINES`·`CATALOG` 행.
//!
//! 파이프라인(`pipeline.rs`)과 unim-voice 의 상주 서비스(`serve.rs`)는 [`SpeechEngine`] 만 본다.

use std::path::Path;

use crate::catalog as voice_models;
use crate::{VoiceEngine, VoiceModel};
// 등록 목록·load 의 시그니처에 드러나는 계약 형 — 이 크레이트만 의존하는 앱도 이름으로 쓸 수 있게.
pub use unim_voice_api::{DevicePref, Engine, GpuDevice, LoadRequest, ModelCaps, Recognized, RunPrefs, SpeechEngine};

/// 이 빌드에 들어 있는 엔진(등록 순서 = 카탈로그 밖 파일을 맡길 때 묻는 순서).
pub fn registry() -> &'static [&'static dyn Engine] {
    static R: &[&dyn Engine] = &[
        #[cfg(feature = "transcribe-cpp")]
        &unim_voice_engine_transcribe_cpp::ENGINE,
        #[cfg(feature = "sherpa")]
        &unim_voice_engine_sherpa_onnx::ENGINE,
    ];
    R
}

/// 연산 장치 선택(설정·CLI 값). 엔진마다 뜻은 같다: GPU 우선 / GPU / CPU.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(feature = "clap", derive(clap::ValueEnum))]
pub enum BackendChoice {
    /// GPU(Vulkan) 우선, 없으면 CPU.
    Auto,
    Vulkan,
    Cpu,
}

impl From<BackendChoice> for DevicePref {
    fn from(b: BackendChoice) -> Self {
        match b {
            BackendChoice::Auto => DevicePref::Auto,
            BackendChoice::Vulkan => DevicePref::Gpu,
            BackendChoice::Cpu => DevicePref::Cpu,
        }
    }
}

/// 이 빌드에 들어 있는 엔진.
pub fn compiled() -> Vec<VoiceEngine> {
    registry().iter().filter_map(|e| VoiceEngine::parse(e.id())).collect()
}

/// 엔진 라이브러리의 진단 로그를 끈다(stdout·stderr 를 깨끗이 둔다).
pub fn quiet_logs() {
    for e in registry() {
        e.quiet_logs();
    }
}

/// 이 빌드의 엔진들이 볼 수 있는 GPU. 엔진 하나의 목록은 그대로 두고, 다른 엔진이 같은 장치(종류·이름이 같음)를
/// 또 내면 뺀다. 소프트웨어 렌더러는 빠진다.
pub fn gpu_devices() -> Vec<GpuDevice> {
    let mut out: Vec<GpuDevice> = Vec::new();
    for e in registry() {
        let seen = out.len();
        for d in e.gpu_devices() {
            if !out[..seen]
                .iter()
                .any(|o| o.kind == d.kind && o.description == d.description)
            {
                out.push(d);
            }
        }
    }
    out
}

/// 모델 파일을 올릴 계획: 엔진 id, 언어 힌트, 카탈로그가 준 모델 종류.
#[derive(Debug, PartialEq, Eq)]
struct Plan {
    engine: &'static str,
    language: &'static str,
    kind: Option<&'static str>,
}

/// 카탈로그 파일이면 그 항목, 아니면 켜진 엔진에게 묻고, 그래도 없으면 코어의 확장자 표(언어는 한국어).
fn plan_for(engines: &[&'static dyn Engine], path: &Path) -> Result<Plan, String> {
    let name = path.file_name().and_then(|n| n.to_str()).unwrap_or_default();
    // `./encoder…` 처럼 상대 경로면 상위 폴더 이름을 알 수 없다 — 절대 경로로 한 번 더 본다.
    let abs = std::fs::canonicalize(path).ok();
    if let Some(e) = voice_models::entry_for_path(path).or_else(|| abs.as_deref().and_then(voice_models::entry_for_path)) {
        return Ok(Plan { engine: e.engine.as_str(), language: e.language, kind: e.kind });
    }
    let language = VoiceModel::local(name).map(|m| voice_models::model_language(&m)).unwrap_or("ko");
    if let Some(e) = unim_voice_api::claimant(engines, path, None) {
        return Ok(Plan { engine: e.id(), language, kind: None });
    }
    // 이 빌드에 없는 엔진의 파일이면 "엔진이 없다" 고 알리도록 코어 표로 id 만 정한다.
    let engine = voice_models::engine_for_file(name)
        .ok_or_else(|| format!("이 모델 파일을 올릴 엔진이 없다({})", path.display()))?;
    Ok(Plan { engine: engine.as_str(), language, kind: None })
}

/// 모델 옵션의 엔진 쪽(언어·숫자 변환)을 올라간 모델에 적용한다. 모델이 못 하는 옵션은 무시하고 그 까닭을
/// 돌려준다(로그용). 문장부호는 엔진이 아니라 [`crate::pipeline::transcribe_with`] 가 처리한다.
pub fn apply_options(engine: &mut dyn SpeechEngine, o: &crate::VoiceModelOptions) -> Vec<String> {
    engine.set_prefs(&RunPrefs { language: o.language.code().map(str::to_string), itn: o.itn })
}

/// 모델 파일을 그 엔진으로 올리고 예열까지 마친다.
pub fn load(path: &Path, backend: BackendChoice) -> Result<Box<dyn SpeechEngine>, String> {
    load_with(registry(), path, backend)
}

/// [`load`] 를 주어진 등록 목록으로 한다(시험이 가짜 엔진을 끼운다).
fn load_with(engines: &[&'static dyn Engine], path: &Path, backend: BackendChoice) -> Result<Box<dyn SpeechEngine>, String> {
    let plan = plan_for(engines, path)?;
    let engine = unim_voice_api::find(engines, plan.engine)
        .ok_or_else(|| format!("이 빌드에는 {} 엔진이 없다", plan.engine))?;
    engine.load(&LoadRequest { path, kind: plan.kind, language: plan.language, device: backend.into() })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn plan(engine: &'static str, language: &'static str, kind: Option<&'static str>) -> Plan {
        Plan { engine, language, kind }
    }

    #[test]
    fn plan_uses_catalog_then_extension() {
        for e in voice_models::entries() {
            let p = voice_models::entry_dir(e, Path::new("/m")).join(e.file);
            assert_eq!(plan_for(registry(), &p).unwrap(), plan(e.engine.as_str(), e.language, e.kind));
        }
        assert_eq!(plan_for(registry(), Path::new("/x/my.GGUF")).unwrap(), plan("transcribe-cpp", "ko", None));
        assert!(plan_for(registry(), Path::new("/x/model.bin")).is_err());
    }

    /// 등록한 엔진은 모두 코어 엔진 표에 있고, 코어 표의 확장자는 그 엔진이 맡는다.
    #[test]
    fn registry_matches_core_engine_table() {
        for e in registry() {
            let id = VoiceEngine::parse(e.id()).unwrap_or_else(|| panic!("{}: 코어 ENGINES 에 없다", e.id()));
            let info = voice_models::engine_info(id).unwrap();
            for x in info.extensions {
                assert!(e.claims(Path::new(&format!("/m/a{x}")), None), "{}: {x} 를 맡지 않는다", e.id());
            }
        }
        for e in voice_models::entries().filter(|e| compiled().contains(&e.engine)) {
            let eng = unim_voice_api::find(registry(), e.engine.as_str()).unwrap();
            let main = voice_models::entry_dir(e, Path::new("/m")).join(e.file);
            assert!(eng.claims(&main, e.kind), "{}: 엔진이 이 카탈로그 항목을 맡지 않는다", e.id);
        }
    }

    #[cfg(feature = "sherpa")]
    #[test]
    fn plan_for_loose_sherpa_files() {
        let p = Path::new("/tmp/my-zip/encoder-epoch-99-avg-1.int8.onnx");
        assert_eq!(plan_for(registry(), p).unwrap().engine, "sherpa-onnx");
        let p = Path::new("/tmp/my-dolphin-small/model.int8.onnx");
        assert_eq!(plan_for(registry(), p).unwrap().engine, "sherpa-onnx");
        assert!(plan_for(registry(), Path::new("/tmp/x/model.onnx")).is_err());
    }

    #[test]
    fn compiled_matches_features() {
        assert_eq!(compiled().contains(&VoiceEngine::TranscribeCpp), cfg!(feature = "transcribe-cpp"));
        assert_eq!(compiled().contains(&VoiceEngine::SherpaOnnx), cfg!(feature = "sherpa"));
        for (id, on) in [("transcribe-cpp", cfg!(feature = "transcribe-cpp")), ("sherpa-onnx", cfg!(feature = "sherpa"))] {
            if !on {
                let e = voice_models::entries().find(|e| e.engine.as_str() == id).unwrap();
                let p = voice_models::entry_dir(e, Path::new("/m")).join(e.file);
                assert!(load(&p, BackendChoice::Cpu).err().unwrap().contains(id));
            }
        }
    }

    /// 새 엔진은 코어·파이프라인을 고치지 않고 등록 목록에 한 줄로 들어온다 — 코어가 모르는 가짜 엔진으로 본다.
    mod fake {
        use std::path::Path;
        use unim_voice_api::{Engine, LoadRequest, Recognized, SpeechEngine};

        pub struct Fake;
        pub static FAKE: Fake = Fake;
        struct Loaded(String);

        impl Engine for Fake {
            fn id(&self) -> &'static str {
                "fake-echo"
            }
            fn claims(&self, path: &Path, _kind: Option<&str>) -> bool {
                path.extension().is_some_and(|x| x == "echo")
            }
            fn load(&self, req: &LoadRequest) -> Result<Box<dyn SpeechEngine>, String> {
                Ok(Box::new(Loaded(req.language.to_string())))
            }
        }
        impl SpeechEngine for Loaded {
            fn recognize(&mut self, pcm: &[f32]) -> Result<Recognized, String> {
                Ok(Recognized { text: format!("{} {}", self.0, pcm.len()), compute_ms: 1.0 })
            }
            fn backend_name(&self) -> String {
                "fake".into()
            }
        }
    }

    #[test]
    fn new_engine_plugs_in_with_one_registry_line() {
        let engines: [&'static dyn Engine; 1] = [&fake::FAKE];
        let p = Path::new("/m/my-model.echo");
        assert_eq!(plan_for(&engines, p).unwrap(), plan("fake-echo", "ko", None));
        let mut m = load_with(&engines, p, BackendChoice::Cpu).unwrap();
        let gate = crate::audio::SpeechGate::default();
        let pcm: Vec<f32> = (0..16_000).map(|i| (i as f32 * 0.05).sin() * 0.3).collect();
        let t = crate::pipeline::transcribe(m.as_mut(), &gate, &pcm).unwrap();
        assert_eq!(t.text, "ko 16000");
        // 등록하지 않은 빌드에서는 맡을 엔진이 없다.
        assert!(load_with(&[], p, BackendChoice::Cpu).is_err());
    }

    /// 워크스페이스 밖 엔진 크레이트(sherpa-onnx)는 버전을 상속하지 못한다 — 릴리스 때 함께 올렸는지 본다.
    #[test]
    fn excluded_engine_crate_version_matches_workspace() {
        let manifest = include_str!("../../unim-voice-engines/sherpa-onnx/Cargo.toml");
        let want = format!("\nversion = \"{}\"\n", env!("CARGO_PKG_VERSION"));
        assert!(manifest.contains(&want), "sherpa-onnx 엔진 크레이트 버전이 {} 가 아니다", env!("CARGO_PKG_VERSION"));
        assert!(!manifest.contains(".workspace = true"), "워크스페이스 밖 크레이트는 상속을 쓸 수 없다");
    }
}
