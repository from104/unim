//! sherpa-onnx 엔진 — ONNX 모델을 CPU 로 올린다.
//!
//! `unim-voice-api` 에만 기댄다. 모델은 여러 파일이고 한 폴더에 함께 놓인다. 엔진에는 주 파일 경로가 오고,
//! 나머지는 같은 폴더에서 이름 규칙으로 찾는다. 모델 구조는 카탈로그가 준 종류(`transducer`·`dolphin`·
//! `omnilingual`)를 먼저 쓰고, 없으면 [`kind_of`] 가 파일·폴더 이름으로 정한다.
//! - 트랜스듀서(Zipformer): `encoder*.onnx` + 같은 꼬리의 decoder·joiner + `tokens.txt`
//! - CTC(Dolphin·Omnilingual): `model*.onnx` + `tokens.txt`
//! 연산 장치는 CPU 만 쓴다(배포 정적 라이브러리가 CPU 판이다) — GPU 를 골라도 CPU 로 돈다.

use std::path::{Path, PathBuf};
use std::time::Instant;

use sherpa_onnx::{OfflineRecognizer, OfflineRecognizerConfig};
use unim_voice_api::{DevicePref, Engine, LoadRequest, Recognized, SpeechEngine, SAMPLE_RATE};

/// 엔진 id(설정 값 `engine.voice.engine`)
pub const ID: &str = "sherpa-onnx";

/// 등록 목록에 넣는 값.
pub static ENGINE: SherpaOnnx = SherpaOnnx;

pub struct SherpaOnnx;

impl Engine for SherpaOnnx {
    fn id(&self) -> &'static str {
        ID
    }
    fn claims(&self, path: &Path, kind: Option<&str>) -> bool {
        resolve_kind(path, kind).is_some()
    }
    fn load(&self, req: &LoadRequest) -> Result<Box<dyn SpeechEngine>, String> {
        Ok(Box::new(Sherpa::load(req.path, req.kind, req.device)?))
    }
}

/// 모델 구조.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Transducer,
    Dolphin,
    Omnilingual,
}

impl Kind {
    /// 카탈로그의 종류 문자열. 모르는 값은 `None`.
    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "transducer" => Some(Self::Transducer),
            "dolphin" => Some(Self::Dolphin),
            "omnilingual" => Some(Self::Omnilingual),
            _ => None,
        }
    }
}

/// 카탈로그가 준 종류가 있으면 그것(모르는 값이면 `None`), 없으면 이름으로 정한다.
fn resolve_kind(path: &Path, kind: Option<&str>) -> Option<Kind> {
    match kind {
        Some(k) => Kind::parse(k),
        None => kind_of(path),
    }
}

/// 주 파일 이름과 그 폴더 이름으로 모델 구조를 정한다(카탈로그 밖 파일). 모르는 모양이면 `None`.
/// 상대 경로는 폴더 이름을 알 수 없어 절대 경로로 한 번 더 본다.
pub fn kind_of(main: &Path) -> Option<Kind> {
    kind_by_name(main).or_else(|| std::fs::canonicalize(main).ok().and_then(|a| kind_by_name(&a)))
}

