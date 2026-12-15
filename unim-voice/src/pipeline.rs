//! 한 구간 처리: 소리 게이트 → 인식 → 정리 → 지어낸 문장 거르기. 파일 모드·상주 모드가 함께 쓴다.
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

pub fn transcribe(engine: &mut dyn SpeechEngine, gate: &SpeechGate, pcm: &[f32]) -> Result<Transcript, String> {
    let secs = pcm.len() as f32 / SAMPLE_RATE as f32;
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
    Ok(Transcript { text, rtf: rtf_of(r.compute_ms), dropped: None, unclear: false })
}
