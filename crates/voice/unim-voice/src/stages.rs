//! 상주 모드의 파이프라인 단계 — 소리 받기 → 말 구간 자르기 → 인식 → 글자 넣기.
//!
//! 단계마다 스레드 하나이고, 단계 사이는 채널로만 잇는다. 단계는 서로의 타입을 모른다 — 주고받는 것은
//! 아래의 메시지뿐이다.
//! - 소리 받기: 마이크 스레드(`Host::open_mic`)가 [`VadIn::Frame`] 을 보낸다.
//! - 말 구간 자르기([`vad_stage`]): 프레임을 `Segmenter` 에 넣고, 말 구간을 [`AsrIn::Segment`] 로 내보낸다.
//!   소리 크기는 상태 기계(`serve.rs`)에 바로, 오래 조용함·녹음 끊김은 인식 단계를 거쳐(앞 구간 결과 뒤에) 알린다.
//! - 인식([`asr_stage`]): 모델을 올려 두고 구간을 글로 바꿔 [`StageEvent::Heard`] 로 알린다.
//! - 글자 넣기: 상태 기계 스레드가 `VoiceLink::commit` 으로 넣는다(입력칸 응답을 기다려야 해서 바깥 통로와 같은 스레드).
//!
//! 모든 메시지에 켜기 번호(`session`)가 붙는다. 끈 뒤에 도착한 지난 켜기의 메시지는 받는 쪽이 버린다.
//! 끌 때 상태 기계는 마이크를 먼저 닫고 [`VadIn::End`] 를 보낸다. 말 구간 단계는 그 앞의 소리를 다 처리한 뒤
//! 끝을 보고, 인식 단계가 [`StageEvent::Ended`] 로 다 끝났음을 알린다.
//!
//! **미리 인식하기**: 쉼([`VadConfig::pause_secs`], 기본 2초)이 다 차기를 기다리지 않고, [`EARLY_SECS`] 만큼 쉬면
//! 그때까지의 구간을 [`AsrIn::Early`] 로 먼저 푼다. 결과는 인식 단계가 들고만 있다가, 쉼이 다 차서 온 구간이
//! 위치까지 같으면 그대로 내놓는다 — 넣는 글과 끊는 자리는 미리 풀지 않을 때와 같고 기다림만 준다.
//! 말이 이어지면 버린다.
//!
//! 실시간(스트리밍) 엔진이 들어오면 [`AsrIn`] 에 프레임 메시지를 더한다. 다른 단계는 고치지 않는다.

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, Sender};

use crate::audio::SpeechGate;
use crate::engine::{BackendChoice, CancelToken};
use crate::pipeline::Transcript;
use crate::serve::{level_of, Host, Msg, Recognizer};
use crate::vad::{Cut, Segmenter, Span, VadConfig, VadEvent};

/// 이만큼 쉬면 미리 인식하기 시작한다(초).
const EARLY_SECS: f32 = 0.5;

/// 미리 인식하기에 쓸 시간의 상한(쉼 길이의 배수). 말이 이어져도 다음 구간은 쉼이 다시 다 찬 뒤에야 오므로
/// 1배까지는 전혀 밀리지 않는다. 2배면 드물게 조금 밀리는 대신 느린 PC 의 긴 말도 미리 풀린다
/// (4코어 RTF 0.28 에서 1배는 7초, 2배는 14초 길이까지).
const EARLY_BUDGET_PAUSES: f32 = 2.0;

/// 말 구간 자르기 단계가 받는 것.
pub enum VadIn {
    /// 새 켜기 — 앞 켜기의 상태는 버린다.
    Begin { session: u64, cfg: VadConfig },
    /// 마이크 조각(약 0.1초)
    Frame { session: u64, pcm: Vec<f32> },
    /// 녹음이 끊겼다(마이크 프로그램이 끝남)
    CaptureEnded { session: u64 },
    /// 끈다. `keep_last` 면 아직 끝나지 않은 말 구간도 인식에 넘긴다. 마지막에 [`AsrIn::Ended`] 를 보낸다.
    End { session: u64, keep_last: bool },
    /// 여기까지 받은 것을 다 처리했다는 표시를 다음 단계로 넘긴다(시험이 순서를 맞출 때).
    #[cfg(test)]
    Barrier(u64),
}

