//! 한 구간 처리: 소리 게이트 → 인식 → 정리 → 지어낸 문장 거르기. 파일 모드·상주 모드가 함께 쓴다.

use crate::asr::Asr;
use crate::audio::{GateVerdict, SpeechGate, SAMPLE_RATE};
use crate::postprocess;

pub struct Transcript {
    /// 커밋할 글. 버렸으면 빈 문자열.
    pub text: String,
    /// 실시간 대비 처리 시간 비율(게이트에서 버렸으면 0).
    pub rtf: f32,
    /// 버린 까닭(로그용, 글 내용은 담지 않는다).
    pub dropped: Option<String>,
}

pub fn transcribe(asr: &mut Asr, gate: &SpeechGate, pcm: &[f32]) -> Result<Transcript, String> {
    let secs = pcm.len() as f32 / SAMPLE_RATE as f32;
    match gate.check(pcm) {
        GateVerdict::Pass => {
            let r = asr.recognize(pcm)?;
            let text = postprocess::clean(&r.text);
            let rtf = r.compute_ms / 1000.0 / secs.max(f32::EPSILON);
            if postprocess::is_hallucination(&text) {
                Ok(Transcript {
                    dropped: Some(format!("지어낸 문장으로 보고 버림 ({}자)", text.chars().count())),
                    text: String::new(),
                    rtf,
                })
            } else {
                Ok(Transcript { text, rtf, dropped: None })
            }
        }
        v => Ok(Transcript {
            text: String::new(),
            rtf: 0.0,
            dropped: Some(format!("소리 게이트에서 버림 ({v:?}, {secs:.2}초)")),
        }),
    }
}
