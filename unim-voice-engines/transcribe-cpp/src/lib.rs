//! transcribe.cpp 엔진 — GGUF 모델(Cohere Transcribe·Qwen3-ASR·Whisper 등 이 라이브러리가 아는 구조)을 올린다.
//!
//! `unim-voice-api` 에만 기댄다. 언어는 요청의 힌트로 고정한다(자동 판별 모델이 외국어를 지어냈다).
//! 설정이 언어를 비우면(`RunPrefs.language = None`) 판별할 수 있는 모델에서만 판별에 맡긴다.
//! 모델을 올린 직후 0.5초 무음으로 한 번 돌려 예열한다 — Vulkan 첫 실행은 셰이더 컴파일로
//! 약 9초가 걸린다(실측). 무음 예열의 결과 텍스트는 버린다.

pub mod langid;

use std::path::Path;
use std::time::Instant;

use transcribe_cpp::{Backend, Feature, Itn, Model, ModelOptions, RunOptions, Session, SessionOptions, TimestampKind, Transcript};
use unim_voice_api::{
    AsrError, DevicePref, Engine, GpuDevice, LoadRequest, ModelCaps, RecognizeOptions, Recognized, RunPrefs,
    SegmentError, SpeechEngine, Timestamps, Word, SAMPLE_RATE,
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

/// CPU 계산에 쓸 스레드 수 — 물리 코어 수(최대 8). 2코어 4스레드만 3개.
///
/// 라이브러리 기본값은 논리 코어 수(최대 8)라 4코어 8스레드 PC 에서 8개가 돈다. 그러면 한 코어를 나눠 쓰는
/// 스레드끼리 서로 기다려 더 느리다. Ryzen 5600T 에서 Cohere 2.0 Q4 를 번갈아 잰 시간의 비(2027-01-01, 다른 일이
/// 도는 중): 4코어 8스레드에서 8개는 4개의 1.81배, 6개는 1.07배. 2코어 4스레드에서 4개는 2개의 0.94배, 3개는 0.87배.
fn cpu_threads() -> i32 {
    threads_for(num_cpus::get_physical(), num_cpus::get())
}

/// `usable` 은 이 프로세스가 쓸 수 있는 논리 코어 수(컨테이너·선호도 제한 포함).
fn threads_for(physical: usize, usable: usize) -> i32 {
    if physical == 2 && usable >= 4 {
        return 3;
    }
    i32::try_from(physical.min(usable).clamp(1, 8)).unwrap_or(1)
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
    // 세션이 쓰는 동안 모델 핸들을 살려 둔다. 키워드 길이를 잴 때도 쓴다.
    model: Model,
    session: Session,
    options: RunOptions,
    /// 실제로 올라간 백엔드 이름(로그용)
    backend_name: String,
    caps: ModelCaps,
    /// 모델이 낼 수 있는 가장 잘게 나눈 시각
    max_timestamps: Timestamps,
    /// 세션에 걸어 둔 멈춤 표. 실행마다 [`RecognizeOptions::cancel`] 의 알림을 여기에 잇는다.
    abort: transcribe_cpp::CancelToken,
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
        let backend_name = model.backend().clone();
        let session = model
            .session_with(&SessionOptions { n_threads: cpu_threads(), ..Default::default() })
            .map_err(|e| format!("세션 생성 실패: {e}"))?;

        eprintln!("unim-voice: 모델 구조 {}", model.arch());
        let options = RunOptions { language: Some(language.to_string()), ..Default::default() };
        let (caps, max_timestamps) = match model.capabilities() {
            Ok(c) => (
                ModelCaps {
                    itn: model.supports(Feature::Itn),
                    lang_detect: c.supports_language_detect,
                    languages: c.languages,
                    keywords: model.supports(Feature::Vocabulary),
                },
                match c.max_timestamp_kind {
                    TimestampKind::Word | TimestampKind::Token => Timestamps::Word,
                    TimestampKind::Segment | TimestampKind::Auto => Timestamps::Segment,
                    TimestampKind::None => Timestamps::None,
                },
            ),
            Err(_) => (ModelCaps::default(), Timestamps::None),
        };

        let mut session = session;
        let abort = transcribe_cpp::CancelToken::new();
        session.set_cancel_token(&abort);
        let mut asr = Self {
            model,
            session,
            options,
            backend_name,
            caps,
            max_timestamps,
            abort,
            load_language: language.to_string(),
        };
        let silence = vec![0.0f32; SAMPLE_RATE as usize / 2];
        asr.session.run(&silence, &asr.options).map_err(|e| format!("예열 실패: {e}"))?;
        Ok(asr)
    }
}

