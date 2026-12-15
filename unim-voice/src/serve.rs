//! 상주 모드의 상태 기계 — 전송 방식(D-Bus·Windows 파이프)을 모른다.
//!
//! 바깥으로 알리는 일은 [`VoiceLink`], 마이크·신호음·모델 찾기 같은 플랫폼 일은 [`Host`] 로 뺐다.
//! Linux 의 D-Bus 서비스 `org.atit.unim.Voice` 는 `serve_dbus.rs` 가 이 루프에 붙인다. 아래 설명은 그 D-Bus 이름 기준이다.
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
//! - 시그널 `ModelMissing()`: 켜 달라는 요청이 왔는데 모델 파일이 없다 — 막대가 "모델 없음"을 보이고 설정을 안내한다.
//!   모델이 없어도 이름은 잡고 뜨며(`idle`), 켜기(`Toggle`·`Start`)마다 모델을 다시 찾는다 — 나중에 받은 모델은
//!   재시작 없이 쓴다. 소리(신호음)는 내지 않는다.
//!
//! 이름은 먼저 잡고 모델은 그 뒤에 올린다. D-Bus 자동 기동은 이름이 잡힐 때까지 기다리는데
//! Vulkan 첫 로드(셰이더 컴파일)가 수 초 걸려서다. 올리는 동안 온 명령은 줄 서 있다가 처리된다.
//!
//! 로그에는 글 내용을 남기지 않는다(글자 수만).

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, Sender};
use std::sync::Arc;

use crate::engine::{BackendChoice, SpeechEngine};
use crate::audio::SpeechGate;
use crate::pipeline::{self, Transcript};
use crate::vad::{Segmenter, VadConfig, VadEvent};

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
pub enum Cmd {
    Toggle,
    Start,
    Stop,
    Cancel,
    /// Linux 데몬이 설정 변경 때 보낸다. Windows 는 보낼 주체가 없다(설정은 켤 때마다 다시 읽음).
    #[cfg_attr(windows, allow(dead_code))]
    Quit,
}

pub enum Msg {
    Cmd(Cmd),
    Audio { session: u64, pcm: Vec<f32> },
    CaptureEnded { session: u64 },
}

/// 상태 기계가 바깥(막대·트레이·데몬)에 알리는 통로. 구현은 전송 방식마다 하나다
/// (Linux: D-Bus 시그널 + `CommitExternalText`, Windows: 허브 파이프).
/// 알림은 실패해도 상태 기계를 멈추지 않는다 — 구현이 로그만 남기고 삼킨다.
pub trait VoiceLink: Send {
    /// 상태가 바뀌었다(`loading`·`idle`·`listening`·`processing`).
    fn state(&self, s: VoiceState);
    /// 듣는 중 마이크 소리 크기(0~1)와 말로 보고 있는지.
    fn level(&self, level: f64, speaking: bool);
    /// 인식한 글과 실제로 입력됐는지.
    fn result(&self, text: &str, committed: bool);
    /// 말은 들었는데 알아듣지 못해 입력하지 않음.
    fn unrecognized(&self);
    /// 켜 달라고 했는데 인식 모델 파일이 없다.
    fn model_missing(&self);
    /// 마이크를 열지 못했다. `kind` 는 `voice_wire::error_kind::*` 문자열. 기본은 아무것도 안 한다
    /// (Linux D-Bus 에는 이 신호가 없다 — Windows 파이프 링크만 허브에 알린다).
    fn error(&self, _kind: &str, _message: &str) {}
    /// 글을 입력칸에 넣어 달라고 한다. `Ok(true)` 입력됨, `Ok(false)` 거부(입력칸 없음·비밀번호 칸 등).
    /// 응답(Windows 는 `commit_ack`)을 기다려 돌려준다.
    fn commit(&self, text: &str) -> Result<bool, String>;
}

/// 마이크 열기 실패 글에 붙이는 분류 꼬리표 `[mic_permission] 글` — 문자열 경로(`Host::open_mic` 의
/// `Err(String)`)를 바꾸지 않고 종류를 실어 나른다. 꼬리표가 없으면(Linux 등) `mic_other`.
#[cfg(any(windows, test))]
pub fn tag_mic_error(kind: &str, message: &str) -> String {
    format!("[{kind}] {message}")
}

/// [`tag_mic_error`] 의 역. 모르는 꼬리표·꼬리표 없음은 `(MIC_OTHER, 원문)` — 원문은 그대로 돌려준다.
pub fn split_mic_error(e: &str) -> (&'static str, &str) {
    // 와이어 모듈은 Linux 비시험 빌드에 없어 문자열을 여기에 둔다 — 시험이 `voice_wire::error_kind` 와 같은지 본다.
    const MIC_OTHER: &str = "mic_other";
    for kind in ["mic_permission", "mic_busy", "mic_missing", MIC_OTHER] {
        if let Some(rest) = e.strip_prefix('[').and_then(|r| r.strip_prefix(kind)) {
            if let Some(msg) = rest.strip_prefix("] ") {
                return (kind, msg);
            }
        }
    }
    (MIC_OTHER, e)
}

