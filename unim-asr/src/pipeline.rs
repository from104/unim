//! 한 구간 처리: 소리 게이트 → 인식 → 정리 → 지어낸 문장 거르기 → 문장부호 처리. 파일 모드·상주 모드가 함께 쓴다.
//!
//! 결과가 이상해 보이면(`postprocess::suspicion`) 입력하지 않는다(`unclear`) — 막대가
//! "못 알아들었어요"를 보인다.

use crate::engine::SpeechEngine;
use crate::audio::{GateVerdict, SpeechGate, SAMPLE_RATE};
use crate::postprocess;

pub struct Transcript {
    /// 커밋할 글. 버렸으면 빈 문자열.
    pub text: String,
    /// 실시간 대비 처리 시간 비율(게이트에서 버렸으면 0).
    pub rtf: f32,
    /// 버린 까닭(로그용, 글 내용은 담지 않는다).
    pub dropped: Option<String>,
    /// 말은 했는데 못 알아들어서 버렸다 — 다시 말해 달라고 알린다.
    pub unclear: bool,
}

impl Transcript {
    fn drop(why: String, rtf: f32, unclear: bool) -> Self {
        Self { text: String::new(), rtf, dropped: Some(why), unclear }
    }
}

/// 문장부호를 모델이 낸 그대로 두고 [`transcribe_with`] 한다.
///
/// # Errors
///
/// 실패하면 까닭을 적은 문자열을 돌려준다.
pub fn transcribe(engine: &mut dyn SpeechEngine, gate: &SpeechGate, pcm: &[f32]) -> Result<Transcript, String> {
    transcribe_with(engine, gate, pcm, crate::Punctuation::Keep)
}

/// 한 구간을 처리한다. 문장부호 처리(`punct`)는 지어낸 문장 거르기를 마친 뒤에 한다 — 거르기는 원문으로 판정한다.
///
/// # Errors
///
/// 실패하면 까닭을 적은 문자열을 돌려준다.
pub fn transcribe_with(
    engine: &mut dyn SpeechEngine,
    gate: &SpeechGate,
    pcm: &[f32],
    punct: crate::Punctuation,
) -> Result<Transcript, String> {
    let secs = unim_num::usize_to_f32(pcm.len()) / unim_num::u32_to_f32(SAMPLE_RATE);
    let v = gate.check(pcm);
    if v != GateVerdict::Pass {
        return Ok(Transcript::drop(format!("소리 게이트에서 버림 ({v:?}, {secs:.2}초)"), 0.0, false));
    }
    let rtf_of = |ms: f32| ms / 1000.0 / secs.max(f32::EPSILON);

    let r = engine.recognize(pcm)?;
    let text = postprocess::clean(&r.text);
    let n = text.chars().count();
    if postprocess::is_hallucination(&text) {
        return Ok(Transcript::drop(format!("지어낸 문장으로 보고 버림 ({n}자)"), rtf_of(r.compute_ms), false));
    }
    if let Some(why) = postprocess::suspicion(&text) {
        return Ok(Transcript::drop(format!("못 알아들음 — {why}({n}자)"), rtf_of(r.compute_ms), true));
    }
    let text = postprocess::apply_punctuation(&text, punct);
    if text.is_empty() {
        return Ok(Transcript::drop("문장부호만 남아 버림".to_string(), rtf_of(r.compute_ms), false));
    }
    Ok(Transcript { text, rtf: rtf_of(r.compute_ms), dropped: None, unclear: false })
}