/// 인식 단계가 받는 것.
pub enum AsrIn {
    /// 말 구간 하나
    Segment { session: u64, span: Span, pcm: Vec<f32> },
    /// 쉬는 중인 말을 미리 푼다. 결과는 알리지 않고 들고 있는다. 말이 이어지면 보낸 쪽이 `stale` 을 세운다.
    /// 푸는 데 쉼(`pause_secs`)의 [`EARLY_BUDGET_PAUSES`] 배보다 오래 걸릴 것 같으면 하지 않는다 — 엔진은 도중에 바로 멈추지 못해, 말이 이어지면
    /// 다음 구간이 그만큼 밀릴 수 있다.
    Early { session: u64, span: Span, pcm: Vec<f32>, stale: CancelToken, pause_secs: f32 },
    /// 이 켜기의 구간은 더 없다.
    Ended { session: u64 },
    #[cfg(test)]
    Barrier(u64),
    /// 상태 기계에 그대로 넘길 알림(오래 조용함·녹음 끊김). 앞서 보낸 구간의 결과보다 먼저 도착하지 않게
    /// 이 단계를 거친다.
    Relay(StageEvent),
    /// 서비스를 끝낸다 — 모델을 놓고 스레드를 끝낸다(상태 기계가 기다린다).
    Shutdown,
    /// 다음 구간부터 쓸 모델 옵션(켤 때마다 설정에서 읽어 보낸다). 모델이 없으면 무시한다.
    /// 둘째 값은 설정의 키워드 목록이다.
    Options(unim::config::VoiceModelOptions, Vec<String>),
    /// 모델을 (바꿔) 올린다. 올린 연산 장치 이름 또는 오류를 `reply` 로 돌려준다.
    Load {
        path: PathBuf,
        backend: BackendChoice,
        reply: Sender<Result<String, String>>,
    },
}

/// 단계가 상태 기계에 알리는 것.
pub enum StageEvent {
    Level {
        session: u64,
        level: f64,
        speaking: bool,
    },
    /// 오래 조용하다 — 끈다.
    IdleTimeout { session: u64 },
    /// 녹음이 끊겼다 — 끈다.
    CaptureEnded { session: u64 },
    /// 구간 하나를 인식하기 시작한다.
    Recognizing { session: u64 },
    /// 구간 인식 결과. `None` 은 인식하지 않았다(취소·모델 없음).
    Heard {
        session: u64,
        result: Option<Result<Transcript, String>>,
    },
    /// [`VadIn::End`] 가 끝까지 처리됐다.
    Ended { session: u64 },
    #[cfg(test)]
    Barrier(u64),
}

struct Active {
    session: u64,
    segmenter: Segmenter,
    /// 오래 조용함·녹음 끊김을 알린 뒤 — 이 켜기의 프레임은 더 받지 않는다(끌 때까지의 상태를 그대로 둔다).
    frozen: bool,
    pause_secs: f32,
    /// 미리 풀게 보낸 구간의 위치와 그것을 버리는 표
    early: Option<(Span, CancelToken)>,
}

impl Active {
    fn drop_early(&mut self) {
        if let Some((_, stale)) = self.early.take() {
            stale.cancel();
        }
    }

    /// 쉬는 중이면 미리 풀게 보내고, 말이 이어졌으면 보낸 것을 버린다.
    fn update_early(&mut self, asr: &Sender<AsrIn>) {
        let Some((span, pcm)) = self.segmenter.pausing(EARLY_SECS) else {
            self.drop_early();
            return;
        };
        if self.early.as_ref().is_some_and(|(s, _)| *s == span) {
            return;
        }
        let pcm = pcm.to_vec();
        self.drop_early();
        let stale = CancelToken::new();
        self.early = Some((span, stale.clone()));
        let _ = asr.send(AsrIn::Early { session: self.session, span, pcm, stale, pause_secs: self.pause_secs });
    }
}