/// 한 번 열린 녹음. `stop` 으로 닫는다.
pub trait Recording {
    /// 로그용 이름(녹음 프로그램 등)
    fn label(&self) -> String;
    fn stop(self: Box<Self>);
}

/// 인식기(모델이 올라 있는 상태). 시험에서 가짜로 바꿔 끼운다.
pub trait Recognizer {
    fn transcribe(&mut self, gate: &SpeechGate, seg: &[f32]) -> Result<Transcript, String>;
    fn backend_name(&self) -> String;
}

impl Recognizer for Box<dyn SpeechEngine> {
    fn transcribe(&mut self, gate: &SpeechGate, seg: &[f32]) -> Result<Transcript, String> {
        pipeline::transcribe(self.as_mut(), gate, seg)
    }
    fn backend_name(&self) -> String {
        self.as_ref().backend_name()
    }
}

/// 마이크 조각 수신 콜백: `Some(표본)` 은 약 0.1초마다, 끝나면 `None` 한 번.
pub type AudioSink = Box<dyn Fn(Option<Vec<f32>>) + Send + 'static>;

/// 플랫폼이 다른 부분 — 마이크·신호음·설정·모델 찾기/올리기.
pub trait Host {
    fn open_mic(&self, mic: &str, sink: AudioSink) -> Result<Box<dyn Recording>, String>;
    /// 신호음. `true` 는 시작음(끝까지 울린 뒤 돌아온다), `false` 는 끝음.
    fn beep(&self, start: bool);
    /// (마이크 이름, 신호음 여부) — 듣기 시작할 때마다 읽는다.
    fn voice_settings(&self) -> (String, bool);
    /// 켤 때마다 모델을 다시 찾는다.
    fn resolve_model(&self, reload: &mut Reload) -> Result<PathBuf, ()>;
    fn load_model(
        &self,
        path: &std::path::Path,
        backend: BackendChoice,
    ) -> Result<Box<dyn Recognizer>, String>;
}

/// 실제 플랫폼(마이크: Linux 는 `capture.rs`, Windows 는 `capture_win.rs`).
pub struct SystemHost;

impl Host for SystemHost {
    #[cfg(unix)]
    fn open_mic(&self, mic: &str, sink: AudioSink) -> Result<Box<dyn Recording>, String> {
        let c = crate::capture::Capture::start(mic, sink)?;
        Ok(Box::new(c))
    }
    #[cfg(windows)]
    fn open_mic(&self, mic: &str, sink: AudioSink) -> Result<Box<dyn Recording>, String> {
        crate::capture_win::open(mic, sink)
    }
    #[cfg(not(any(unix, windows)))]
    fn open_mic(&self, _mic: &str, _sink: AudioSink) -> Result<Box<dyn Recording>, String> {
        Err("이 플랫폼의 마이크 캡처는 아직 없다".to_string())
    }
    fn beep(&self, start: bool) {
        crate::beep::announce_voice(start, start);
    }
    fn voice_settings(&self) -> (String, bool) {
        read_voice_settings()
    }
    fn resolve_model(&self, reload: &mut Reload) -> Result<PathBuf, ()> {
        if !reload.choice_pinned {
            let (engine, choice) = crate::configured_model();
            reload.engine = engine;
            reload.choice = choice;
        }
        // Windows 는 데몬이 `Quit` 으로 재시작시켜 주지 않으므로 연산 장치 설정도 켤 때마다 다시 읽는다
        // (Linux 는 지금까지처럼 재시작으로 바뀐다 — 동작 불변).
        #[cfg(windows)]
        if !reload.backend_pinned {
            let configured = crate::configured_backend();
            if configured != reload.configured {
                let (backend, gpu) = crate::decide_backend(configured);
                eprintln!("unim-voice: 연산 장치 설정이 바뀜 → 모델을 다시 올린다");
                reload.configured = configured;
                reload.backend = backend;
                reload.gpu = gpu;
            }
        }
        crate::model_path::resolve_for(reload.explicit.as_deref(), &reload.choice, reload.engine, reload.gpu)
            .map(|(p, _)| p)
            .map_err(|_| ())
    }
    fn load_model(
        &self,
        path: &std::path::Path,
        backend: BackendChoice,
    ) -> Result<Box<dyn Recognizer>, String> {
        Ok(Box::new(crate::engine::load(path, backend)?))
    }
}

#[cfg(unix)]
impl Recording for crate::capture::Capture {
    fn label(&self) -> String {
        self.program.clone()
    }
    fn stop(self: Box<Self>) {
        (*self).stop()
    }
}

