//! 한 구간 처리: 소리 게이트 → 인식 → 정리 → 지어낸 문장 거르기. 파일 모드·상주 모드가 함께 쓴다.
//!
//! 결과가 이상해 보이면(`postprocess::suspicion`) 단어목록 없이·온도 0 으로 한 번 더 풀고,
//! 그래도 이상하면 입력하지 않는다(`unclear`) — 막대가 "못 알아들었어요"를 보인다.

use crate::asr::Asr;
use crate::audio::{GateVerdict, SpeechGate, SAMPLE_RATE};
use crate::postprocess;

pub struct Transcript {
    /// 커밋할 글. 버렸으면 빈 문자열.
    pub text: String,
    /// 실시간 대비 처리 시간 비율(게이트에서 버렸으면 0, 다시 풀었으면 두 번 합).
    pub rtf: f32,
    /// 버린 까닭(로그용, 글 내용은 담지 않는다).
    pub dropped: Option<String>,
    /// 말은 했는데 못 알아들어서 버렸다 — 다시 말해 달라고 알린다.
    pub unclear: bool,
    /// 다시 풀어서 쓴 경우 그 까닭(로그용, 글 내용은 담지 않는다).
    pub retried: Option<String>,
}

impl Transcript {
    fn drop(why: String, rtf: f32, unclear: bool) -> Self {
        Self { text: String::new(), rtf, dropped: Some(why), unclear, retried: None }
    }
}

pub fn transcribe(asr: &mut Asr, gate: &SpeechGate, pcm: &[f32]) -> Result<Transcript, String> {
    let secs = pcm.len() as f32 / SAMPLE_RATE as f32;
    let v = gate.check(pcm);
    if v != GateVerdict::Pass {
        return Ok(Transcript::drop(format!("소리 게이트에서 버림 ({v:?}, {secs:.2}초)"), 0.0, false));
    }
    let rtf_of = |ms: f32| ms / 1000.0 / secs.max(f32::EPSILON);

    let r = asr.recognize(pcm)?;
    let text = postprocess::clean(&r.text);
    let n = text.chars().count();
    if postprocess::is_hallucination(&text) {
        return Ok(Transcript::drop(format!("지어낸 문장으로 보고 버림 ({n}자)"), rtf_of(r.compute_ms), false));
    }
    let Some(why) = postprocess::suspicion(&text, asr.terms()) else {
        return Ok(Transcript { text, rtf: rtf_of(r.compute_ms), dropped: None, unclear: false, retried: None });
    };

    let r2 = asr.recognize_plain(pcm)?;
    let rtf = rtf_of(r.compute_ms + r2.compute_ms);
    let text2 = postprocess::clean(&r2.text);
    let n2 = text2.chars().count();
    let why2 = if postprocess::is_hallucination(&text2) {
        Some("빈 글·지어낸 문장")
    } else {
        postprocess::suspicion(&text2, &[])
    };
    match why2 {
        None => Ok(Transcript {
            text: text2,
            rtf,
            dropped: None,
            unclear: false,
            retried: Some(format!("1차 {why}({n}자) → 단어목록 없이 다시 풀어 씀({n2}자)")),
        }),
        Some(why2) => Ok(Transcript::drop(
            format!("못 알아들음 — 1차 {why}({n}자), 다시 풀어도 {why2}({n2}자)"),
            rtf,
            true,
        )),
    }
}