fn kind_by_name(main: &Path) -> Option<Kind> {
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

/// 트랜스듀서 모델 파일들.
#[derive(Debug, PartialEq, Eq)]
struct TransducerFiles {
    encoder: PathBuf,
    decoder: PathBuf,
    joiner: PathBuf,
    tokens: PathBuf,
}

/// 인코더 이름(`encoder-…onnx`)에서 같은 꼬리의 decoder·joiner 와 `tokens.txt` 를 찾는다.
fn transducer_files(encoder: &Path) -> Result<TransducerFiles, String> {
    let name = encoder.file_name().and_then(|n| n.to_str()).unwrap_or_default();
    let tail = name
        .strip_prefix("encoder")
        .ok_or_else(|| format!("sherpa-onnx 인코더 파일 이름이 아니다: {name}"))?;
    let dir = encoder.parent().unwrap_or(Path::new("."));
    let f = TransducerFiles {
        encoder: encoder.to_path_buf(),
        decoder: dir.join(format!("decoder{tail}")),
        joiner: dir.join(format!("joiner{tail}")),
        tokens: dir.join("tokens.txt"),
    };
    for p in [&f.encoder, &f.decoder, &f.joiner, &f.tokens] {
        if !p.is_file() {
            return Err(format!("모델 파일이 없다: {}", p.display()));
        }
    }
    Ok(f)
}

struct Sherpa {
    recognizer: OfflineRecognizer,
}

impl Sherpa {
    /// 모델을 올리고 0.5초 무음으로 한 번 돌려 예열한다. `language` 는 트랜스듀서가 쓰지 않는다.
    fn load(main: &Path, kind: Option<&str>, device: DevicePref) -> Result<Self, String> {
        if device == DevicePref::Gpu {
            eprintln!("unim-voice: sherpa-onnx 는 CPU 로만 받아씁니다");
        }
        let s = |p: &Path| Some(p.to_string_lossy().into_owned());
        let mut cfg = OfflineRecognizerConfig::default();
        let kind = resolve_kind(main, kind).ok_or_else(|| format!("sherpa-onnx 모델 구조를 모른다: {}", main.display()))?;
        let tokens = match kind {
            Kind::Transducer => {
                let f = transducer_files(main)?;
                cfg.model_config.transducer.encoder = s(&f.encoder);
                cfg.model_config.transducer.decoder = s(&f.decoder);
                cfg.model_config.transducer.joiner = s(&f.joiner);
                f.tokens
            }
            Kind::Dolphin | Kind::Omnilingual => {
                let tokens = main.parent().unwrap_or(Path::new(".")).join("tokens.txt");
                for p in [main, tokens.as_path()] {
                    if !p.is_file() {
                        return Err(format!("모델 파일이 없다: {}", p.display()));
                    }
                }
                if kind == Kind::Dolphin {
                    cfg.model_config.dolphin.model = s(main);
                } else {
                    cfg.model_config.omnilingual.model = s(main);
                }
                tokens
            }
        };
        cfg.model_config.tokens = s(&tokens);
        cfg.model_config.provider = Some("cpu".to_string());
        cfg.model_config.num_threads = std::thread::available_parallelism()
            .map(|n| n.get().clamp(1, 4) as i32)
            .unwrap_or(2);
        cfg.decoding_method = Some("greedy_search".to_string());
        let recognizer = OfflineRecognizer::create(&cfg)
            .ok_or_else(|| format!("sherpa-onnx 모델 로드 실패({})", main.display()))?;
        let mut me = Self { recognizer };
        me.recognize(&vec![0.0f32; SAMPLE_RATE as usize / 2])
            .map_err(|e| format!("예열 실패: {e}"))?;
        Ok(me)
    }
}

impl SpeechEngine for Sherpa {
    fn recognize(&mut self, pcm: &[f32]) -> Result<Recognized, String> {
        let t0 = Instant::now();
        let stream = self.recognizer.create_stream();
        stream.accept_waveform(SAMPLE_RATE as i32, pcm);
        self.recognizer.decode(&stream);
        let text = stream.get_result().map(|r| r.text).unwrap_or_default();
        Ok(Recognized {
            text: text.trim().to_string(),
            compute_ms: t0.elapsed().as_secs_f32() * 1000.0,
            ..Default::default()
        })
    }
    fn backend_name(&self) -> String {
        "sherpa-onnx cpu".to_string()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn transducer_names_follow_encoder_tail() {
        let d = std::env::temp_dir().join(format!("unim-sherpa-files-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        let enc = d.join("encoder-epoch-99-avg-1.int8.onnx");
        for n in ["encoder-epoch-99-avg-1.int8.onnx", "decoder-epoch-99-avg-1.int8.onnx", "joiner-epoch-99-avg-1.int8.onnx"] {
            std::fs::write(d.join(n), b"x").unwrap();
        }
        assert!(transducer_files(&enc).is_err(), "tokens.txt 없음");
        std::fs::write(d.join("tokens.txt"), b"x").unwrap();
        let f = transducer_files(&enc).unwrap();
        assert_eq!(f.joiner, d.join("joiner-epoch-99-avg-1.int8.onnx"));
        assert!(transducer_files(&d.join("model.onnx")).is_err());
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn kind_from_file_and_folder_name() {
        let k = |p: &str| kind_by_name(Path::new(p));
        assert_eq!(k("/m/zip/encoder-epoch-99-avg-1.int8.onnx"), Some(Kind::Transducer));
        assert_eq!(k("/m/dolphin-small-ctc-multi-lang-int8-2025-04-02/model.int8.onnx"), Some(Kind::Dolphin));
        assert_eq!(k("/m/omnilingual-asr-300m-ctc-int8-2025-11-12/model.int8.onnx"), Some(Kind::Omnilingual));
        assert_eq!(k("/m/other/model.int8.onnx"), None);
        assert_eq!(k("/m/dolphin/tokens.txt"), None);
        assert_eq!(k("/m/dolphin/weights.onnx"), None);
    }

    #[test]
    fn catalog_kind_wins_over_names() {
        let p = Path::new("/m/anything/model.int8.onnx");
        assert!(!ENGINE.claims(p, None));
        assert!(ENGINE.claims(p, Some("dolphin")));
        assert!(!ENGINE.claims(Path::new("/m/zip/encoder.onnx"), Some("nope")), "모르는 종류는 맡지 않는다");
        assert!(ENGINE.claims(Path::new("/m/zip/encoder.onnx"), None));
        assert!(!ENGINE.claims(Path::new("/m/a.gguf"), None));
    }
}