impl Asr {
    /// 이번 구간에 쓸 언어. 설정의 언어 고르기(`set_prefs`)와 같은 규칙으로 모르는 언어는 올릴 때 언어로 돌린다.
    fn language_for(&self, lang: &str) -> String {
        // `ko-KR`·`KO` 도 `ko` 로 본다.
        let lang = lang.split(['-', '_']).next().unwrap_or(lang).to_ascii_lowercase();
        if self.caps.languages.is_empty() || self.caps.languages.contains(&lang) {
            lang
        } else {
            self.load_language.clone()
        }
    }

    /// 키워드를 라이브러리에 넘길 꼴로 바꾼다.
    ///
    /// Whisper 는 라이브러리가 낱말을 쉼표로 잇는데, 그러면 모델이 그 문체를 따라 쉬는 곳마다 쉼표를 찍는다
    /// (2026-11-29 실측). 그래서 띄어쓰기로 이은 한 덩어리로 넘긴다. 자리를 넘는 덩어리는 라이브러리가 통째로
    /// 버리므로 앞에서부터 들어가는 만큼만 잇는다. 다른 구조는 라이브러리가 알아서 잇고 자른다.
    fn vocabulary_for(&self, keywords: &[String], ignored: &mut Vec<String>) -> Vec<String> {
        if keywords.is_empty() {
            return Vec::new();
        }
        if !self.caps.keywords {
            ignored.push("키워드를 받지 않는 모델".to_string());
            return Vec::new();
        }
        if self.model.arch() != "whisper" {
            return keywords.to_vec();
        }
        let (joined, n) = join_within(keywords, |s| {
            self.model.tokenize(&format!(" {s}")).is_ok_and(|t| t.len() <= WHISPER_PROMPT_TOKENS)
        });
        if n < keywords.len() {
            ignored.push(format!("키워드가 길어 앞의 {n}개만 쓴다"));
        }
        if joined.is_empty() { Vec::new() } else { vec![joined] }
    }

    /// 청한 시각을 모델이 낼 수 있는 만큼으로 줄인다.
    fn timestamps_for(&self, want: Timestamps) -> TimestampKind {
        let rank = |t: Timestamps| match t {
            Timestamps::None => 0,
            Timestamps::Segment => 1,
            Timestamps::Word => 2,
        };
        match if rank(want) <= rank(self.max_timestamps) { want } else { self.max_timestamps } {
            Timestamps::None => TimestampKind::None,
            Timestamps::Segment => TimestampKind::Segment,
            Timestamps::Word => TimestampKind::Word,
        }
    }
}

/// Whisper 가 앞글로 받는 토큰 수(문맥 448 의 절반 - 1)에 조금 여유를 둔 값.
const WHISPER_PROMPT_TOKENS: usize = 220;

/// 앞에서부터 띄어쓰기로 이어 `fits` 가 참인 데까지. (이은 글, 들어간 수)
fn join_within(words: &[String], fits: impl Fn(&str) -> bool) -> (String, usize) {
    let mut out = String::new();
    for (i, w) in words.iter().enumerate() {
        let next = if out.is_empty() { w.clone() } else { format!("{out} {w}") };
        if !fits(&next) {
            return (out, i);
        }
        out = next;
    }
    (out, words.len())
}

fn ms(t: i64) -> u32 {
    u32::try_from(t.clamp(0, i64::from(u32::MAX))).unwrap_or(u32::MAX)
}

