//! 인식 엔진 등록 목록 — 엔진 구현은 크레이트마다 따로 있고(`unim-voice-engines/*`) `unim-voice-api` 에만 기댄다.
//!
//! 엔진 id·이름과 모델 카탈로그는 [`crate::catalog`] 가 정한다(코어 `unim::voice_models` 가 다시 내보내
//! 설정 앱·CLI 가 엔진을 링크하지 않고 읽는 데이터). 이 모듈은 켜진 엔진을 [`registry`] 에 한 줄씩 넣고, 모델 파일을 맡을 엔진을 고른다.
//! 엔진을 늘릴 때: 엔진 크레이트 하나 + 아래 등록 한 줄(+ cargo feature) + `catalog` 의 `ENGINES`·`CATALOG` 행.
//!
//! 파이프라인(`pipeline.rs`)과 unim-voice 의 상주 서비스(`serve.rs`)는 [`SpeechEngine`] 만 본다.

use std::path::Path;

use crate::catalog as voice_models;
use crate::{VoiceBackend, VoiceEngine, VoiceModel};
// 등록 목록·load 의 시그니처에 드러나는 계약 형 — 이 크레이트만 의존하는 앱도 이름으로 쓸 수 있게.
pub use unim_voice_api::{
    AsrError, CancelHookGuard, CancelToken, DevicePref, Engine, GpuDevice, LoadRequest, ModelCaps, RecognizeOptions,
    Recognized, RunPrefs, SegmentError, SpeechEngine, Timestamps, Word,
};

/// 언어 판별(transcribe.cpp `LangId` 역할 모델). 모델 항목은 [`crate::catalog::LANGID_CATALOG`].
#[cfg(feature = "transcribe-cpp")]
pub use unim_voice_engine_transcribe_cpp::langid::{LangId, LangPick};

/// `TinyASR` — GPL 이라 링크하지 않고 별도 프로그램(unim-voice-engines/tinyasr)으로 띄운다.
#[cfg(feature = "tinyasr")]
static TINYASR: unim_voice_ipc::ProcessEngine = unim_voice_ipc::ProcessEngine {
    id: "tinyasr",
    program: "unim-voice-engine-tinyasr",
    extensions: &[],
    sealed: Some(&["silero_vad.onnx.gz"]),
    limits: unim_voice_ipc::Limits::DEFAULT,
};

