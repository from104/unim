//! 언어 판별 — transcribe.cpp 의 `LangId` 역할 모델(VoxLingua107 ECAPA GGUF 등).
//!
//! 한 구간의 소리를 받아 허용한 언어 가운데 가장 그럴듯한 하나와 그 확률을 돌려준다. 인식 엔진과 따로
//! 올리는 작은 모델이다(`Q8_0` 약 27 MB). 언어 코드는 앞쪽 주 태그만 보고 소문자로 맞춘다(`ko-KR` → `ko`).
//! 고른 언어는 허용 목록에 준 꼴 그대로 돌려준다(모델 라벨이 `iw` 이고 목록에 `he` 를 주었으면 `he`).
//! 별칭 판정은 모델 메타데이터의 별칭표(라벨 번호)로 한다.

use std::path::Path;

use transcribe_cpp::{LangIdOptions, LangIdSession, Model, ModelOptions};
use unim_voice_api::{AsrError, CancelToken, DevicePref, SegmentError, SAMPLE_RATE};

/// 판별 결과.
#[derive(Debug, Clone, PartialEq)]
pub struct LangPick {
    /// 고른 언어(허용 목록에 준 꼴의 주 태그, 소문자)
    pub lang: String,
    /// 허용한 언어들 안에서 다시 맞춘 확률(0..=1)
    pub p: f32,
    /// 허용 목록 밖까지 본 확률 가운데 허용한 언어들의 몫. 낮으면 목록에 없는 언어일 가능성이 크다.
    /// 판별 없이 고른 경우(허용 언어가 하나)는 1.0.
    pub allowed_mass: f32,
}

/// 언어 판별 모델 하나.
pub struct LangId {
    model: Model,
    session: LangIdSession,
    abort: transcribe_cpp::CancelToken,
    min_ms: u32,
    max_ms: u32,
    backend_name: String,
}

/// `ko-KR`·`KO` → `ko`.
#[must_use]
pub fn primary_tag(code: &str) -> String {
    code.split(['-', '_']).next().unwrap_or(code).trim().to_ascii_lowercase()
}

/// 모델 라벨 → 지금 쓰는 ISO 639-1 코드(VoxLingua107 은 옛 코드를 쓴다).
#[must_use]
pub fn modern_code(label: &str) -> String {
    match primary_tag(label).as_str() {
        "iw" => "he".into(),
        "jw" => "jv".into(),
        "in" => "id".into(),
        "ji" => "yi".into(),
        other => other.into(),
    }
}

fn to_ms(v: i32) -> u32 {
    u32::try_from(v.max(0)).unwrap_or(u32::MAX)
}

impl LangId {
    /// 모델을 올린다. `LangId` 역할이 없는 모델이면 `Fatal`.
    ///
    /// # Errors
    ///
    /// 실패하면 `AsrError` 를 돌려준다.
    pub fn load(path: &Path, device: DevicePref) -> Result<LangId, AsrError> {
        transcribe_cpp::init_backends_default().map_err(|e| AsrError::Fatal(format!("백엔드 초기화 실패: {e}")))?;
        // GPU 를 못 박았는데 이 컴퓨터에 GPU 가 없으면 실패하지 않고 CPU 로 내려간다(인식 엔진과 같다).
        let device = if device == DevicePref::Gpu && crate::gpu_devices().is_empty() { DevicePref::Cpu } else { device };
        let backend = match device {
            DevicePref::Auto => transcribe_cpp::Backend::Auto,
            DevicePref::Gpu => transcribe_cpp::Backend::Vulkan,
            DevicePref::Cpu => transcribe_cpp::Backend::Cpu,
        };
        let model = Model::load_with(path, &ModelOptions { backend, ..Default::default() })
            .map_err(|e| AsrError::Fatal(format!("언어 판별 모델을 올리지 못함({}): {e}", path.display())))?;
        let info = model.langid_info().map_err(|e| AsrError::Fatal(format!("언어 판별 모델이 아님: {e}")))?;
        let mut session = model.langid_session().map_err(|e| AsrError::Fatal(format!("언어 판별 세션 실패: {e}")))?;
        let abort = transcribe_cpp::CancelToken::new();
        session.set_cancel_token(&abort);
        let backend_name = model.backend().clone();
        Ok(LangId { min_ms: to_ms(info.min_audio_ms), max_ms: to_ms(info.max_audio_ms), model, session, abort, backend_name })
    }

    /// 판별에 필요한 가장 짧은 소리(초). 이보다 짧은 구간은 [`LangId::pick`] 이 `TooShort` 다.
    #[must_use]
    pub fn min_secs(&self) -> f32 {
        unim_num::u32_to_f32(self.min_ms) / 1000.0
    }

    /// 한 번에 보는 가장 긴 소리(초, 0 이면 제한 없음). 더 긴 구간은 앞부분만 본다.
    #[must_use]
    pub fn max_secs(&self) -> f32 {
        unim_num::u32_to_f32(self.max_ms) / 1000.0
    }

    /// 실제로 쓰는 연산 장치 이름(로그용)
    #[must_use]
    pub fn backend_name(&self) -> &str {
        &self.backend_name
    }

    /// 모델이 아는 언어인가(별칭 포함, 예 `he`·`iw` 둘 다 참).
    #[must_use]
    pub fn knows(&self, code: &str) -> bool {
        let c = primary_tag(code);
        self.model.langid_label_index(&c).is_some()
    }