fn to_recognized(r: Transcript, t0: Instant, partial: bool) -> Recognized {
    let mut compute_ms = r.timings.encode_ms + r.timings.decode_ms;
    if compute_ms <= 0.0 {
        compute_ms = t0.elapsed().as_secs_f32() * 1000.0;
    }
    Recognized {
        words: r.words.into_iter().map(|w| Word { text: w.text, t0_ms: ms(w.t0_ms), t1_ms: ms(w.t1_ms) }).collect(),
        segments: r.segments.into_iter().map(|s| Word { text: s.text, t0_ms: ms(s.t0_ms), t1_ms: ms(s.t1_ms) }).collect(),
        text: r.text,
        compute_ms,
        partial,
    }
}

/// transcribe.cpp 오류를 구간 실패·멈춤·엔진 고장으로 나눈다. 출력이 상한·되풀이로 멈췄으면 앞부분을 살린다.
fn classify(e: transcribe_cpp::Error, t0: Instant) -> Result<Recognized, AsrError> {
    use transcribe_cpp::Error as E;
    match e {
        E::Aborted { .. } => Err(AsrError::Cancelled),
        E::OutputTruncated { partial, .. } | E::OutputRepetition { partial, .. } => match partial {
            Some(p) if !p.text.trim().is_empty() => Ok(to_recognized(*p, t0, true)),
            _ => Err(AsrError::Segment(SegmentError::NoOutput)),
        },
        E::InputTooShort(_) => Err(AsrError::Segment(SegmentError::TooShort)),
        E::InputTooLong(_) => Err(AsrError::Segment(SegmentError::TooLong)),
        E::ModelFileNotFound(m) | E::ModelLoad(m) | E::OutOfMemory(m) | E::Backend(m) | E::BadStructSize(m)
        | E::VersionMismatch(m) => Err(AsrError::Fatal(m)),
        other => Err(AsrError::Segment(SegmentError::Other(other.to_string()))),
    }
}

impl SpeechEngine for Asr {
    fn recognize(&mut self, pcm: &[f32]) -> Result<Recognized, String> {
        let t0 = Instant::now();
        // 앞의 `recognize_with` 가 멈춘 표를 남겼을 수 있다 — 이 실행은 멈춤을 받지 않는다.
        self.abort.reset();
        let r = self.session.run(pcm, &self.options).map_err(|e| format!("인식 실패: {e}"))?;
        Ok(to_recognized(r, t0, false))
    }
    fn recognize_with(&mut self, pcm: &[f32], o: &RecognizeOptions) -> Result<Recognized, AsrError> {
        let t0 = Instant::now();
        let mut options = self.options.clone();
        if let Some(l) = o.language {
            options.language = Some(self.language_for(l));
        }
        if o.no_keywords {
            options.vocabulary.clear();
        }
        options.timestamps = self.timestamps_for(o.timestamps);
        self.abort.reset();
        let hook = o.cancel.map(|c| {
            let abort = self.abort.clone();
            c.on_cancel(move || abort.cancel())
        });
        let r = self.session.run(pcm, &options);
        // 실행이 끝난 뒤 온 멈춤이 세션 표에 남지 않게, 알림을 먼저 풀고 표를 지운다.
        drop(hook);
        self.abort.reset();
        match r {
            Ok(r) => Ok(to_recognized(r, t0, false)),
            Err(e) => classify(e, t0),
        }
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
        self.options.vocabulary = self.vocabulary_for(&prefs.keywords, &mut ignored);
        ignored
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn threads_follow_physical_cores() {
        // (물리, 쓸 수 있는 논리) — i3-10100, 6코어, 24코어, 2코어 4스레드, 2코어, 2개로 묶인 컨테이너, 알 수 없음
        let got = [(4, 8), (6, 12), (24, 32), (2, 4), (2, 2), (8, 2), (0, 0)].map(|(p, u)| threads_for(p, u));
        assert_eq!(got, [4, 6, 8, 3, 2, 2, 1]);
    }
}
