//! sherpa-onnx 엔진 — ONNX 모델을 CPU 로 올린다.
//!
//! 모델은 여러 파일이고 카탈로그 항목의 하위 폴더에 함께 놓인다. 엔진에는 주 파일 경로가 오고,
//! 나머지는 같은 폴더에서 이름 규칙으로 찾는다. 모델 구조는 [`kind_of`] 가 정한다.
//! - 트랜스듀서(Zipformer): `encoder*.onnx` + 같은 꼬리의 decoder·joiner + `tokens.txt`
//! - CTC(Dolphin·Omnilingual): `model*.onnx` + `tokens.txt`, 구조는 폴더 이름으로 가른다
//! 연산 장치는 CPU 만 쓴다(배포 정적 라이브러리가 CPU 판이다) — GPU 를 골라도 CPU 로 돈다.

use std::path::{Path, PathBuf};
use std::time::Instant;

use sherpa_onnx::{OfflineRecognizer, OfflineRecognizerConfig};

use super::{kind_of, BackendChoice, Kind, Recognized, SpeechEngine};
use crate::audio::SAMPLE_RATE;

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

pub struct Sherpa {
    recognizer: OfflineRecognizer,
}

impl Sherpa {
    /// 모델을 올리고 0.5초 무음으로 한 번 돌려 예열한다. `language` 는 트랜스듀서가 쓰지 않는다.
    pub fn load(main: &Path, backend: BackendChoice, _language: &str) -> Result<Self, String> {
        if backend == BackendChoice::Vulkan {
            eprintln!("unim-voice: sherpa-onnx 는 CPU 로만 받아씁니다");
        }
        let s = |p: &Path| Some(p.to_string_lossy().into_owned());
        let mut cfg = OfflineRecognizerConfig::default();
        let kind = kind_of(main).ok_or_else(|| format!("sherpa-onnx 모델 구조를 모른다: {}", main.display()))?;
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
        Ok(Recognized { text: text.trim().to_string(), compute_ms: t0.elapsed().as_secs_f32() * 1000.0 })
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
}