/// 말 구간 자르기 단계. `rx` 가 닫히면 끝난다.
pub fn vad_stage(rx: &Receiver<VadIn>, asr: &Sender<AsrIn>, out: &Sender<Msg>) {
    let ev = |e: StageEvent| {
        let _ = out.send(Msg::Stage(e));
    };
    let mut cur: Option<Active> = None;
    for m in rx {
        match m {
            VadIn::Begin { session, cfg } => {
                if let Some(a) = cur.as_mut() {
                    a.drop_early();
                }
                cur = Some(Active {
                    session,
                    segmenter: Segmenter::new(cfg, 0),
                    frozen: false,
                    pause_secs: cfg.pause_secs,
                    early: None,
                });
            }
            VadIn::Frame { session, pcm } => {
                let Some(a) = cur.as_mut().filter(|a| a.session == session && !a.frozen) else {
                    continue; // 지난 켜기의 늦은 조각
                };
                let events = a.segmenter.push(&pcm);
                ev(StageEvent::Level {
                    session,
                    level: level_of(&pcm),
                    speaking: a.segmenter.in_speech(),
                });
                for e in events {
                    match e {
                        VadEvent::Segment(seg) => {
                            // 쉬어서 끊긴 구간은 미리 푼 것과 같다 — 버리지 않고 결과를 쓰게 둔다.
                            // 아직 푸는 중이면 인식 단계가 바빠 못 알리므로 "인식 중"을 여기서 먼저 알린다.
                            if seg.cut == Cut::Pause && a.early.take().is_some() {
                                let _ = out.send(Msg::Stage(StageEvent::Recognizing { session }));
                            }
                            let _ = asr.send(AsrIn::Segment { session, span: seg.span, pcm: seg.pcm });
                        }
                        VadEvent::IdleTimeout => {
                            a.frozen = true;
                            let _ = asr.send(AsrIn::Relay(StageEvent::IdleTimeout { session }));
                            break;
                        }
                    }
                }
                a.update_early(asr);
            }
            VadIn::CaptureEnded { session } => {
                if let Some(a) = cur.as_mut().filter(|a| a.session == session && !a.frozen) {
                    a.frozen = true;
                    let _ = asr.send(AsrIn::Relay(StageEvent::CaptureEnded { session }));
                }
            }
            VadIn::End { session, keep_last } => {
                if let Some(mut a) = cur.take_if_session(session) {
                    // 쉬는 중에 껐으면 뒤쪽 쉼을 뺀 구간을 보낸다 — 이미 미리 풀었으면 그 결과를 쓴다.
                    let last = match a.segmenter.pausing(EARLY_SECS) {
                        _ if !keep_last => None,
                        Some((span, pcm)) => Some((span, pcm.to_vec())),
                        None => a.segmenter.finish().map(|s| (s.span, s.pcm)),
                    };
                    if last.as_ref().map(|l| l.0) != a.early.as_ref().map(|e| e.0) {
                        a.drop_early();
                    }
                    if let Some((span, pcm)) = last {
                        let _ = asr.send(AsrIn::Segment { session, span, pcm });
                    }
                }
                let _ = asr.send(AsrIn::Ended { session });
            }
            #[cfg(test)]
            VadIn::Barrier(n) => {
                let _ = asr.send(AsrIn::Barrier(n));
            }
        }
    }
}

trait TakeIfSession {
    fn take_if_session(&mut self, session: u64) -> Option<Active>;
}

impl TakeIfSession for Option<Active> {
    fn take_if_session(&mut self, session: u64) -> Option<Active> {
        if self.as_ref().is_some_and(|a| a.session == session) {
            self.take()
        } else {
            None
        }
    }
}