pub struct ServeOptions {
    /// 시작할 때 찾은 모델. 없으면 `None` — 켤 때마다 다시 찾는다.
    pub model: Option<PathBuf>,
    /// 설정의 모델 선택·실제 연산 장치·`--model` — 다시 찾을 때 쓴다.
    pub choice: unim::config::VoiceModel,
    /// 자동 선택을 좁힐 엔진(`engine.voice.engine`)
    pub engine: unim::config::VoiceEngine,
    /// 명령행으로 모델을 못 박았는가(참이면 켤 때 설정의 모델 선택을 다시 읽지 않는다)
    pub choice_pinned: bool,
    pub gpu: bool,
    pub explicit: Option<PathBuf>,
    pub backend: BackendChoice,
    /// 설정·명령행이 고른 연산 장치(자동 → CPU 같은 판정 전의 값) — 바뀌었는지 견주는 기준.
    pub configured_backend: BackendChoice,
    /// 명령행(`--backend`)으로 못 박았다 — 켤 때 설정을 다시 읽지 않는다
    pub backend_pinned: bool,
    pub vad: VadConfig,
    pub verbose: bool,
}

struct Listening {
    capture: Box<dyn Recording>,
    segmenter: Segmenter,
    /// 이번 켜기에서 커밋한 글 — 비어 있지 않으면 다음 구간 앞에 띄어쓰기를 붙인다.
    /// (앞 글을 프롬프트 문맥으로 넘기는 건 실측에서 되읊음이 늘어 쓰지 않는다.)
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

/// 모델을 뒤늦게 올리는 데 필요한 값.
pub struct Reload {
    pub choice: unim::config::VoiceModel,
    pub engine: unim::config::VoiceEngine,
    /// 명령행(`--voice-model`)으로 못 박았다 — 설정을 다시 읽지 않는다
    pub choice_pinned: bool,
    pub gpu: bool,
    pub explicit: Option<PathBuf>,
    pub backend: BackendChoice,
    /// Windows 만 켤 때마다 설정을 다시 읽어 견준다.
    #[cfg_attr(not(windows), allow(dead_code))]
    pub configured: BackendChoice,
    #[cfg_attr(not(windows), allow(dead_code))]
    pub backend_pinned: bool,
}

/// 켜기 요청 때 모델 상태에 따라 할 일.
#[derive(Debug, PartialEq, Eq)]
enum ModelAction {
    /// 올라 있는 모델 그대로 켠다
    Ready,
    /// 새로 찾았다(처음이거나 다른 파일로 바뀜) — 올린 뒤 켠다
    Load(PathBuf),
    /// 아직 없다 — `ModelMissing` 을 알리고 꺼 둔 채로 둔다
    Missing,
}

/// 올라 있는 모델 경로와 다시 찾은 결과로 할 일을 정한다(순수 함수 — 시험용).
/// 쉬는 중에만 부른다 — 듣는 중에는 모델을 바꾸지 않는다. 올린 파일이 지워져 못 찾으면 메모리의 모델을 계속 쓴다.
fn need_model<E>(loaded: Option<&std::path::Path>, resolved: Result<PathBuf, E>) -> ModelAction {
    match (loaded, resolved) {
        (Some(l), Ok(p)) if l == p => ModelAction::Ready,
        (_, Ok(p)) => ModelAction::Load(p),
        (Some(_), Err(_)) => ModelAction::Ready,
        (None, Err(_)) => ModelAction::Missing,
    }
}

struct Worker {
    link: Box<dyn VoiceLink>,
    host: Box<dyn Host>,
    /// `Cancel` 이 세운 "버려라" 플래그 — 새 켜기(`start`)에서 내린다.
    /// 전송 쪽이 `Cmd::Cancel` 을 보내기 전에 먼저 세운다(처리 중에는 루프가 막혀 있어서).
    cancel: Arc<AtomicBool>,
    tx: Sender<Msg>,
    asr: Option<Box<dyn Recognizer>>,
    /// `asr` 가 읽어 온 파일 경로 — 켤 때마다 다시 찾은 경로와 견줘 바뀌었으면 다시 올린다.
    loaded: Option<PathBuf>,
    /// `asr` 를 올릴 때의 연산 장치 — 다시 찾은 `reload.backend` 와 다르면 같은 파일이라도 다시 올린다.
    loaded_backend: Option<BackendChoice>,
    /// 모델을 나중에 올릴 때 쓰는 값들(시작할 때 모델이 없었던 경우)
    reload: Reload,
    gate: SpeechGate,
    vad: VadConfig,
    session: u64,
    listening: Option<Listening>,
    /// `Quit` 을 받았다 — 서비스 루프를 끝낸다.
    quit: bool,
}

/// 상태 기계를 돌린다. `cmds` 는 명령·마이크 조각이 모이는 채널의 수신단, `tx` 는 그 송신단(마이크 콜백용).
pub fn run(
    link: Box<dyn VoiceLink>,
    host: Box<dyn Host>,
    cmds: Receiver<Msg>,
    tx: Sender<Msg>,
    cancel: Arc<AtomicBool>,
    opts: ServeOptions,
) -> Result<(), String> {
    let mut w = Worker {
        link,
        host,
        cancel,
        tx,
        asr: None,
        loaded: None,
        loaded_backend: None,
        reload: Reload {
            choice: opts.choice,
            engine: opts.engine,
            choice_pinned: opts.choice_pinned,
            gpu: opts.gpu,
            explicit: opts.explicit,
            backend: opts.backend,
            configured: opts.configured_backend,
            backend_pinned: opts.backend_pinned,
        },
        gate: SpeechGate::default(),
        vad: opts.vad,
        session: 0,
        listening: None,
        quit: false,
    };
    if !opts.verbose {
        crate::engine::quiet_logs();
    }
    if let Some(model) = &opts.model {
        w.set_state(VoiceState::Loading);
        // 올리지 못해도 상주한다 — 켤 때 다시 찾고, 또 실패하면 그때 오류를 알린다.
        if let Err(e) = w.load_model(model) {
            eprintln!("unim-voice: 모델을 올리지 못함(켤 때 다시 시도): {e}");
        }
    }
    // 켜 달라는 요청(자동 기동을 부른 Toggle 등)이 이미 와 있으면 idle 을 거치지 않고 바로 듣는다 —
    // loading→idle→listening 이면 막대가 아주 잠깐 꺼졌다 켜진다.
    match cmds.try_recv() {
        Ok(Msg::Cmd(cmd @ (Cmd::Toggle | Cmd::Start))) => w.on_cmd(cmd),
        Ok(other) => {
            w.set_state(VoiceState::Idle);
            w.handle(other);
        }
        Err(_) => w.set_state(VoiceState::Idle),
    }
    w.serve(cmds);
    Ok(())
}

impl Worker {
    fn set_state(&mut self, s: VoiceState) {
        self.link.state(s);
    }