/// 이 빌드에 들어 있는 엔진(등록 순서 = 카탈로그 밖 파일을 맡길 때 묻는 순서).
#[must_use]
pub fn registry() -> &'static [&'static dyn Engine] {
    static R: &[&dyn Engine] = &[
        #[cfg(feature = "transcribe-cpp")]
        &unim_voice_engine_transcribe_cpp::ENGINE,
        #[cfg(feature = "sherpa")]
        &unim_voice_engine_sherpa_onnx::ENGINE,
        #[cfg(feature = "tinyasr")]
        &TINYASR,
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

/// 이 빌드에 들어 있고 지금 쓸 수 있는 엔진(별도 프로그램인 엔진은 설치돼 있을 때만).
#[must_use]
pub fn compiled() -> Vec<VoiceEngine> {
    registry().iter().filter(|e| e.available()).filter_map(|e| VoiceEngine::parse(e.id())).collect()
}

/// 엔진 라이브러리의 진단 로그를 끈다(stdout·stderr 를 깨끗이 둔다).
pub fn quiet_logs() {
    for e in registry() {
        e.quiet_logs();
    }
}

/// 이 빌드의 엔진들이 볼 수 있는 GPU. 엔진 하나의 목록은 그대로 두고, 다른 엔진이 같은 장치(종류·이름이 같음)를
/// 또 내면 뺀다. 소프트웨어 렌더러는 빠진다.
#[must_use]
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

/// [`decide_device`] 의 판정.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ResolvedDevice {
    /// 모델을 올릴 장치.
    pub backend: BackendChoice,
    /// GPU 를 쓰는가(권장 모델 고르기에 쓴다).
    pub gpu: bool,
    /// 자동인데 내장 그래픽만 있어 CPU 로 내렸다(사용자에게 알릴 만한 일).
    pub integrated_only: bool,
}

/// 설정이 고른 연산 장치로 실제로 모델을 올릴 장치를 정한다. 모델을 고르기 전에 부른다.
///
/// 자동이면 별도 그래픽카드가 있을 때만 GPU 를 쓴다. 내장 그래픽은 CPU 보다 느렸다(회사 PC UHD 630,
/// 인식 RTF CPU 0.89~1.30 대 Vulkan 1.84~2.87, 2026-12-02). GPU 로 못 박았으면 내장 그래픽도 쓴다 —
/// GPU 가 하나도 없으면 엔진이 올릴 때 CPU 로 내린다.
#[must_use]
pub fn decide_device(configured: BackendChoice) -> ResolvedDevice {
    resolve_device(configured, &gpu_devices())
}

fn resolve_device(configured: BackendChoice, devices: &[GpuDevice]) -> ResolvedDevice {
    let policy = match configured {
        BackendChoice::Auto => VoiceBackend::Auto,
        BackendChoice::Vulkan => VoiceBackend::Gpu,
        BackendChoice::Cpu => VoiceBackend::Cpu,
    };
    let gpu = voice_models::uses_gpu(policy, !devices.is_empty(), devices.iter().any(|d| !d.integrated));
    match configured {
        BackendChoice::Auto if !gpu => {
            ResolvedDevice { backend: BackendChoice::Cpu, gpu, integrated_only: !devices.is_empty() }
        }
        other => ResolvedDevice { backend: other, gpu, integrated_only: false },
    }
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
    let language = VoiceModel::local(name).map_or("ko", |m| voice_models::model_language(&m));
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
/// `keywords` 는 이 모델에 알려 줄 낱말([`active_keywords`]).
pub fn apply_options(engine: &mut dyn SpeechEngine, o: &crate::VoiceModelOptions, keywords: &[String]) -> Vec<String> {
    engine.set_prefs(&RunPrefs { language: o.language.code().map(str::to_string), itn: o.itn, keywords: keywords.to_vec() })
}

/// 설정한 키워드 목록 가운데 이 모델에 실제로 알려 줄 것. 모델이 키워드를 못 받거나 옵션에서 껐으면 비어 있다.
pub fn active_keywords(engine: &dyn SpeechEngine, o: &crate::VoiceModelOptions, list: &[String]) -> Vec<String> {
    if o.keywords_on() && engine.capabilities().keywords { crate::keywords::usable_keywords(list) } else { Vec::new() }
}

/// 모델 파일을 그 엔진으로 올리고 예열까지 마친다.
///
/// # Errors
///
/// 실패하면 까닭을 적은 문자열을 돌려준다.
pub fn load(path: &Path, backend: BackendChoice) -> Result<Box<dyn SpeechEngine>, String> {
    load_with(registry(), path, backend)
}

/// [`load`] 를 주어진 등록 목록으로 한다(시험이 가짜 엔진을 끼운다).
fn load_with(engines: &[&'static dyn Engine], path: &Path, backend: BackendChoice) -> Result<Box<dyn SpeechEngine>, String> {
    let plan = plan_for(engines, path)?;
    let engine = unim_voice_api::find(engines, plan.engine)
        .ok_or_else(|| format!("이 빌드에는 {} 엔진이 없다", plan.engine))?;
    engine.load(&LoadRequest { path, kind: plan.kind, language: plan.language, device: backend.into(), data: &[] })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 실제 언어 판별 모델 실측. `UNIM_LANGID_MODEL`(모델 경로)과 `UNIM_LANGID_SAMPLES`
    /// (`ko=a.wav,en=b.wav` — 16 kHz mono WAV, 기대 언어=경로)를 주면 돈다. 없으면 건너뛴다.
    /// 허용 언어는 ko·en·ja 셋이다.
    #[cfg(feature = "transcribe-cpp")]
    #[test]
    fn langid_real_samples() {
        let (Some(m), Some(list)) = (std::env::var_os("UNIM_LANGID_MODEL"), std::env::var("UNIM_LANGID_SAMPLES").ok()) else {
            return;
        };
        let mut l = LangId::load(std::path::Path::new(&m), DevicePref::Cpu).expect("load");
        eprintln!("langid: 최소 {:.2}초, 최대 {:.2}초, {}", l.min_secs(), l.max_secs(), l.backend_name());
        let mut wrong = 0;
        for item in list.split(',') {
            let (want, path) = item.split_once('=').expect("lang=path");
            let pcm = crate::audio::load_wav_16k_mono(std::path::Path::new(path)).expect("wav");
            let t = std::time::Instant::now();
            let r = l.pick(&pcm, &["ko", "en", "ja"], None).expect("pick");
            eprintln!("{path}: 기대 {want} → {} p={:.3} mass={:.3} ({} ms)", r.lang, r.p, r.allowed_mass, t.elapsed().as_millis());
            assert!(["ko", "en", "ja"].contains(&r.lang.as_str()));
            wrong += usize::from(r.lang != want);
        }
        // 판별률은 소리에 따라 다르다 — 실측 값을 보이기만 하고 틀린 수로 실패시키지 않는다.
        eprintln!("langid: 틀림 {wrong}");
    }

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
                Ok(Recognized { text: format!("{} {}", self.0, pcm.len()), compute_ms: 1.0, ..Default::default() })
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
        let pcm: Vec<f32> = (0..16_000).map(|i| (unim_num::i32_to_f32(i) * 0.05).sin() * 0.3).collect();
        let t = crate::pipeline::transcribe(m.as_mut(), &gate, &pcm).unwrap();
        assert_eq!(t.text, "ko 16000");
        // 등록하지 않은 빌드에서는 맡을 엔진이 없다.
        assert!(load_with(&[], p, BackendChoice::Cpu).is_err());
    }

    /// 워크스페이스 밖 엔진 크레이트는 버전을 상속하지 못한다 — 릴리스 때 함께 올렸는지 본다.
    #[test]
    fn excluded_engine_crate_version_matches_workspace() {
        let want = format!("\nversion = \"{}\"\n", env!("CARGO_PKG_VERSION"));
        for (name, manifest) in [
            ("sherpa-onnx", include_str!("../../unim-voice-engines/sherpa-onnx/Cargo.toml")),
            ("tinyasr", include_str!("../../unim-voice-engines/tinyasr/Cargo.toml")),
        ] {
            assert!(manifest.contains(&want), "{name} 엔진 크레이트 버전이 {} 가 아니다", env!("CARGO_PKG_VERSION"));
            assert!(!manifest.contains(".workspace = true"), "워크스페이스 밖 크레이트는 상속을 쓸 수 없다");
        }
    }

    /// 별도 프로그램인 엔진은 그 프로그램이 옆에 없으면 목록에 없고, 올리면 없다고 알린다.
    #[cfg(feature = "tinyasr")]
    #[test]
    fn missing_engine_program_is_hidden() {
        assert!(!compiled().iter().any(|e| e.as_str() == "tinyasr"));
        let e = voice_models::entries().find(|e| e.id == "tinyasr-ko").unwrap();
        let p = voice_models::entry_dir(e, Path::new("/m")).join(e.file);
        assert!(load(&p, BackendChoice::Cpu).err().unwrap().contains("unim-voice-engine-tinyasr"));
    }

    #[test]
    fn resolve_device_matrix() {
        let igpu = GpuDevice { kind: "Vulkan0".into(), description: "UHD 630".into(), integrated: true };
        let dgpu = GpuDevice { kind: "Vulkan1".into(), description: "RTX".into(), integrated: false };
        let r = resolve_device(BackendChoice::Auto, std::slice::from_ref(&igpu));
        assert_eq!(r, ResolvedDevice { backend: BackendChoice::Cpu, gpu: false, integrated_only: true });
        let r = resolve_device(BackendChoice::Auto, &[]);
        assert_eq!(r, ResolvedDevice { backend: BackendChoice::Cpu, gpu: false, integrated_only: false });
        let r = resolve_device(BackendChoice::Auto, &[igpu.clone(), dgpu]);
        assert_eq!(r, ResolvedDevice { backend: BackendChoice::Auto, gpu: true, integrated_only: false });
        let r = resolve_device(BackendChoice::Vulkan, &[igpu]);
        assert_eq!(r, ResolvedDevice { backend: BackendChoice::Vulkan, gpu: true, integrated_only: false });
        let r = resolve_device(BackendChoice::Cpu, &[]);
        assert_eq!(r, ResolvedDevice { backend: BackendChoice::Cpu, gpu: false, integrated_only: false });
    }
}