/// 처리 시간 비율(처리 시간 ÷ 말 길이)의 어림 — 최근 세 구간의 가운데 값. 짧은 말이나 메모리가 모자라
/// 한 번 느렸던 구간 하나에 흔들리지 않는다.
#[derive(Default)]
struct Speed(Vec<f32>);

impl Speed {
    /// 아직 잰 적이 없을 때의 값. 처음부터 긴 말을 느린 PC 에서 미리 풀다 다음 말이 밀리지 않게 넉넉히 잡는다.
    const UNKNOWN: f32 = 0.5;

    /// 실제로 푼 구간만 기억한다(소리 게이트에서 버린 구간은 0 이다).
    fn remember(&mut self, r: &Result<Transcript, String>) {
        if let Ok(t) = r
            && t.rtf > 0.0 {
                if self.0.len() == 3 {
                    self.0.remove(0);
                }
                self.0.push(t.rtf);
            }
    }

    /// 두 개뿐이면 느린 쪽.
    fn rtf(&self) -> Option<f32> {
        let mut v = self.0.clone();
        v.sort_by(f32::total_cmp);
        v.get(v.len() / 2).copied()
    }

    /// `secs` 길이의 말을 미리 풀기에는 느린가. 속도를 모르면 쉼 안에 끝날 만한 것만 푼다.
    fn too_slow(&self, secs: f32, pause_secs: f32) -> bool {
        match self.rtf() {
            Some(rtf) => secs * rtf > pause_secs * EARLY_BUDGET_PAUSES,
            None => secs * Self::UNKNOWN > pause_secs,
        }
    }
}

