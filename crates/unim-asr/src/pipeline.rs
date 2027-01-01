//! 한 구간 처리: 소리 게이트 → 인식 → 정리 → 지어낸 문장 거르기 → 문장부호 처리. 파일 모드·상주 모드가 함께 쓴다.
//!
//! 결과가 이상해 보이면(`postprocess::suspicion`) 입력하지 않는다(`unclear`) — 막대가
//! "못 알아들었어요"를 보인다.

use crate::engine::{CancelToken, RecognizeOptions, Recognized, SpeechEngine};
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
    transcribe_keywords(engine, gate, pcm, punct, &[])
}

/// 키워드를 알려 준 채로 풀고, 목록 때문에 틀어진 것으로 보이면 그 구간만 키워드 없이 한 번 더 푼다.
/// 목록이 말과 맞지 않으면 모델이 목록을 읊거나 빈 글·엉뚱한 글을 내거나 되풀이로 멈춘다.
/// 짧거나 긴 구간·답하지 않는 엔진처럼 다시 풀어도 같은 실패는 그대로 돌려준다.
fn recognize_keywords(
    engine: &mut dyn SpeechEngine,
    pcm: &[f32],
    keywords: &[String],
    cancel: Option<&CancelToken>,
) -> Result<Recognized, String> {
    use crate::engine::{AsrError, SegmentError};
    let odd = |t: &str| postprocess::is_hallucination(t) || postprocess::suspicion(t).is_some();
    let first = match engine.recognize_with(pcm, &RecognizeOptions { cancel, ..Default::default() }) {
        Ok(r) => Some(r),
        Err(AsrError::Segment(SegmentError::NoOutput | SegmentError::Other(_))) => None,
        Err(e) => return Err(e.to_string()),
    };
    // 상한·되풀이로 멈춘 글(partial)은 키워드 없이도 실패로 다룬다(`recognize`).
    let first = first.filter(|r| !r.partial);
    let text = first.as_ref().map(|r| postprocess::clean(&r.text)).unwrap_or_default();
    let echo = crate::keywords::echoes(&text, keywords);
    let first = match first {
        Some(r) if !odd(&text) && !echo => return Ok(r),
        other => other,
    };
    let ms = first.as_ref().map_or(0.0, |r| r.compute_ms);
    let again = engine
        .recognize_with(pcm, &RecognizeOptions { no_keywords: true, cancel, ..Default::default() })
        .and_then(|r| if r.partial { Err(AsrError::Segment(SegmentError::NoOutput)) } else { Ok(r) });
    let again = match (again, first.as_ref()) {
        (Ok(r), _) => r,
        // 견줄 글을 못 얻었다 — 키워드만 말한 것일 수 있으니 처음 글을 버리지 않는다.
        (Err(_), Some(r)) if echo && !odd(&text) => return Ok(r.clone()),
        (Err(e), _) => return Err(e.to_string()),
    };
    let compute_ms = again.compute_ms + ms;
    match first {
        // 키워드만 이어 말한 것이었다 — 키워드로 푼 글이 더 정확하다.
        Some(r) if echo && !odd(&text) && crate::keywords::same_speech(&text, &again.text) => Ok(Recognized { compute_ms, ..r }),
        _ => Ok(Recognized { compute_ms, ..again }),
    }
}

/// 엔진에 키워드를 알려 준 채로 한 구간을 처리한다. `keywords` 는 [`crate::engine::apply_options`] 에 넘긴 것과
/// 같은 목록이다. 결과가 이상하면 그 구간만 키워드 없이 한 번 더 푼다.
///
/// # Errors
///
/// 실패하면 까닭을 적은 문자열을 돌려준다.
pub fn transcribe_keywords(
    engine: &mut dyn SpeechEngine,
    gate: &SpeechGate,
    pcm: &[f32],
    punct: crate::Punctuation,
    keywords: &[String],
) -> Result<Transcript, String> {
    transcribe_cancellable(engine, gate, pcm, punct, keywords, None)
}

