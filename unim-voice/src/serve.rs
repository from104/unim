//! 상주 모드 — D-Bus 서비스 `org.atit.unim.Voice` (3단계).
//!
//! 상태: `loading`(모델 올리는 중) → `idle` ⇄ `listening`(마이크 열림) → `processing`(마지막 구간 인식).
//! - `Toggle()`: 꺼져 있으면 켜고, 듣는 중이면 끈다(남은 말은 인식해 커밋).
//! - `Start()`·`Stop()`: 켜기·끄기(말한 글은 유지). `Cancel()`: 남은 말을 버리고 끈다 — 인식·처리 중인 구간도
//!   (처리 중에는 메시지 루프가 막혀 있어 D-Bus 핸들러가 공유 `cancel` 플래그를 즉시 세우고, 커밋 직전에 확인한다).
//!   이미 커밋된 글은 그대로다. 키 입력·포커스 이탈로 데몬이 이것을 부른다(`engine.voice.key_interrupt`).
//! - `Quit()`: 듣는 중이면 버리고(글 확정 안 함) 프로세스를 끝낸다 — 연산 장치 같은 설정이 바뀌면 데몬이 부르고,
//!   D-Bus 활성화라 다음 `Toggle` 때 새 설정으로 다시 뜬다.
//! - 듣는 중 짧게 쉬면 그 구간을 인식해 바로 커밋하고(`Result` 시그널; 못 알아들으면 `Unrecognized`), 오래 조용하면 저절로 끈다.
//! - 시그널 `StateChanged(state)` 로 상태를 알린다 — 마이크 막대·트레이가 구독한다.
//!
//! 이름은 먼저 잡고 모델은 그 뒤에 올린다. D-Bus 자동 기동은 이름이 잡힐 때까지 기다리는데
//! Vulkan 첫 로드(셰이더 컴파일)가 수 초 걸려서다. 올리는 동안 온 명령은 줄 서 있다가 처리된다.
//!
//! 로그에는 글 내용을 남기지 않는다(글자 수만).

use std::path::PathBuf;
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use zbus::{interface, SignalContext};

use crate::asr::{Asr, BackendChoice};
use crate::audio::SpeechGate;
use crate::capture::Capture;
use crate::pipeline;
use crate::vad::{Segmenter, VadConfig, VadEvent};

pub const BUS_NAME: &str = "org.atit.unim.Voice";
pub const OBJECT_PATH: &str = "/org/atit/unim/Voice";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VoiceState {
    Loading,
    Idle,
    Listening,
    Processing,
}

impl VoiceState {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Loading => "loading",
            Self::Idle => "idle",
            Self::Listening => "listening",
            Self::Processing => "processing",
        }
    }
}

#[derive(Debug)]
enum Cmd {
    Toggle,
    Start,
    Stop,
    Cancel,
    Quit,
}

enum Msg {
    Cmd(Cmd),
    Audio { session: u64, pcm: Vec<f32> },
    CaptureEnded { session: u64 },
}

struct VoiceIface {
    tx: Mutex<Sender<Msg>>,
    state: Arc<Mutex<VoiceState>>,
    /// `Cancel` 요청 — 서비스 루프가 `process()` 로 막혀 있어도 핸들러가 즉시 세운다.
    cancel: Arc<AtomicBool>,
}

impl VoiceIface {
    fn send(&self, cmd: Cmd) {
        if let Ok(tx) = self.tx.lock() {
            let _ = tx.send(Msg::Cmd(cmd));
        }
    }
}

