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
//! 실시간(스트리밍) 엔진이 들어오면 [`AsrIn`] 에 프레임 메시지를 더한다. 다른 단계는 고치지 않는다.

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, Sender};

use crate::audio::SpeechGate;
use crate::engine::BackendChoice;
use crate::pipeline::Transcript;
use crate::serve::{level_of, Host, Msg, Recognizer};
use crate::vad::{Segmenter, VadConfig, VadEvent};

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
    Segment { session: u64, pcm: Vec<f32> },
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
                cur = Some(Active {
                    session,
                    segmenter: Segmenter::new(cfg, 0),
                    frozen: false,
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
                            let _ = asr.send(AsrIn::Segment { session, pcm: seg.pcm });
                        }
                        VadEvent::IdleTimeout => {
                            a.frozen = true;
                            let _ = asr.send(AsrIn::Relay(StageEvent::IdleTimeout { session }));
                            break;
                        }
                    }
                }
            }
            VadIn::CaptureEnded { session } => {
                if let Some(a) = cur.as_mut().filter(|a| a.session == session && !a.frozen) {
                    a.frozen = true;
                    let _ = asr.send(AsrIn::Relay(StageEvent::CaptureEnded { session }));
                }
            }
            VadIn::End { session, keep_last } => {
                if let Some(mut a) = cur.take_if_session(session)
                    && let (true, Some(last)) = (keep_last, a.segmenter.finish()) {
                        let _ = asr.send(AsrIn::Segment { session, pcm: last.pcm });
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
    for m in rx {
        match m {
            AsrIn::Load {
                path,
                backend,
                reply,
            } => {
                // 바꿔 올릴 때 옛 모델(수백 MB)을 먼저 놓는다 — 둘이 동시에 메모리에 있지 않게.
                rec = None;
                let r = host.load_model(&path, backend).map(|r| {
                    let name = r.backend_name();
                    rec = Some(r);
                    name
                });
                let _ = reply.send(r);
            }
            AsrIn::Segment { session, pcm } => {
                ev(StageEvent::Recognizing { session });
                let result = if cancel.load(Ordering::SeqCst) {
                    eprintln!("unim-voice: 취소 요청 — 이 구간을 버림");
                    None
                } else {
                    rec.as_mut().map(|r| r.transcribe(gate, &pcm))
                };
                ev(StageEvent::Heard { session, result });
            }
            AsrIn::Options(o, keywords) => {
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