    /// 모델이 아는 언어 코드 전부(지금 코드로 바꾼 것).
    #[must_use]
    pub fn languages(&self) -> Vec<String> {
        self.model.langid_labels().map(|v| v.into_iter().map(|(c, _)| modern_code(&c)).collect()).unwrap_or_default()
    }

    /// `allowed` 안에서 가장 그럴듯한 언어를 고른다. 모델이 모르는 코드는 빼고 본다.
    ///
    /// - 남는 언어가 하나면 판별하지 않고 그 언어를 `p = 1.0` 으로 돌려준다(짧은 구간도 괜찮다).
    /// - 남는 언어가 없으면 `Segment(Other)`.
    /// - 소리가 [`LangId::min_secs`] 보다 짧으면 `Segment(TooShort)`.
    /// - `cancel` 이 멈추면 `Cancelled`.
    ///
    /// # Errors
    ///
    /// 실패하면 `AsrError` 를 돌려준다.
    pub fn pick(&mut self, pcm: &[f32], allowed: &[&str], cancel: Option<&CancelToken>) -> Result<LangPick, AsrError> {
        // (허용 목록에 준 꼴, 모델 라벨 번호). 같은 라벨의 별칭(`he`·`iw`)은 하나로 친다.
        let mut want: Vec<(String, i32)> = Vec::new();
        for a in allowed {
            let c = primary_tag(a);
            if c.is_empty() {
                continue;
            }
            if let Some(idx) = self.model.langid_label_index(&c) {
                if !want.iter().any(|(_, i)| *i == idx) {
                    want.push((c, idx));
                }
            }
        }
        match want.len() {
            0 => {
                return Err(AsrError::Segment(SegmentError::Other(format!(
                    "언어 판별 모델이 아는 언어가 허용 목록에 없음: {allowed:?}"
                ))))
            }
            1 => return Ok(LangPick { lang: want.remove(0).0, p: 1.0, allowed_mass: 1.0 }),
            _ => {}
        }
        if cancel.is_some_and(unim_voice_api::CancelToken::is_cancelled) {
            return Err(AsrError::Cancelled);
        }
        if (pcm.len() as u64) * 1000 < u64::from(self.min_ms) * u64::from(SAMPLE_RATE) {
            return Err(AsrError::Segment(SegmentError::TooShort));
        }
        self.abort.reset();
        let guard = cancel.map(|c| {
            let abort = self.abort.clone();
            c.on_cancel(move || abort.cancel())
        });
        let r = self.session.run(pcm, &LangIdOptions { allowed: Some(want.iter().map(|(c, _)| c.clone()).collect()) });
        drop(guard);
        self.abort.reset();
        let r = r.map_err(classify)?;
        let best = r.candidates.first().ok_or(AsrError::Segment(SegmentError::NoOutput))?;
        // 모델은 자기 라벨(`iw`)로 답한다 — 라벨 번호로 허용 목록에 준 꼴(`he`)을 찾는다.
        let lang = want.iter().find(|(_, i)| *i == best.index).map_or_else(|| modern_code(&best.code), |(c, _)| c.clone());
        Ok(LangPick { lang, p: best.p, allowed_mass: r.allowed_mass })
    }
}

fn classify(e: transcribe_cpp::Error) -> AsrError {
    use transcribe_cpp::Error as E;
    match e {
        E::Aborted { .. } => AsrError::Cancelled,
        E::InputTooShort(_) => AsrError::Segment(SegmentError::TooShort),
        E::InputTooLong(_) => AsrError::Segment(SegmentError::TooLong),
        E::ModelFileNotFound(m) | E::ModelLoad(m) | E::OutOfMemory(m) | E::Backend(m) | E::BadStructSize(m)
        | E::VersionMismatch(m) => AsrError::Fatal(m),
        other => AsrError::Segment(SegmentError::Other(other.to_string())),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn codes() {
        assert_eq!(primary_tag("ko-KR"), "ko");
        assert_eq!(primary_tag("EN_us"), "en");
        assert_eq!(modern_code("iw"), "he");
        assert_eq!(modern_code("jw"), "jv");
        assert_eq!(modern_code("zh"), "zh");
    }

    /// `UNIM_LANGID_MODEL` 에 모델 경로를 주면 실제로 올려 본다(없으면 건너뛴다).
    #[test]
    fn real_model_single_and_short() {
        let Some(p) = std::env::var_os("UNIM_LANGID_MODEL") else { return };
        let mut l = LangId::load(Path::new(&p), DevicePref::Cpu).expect("load");
        assert!(l.knows("ko") && l.knows("he") && l.knows("iw"));
        assert!(!l.knows("xx"));
        // 하나만 남으면 판별 없이 그대로
        let one = l.pick(&[], &["ko-KR", "xx"], None).unwrap();
        assert_eq!((one.lang.as_str(), one.p), ("ko", 1.0));
        // 별칭은 한 언어로 친다 — 판별 없이 처음 준 꼴로
        let alias = l.pick(&[], &["he", "iw"], None).unwrap();
        assert_eq!((alias.lang.as_str(), alias.p), ("he", 1.0));
        // 둘 이상이면 짧은 구간은 TooShort
        assert!(matches!(l.pick(&[0.0; 160], &["ko", "en"], None), Err(AsrError::Segment(SegmentError::TooShort))));
        // 멈춘 표는 곧바로 Cancelled
        let c = CancelToken::new();
        c.cancel();
        assert!(matches!(l.pick(&vec![0.0; 48_000], &["ko", "en"], Some(&c)), Err(AsrError::Cancelled)));
        assert!(matches!(l.pick(&[], &["xx"], None), Err(AsrError::Segment(SegmentError::Other(_)))));
    }
}