#[interface(name = "org.atit.unim.Voice")]
impl VoiceIface {
    /// 꺼져 있으면 켜고, 듣는 중이면 끈다.
    fn toggle(&self) {
        self.send(Cmd::Toggle);
    }
    fn start(&self) {
        self.send(Cmd::Start);
    }
    /// 끈다. 말하던 중이면 그 구간은 인식해 커밋한다.
    fn stop(&self) {
        self.send(Cmd::Stop);
    }
    /// 끈다. 말하던 구간은 버린다.
    fn cancel(&self) {
        // 메시지보다 먼저 세운다 — 지금 인식·처리 중인 구간이 커밋 직전에 이것을 보고 버린다.
        self.cancel.store(true, Ordering::SeqCst);
        self.send(Cmd::Cancel);
    }
    /// 듣는 중이면 버리고 서비스를 끝낸다. 다음 `Toggle` 때 D-Bus 활성화로 다시 뜬다.
    fn quit(&self) {
        self.send(Cmd::Quit);
    }

    /// `loading` · `idle` · `listening` · `processing`
    #[zbus(property)]
    fn state(&self) -> String {
        self.state.lock().map(|s| s.as_str()).unwrap_or("idle").to_string()
    }

    #[zbus(signal, name = "StateChanged")]
    async fn notify_state(ctxt: &SignalContext<'_>, state: &str) -> zbus::Result<()>;

    /// 인식한 글과 실제로 입력됐는지(`false`: 데몬 거부 — 포커스된 입력칸 없음·비밀번호 칸 등).
    #[zbus(signal, name = "Result")]
    async fn notify_result(ctxt: &SignalContext<'_>, text: &str, committed: bool) -> zbus::Result<()>;

    /// 말은 들었는데 알아듣지 못해 입력하지 않음 — 막대가 "다시 말해 주세요"를 보인다.
    /// 소리 게이트·알려진 무음 환각으로 버린 구간에는 보내지 않는다(조용히 버린다).
    #[zbus(signal, name = "Unrecognized")]
    async fn notify_unrecognized(ctxt: &SignalContext<'_>) -> zbus::Result<()>;

    /// 듣는 중 마이크 소리 크기(0~1, 약 0.1초마다)와 말로 보고 있는지 — 막대의 소리 막대용.
    #[zbus(signal, name = "Level")]
    async fn notify_level(ctxt: &SignalContext<'_>, level: f64, speaking: bool) -> zbus::Result<()>;
}

pub struct ServeOptions {
    pub model: PathBuf,
    pub backend: BackendChoice,
    pub prompt: Option<crate::vocab::Prompt>,
    pub vad: VadConfig,
    pub verbose: bool,
}

struct Listening {
    capture: Capture,
    segmenter: Segmenter,
    /// 이번 켜기에서 커밋한 글 — 비어 있지 않으면 다음 구간 앞에 띄어쓰기를 붙인다.
    /// (앞 글을 whisper 프롬프트 문맥으로 넘기는 건 실측에서 되읊음이 늘어 쓰지 않는다.)
    said: String,
    /// 이 켜기를 시작할 때의 신호음 설정 — 끌 때도 같은 값을 쓴다(중간에 바뀌어도 한 쌍으로).
    beep: bool,
}

/// 설정 파일의 `engine.voice` 에서 (마이크 이름, 신호음 여부)를 읽는다. 읽기 전용(손상 복구를
/// 일으키지 않음) — 파일이 없거나 읽지 못하면 (기본 마이크, 신호음 켬).
fn read_voice_settings() -> (String, bool) {
    use unim::config::Config;
    Config::default_config_path()
        .and_then(|p| Config::load_from_path(&p).ok())
        .map(|c| (c.engine.voice.microphone, c.engine.voice.beep))
        .unwrap_or_else(|| (String::new(), true))
}

struct Worker {
    rt: tokio::runtime::Runtime,
    ctxt: SignalContext<'static>,
    state: Arc<Mutex<VoiceState>>,
    /// `Cancel` 이 세운 "버려라" 플래그 — 새 켜기(`start`)에서 내린다.
    cancel: Arc<AtomicBool>,
    tx: Sender<Msg>,
    asr: Option<Asr>,
    gate: SpeechGate,
    vad: VadConfig,
    session: u64,
    listening: Option<Listening>,
    /// `Quit` 을 받았다 — 서비스 루프를 끝낸다.
    quit: bool,
    client: Option<unim_dbus::client::UnimClient>,
}

pub fn run(opts: ServeOptions) -> Result<(), String> {
    let rt = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(1)
        .enable_all()
        .build()
        .map_err(|e| format!("tokio 런타임 생성 실패: {e}"))?;
    let (tx, rx) = mpsc::channel::<Msg>();
    let state = Arc::new(Mutex::new(VoiceState::Loading));
    let cancel = Arc::new(AtomicBool::new(false));
    let iface = VoiceIface { tx: Mutex::new(tx.clone()), state: state.clone(), cancel: cancel.clone() };
    let conn = rt
        .block_on(async {
            zbus::connection::Builder::session()?
                .name(BUS_NAME)?
                .serve_at(OBJECT_PATH, iface)?
                .build()
                .await
        })
        .map_err(|e| format!("D-Bus 이름 {BUS_NAME} 을 잡지 못함(이미 실행 중?): {e}"))?;
    let ctxt = SignalContext::new(&conn, OBJECT_PATH)
        .map_err(|e| format!("시그널 컨텍스트 실패: {e}"))?
        .into_owned();
    eprintln!("unim-voice: {BUS_NAME} 등록, 모델 {} 로드 중…", opts.model.display());

    let mut w = Worker {
        rt,
        ctxt,
        state,
        cancel,
        tx,
        asr: None,
        gate: SpeechGate::default(),
        vad: opts.vad,
        session: 0,
        listening: None,
        quit: false,
        client: None,
    };
    w.set_state(VoiceState::Loading);
    if !opts.verbose {
        transcribe_cpp::disable_logging();
    }
    let asr = Asr::load(&opts.model, opts.backend, opts.prompt)?;
    eprintln!("unim-voice: 준비됨 (backend={})", asr.backend_name);
    w.asr = Some(asr);
    // 켜 달라는 요청(자동 기동을 부른 Toggle 등)이 이미 와 있으면 idle 을 거치지 않고 바로 듣는다 —
    // loading→idle→listening 이면 막대가 아주 잠깐 꺼졌다 켜진다.
    match rx.try_recv() {
        Ok(Msg::Cmd(cmd @ (Cmd::Toggle | Cmd::Start))) => w.on_cmd(cmd),
        Ok(other) => {
            w.set_state(VoiceState::Idle);
            w.handle(other);
        }
        Err(_) => w.set_state(VoiceState::Idle),
    }
    w.serve(rx);
    drop(conn);
    Ok(())
}

impl Worker {
    fn set_state(&mut self, s: VoiceState) {
        if let Ok(mut cur) = self.state.lock() {
            *cur = s;
        }
        let ctxt = &self.ctxt;
        if let Err(e) = self.rt.block_on(VoiceIface::notify_state(ctxt, s.as_str())) {
            eprintln!("unim-voice: StateChanged 발신 실패: {e}");
        }
    }

    fn serve(&mut self, rx: Receiver<Msg>) {
        while !self.quit {
            let Ok(msg) = rx.recv() else { break };
            self.handle(msg);
        }
    }

    fn handle(&mut self, msg: Msg) {
        match msg {
            Msg::Cmd(cmd) => self.on_cmd(cmd),
            Msg::Audio { session, pcm } if session == self.session => self.on_audio(&pcm),
            Msg::CaptureEnded { session } if session == self.session && self.listening.is_some() => {
                eprintln!("unim-voice: 녹음이 끊김 — 끕니다");
                self.stop(true);
            }
            _ => {} // 이미 끈 녹음의 늦은 조각
        }
    }

    fn on_cmd(&mut self, cmd: Cmd) {
        let on = self.listening.is_some();
        match (cmd, on) {
            (Cmd::Toggle, false) | (Cmd::Start, false) => self.start(),
            (Cmd::Toggle, true) | (Cmd::Stop, true) => self.stop(true),
            (Cmd::Cancel, true) => self.stop(false),
            (Cmd::Quit, _) => {
                self.quit = true; // 먼저 세운다 — stop 이 끝 신호음을 내지 않게(설정 변경 재시작은 조용히)
                if on {
                    self.stop(false);
                }
                eprintln!("unim-voice: 종료 요청 — 끝냅니다");
            }
            _ => {}
        }
    }

    fn start(&mut self) {
        // 시작 신호음(Windows Win+H 처럼) — 마이크를 열기 전에 다 울려야 녹음에 안 섞인다.
        // 설정(마이크·신호음)은 듣기 시작할 때마다 다시 읽는다 — 재시작 없이 바뀐다.
        let (mic, beep) = read_voice_settings();
        if beep {
            unim_dbus::beep::announce_voice(true, true);
        }
        self.cancel.store(false, Ordering::SeqCst); // 지난 켜기의 버림 요청이 새 켜기에 남지 않게
        self.session += 1;
        let session = self.session;
        let tx = self.tx.clone();
        let capture = Capture::start(&mic, move |chunk| {
            let _ = tx.send(match chunk {
                Some(pcm) => Msg::Audio { session, pcm },
                None => Msg::CaptureEnded { session },
            });
        });
        match capture {
            Ok(capture) => {
                eprintln!("unim-voice: 듣는 중 ({})", capture.program);
                self.listening = Some(Listening {
                    capture,
                    segmenter: Segmenter::new(self.vad),
                    said: String::new(),
                    beep,
                });
                self.set_state(VoiceState::Listening);
            }
            Err(e) => {
                eprintln!("unim-voice: 마이크를 열지 못함: {e}");
                // 준비 직후 바로 켜다 실패하면 아직 loading 이라 막대가 남는다 — idle 로 내린다.
                self.set_state(VoiceState::Idle);
            }
        }
    }

    fn stop(&mut self, keep_last: bool) {
        let Some(mut l) = self.listening.take() else { return };
        l.capture.stop();
        if !self.quit && l.beep {
            unim_dbus::beep::announce_voice(false, false); // 끝 신호음 — 마이크를 닫은 뒤
        }
        self.session += 1; // 남은 조각 무시
        if let (true, Some(last)) = (keep_last, l.segmenter.finish()) {
            self.set_state(VoiceState::Processing);
            self.process(&last, &mut l.said);
        }
        eprintln!("unim-voice: 끔");
        self.set_state(VoiceState::Idle);
    }

    fn on_audio(&mut self, pcm: &[f32]) {
        let Some(l) = self.listening.as_mut() else { return };
        let events = l.segmenter.push(pcm);
        let speaking = l.segmenter.in_speech();
        let ctxt = &self.ctxt;
        let _ = self.rt.block_on(VoiceIface::notify_level(ctxt, level_of(pcm), speaking));
        for ev in events {
            match ev {
                VadEvent::Segment(seg) => {
                    let mut said = self.listening.as_mut().map(|l| std::mem::take(&mut l.said)).unwrap_or_default();
                    // 듣기는 계속하되 막대에는 인식 중을 보인다.
                    self.set_state(VoiceState::Processing);
                    self.process(&seg, &mut said);
                    if let Some(l) = self.listening.as_mut() {
                        l.said = said;
                        self.set_state(VoiceState::Listening);
                    }
                }
                VadEvent::IdleTimeout => {
                    eprintln!("unim-voice: 오래 조용해서 저절로 끔");
                    self.stop(true);
                    return;
                }
            }
        }
    }

    /// 한 구간을 인식해 커밋한다.
    fn process(&mut self, seg: &[f32], said: &mut String) {
        // 취소가 이미 와 있으면 인식도 하지 않는다(시간 절약).
        if self.cancel.load(Ordering::SeqCst) {
            eprintln!("unim-voice: 취소 요청 — 이 구간을 버림");
            return;
        }
        let Some(asr) = self.asr.as_mut() else { return };
        let t = match pipeline::transcribe(asr, &self.gate, seg) {
            Ok(t) => t,
            Err(e) => {
                eprintln!("unim-voice: 인식 실패: {e}");
                return;
            }
        };
        if let Some(why) = &t.retried {
            eprintln!("unim-voice: {why}");
        }
        if let Some(why) = t.dropped {
            eprintln!("unim-voice: {why}");
            if t.unclear {
                let _ = self.rt.block_on(VoiceIface::notify_unrecognized(&self.ctxt));
            }
            return;
        }
        if t.text.is_empty() {
            return;
        }
        // 인식하는 동안 `Cancel` 이 왔으면(키 입력·포커스 이탈) 커서가 이미 옮겨졌을 수 있다 — 커밋하지 않고 버린다.
        if self.cancel.load(Ordering::SeqCst) {
            eprintln!("unim-voice: 인식 중 취소 요청 — 이 구간을 버림 ({}자)", t.text.chars().count());
            return;
        }
        let text = if said.is_empty() { t.text } else { format!(" {}", t.text) };
        let n = text.chars().count();
        let committed = match self.commit(&text) {
            Ok(true) => {
                said.push_str(&text);
                eprintln!("unim-voice: 커밋함 ({n}자, RTF {:.3})", t.rtf);
                true
            }
            Ok(false) => {
                eprintln!("unim-voice: 데몬이 커밋을 거부함 ({n}자) — 포커스된 입력칸 없음·비밀번호 칸 등");
                false
            }
            Err(e) => {
                eprintln!("unim-voice: 커밋 실패: {e}");
                false
            }
        };
        let ctxt = &self.ctxt;
        let _ = self.rt.block_on(VoiceIface::notify_result(ctxt, text.trim_start(), committed));
    }

    fn commit(&mut self, text: &str) -> Result<bool, String> {
        if self.client.is_none() {
            let c = self
                .rt
                .block_on(unim_dbus::client::UnimClient::connect())
                .map_err(|e| format!("데몬에 연결하지 못함: {e}"))?;
            self.client = Some(c);
        }
        let client = self.client.as_ref().expect("방금 채움");
        let r = self.rt.block_on(async {
            let im = client.input_method().await?;
            im.commit_external_text(text, "voice").await
        });
        r.map_err(|e| {
            // 연결이 끊겼을 수 있으니 다음엔 다시 붙는다.
            self.client = None;
            format!("CommitExternalText 실패: {e}")
        })
    }
}

/// 소리 크기(RMS)를 막대 높이(0~1)로: -60 dBFS → 0, -10 dBFS → 1.
fn level_of(pcm: &[f32]) -> f64 {
    if pcm.is_empty() {
        return 0.0;
    }
    let rms = (pcm.iter().map(|s| s * s).sum::<f32>() / pcm.len() as f32).sqrt().max(1e-6);
    ((20.0 * rms.log10() as f64 + 60.0) / 50.0).clamp(0.0, 1.0)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn iface() -> (VoiceIface, Receiver<Msg>, Arc<AtomicBool>) {
        let (tx, rx) = mpsc::channel::<Msg>();
        let cancel = Arc::new(AtomicBool::new(false));
        let iface = VoiceIface {
            tx: Mutex::new(tx),
            state: Arc::new(Mutex::new(VoiceState::Listening)),
            cancel: cancel.clone(),
        };
        (iface, rx, cancel)
    }

    /// `Cancel` 만 버림 플래그를 세운다 — Toggle/Stop(말한 글 유지)과 의미가 섞이지 않는다.
    #[test]
    fn only_cancel_raises_the_discard_flag() {
        let (iface, rx, cancel) = iface();
        iface.toggle();
        iface.start();
        iface.stop();
        assert!(!cancel.load(Ordering::SeqCst), "Toggle/Start/Stop 은 버림 요청이 아니다");
        iface.cancel();
        assert!(cancel.load(Ordering::SeqCst), "Cancel 은 메시지 루프를 기다리지 않고 즉시 세운다");
        let cmds: Vec<String> = rx.try_iter().map(|m| match m {
            Msg::Cmd(c) => format!("{c:?}"),
            _ => "other".into(),
        }).collect();
        assert_eq!(cmds, ["Toggle", "Start", "Stop", "Cancel"], "차례 보존");
    }
}