/// [`transcribe_keywords`] 를 도중에 멈출 수 있게 한다. 멈췄으면 결과를 쓰지 말아야 한다 — 부르는 쪽이
/// 끝난 뒤 `cancel` 을 본다(멈춤을 모르는 엔진은 끝까지 풀고 글을 돌려준다).
///
/// # Errors
///
/// 실패하거나 멈추면 까닭을 적은 문자열을 돌려준다.
pub fn transcribe_cancellable(
    engine: &mut dyn SpeechEngine,
    gate: &SpeechGate,
    pcm: &[f32],
    punct: crate::Punctuation,
    keywords: &[String],
    cancel: Option<&CancelToken>,
) -> Result<Transcript, String> {
    let secs = unim_num::usize_to_f32(pcm.len()) / unim_num::u32_to_f32(SAMPLE_RATE);
    let v = gate.check(pcm);
    if v != GateVerdict::Pass {
        return Ok(Transcript::drop(format!("소리 게이트에서 버림 ({v:?}, {secs:.2}초)"), 0.0, false));
    }
    let rtf_of = |ms: f32| ms / 1000.0 / secs.max(f32::EPSILON);

    let r = match cancel {
        _ if !keywords.is_empty() => recognize_keywords(engine, pcm, keywords, cancel)?,
        None => engine.recognize(pcm)?,
        // `recognize` 처럼 상한·되풀이로 멈춘 글(partial)은 실패로 다룬다.
        Some(_) => match engine.recognize_with(pcm, &RecognizeOptions { cancel, ..Default::default() }) {
            Ok(r) if r.partial => return Err("인식 실패: 출력이 도중에 멈췄다".to_string()),
            r => r.map_err(|e| e.to_string())?,
        },
    };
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::engine::{AsrError, SegmentError};

    /// 키워드로 풀면 `0`, 없이 풀면 `1`(`!` 는 실패) 을 내는 인식기. `2` 는 없이 푼 횟수.
    struct Two(Result<&'static str, AsrError>, &'static str, u32);
    impl SpeechEngine for Two {
        fn recognize(&mut self, _: &[f32]) -> Result<Recognized, String> {
            self.recognize_with(&[], &RecognizeOptions::default()).map_err(|e| e.to_string())
        }
        fn recognize_with(&mut self, _: &[f32], o: &RecognizeOptions) -> Result<Recognized, AsrError> {
            let text = if o.no_keywords {
                self.2 += 1;
                self.1
            } else {
                self.0.clone()?
            };
            if text == "!" {
                return Err(AsrError::Segment(SegmentError::NoOutput));
            }
            Ok(Recognized { text: text.into(), ..Default::default() })
        }
        fn backend_name(&self) -> String {
            "two".into()
        }
    }

    #[test]
    fn spoiled_result_is_retried_without_keywords() {
        let kw: Vec<String> = ["홍길동", "UNIM", "키보드"].map(String::from).to_vec();
        let pcm: Vec<f32> = (0..16_000).map(|i| (unim_num::i32_to_f32(i) * 0.05).sin() * 0.3).collect();
        let run = |first: Result<&'static str, AsrError>, again: &'static str, kw: &[String]| {
            let mut e = Two(first, again, 0);
            let r = transcribe_keywords(&mut e, &SpeechGate::default(), &pcm, crate::Punctuation::Keep, kw);
            (r.map(|t| t.text).ok(), e.2)
        };
        let seg = |e| Err(AsrError::Segment(e));
        for bad in [Ok("홍길동 UNIM 키보드"), Ok(""), Ok("안녕 ありがとう"), seg(SegmentError::NoOutput)] {
            assert_eq!(run(bad, "다시 푼 글", &kw), (Some("다시 푼 글".into()), 1));
        }
        // 키워드만 이어 말했으면 키워드로 푼 글을 쓴다
        assert_eq!(run(Ok("홍길동 UNIM 키보드"), "홍기동 유님 키보드", &kw), (Some("홍길동 UNIM 키보드".into()), 1));
        assert_eq!(run(Ok("오늘 홍길동 UNIM 키보드"), "x", &kw), (Some("오늘 홍길동 UNIM 키보드".into()), 0));
        assert_eq!(run(Ok("홍길동 UNIM 키보드"), "!", &kw), (Some("홍길동 UNIM 키보드".into()), 1));
        assert_eq!(run(Ok(""), "!", &kw), (None, 1));
        // 다시 풀어도 같은 실패는 다시 풀지 않는다
        for e in [seg(SegmentError::TooShort), seg(SegmentError::Lost("끊김".into())), Err(AsrError::Fatal("고장".into()))] {
            assert_eq!(run(e, "x", &kw), (None, 0));
        }
        assert_eq!(run(seg(SegmentError::NoOutput), "x", &[]), (None, 0));
    }
}