/// 인식 단계. 모델은 이 스레드에서 올리고 이 스레드에서만 쓴다. [`AsrIn::Shutdown`] 이나 `rx` 가 닫히면 끝난다.
/// 엔진이 패닉하면 프로세스가 끝난다(작업 공간 프로필이 `panic = "abort"`) — 상주 서비스는 다음 켜기 때
/// D-Bus 활성화·허브가 다시 띄운다.
/// `cancel` 이 서 있으면 구간을 인식하지 않는다(시간 절약 — 상태 기계가 어차피 버린다).
pub fn asr_stage(
    rx: &Receiver<AsrIn>,
    out: &Sender<Msg>,
    host: &dyn Host,
    cancel: &AtomicBool,
) {
    let ev = |e: StageEvent| {
        let _ = out.send(Msg::Stage(e));
    };
    let gate = SpeechGate::default();
    let mut rec: Option<Box<dyn Recognizer>> = None;
    // 미리 푼 결과(켜기 번호, 위치, 결과)
    let mut early: Option<(u64, Span, Result<Transcript, String>)> = None;
    // 미리 풀 만한 길이인지 어림한다.
    let mut speed = Speed::default();
    for m in rx {
        match m {
            AsrIn::Load {
                path,
                backend,
                reply,
            } => {
                // 바꿔 올릴 때 옛 모델(수백 MB)을 먼저 놓는다 — 둘이 동시에 메모리에 있지 않게.
                rec = None;
                early = None;
                speed = Speed::default();
                let r = host.load_model(&path, backend).map(|r| {
                    let name = r.backend_name();
                    rec = Some(r);
                    name
                });
                let _ = reply.send(r);
            }
            AsrIn::Early { session, span, pcm, stale, pause_secs } => {
                early = None;
                let secs = unim_num::usize_to_f32(pcm.len()) / unim_num::u32_to_f32(crate::audio::SAMPLE_RATE);
                if stale.is_cancelled() || cancel.load(Ordering::SeqCst) || speed.too_slow(secs, pause_secs) {
                    continue;
                }
                let Some(r) = rec.as_mut() else { continue };
                let result = r.transcribe_early(gate, &pcm, &stale);
                // 버릴 결과라도 끝까지 푼 것이면 속도는 안다(도중에 멈추지 못하는 엔진).
                speed.remember(&result);
                if !stale.is_cancelled() {
                    early = Some((session, span, result));
                }
            }
            AsrIn::Segment { session, span, pcm } => {
                let ready = early.take().filter(|(s, p, _)| (*s, *p) == (session, span));
                if let (Some((_, _, result)), false) = (ready, cancel.load(Ordering::SeqCst)) {
                    ev(StageEvent::Heard { session, result: Some(result) });
                    continue;
                }
                ev(StageEvent::Recognizing { session });
                let result = if cancel.load(Ordering::SeqCst) {
                    eprintln!("unim-voice: 취소 요청 — 이 구간을 버림");
                    None
                } else {
                    rec.as_mut().map(|r| r.transcribe(gate, &pcm))
                };
                if let Some(r) = &result {
                    speed.remember(r);
                }
                ev(StageEvent::Heard { session, result });
            }
            AsrIn::Options(o, keywords) => {
                early = None;
                if let Some(r) = rec.as_mut() {
                    r.set_options(&o, &keywords);
                }
            }
            AsrIn::Ended { session } => ev(StageEvent::Ended { session }),
            #[cfg(test)]
            AsrIn::Barrier(n) => ev(StageEvent::Barrier(n)),
            AsrIn::Relay(e) => ev(e),
            AsrIn::Shutdown => break,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{mpsc, Arc, Mutex};

    /// 푼 구간의 길이를 적고, 길이를 글로 내는 인식기. `1` 은 낼 처리 시간 비율.
    struct Rec(Arc<Mutex<Vec<usize>>>, f32);
    impl Recognizer for Rec {
        fn transcribe(&mut self, _: SpeechGate, pcm: &[f32]) -> Result<Transcript, String> {
            self.0.lock().unwrap().push(pcm.len());
            Ok(Transcript { text: pcm.len().to_string(), rtf: self.1, dropped: None, unclear: false })
        }
        fn backend_name(&self) -> String {
            "rec".into()
        }
    }
    struct OneModel(Arc<Mutex<Vec<usize>>>, f32);
    impl Host for OneModel {
        fn open_mic(&self, _: &str, _: crate::serve::AudioSink) -> Result<Box<dyn crate::serve::Recording>, String> {
            Err("없음".into())
        }
        fn beep(&self, _: bool) {}
        fn voice_settings(&self) -> (String, bool) {
            (String::new(), false)
        }
        fn resolve_model(&self, _: &mut crate::serve::Reload) -> Result<PathBuf, ()> {
            Err(())
        }
        fn load_model(&self, _: &std::path::Path, _: BackendChoice) -> Result<Box<dyn Recognizer>, String> {
            Ok(Box::new(Rec(self.0.clone(), self.1)))
        }
    }

    fn tone(secs: f32, amp: f32) -> Vec<f32> {
        (0..unim_num::f32_to_usize(secs * 16000.0)).map(|i| amp * (unim_num::usize_to_f32(i) * 0.07).sin()).collect()
    }

    /// 소리를 두 단계에 차례로 흘린다. (알린 글들, 실제로 푼 구간 길이들, 인식 중 알림 수)
    fn run(sound: &[(f32, f32)], end: Option<bool>, rtf: f32, stop: bool) -> (Vec<String>, Vec<usize>, usize) {
        let (vad, vad_rx) = mpsc::channel();
        let (asr, asr_rx) = mpsc::channel();
        let (out, out_rx) = mpsc::channel();
        let (reply, _keep) = mpsc::channel();
        asr.send(AsrIn::Load { path: "/m".into(), backend: BackendChoice::Cpu, reply }).unwrap();
        vad.send(VadIn::Begin { session: 1, cfg: VadConfig { idle_secs: None, ..Default::default() } }).unwrap();
        for (secs, amp) in sound {
            for pcm in tone(*secs, *amp).chunks(1600) {
                vad.send(VadIn::Frame { session: 1, pcm: pcm.to_vec() }).unwrap();
            }
        }
        if let Some(keep_last) = end {
            vad.send(VadIn::End { session: 1, keep_last }).unwrap();
        }
        drop(vad);
        vad_stage(&vad_rx, &asr, &out);
        drop(asr);
        let done = Arc::default();
        asr_stage(&asr_rx, &out, &OneModel(Arc::clone(&done), rtf), &AtomicBool::new(stop));
        drop(out);
        let (mut texts, mut shown) = (Vec::new(), 0);
        for m in out_rx {
            match m {
                Msg::Stage(StageEvent::Heard { result: Some(Ok(t)), .. }) => texts.push(t.text),
                Msg::Stage(StageEvent::Recognizing { .. }) => shown += 1,
                _ => {}
            }
        }
        let done = done.lock().unwrap().clone();
        (texts, done, shown)
    }

    const QUIET: f32 = 0.0005;

    #[test]
    fn early_result_is_used_once_the_pause_completes() {
        let (texts, done, shown) = run(&[(0.3, QUIET), (1.0, 0.3), (2.5, QUIET)], None, 0.1, false);
        assert_eq!((texts.len(), done.len(), shown), (1, 1, 1), "한 번만 풀고 그 글을 낸다");
        assert_eq!(texts[0], done[0].to_string());
    }

    /// 말이 이어지면 앞에서 미리 푼 것은 버리고 전체를 낸다. 여기서는 말 구간 단계가 먼저 끝나 푸는 일조차 없다.
    #[test]
    fn resumed_speech_drops_the_early_work() {
        let (texts, done, _) = run(&[(0.3, QUIET), (1.0, 0.3), (0.8, QUIET), (1.0, 0.3), (2.5, QUIET)], None, 0.1, false);
        assert_eq!((texts.len(), done.len()), (1, 1));
        assert!(done[0] > 16_000 * 27 / 10, "쉼을 사이에 둔 두 말이 한 구간: {done:?}");
    }

    #[test]
    fn stopping_during_a_pause_uses_the_early_result() {
        let sound = [(0.3, QUIET), (1.0, 0.3), (1.0, QUIET)];
        let (texts, done, _) = run(&sound, Some(true), 0.1, false);
        assert_eq!((texts.len(), done.len()), (1, 1));
        let (texts, done, _) = run(&sound, Some(false), 0.1, false);
        assert_eq!((texts.len(), done.len()), (0, 0), "버리며 끄면 풀지 않는다");
        let (texts, done, _) = run(&sound, Some(true), 0.1, true);
        assert_eq!((texts.len(), done.len()), (0, 0), "취소 중에는 풀지 않는다");
    }

    #[test]
    fn speed_is_the_median_of_recent_segments() {
        let mut s = Speed::default();
        let got = [0.4, 14.0, 0.5, 0.6, 0.0].map(|rtf| {
            s.remember(&Ok(Transcript { text: String::new(), rtf, dropped: None, unclear: false }));
            s.rtf()
        });
        assert_eq!(got, [0.4, 14.0, 0.5, 0.6, 0.6].map(Some));
    }

    /// 느린 PC: 쉼보다 오래 걸릴 구간은 미리 풀지 않고 쉼이 다 찬 뒤에 푼다.
    #[test]
    fn slow_machine_waits_for_the_real_pause() {
        let one = [(0.3, QUIET), (1.0, 0.3), (2.5, QUIET)];
        let (texts, done, shown) = run(&[one, one].concat(), None, 9.0, false);
        assert_eq!((texts.len(), done.len(), shown), (2, 2, 3), "짧은 첫 구간은 미리 풀고, 다음은 기다린다");
        let long = [(0.3, QUIET), (5.0, 0.3), (1.0, QUIET)];
        assert!(run(&long, None, 0.1, false).1.is_empty(), "속도를 모르면 긴 말은 미리 풀지 않는다");
    }
}
