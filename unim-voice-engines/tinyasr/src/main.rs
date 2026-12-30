//! TinyASR 엔진 프로그램. `unim-voice` 가 띄우고 표준 입출력으로 말한다([`unim_voice_ipc`]).
//!
//! SPDX-License-Identifier: GPL-3.0-or-later

use std::io::Read;
use std::path::Path;
use std::process::ExitCode;
use std::time::Instant;

use tinyasr::{DEFAULT_BEAM, DEFAULT_CONTEXT_SCORE, Files, Models, Transcription};
use unim_voice_api::{
    AsrError, CancelToken, Engine, LoadRequest, ModelCaps, RecognizeOptions, Recognized, RunPrefs,
    SAMPLE_RATE, SegmentError, SpeechEngine, Timestamps, Word,
};

/// 메모리 상한. 한국어 모델은 125 MB 안팎을 쓴다.
const MAX_MEMORY: usize = 1 << 30;
/// 푼 모델 파일의 상한(한국어 42 MB).
const MAX_FILE: u64 = 256 << 20;

/// TinyASR 이 한 번에 받는 키워드 수(`ContextGraph::from_phrases`).
const MAX_PHRASES: usize = 64;

struct TinyAsr;

fn gunzip(gz: &[u8]) -> Result<Vec<u8>, String> {
    let mut out = Vec::new();
    flate2::read::GzDecoder::new(gz)
        .take(MAX_FILE + 1)
        .read_to_end(&mut out)
        .map_err(|e| format!("모델 압축을 풀지 못함: {e}"))?;
    if out.len() as u64 > MAX_FILE {
        return Err("모델 파일이 너무 크다".into());
    }
    Ok(out)
}

impl Engine for TinyAsr {
    fn id(&self) -> &'static str {
        "tinyasr"
    }
    fn claims(&self, path: &Path, _kind: Option<&str>) -> bool {
        path.to_string_lossy()
            .to_ascii_lowercase()
            .ends_with(".tzf.gz")
    }
    /// 모델과 `silero_vad.onnx.gz` 를 서비스에게서 받는다. 권한을 내려놓고 나서야 내용을 해석한다.
    fn load(&self, r: &LoadRequest) -> Result<Box<dyn SpeechEngine>, String> {
        let [asr, vad] = r.data else {
            return Err("모델 파일 두 개를 받지 못했다".into());
        };
        // cgroup 파일을 읽으므로 막기 전에 부른다.
        let cores = std::thread::available_parallelism().map_or(1, std::num::NonZero::get);
        unim_voice_ipc::lock_down(MAX_MEMORY)?;

        let mut models = Models::load(Files {
            asr: &gunzip(asr)?,
            vad: &gunzip(vad)?,
        })?;
        models.set_threads(cores.div_ceil(2).min(4));
        // 없는 언어면 여기서 알린다 — 말한 뒤에야 실패하지 않게.
        Transcription::new(&models, r.language, DEFAULT_BEAM)?;
        Ok(Box::new(Model {
            models,
            language: r.language.to_string(),
            keywords: Vec::new(),
        }))
    }
}

struct Model {
    models: Models,
    language: String,
    keywords: Vec<String>,
}

#[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)] // f32→u32 는 범위를 넘으면 끝값에 멈춘다
fn ms(s: f32) -> u32 {
    (s * 1000.0) as u32
}

impl SpeechEngine for Model {
    fn recognize(&mut self, pcm: &[f32]) -> Result<Recognized, String> {
        self.recognize_with(pcm, &RecognizeOptions::default())
            .map_err(|e| e.to_string())
    }

    fn backend_name(&self) -> String {
        "CPU".into()
    }

    fn capabilities(&self) -> ModelCaps {
        ModelCaps {
            languages: self
                .models
                .langs()
                .into_iter()
                .map(str::to_string)
                .collect(),
            keywords: true,
            ..ModelCaps::default()
        }
    }

    /// 언어·숫자 변환은 이 모델에 고를 것이 없다. 키워드만 받는다.
    fn set_prefs(&mut self, prefs: &RunPrefs) -> Vec<String> {
        self.keywords.clone_from(&prefs.keywords);
        if self.keywords.len() > MAX_PHRASES {
            self.keywords.truncate(MAX_PHRASES);
            return vec![format!("키워드는 앞의 {MAX_PHRASES}개만 쓴다")];
        }
        Vec::new()
    }

    fn recognize_with(
        &mut self,
        pcm: &[f32],
        o: &RecognizeOptions,
    ) -> Result<Recognized, AsrError> {
        if pcm.len() < SAMPLE_RATE as usize / 10 {
            return Err(AsrError::Segment(SegmentError::TooShort));
        }
        let start = Instant::now();
        let mut t = Transcription::new(
            &self.models,
            o.language.unwrap_or(&self.language),
            DEFAULT_BEAM,
        )
        .map_err(|e| AsrError::Segment(SegmentError::Other(e)))?;
        if !o.no_keywords && !self.keywords.is_empty() {
            let phrases: Vec<&str> = self.keywords.iter().map(String::as_str).collect();
            t.set_context_phrases(&phrases, DEFAULT_CONTEXT_SCORE);
        }
        t.push(pcm);
        t.finish();
        let mut out = Recognized::default();
        for w in t.by_ref().flatten() {
            if o.cancel.is_some_and(CancelToken::is_cancelled) {
                return Err(AsrError::Cancelled);
            }
            // 한국어는 낱말을 음절로 쪼개 준다. `join` 이면 앞 낱말에 붙인다.
            match out.words.last_mut() {
                Some(last) if w.join => {
                    last.text.push_str(&w.text);
                    last.t1_ms = ms(w.end);
                }
                _ => out.words.push(Word {
                    text: w.text,
                    t0_ms: ms(w.start),
                    t1_ms: ms(w.end),
                }),
            }
        }
        if out.words.is_empty() {
            return Err(AsrError::Segment(SegmentError::NoOutput));
        }
        out.text = out
            .words
            .iter()
            .map(|w| w.text.as_str())
            .collect::<Vec<_>>()
            .join(" ");
        if o.timestamps == Timestamps::None {
            out.words.clear();
        }
        out.compute_ms = start.elapsed().as_secs_f32() * 1000.0;
        Ok(out)
    }
}

fn main() -> ExitCode {
    unim_voice_ipc::serve(&TinyAsr)
}