    /// 모델을 올린다(실패하면 오류).
    fn load_model(&mut self, model: &std::path::Path) -> Result<(), String> {
        // 바꿔 올릴 때 옛 모델(수백 MB)을 먼저 놓는다 — 둘이 동시에 메모리에 있지 않게.
        self.asr = None;
        self.loaded = None;
        self.loaded_backend = None;
        let asr = self.host.load_model(model, self.reload.backend)?;
        eprintln!("unim-voice: 준비됨 (backend={})", asr.backend_name());
        self.asr = Some(asr);
        self.loaded = Some(model.to_path_buf());
        self.loaded_backend = Some(self.reload.backend);
        Ok(())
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
            Msg::CaptureEnded { session }
                if session == self.session && self.listening.is_some() =>
            {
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
        // 켤 때마다 모델을 다시 찾는다 — 그 사이 설정 앱이 받거나 지웠거나 다른 모델로 골랐을 수 있다.
        // (듣는 중에는 여기 오지 않는다. 그래서 설정을 바꿔도 서비스를 끌 필요가 없다.)
        let resolved = self.host.resolve_model(&mut self.reload);
        let mut action = need_model(self.loaded.as_deref(), resolved);
        // 같은 파일이어도 연산 장치가 바뀌었으면(Windows 설정 반영) 새 장치로 다시 올린다.
        if let (ModelAction::Ready, Some(l), Some(b)) = (&action, &self.loaded, self.loaded_backend)
        {
            if b != self.reload.backend {
                action = ModelAction::Load(l.clone());
            }
        }
        match action {
            ModelAction::Ready => {}
            ModelAction::Missing => {
                eprintln!("unim-voice: 모델 파일이 없어 켜지 않는다 (ModelMissing 알림)");
                self.link.model_missing();
                self.set_state(VoiceState::Idle);
                return;
            }
            ModelAction::Load(path) => {
                self.set_state(VoiceState::Loading);
                if let Err(e) = self.load_model(&path) {
                    eprintln!("unim-voice: 모델을 올리지 못함: {e}");
                    // 올릴 수 없는 모델(깨진 파일 등)은 없는 것과 같다 — 다시 받거나 다른 모델을 고르게 안내한다.
                    self.link.model_missing();
                    self.set_state(VoiceState::Idle);
                    return;
                }
            }
        }
        // 시작 신호음(Windows Win+H 처럼) — 마이크를 열기 전에 다 울려야 녹음에 안 섞인다.
        // 설정(마이크·신호음)은 듣기 시작할 때마다 다시 읽는다 — 재시작 없이 바뀐다.
        let (mic, beep) = self.host.voice_settings();
        if beep {
            self.host.beep(true);
        }
        self.cancel.store(false, Ordering::SeqCst); // 지난 켜기의 버림 요청이 새 켜기에 남지 않게
        self.session += 1;
        let session = self.session;
        let tx = self.tx.clone();
        let capture = self.host.open_mic(
            &mic,
            Box::new(move |chunk| {
                let _ = tx.send(match chunk {
                    Some(pcm) => Msg::Audio { session, pcm },
                    None => Msg::CaptureEnded { session },
                });
            }),
        );
        match capture {
            Ok(capture) => {
                eprintln!("unim-voice: 듣는 중 ({})", capture.label());
                self.listening = Some(Listening {
                    capture,
                    segmenter: Segmenter::new(self.vad),
                    said: String::new(),
                    beep,
                });
                self.set_state(VoiceState::Listening);
            }
            Err(e) => {
                let (kind, msg) = split_mic_error(&e);
                eprintln!("unim-voice: 마이크를 열지 못함: {msg}");
                self.link.error(kind, msg);
                // 준비 직후 바로 켜다 실패하면 아직 loading 이라 막대가 남는다 — idle 로 내린다.
                self.set_state(VoiceState::Idle);
            }
        }
    }

    fn stop(&mut self, keep_last: bool) {
        let Some(mut l) = self.listening.take() else {
            return;
        };
        l.capture.stop();
        if !self.quit && l.beep {
            self.host.beep(false); // 끝 신호음 — 마이크를 닫은 뒤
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
        let Some(l) = self.listening.as_mut() else {
            return;
        };
        let events = l.segmenter.push(pcm);
        let speaking = l.segmenter.in_speech();
        self.link.level(level_of(pcm), speaking);
        for ev in events {
            match ev {
                VadEvent::Segment(seg) => {
                    let mut said = self
                        .listening
                        .as_mut()
                        .map(|l| std::mem::take(&mut l.said))
                        .unwrap_or_default();
                    // 듣기는 계속하되 막대에는 인식 중을 보인다.
                    self.set_state(VoiceState::Processing);
                    self.process(&seg, &mut said);
                    // 인식하는 동안 `Cancel` 이 왔으면 "listening" 을 거치지 않고 바로 끈다 —
                    // 안 그러면 막대가 잠깐 듣는 중으로 돌아갔다가 꺼진다. 뒤따르는 `Cmd::Cancel` 은 이미 꺼져 있어 무해.
                    if self.cancel.load(Ordering::SeqCst) {
                        self.stop(false);
                        return;
                    }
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
        let t = match asr.transcribe(&self.gate, seg) {
            Ok(t) => t,
            Err(e) => {
                eprintln!("unim-voice: 인식 실패: {e}");
                return;
            }
        };
        if let Some(why) = t.dropped {
            eprintln!("unim-voice: {why}");
            if t.unclear {
                self.link.unrecognized();
            }
            return;
        }
        if t.text.is_empty() {
            return;
        }
        // 인식하는 동안 `Cancel` 이 왔으면(키 입력·포커스 이탈) 커서가 이미 옮겨졌을 수 있다 — 커밋하지 않고 버린다.
        if self.cancel.load(Ordering::SeqCst) {
            eprintln!(
                "unim-voice: 인식 중 취소 요청 — 이 구간을 버림 ({}자)",
                t.text.chars().count()
            );
            return;
        }
        let text = if said.is_empty() {
            t.text
        } else {
            format!(" {}", t.text)
        };
        let n = text.chars().count();
        let committed = match self.link.commit(&text) {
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
        self.link.result(text.trim_start(), committed);
    }
}

/// 소리 크기(RMS)를 막대 높이(0~1)로: -60 dBFS → 0, -10 dBFS → 1.
fn level_of(pcm: &[f32]) -> f64 {
    if pcm.is_empty() {
        return 0.0;
    }
    let rms = (pcm.iter().map(|s| s * s).sum::<f32>() / pcm.len() as f32)
        .sqrt()
        .max(1e-6);
    ((20.0 * rms.log10() as f64 + 60.0) / 50.0).clamp(0.0, 1.0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc;
    use std::sync::Mutex;

    type Log = Arc<Mutex<Vec<String>>>;

    struct FakeLink {
        log: Log,
        commit_result: Result<bool, String>,
    }
    impl VoiceLink for FakeLink {
        fn state(&self, s: VoiceState) {
            self.log
                .lock()
                .unwrap()
                .push(format!("state:{}", s.as_str()));
        }
        fn level(&self, _: f64, _: bool) {} // 소리 막대는 개수가 들쭉날쭉해 기록하지 않는다
        fn result(&self, text: &str, committed: bool) {
            self.log
                .lock()
                .unwrap()
                .push(format!("result:{text}:{committed}"));
        }
        fn unrecognized(&self) {
            self.log.lock().unwrap().push("unrecognized".into());
        }
        fn model_missing(&self) {
            self.log.lock().unwrap().push("model_missing".into());
        }
        fn error(&self, kind: &str, message: &str) {
            self.log
                .lock()
                .unwrap()
                .push(format!("error:{kind}:{message}"));
        }
        fn commit(&self, text: &str) -> Result<bool, String> {
            self.log.lock().unwrap().push(format!("commit:{text}"));
            self.commit_result.clone()
        }
    }

    struct FakeRec;
    impl Recording for FakeRec {
        fn label(&self) -> String {
            "fake".into()
        }
        fn stop(self: Box<Self>) {}
    }

    struct FakeRecognizer(&'static str);
    impl Recognizer for FakeRecognizer {
        fn transcribe(&mut self, _: &SpeechGate, _: &[f32]) -> Result<Transcript, String> {
            Ok(Transcript {
                text: self.0.to_string(),
                rtf: 0.1,
                dropped: None,
                unclear: false,
            })
        }
        fn backend_name(&self) -> String {
            "fake".into()
        }
    }

    /// 인식하는 도중(`transcribe` 안)에 `Cancel` 이 도착한 것처럼 버림 플래그를 세운다.
    struct CancellingRecognizer(Arc<AtomicBool>);
    impl Recognizer for CancellingRecognizer {
        fn transcribe(&mut self, _: &SpeechGate, _: &[f32]) -> Result<Transcript, String> {
            self.0.store(true, Ordering::SeqCst);
            Ok(Transcript {
                text: "안녕하세요".to_string(),
                rtf: 0.1,
                dropped: None,
                unclear: false,
            })
        }
        fn backend_name(&self) -> String {
            "fake-cancelling".into()
        }
    }

    struct FakeHost {
        log: Log,
        has_model: bool,
        /// 참이면 인식기가 `transcribe` 안에서 버림 플래그를 세운다(커밋 직전 확인 시험).
        cancel_in_transcribe: Option<Arc<AtomicBool>>,
        /// 마이크를 여는 순간 `Cancel` 이 도착한 것처럼 버림 플래그를 세운다.
        cancel_on_open: Option<Arc<AtomicBool>>,
        /// 있으면 마이크 열기가 이 글로 실패한다.
        open_error: Option<String>,
        /// 참이면 모델 올리기가 실패한다(깨진 파일·이 빌드에 없는 엔진).
        load_fails: bool,
    }
    impl Host for FakeHost {
        fn open_mic(&self, _: &str, _: AudioSink) -> Result<Box<dyn Recording>, String> {
            self.log.lock().unwrap().push("mic:open".into());
            if let Some(e) = &self.open_error {
                return Err(e.clone());
            }
            if let Some(c) = &self.cancel_on_open {
                c.store(true, Ordering::SeqCst);
            }
            Ok(Box::new(FakeRec))
        }
        fn beep(&self, start: bool) {
            self.log
                .lock()
                .unwrap()
                .push(format!("beep:{}", if start { "start" } else { "end" }));
        }
        fn voice_settings(&self) -> (String, bool) {
            (String::new(), true)
        }
        fn resolve_model(&self, _: &mut Reload) -> Result<PathBuf, ()> {
            if self.has_model {
                Ok(PathBuf::from("/fake.gguf"))
            } else {
                Err(())
            }
        }
        fn load_model(
            &self,
            _: &std::path::Path,
            _: BackendChoice,
        ) -> Result<Box<dyn Recognizer>, String> {
            if self.load_fails {
                return Err("깨진 모델".into());
            }
            if let Some(c) = &self.cancel_in_transcribe {
                return Ok(Box::new(CancellingRecognizer(c.clone())));
            }
            Ok(Box::new(FakeRecognizer("안녕하세요")))
        }
    }

    fn tone(secs: f32, amp: f32) -> Vec<f32> {
        (0..(secs * 16000.0) as usize)
            .map(|i| amp * (i as f32 * 0.07).sin())
            .collect()
    }

    fn opts(model: Option<&str>) -> ServeOptions {
        ServeOptions {
            model: model.map(PathBuf::from),
            choice: Default::default(),
            engine: Default::default(),
            choice_pinned: true,
            gpu: false,
            explicit: None,
            backend: BackendChoice::Cpu,
            configured_backend: BackendChoice::Cpu,
            backend_pinned: true,
            vad: VadConfig {
                pause_secs: 0.2,
                idle_secs: 1.0,
                max_segment_secs: 25.0,
            },
            verbose: true,
        }
    }

    /// 켜기 → 말 한 구간 → 쉼에서 인식·커밋 → 오래 조용해 저절로 꺼짐 → 종료. 시그널 순서까지 본다.
    fn run_scenario(
        commit_result: Result<bool, String>,
        cancel_on_open: bool,
        model: Option<&str>,
        has_model: bool,
    ) -> Vec<String> {
        run_scenario_with(commit_result, cancel_on_open, false, model, has_model)
    }

    fn run_scenario_with(
        commit_result: Result<bool, String>,
        cancel_on_open: bool,
        cancel_in_transcribe: bool,
        model: Option<&str>,
        has_model: bool,
    ) -> Vec<String> {
        let log: Log = Arc::default();
        let cancel = Arc::new(AtomicBool::new(false));
        let (tx, rx) = mpsc::channel::<Msg>();
        tx.send(Msg::Cmd(Cmd::Start)).unwrap();
        // 첫 켜기라 세션 번호는 1. 약한 잡음 → 말 → 쉼 → 오래 조용.
        let mut chunks = vec![tone(0.2, 0.0005), tone(0.5, 0.3), tone(2.5, 0.0005)];
        for c in chunks.drain(..) {
            for piece in c.chunks(1600) {
                tx.send(Msg::Audio {
                    session: 1,
                    pcm: piece.to_vec(),
                })
                .unwrap();
            }
        }
        tx.send(Msg::Cmd(Cmd::Quit)).unwrap();
        let link = FakeLink {
            log: log.clone(),
            commit_result,
        };
        let host = FakeHost {
            log: log.clone(),
            has_model,
            cancel_in_transcribe: cancel_in_transcribe.then(|| cancel.clone()),
            cancel_on_open: cancel_on_open.then(|| cancel.clone()),
            open_error: None,
            load_fails: false,
        };
        run(Box::new(link), Box::new(host), rx, tx, cancel, opts(model)).unwrap();
        let v = log.lock().unwrap().clone();
        v
    }

    fn strs(v: &[&str]) -> Vec<String> {
        v.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn scripted_session_commits_then_idles_out() {
        let got = run_scenario(Ok(true), false, Some("/fake.gguf"), true);
        assert_eq!(
            got,
            strs(&[
                "state:loading",
                "beep:start",
                "mic:open",
                "state:listening",
                "state:processing",
                "commit:안녕하세요",
                "result:안녕하세요:true",
                "state:listening",
                "beep:end",
                "state:idle",
            ])
        );
    }

    /// 데몬이 거부하면(`Ok(false)`)·커밋이 실패하면 `Result` 는 committed=false 로 나간다.
    #[test]
    fn rejected_or_failed_commit_reports_uncommitted() {
        for r in [Ok(false), Err("끊김".to_string())] {
            let got = run_scenario(r, false, Some("/fake.gguf"), true);
            assert!(
                got.contains(&"result:안녕하세요:false".to_string()),
                "{got:?}"
            );
        }
    }

    /// 인식 직전에 취소가 와 있으면 커밋도 `Result` 도 없다.
    #[test]
    fn cancel_before_commit_discards_the_segment() {
        let got = run_scenario(Ok(true), true, Some("/fake.gguf"), true);
        assert!(
            !got.iter()
                .any(|e| e.starts_with("commit:") || e.starts_with("result:")),
            "{got:?}"
        );
        assert_eq!(got.last().map(String::as_str), Some("state:idle"));
    }

    /// 인식하는 **도중**에 취소가 오면(커서가 이미 옮겨졌을 수 있다) 인식은 끝났어도 커밋도 `Result` 도 없다 —
    /// 커밋 직전의 두 번째 취소 확인을 덮는다.
    #[test]
    fn cancel_during_transcribe_discards_before_commit() {
        let got = run_scenario_with(Ok(true), false, true, Some("/fake.gguf"), true);
        assert!(
            got.contains(&"state:processing".to_string()),
            "구간은 인식까지 갔다: {got:?}"
        );
        assert!(
            !got.iter()
                .any(|e| e.starts_with("commit:") || e.starts_with("result:")),
            "{got:?}"
        );
        assert_eq!(got.last().map(String::as_str), Some("state:idle"));
    }

    /// 인식 도중 취소가 오면 "processing" 다음에 "listening" 을 거치지 않고 곧바로 "idle" 로 간다
    /// (막대가 잠깐 듣는 중으로 돌아갔다 꺼지는 깜박임 방지).
    #[test]
    fn cancel_after_segment_goes_straight_to_idle() {
        let got = run_scenario_with(Ok(true), false, true, Some("/fake.gguf"), true);
        let p = got
            .iter()
            .position(|e| e == "state:processing")
            .unwrap_or_else(|| panic!("processing 없음: {got:?}"));
        let after: Vec<&str> = got[p + 1..]
            .iter()
            .filter(|e| e.starts_with("state:"))
            .map(String::as_str)
            .collect();
        assert_eq!(after, ["state:idle"], "{got:?}");
    }

    /// 모델이 없으면 켜지 않고 `ModelMissing` 만 — 마이크도 신호음도 없다.
    #[test]
    fn start_without_model_reports_missing() {
        let log: Log = Arc::default();
        let (tx, rx) = mpsc::channel::<Msg>();
        tx.send(Msg::Cmd(Cmd::Start)).unwrap();
        tx.send(Msg::Cmd(Cmd::Quit)).unwrap();
        let link = FakeLink {
            log: log.clone(),
            commit_result: Ok(true),
        };
        let host = FakeHost {
            log: log.clone(),
            has_model: false,
            cancel_in_transcribe: None,
            cancel_on_open: None,
            open_error: None,
            load_fails: false,
        };
        run(
            Box::new(link),
            Box::new(host),
            rx,
            tx,
            Arc::new(AtomicBool::new(false)),
            opts(None),
        )
        .unwrap();
        assert_eq!(*log.lock().unwrap(), strs(&["model_missing", "state:idle"]));
    }

    /// 미리 올리던 모델이 실패해도 상주하고, 켤 때 다시 실패하면 `ModelMissing` 으로 알린다.
    #[test]
    fn load_failure_keeps_service_and_reports_missing() {
        let log: Log = Arc::default();
        let (tx, rx) = mpsc::channel::<Msg>();
        tx.send(Msg::Cmd(Cmd::Start)).unwrap();
        tx.send(Msg::Cmd(Cmd::Quit)).unwrap();
        let link = FakeLink { log: log.clone(), commit_result: Ok(true) };
        let host = FakeHost {
            log: log.clone(),
            has_model: true,
            cancel_in_transcribe: None,
            cancel_on_open: None,
            open_error: None,
            load_fails: true,
        };
        run(
            Box::new(link),
            Box::new(host),
            rx,
            tx,
            Arc::new(AtomicBool::new(false)),
            opts(Some("/fake.gguf")),
        )
        .unwrap();
        let got = log.lock().unwrap().clone();
        assert!(!got.iter().any(|l| l == "mic:open"), "{got:?}");
        assert!(got.iter().any(|l| l == "model_missing"), "{got:?}");
        assert_eq!(got.last().map(String::as_str), Some("state:idle"), "{got:?}");
    }

    /// 마이크 열기 실패의 꼬리표 왕복 — 꼬리표 없는 글(Linux)은 `mic_other`·원문 그대로.
    #[test]
    fn mic_error_tag_roundtrip() {
        use crate::wire::voice_wire::error_kind::*;
        // serve.rs 안 문자열이 와이어 상수와 같다.
        assert_eq!(split_mic_error("[mic_permission] x").0, MIC_PERMISSION);
        assert_eq!(split_mic_error("[mic_busy] x").0, MIC_BUSY);
        assert_eq!(split_mic_error("[mic_missing] x").0, MIC_MISSING);
        assert_eq!(split_mic_error("[mic_other] x").0, MIC_OTHER);
        for k in [MIC_PERMISSION, MIC_BUSY, MIC_MISSING, MIC_OTHER] {
            assert_eq!(split_mic_error(&tag_mic_error(k, "글 [a] b")), (k, "글 [a] b"));
        }
        assert_eq!(split_mic_error("arecord 실패"), (MIC_OTHER, "arecord 실패"));
        assert_eq!(split_mic_error("[mic_zzz] x"), (MIC_OTHER, "[mic_zzz] x"));
        assert_eq!(split_mic_error("[mic_busy]x"), (MIC_OTHER, "[mic_busy]x"));
    }

    /// 마이크를 못 열면 링크에 `error` 가 한 번 가고 idle 로 돌아간다.
    #[test]
    fn open_mic_failure_reports_error() {
        let log: Log = Arc::default();
        let (tx, rx) = mpsc::channel::<Msg>();
        tx.send(Msg::Cmd(Cmd::Start)).unwrap();
        tx.send(Msg::Cmd(Cmd::Quit)).unwrap();
        let link = FakeLink {
            log: log.clone(),
            commit_result: Ok(true),
        };
        let host = FakeHost {
            log: log.clone(),
            has_model: true,
            cancel_in_transcribe: None,
            cancel_on_open: None,
            open_error: Some(tag_mic_error("mic_permission", "권한 꺼짐")),
            load_fails: false,
        };
        run(
            Box::new(link),
            Box::new(host),
            rx,
            tx,
            Arc::new(AtomicBool::new(false)),
            opts(Some("/fake.gguf")),
        )
        .unwrap();
        let l = log.lock().unwrap().clone();
        assert!(l.contains(&"error:mic_permission:권한 꺼짐".to_string()), "{l:?}");
        assert_eq!(l.iter().filter(|x| x.starts_with("error:")).count(), 1);
        assert_eq!(l.last().map(String::as_str), Some("state:idle"), "{l:?}");
    }

    /// 올라 있는 경로와 다시 찾은 경로를 견줘 유지·다시 올리기·없음을 정한다.
    #[test]
    fn need_model_decisions() {
        use std::path::Path;
        let (a, b) = (PathBuf::from("/a.gguf"), PathBuf::from("/b.gguf"));
        // 같은 파일 — 유지
        assert_eq!(
            need_model(Some(a.as_path()), Ok::<_, ()>(a.clone())),
            ModelAction::Ready
        );
        // 다른 파일(다른 모델을 골랐거나 새로 받음) — 다시 올림
        assert_eq!(
            need_model(Some(a.as_path()), Ok::<_, ()>(b.clone())),
            ModelAction::Load(b.clone())
        );
        // 처음 찾음
        assert_eq!(
            need_model(None::<&Path>, Ok::<_, ()>(b.clone())),
            ModelAction::Load(b)
        );
        // 올린 파일을 지워 못 찾음 — 메모리의 모델을 계속 쓴다
        assert_eq!(
            need_model(Some(a.as_path()), Err::<PathBuf, _>("없음")),
            ModelAction::Ready
        );
        // 아무것도 없음
        assert_eq!(
            need_model(None::<&Path>, Err::<PathBuf, _>("없음")),
            ModelAction::Missing
        );
    }
}
