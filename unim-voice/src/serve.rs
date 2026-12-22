//! 상주 모드의 상태 기계 — 전송 방식(D-Bus·Windows 파이프)을 모른다.
//!
//! 음성 처리는 소리 받기 → 말 구간 자르기 → 인식 → 글자 넣기 네 단계이고, 단계마다 스레드가 따로이며
//! 채널로만 잇는다(`stages.rs`). 이 상태 기계는 명령을 받아 단계를 켜고 끄며, 마지막 단계(글자 넣기)를 맡는다.
//! 바깥으로 알리는 일은 [`VoiceLink`], 마이크·신호음·모델 찾기 같은 플랫폼 일은 [`Host`] 로 뺐다.
//! Linux 의 D-Bus 서비스 `org.atit.unim.Voice` 는 `serve_dbus.rs` 가 이 루프에 붙인다. 아래 설명은 그 D-Bus 이름 기준이다.
//!
//! 상태: `loading`(모델 올리는 중) → `idle` ⇄ `listening`(마이크 열림) → `processing`(마지막 구간 인식).
//! - `Toggle()`: 꺼져 있으면 켜고, 듣는 중이면 끈다(남은 말은 인식해 커밋).
//! - `Start()`·`Stop()`: 켜기·끄기(말한 글은 유지). `Cancel()`: 남은 말을 버리고 끈다 — 인식·처리 중인 구간도
//!   (D-Bus 핸들러가 공유 `cancel` 플래그를 즉시 세운다 — 인식 단계는 남은 구간을 건너뛰고, 커밋 직전에도 확인한다).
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

use std::collections::VecDeque;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::Arc;

use crate::audio::SpeechGate;
use crate::engine::{BackendChoice, SpeechEngine};
use crate::pipeline::{self, Transcript};
use crate::stages::{self, AsrIn, StageEvent, VadIn};
use crate::vad::VadConfig;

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
    /// 마이크 조각 — 말 구간 단계로 넘긴다. 실제 마이크는 단계로 곧장 보내고, 시험만 이 길로 소리를 넣는다.
    #[cfg(test)]
    Audio { session: u64, pcm: Vec<f32> },
    /// 시험 전용: 앞 단계가 지금까지 받은 것을 다 처리할 때까지 기다린다(뒤에 오는 명령이 그 결과를 본 뒤에 처리되게).
    #[cfg(test)]
    Sync,
    /// 파이프라인 단계의 알림(`stages.rs`)
    Stage(StageEvent),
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
    fn transcribe(&mut self, gate: SpeechGate, seg: &[f32]) -> Result<Transcript, String>;
    fn backend_name(&self) -> String;
    /// 다음 구간부터 쓸 모델 옵션(언어·숫자 변환·문장부호).
    fn set_options(&mut self, _o: &unim::config::VoiceModelOptions) {}
}

/// 올라간 모델과 그 모델의 문장부호 처리.
pub struct Loaded {
    engine: Box<dyn SpeechEngine>,
    punct: unim::config::Punctuation,
}

impl Loaded {
    pub fn new(engine: Box<dyn SpeechEngine>) -> Self {
        Self { engine, punct: unim::config::Punctuation::Keep }
    }
}

impl Recognizer for Loaded {
    fn transcribe(&mut self, gate: unim_asr::audio::SpeechGate, seg: &[f32]) -> Result<Transcript, String> {
        pipeline::transcribe_with(self.engine.as_mut(), &gate, seg, self.punct)
    }
    fn backend_name(&self) -> String {
        self.engine.backend_name()
    }
    fn set_options(&mut self, o: &unim::config::VoiceModelOptions) {
        for why in crate::engine::apply_options(self.engine.as_mut(), o) {
            eprintln!("unim-voice: 옵션 무시 — {why}");
        }
        self.punct = o.punctuation;
    }
}

/// 마이크 조각 수신 콜백: `Some(표본)` 은 약 0.1초마다, 끝나면 `None` 한 번.
pub type AudioSink = Box<dyn Fn(Option<Vec<f32>>) + Send + 'static>;

/// 플랫폼이 다른 부분 — 마이크·신호음·설정·모델 찾기/올리기.
/// 모델 올리기는 인식 단계 스레드가 부르므로 스레드 사이에서 함께 쓴다.
pub trait Host: Send + Sync {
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
    /// 모델 파일의 옵션 — 켤 때마다 읽는다(바꿔도 다시 띄우지 않는다).
    fn model_options(&self, _path: &std::path::Path) -> unim::config::VoiceModelOptions {
        unim::config::VoiceModelOptions::default()
    }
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
        if !reload.pinned.choice {
            let (engine, choice) = crate::configured_model();
            reload.engine = engine;
            reload.choice = choice;
        }
        // Windows 는 데몬이 `Quit` 으로 재시작시켜 주지 않으므로 연산 장치 설정도 켤 때마다 다시 읽는다
        // (Linux 는 지금까지처럼 재시작으로 바뀐다 — 동작 불변).
        #[cfg(windows)]
        if !reload.pinned.backend {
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
        Ok(Box::new(Loaded::new(crate::engine::load(path, backend)?)))
    }
    fn model_options(&self, path: &std::path::Path) -> unim::config::VoiceModelOptions {
        crate::configured_options(path)
    }
}

#[cfg(unix)]
impl Recording for crate::capture::Capture {
    fn label(&self) -> String {
        self.program.clone()
    }
    fn stop(self: Box<Self>) {
        (*self).stop();
    }
}

pub struct ServeOptions {
    /// 시작할 때 찾은 모델. 없으면 `None` — 켤 때마다 다시 찾는다.
    pub model: Option<PathBuf>,
    /// 설정의 모델 선택·실제 연산 장치·`--model` — 다시 찾을 때 쓴다.
    pub choice: unim::config::VoiceModel,
    /// 자동 선택을 좁힐 엔진(`engine.voice.engine`)
    pub engine: unim::config::VoiceEngine,
    /// 명령행으로 못 박은 것(켤 때 설정을 다시 읽지 않는다)
    pub pinned: Pinned,
    pub gpu: bool,
    pub explicit: Option<PathBuf>,
    pub backend: BackendChoice,
    /// 설정·명령행이 고른 연산 장치(자동 → CPU 같은 판정 전의 값) — 바뀌었는지 견주는 기준.
    pub configured_backend: BackendChoice,
    pub vad: VadConfig,
    pub verbose: bool,
}

struct Listening {
    capture: Box<dyn Recording>,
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
        .and_then(|p| Config::load_from_path(&p).ok()).map_or_else(|| (String::new(), true), |c| (c.engine.voice.microphone, c.engine.voice.beep))
}

/// 모델을 뒤늦게 올리는 데 필요한 값.
pub struct Reload {
    pub choice: unim::config::VoiceModel,
    pub engine: unim::config::VoiceEngine,
    /// 명령행으로 못 박은 것 — 설정을 다시 읽지 않는다
    pub pinned: Pinned,
    pub gpu: bool,
    pub explicit: Option<PathBuf>,
    pub backend: BackendChoice,
    /// Windows 만 켤 때마다 설정을 다시 읽어 견준다.
    #[cfg_attr(not(windows), allow(dead_code))]
    pub configured: BackendChoice,
}

/// 명령행으로 못 박아 켤 때 설정을 다시 읽지 않는 값.
#[derive(Clone, Copy, Debug)]
pub struct Pinned {
    /// `--voice-model`·`--model` 로 모델 선택을 못 박았다.
    pub choice: bool,
    /// `--backend` 로 연산 장치를 못 박았다(Windows 만 켤 때 설정을 다시 읽는다).
    #[cfg_attr(not(windows), allow(dead_code))]
    pub backend: bool,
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
    host: Arc<dyn Host>,
    /// `Cancel` 이 세운 "버려라" 플래그 — 새 켜기(`start`)에서 내린다.
    /// 전송 쪽이 `Cmd::Cancel` 을 보내기 전에 먼저 세운다(인식 단계가 바로 보고 건너뛴다).
    cancel: Arc<AtomicBool>,
    /// 말 구간 자르기 단계로 가는 통로(마이크 콜백도 이 통로로 보낸다)
    vad: Sender<VadIn>,
    /// 인식 단계로 가는 통로 — 모델 올리기만 직접 보낸다(구간은 말 구간 단계가 보낸다).
    asr: Sender<AsrIn>,
    /// 올린 모델이 있다
    ready: bool,
    /// 올린 모델 파일 경로 — 켤 때마다 다시 찾은 경로와 견줘 바뀌었으면 다시 올린다.
    loaded: Option<PathBuf>,
    /// 모델을 올릴 때의 연산 장치 — 다시 찾은 `reload.backend` 와 다르면 같은 파일이라도 다시 올린다.
    loaded_backend: Option<BackendChoice>,
    /// 모델을 나중에 올릴 때 쓰는 값들(시작할 때 모델이 없었던 경우)
    reload: Reload,
    vad_cfg: VadConfig,
    session: u64,
    listening: Option<Listening>,
    /// 끄는 중인 켜기: (번호, 남은 말을 살리는가, 그 켜기에서 커밋한 글)
    draining: Option<(u64, bool, String)>,
    /// 기다리는 동안(끄기·순서 맞춤) 도착한 명령 — 기다림이 끝나면 차례로 처리한다.
    pending: VecDeque<Cmd>,
    /// 시험 전용 순서 맞춤(`Msg::Sync`)의 번호
    #[cfg(test)]
    barrier: u64,
    #[cfg(test)]
    barrier_reached: u64,
    /// 인식 단계가 구간 하나를 처리하는 중 — 소리 막대를 멈춘다(막대가 "인식 중"을 보이는 동안).
    recognizing: bool,
    /// `Quit` 을 받았다 — 서비스 루프를 끝낸다.
    quit: bool,
}

/// 상태 기계를 돌린다. `cmds` 는 명령·단계 알림이 모이는 채널의 수신단, `tx` 는 그 송신단.
/// 말 구간 자르기·인식 단계 스레드를 띄우고 채널로 잇는다(`stages.rs`).
pub fn run(
    link: Box<dyn VoiceLink>,
    host: Box<dyn Host>,
    cmds: &Receiver<Msg>,
    tx: Sender<Msg>,
    cancel: Arc<AtomicBool>,
    opts: ServeOptions,
) -> Result<(), String> {
    let host: Arc<dyn Host> = Arc::from(host);
    let (vad_tx, vad_rx) = mpsc::channel::<VadIn>();
    let (asr_tx, asr_rx) = mpsc::channel::<AsrIn>();
    {
        let (asr_tx, tx) = (asr_tx.clone(), tx.clone());
        std::thread::Builder::new()
            .name("voice-vad".into())
            .spawn(move || stages::vad_stage(&vad_rx, &asr_tx, &tx))
            .map_err(|e| format!("말 구간 스레드를 띄우지 못함: {e}"))?;
    }
    let asr_thread = {
        let (host, cancel) = (host.clone(), cancel.clone());
        std::thread::Builder::new()
            .name("voice-asr".into())
            .spawn(move || stages::asr_stage(&asr_rx, &tx, &*host, &cancel))
            .map_err(|e| format!("인식 스레드를 띄우지 못함: {e}"))?
    };
    let mut w = Worker {
        link,
        host,
        cancel,
        vad: vad_tx,
        asr: asr_tx,
        ready: false,
        loaded: None,
        loaded_backend: None,
        reload: Reload {
            choice: opts.choice,
            engine: opts.engine,
            pinned: opts.pinned,
            gpu: opts.gpu,
            explicit: opts.explicit,
            backend: opts.backend,
            configured: opts.configured_backend,
        },
        vad_cfg: opts.vad,
        session: 0,
        listening: None,
        draining: None,
        pending: VecDeque::new(),
        #[cfg(test)]
        barrier: 0,
        #[cfg(test)]
        barrier_reached: 0,
        recognizing: false,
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
        Ok(Msg::Cmd(cmd @ (Cmd::Toggle | Cmd::Start))) => w.on_cmd(cmds, cmd),
        Ok(other) => {
            w.set_state(VoiceState::Idle);
            w.handle(cmds, other);
        }
        Err(_) => w.set_state(VoiceState::Idle),
    }
    w.serve(cmds);
    // 채널이 닫혀 끝난 경우에도 마이크를 닫는다.
    if let Some(l) = w.listening.take() {
        l.capture.stop();
    }
    // 모델(C++·GPU 자원)을 인식 스레드에서 놓은 뒤에 돌아간다 — 프로세스 종료 정리와 겹치지 않게.
    let _ = w.asr.send(AsrIn::Shutdown);
    drop(w);
    let _ = asr_thread.join();
    Ok(())
}

impl Worker {
    fn set_state(&mut self, s: VoiceState) {
        self.link.state(s);
    }

    /// 인식 단계에 모델을 올리게 하고 끝날 때까지 기다린다(실패하면 오류).
    fn load_model(&mut self, model: &std::path::Path) -> Result<(), String> {
        self.ready = false;
        self.loaded = None;
        self.loaded_backend = None;
        let (reply, answer) = mpsc::channel();
        self.asr
            .send(AsrIn::Load { path: model.to_path_buf(), backend: self.reload.backend, reply })
            .map_err(|_| "인식 단계가 끝났다".to_string())?;
        let backend = answer.recv().map_err(|_| "인식 단계가 끝났다".to_string())??;
        eprintln!("unim-voice: 준비됨 (backend={backend})");
        self.ready = true;
        self.loaded = Some(model.to_path_buf());
        self.loaded_backend = Some(self.reload.backend);
        Ok(())
    }

    fn serve(&mut self, rx: &Receiver<Msg>) {
        while !self.quit {
            let msg = match self.pending.pop_front() {
                Some(c) => Msg::Cmd(c),
                None => match rx.recv() {
                    Ok(m) => m,
                    Err(_) => break,
                },
            };
            self.handle(rx, msg);
        }
    }

    fn handle(&mut self, rx: &Receiver<Msg>, msg: Msg) {
        match msg {
            // 명령은 도착한 때 바로 처리한다. 끄기는 마이크를 먼저 닫아 누른 뒤의 소리를 받지 않고,
            // 그 앞의 소리는 말 구간 단계가 차례로 다 처리한 뒤에 끝 표시를 본다.
            Msg::Cmd(cmd) => self.on_cmd(rx, cmd),
            #[cfg(test)]
            Msg::Sync => self.sync(rx),
            #[cfg(test)]
            Msg::Audio { session, pcm } => {
                let _ = self.vad.send(VadIn::Frame { session, pcm });
            }
            Msg::Stage(e) => self.on_stage(rx, e),
        }
    }

    /// 순서 맞춤(시험 전용): 표시를 흘려 보내고 돌아올 때까지 단계 알림을 처리한다. 그동안 온 명령은 미룬다.
    #[cfg(test)]
    fn sync(&mut self, rx: &Receiver<Msg>) {
        self.barrier += 1;
        let n = self.barrier;
        if self.vad.send(VadIn::Barrier(n)).is_err() {
            return;
        }
        while self.barrier_reached < n {
            let Ok(m) = rx.recv() else { return };
            self.handle_waiting(rx, m);
        }
    }

    /// 기다리는 중에 온 메시지: 명령은 미루고 나머지는 처리한다.
    #[allow(clippy::match_wildcard_for_single_variants, reason = "시험 빌드에는 Audio·Sync 변형이 더 있다")]
    fn handle_waiting(&mut self, rx: &Receiver<Msg>, m: Msg) {
        match m {
            // 끄는 중에 온 Quit: 이미 끈 말은 끝까지 커밋하고(사용자가 끝낸 말), 미뤄 둔 켜기 등은 하지 않고 끝낸다.
            Msg::Cmd(Cmd::Quit) if self.draining.is_some() => {
                eprintln!("unim-voice: 끝내기 요청 — 남은 구간을 커밋한 뒤 끝냄");
                self.quit = true; // 끄기가 끝나면 serve 루프가 빠져나간다
                self.pending.clear();
            }
            Msg::Cmd(c) => self.pending.push_back(c),
            other => self.handle(rx, other),
        }
    }

    fn on_stage(&mut self, rx: &Receiver<Msg>, e: StageEvent) {
        let live = |w: &Self, s: u64| w.listening.is_some() && s == w.session;
        match e {
            #[cfg(test)]
            StageEvent::Barrier(n) => self.barrier_reached = self.barrier_reached.max(n),
            StageEvent::Level { session, level, speaking } if live(self, session) && !self.recognizing => {
                self.link.level(level, speaking);
            }
            StageEvent::IdleTimeout { session } if live(self, session) => {
                eprintln!("unim-voice: 오래 조용해서 저절로 끔");
                self.stop(rx, true);
            }
            StageEvent::CaptureEnded { session } if live(self, session) => {
                eprintln!("unim-voice: 녹음이 끊김 — 끕니다");
                self.stop(rx, true);
            }
            StageEvent::Recognizing { session } if self.wanted(session) => {
                // 듣기는 계속하되 막대에는 인식 중을 보인다.
                self.recognizing = true;
                self.set_state(VoiceState::Processing);
            }
            StageEvent::Heard { session, result } if self.wanted(session) => {
                self.recognizing = false;
                let mut said = self.take_said(session);
                if let Some(r) = result {
                    self.commit(r, &mut said);
                }
                self.put_said(session, said);
                if live(self, session) {
                    // 인식하는 동안 `Cancel` 이 왔으면 "listening" 을 거치지 않고 바로 끈다 —
                    // 안 그러면 막대가 잠깐 듣는 중으로 돌아갔다가 꺼진다. 뒤따르는 `Cmd::Cancel` 은 이미 꺼져 있어 무해.
                    if self.cancel.load(Ordering::SeqCst) {
                        self.stop(rx, false);
                    } else {
                        self.set_state(VoiceState::Listening);
                    }
                }
            }
            StageEvent::Ended { session } if self.draining.as_ref().is_some_and(|d| d.0 == session) => {
                self.draining = None;
            }
            _ => {} // 이미 끈 켜기의 늦은 알림
        }
    }

    /// 이 켜기의 인식 결과를 받을 것인가 — 듣는 중이거나, 남은 말을 살리며 끄는 중.
    fn wanted(&self, session: u64) -> bool {
        (self.listening.is_some() && session == self.session)
            || self.draining.as_ref().is_some_and(|d| d.0 == session && d.1)
    }

    fn take_said(&mut self, session: u64) -> String {
        match (&mut self.listening, &mut self.draining) {
            (Some(l), _) if session == self.session => std::mem::take(&mut l.said),
            (_, Some(d)) if d.0 == session => std::mem::take(&mut d.2),
            _ => String::new(),
        }
    }

    fn put_said(&mut self, session: u64, said: String) {
        match (&mut self.listening, &mut self.draining) {
            (Some(l), _) if session == self.session => l.said = said,
            (_, Some(d)) if d.0 == session => d.2 = said,
            _ => {}
        }
    }

    fn on_cmd(&mut self, rx: &Receiver<Msg>, cmd: Cmd) {
        let on = self.listening.is_some();
        match (cmd, on) {
            (Cmd::Toggle | Cmd::Start, false) => self.start(),
            (Cmd::Toggle | Cmd::Stop, true) => self.stop(rx, true),
            (Cmd::Cancel, true) => {
                self.cancel.store(true, Ordering::SeqCst); // 전송 쪽이 이미 세웠어도 다시 — 다른 길로 온 Cancel 도 같게
                self.stop(rx, false);
            }
            (Cmd::Quit, _) => {
                self.quit = true; // 먼저 세운다 — stop 이 끝 신호음을 내지 않게(설정 변경 재시작은 조용히)
                                  // 듣던 말은 버린다 — 인식 단계가 남은 구간을 건너뛰고, 인식 중이던 구간도 커밋하지 않는다.
                self.cancel.store(true, Ordering::SeqCst);
                if on {
                    self.stop(rx, false);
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
        let loaded = if self.ready { self.loaded.as_deref() } else { None };
        let mut action = need_model(loaded, resolved);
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
        // 모델 옵션도 켤 때마다 읽는다 — 설정 앱에서 바꾼 값이 다음 켜기부터 들어간다.
        if let Some(path) = &self.loaded {
            let _ = self.asr.send(AsrIn::Options(self.host.model_options(path)));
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
        let _ = self.vad.send(VadIn::Begin { session, cfg: self.vad_cfg });
        // 마이크 조각은 상태 기계를 거치지 않고 곧장 말 구간 단계로 간다.
        let vad = self.vad.clone();
        let capture = self.host.open_mic(
            &mic,
            Box::new(move |chunk| {
                let _ = vad.send(match chunk {
                    Some(pcm) => VadIn::Frame { session, pcm },
                    None => VadIn::CaptureEnded { session },
                });
            }),
        );
        match capture {
            Ok(capture) => {
                eprintln!("unim-voice: 듣는 중 ({})", capture.label());
                self.listening = Some(Listening { capture, said: String::new(), beep });
                self.set_state(VoiceState::Listening);
            }
            Err(e) => {
                let (kind, msg) = split_mic_error(&e);
                eprintln!("unim-voice: 마이크를 열지 못함: {msg}");
                self.link.error(kind, msg);
                let _ = self.vad.send(VadIn::End { session, keep_last: false });
                // 준비 직후 바로 켜다 실패하면 아직 loading 이라 막대가 남는다 — idle 로 내린다.
                self.set_state(VoiceState::Idle);
            }
        }
    }

    /// 끈다: 마이크를 닫고 말 구간 단계에 끝을 알린 뒤, 남은 구간이 인식·커밋될 때까지 기다린다.
    fn stop(&mut self, rx: &Receiver<Msg>, keep_last: bool) {
        let Some(l) = self.listening.take() else {
            return;
        };
        l.capture.stop();
        if !self.quit && l.beep {
            self.host.beep(false); // 끝 신호음 — 마이크를 닫은 뒤
        }
        let session = self.session;
        self.draining = Some((session, keep_last, l.said));
        if self.vad.send(VadIn::End { session, keep_last }).is_err() {
            self.draining = None; // 말 구간 단계가 없다 — 기다릴 것이 없다
        }
        while self.draining.is_some() {
            let Ok(m) = rx.recv() else { break };
            self.handle_waiting(rx, m);
        }
        self.draining = None;
        self.recognizing = false;
        eprintln!("unim-voice: 끔");
        self.set_state(VoiceState::Idle);
    }

    /// 글자 넣기 단계: 인식 결과를 입력칸에 넣고 결과를 알린다.
    fn commit(&mut self, r: Result<Transcript, String>, said: &mut String) {
        let t = match r {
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
pub(crate) fn level_of(pcm: &[f32]) -> f64 {
    if pcm.is_empty() {
        return 0.0;
    }
    let rms = (pcm.iter().map(|s| s * s).sum::<f32>() / unim_num::usize_to_f32(pcm.len()))
        .sqrt()
        .max(1e-6);
    ((20.0 * f64::from(rms.log10()) + 60.0) / 50.0).clamp(0.0, 1.0)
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

    /// 늘 같은 글을 내는 인식기. 문장부호 옵션은 실제 후처리로 적용한다.
    struct FakeRecognizer(&'static str, unim::config::Punctuation);
    impl Recognizer for FakeRecognizer {
        fn set_options(&mut self, o: &unim::config::VoiceModelOptions) {
            self.1 = o.punctuation;
        }
        fn transcribe(&mut self, _: unim_asr::audio::SpeechGate, _: &[f32]) -> Result<Transcript, String> {
            Ok(Transcript {
                text: unim_asr::postprocess::apply_punctuation(self.0, self.1),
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
        fn transcribe(&mut self, _: unim_asr::audio::SpeechGate, _: &[f32]) -> Result<Transcript, String> {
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
        /// 인식기가 낼 글과 설정의 모델 옵션.
        text: &'static str,
        options: unim::config::VoiceModelOptions,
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
            Ok(Box::new(FakeRecognizer(self.text, unim::config::Punctuation::default())))
        }
        fn model_options(&self, _: &std::path::Path) -> unim::config::VoiceModelOptions {
            self.options.clone()
        }
    }

    fn tone(secs: f32, amp: f32) -> Vec<f32> {
        (0..unim_num::f32_to_usize(secs * 16000.0))
            .map(|i| amp * (unim_num::usize_to_f32(i) * 0.07).sin())
            .collect()
    }

    fn opts(model: Option<&str>) -> ServeOptions {
        ServeOptions {
            model: model.map(PathBuf::from),
            choice: unim::config::VoiceModel::default(),
            engine: unim::config::VoiceEngine::default(),
            pinned: Pinned { choice: true, backend: true },
            gpu: false,
            explicit: None,
            backend: BackendChoice::Cpu,
            configured_backend: BackendChoice::Cpu,
            vad: VadConfig {
                pause_secs: 0.2,
                idle_secs: Some(1.0),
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
        tx.send(Msg::Sync).unwrap(); // 소리를 다 처리한 뒤(오래 조용해 저절로 꺼진 뒤)에 끝낸다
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
            text: "안녕하세요",
            options: unim::config::VoiceModelOptions::default(),
        };
        run(Box::new(link), Box::new(host), &rx, tx, cancel, opts(model)).unwrap();
        let v = log.lock().unwrap().clone();
        v
    }

    fn strs(v: &[&str]) -> Vec<String> {
        v.iter().map(std::string::ToString::to_string).collect()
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

    /// 켤 때 읽은 모델 옵션(문장부호 끝 지우기)이 인식 결과에 들어간다.
    #[test]
    fn model_options_apply_on_start() {
        let log: Log = Arc::default();
        let cancel = Arc::new(AtomicBool::new(false));
        let (tx, rx) = mpsc::channel::<Msg>();
        tx.send(Msg::Cmd(Cmd::Start)).unwrap();
        for c in [tone(0.2, 0.0005), tone(0.5, 0.3), tone(2.5, 0.0005)] {
            for piece in c.chunks(1600) {
                tx.send(Msg::Audio { session: 1, pcm: piece.to_vec() }).unwrap();
            }
        }
        tx.send(Msg::Sync).unwrap();
        tx.send(Msg::Cmd(Cmd::Quit)).unwrap();
        let link = FakeLink { log: log.clone(), commit_result: Ok(true) };
        let host = FakeHost {
            log: log.clone(),
            has_model: true,
            cancel_in_transcribe: None,
            cancel_on_open: None,
            open_error: None,
            load_fails: false,
            text: "안녕하세요.",
            options: unim::config::VoiceModelOptions {
                punctuation: unim::config::Punctuation::StripEnd,
                ..Default::default()
            },
        };
        run(Box::new(link), Box::new(host), &rx, tx, cancel, opts(Some("/fake.gguf"))).unwrap();
        let got = log.lock().unwrap().clone();
        assert!(got.contains(&"commit:안녕하세요".to_string()), "{got:?}");
    }

    /// 말 구간 둘 → 두 번째 글 앞에 띄어쓰기. 끄기(Toggle)가 말하는 도중에 오면 남은 구간도 인식해 넣고 idle.
    #[test]
    fn two_segments_then_toggle_keeps_the_tail() {
        let log: Log = Arc::default();
        let cancel = Arc::new(AtomicBool::new(false));
        let (tx, rx) = mpsc::channel::<Msg>();
        tx.send(Msg::Cmd(Cmd::Start)).unwrap();
        for c in [tone(0.2, 0.0005), tone(0.5, 0.3), tone(0.5, 0.0005), tone(0.5, 0.3), tone(0.5, 0.0005), tone(0.4, 0.3)] {
            for piece in c.chunks(1600) {
                tx.send(Msg::Audio { session: 1, pcm: piece.to_vec() }).unwrap();
            }
        }
        tx.send(Msg::Cmd(Cmd::Toggle)).unwrap();
        tx.send(Msg::Cmd(Cmd::Quit)).unwrap();
        let link = FakeLink { log: log.clone(), commit_result: Ok(true) };
        let host = FakeHost {
            log: log.clone(),
            has_model: true,
            cancel_in_transcribe: None,
            cancel_on_open: None,
            open_error: None,
            load_fails: false,
            text: "안녕하세요",
            options: unim::config::VoiceModelOptions::default(),
        };
        run(Box::new(link), Box::new(host), &rx, tx, cancel, opts(Some("/fake.gguf"))).unwrap();
        let got = log.lock().unwrap().clone();
        let commits: Vec<&str> = got.iter().filter(|e| e.starts_with("commit:")).map(String::as_str).collect();
        assert_eq!(commits, ["commit:안녕하세요", "commit: 안녕하세요", "commit: 안녕하세요"], "{got:?}");
        // 인식이 소리를 못 따라간 채 끄기가 왔다: 마이크를 닫고 끝 신호음 → 쌓인 구간과 남은 구간을 차례로
        // 인식·커밋 → idle. 끈 뒤에도 끄기 전에 받은 말은 잃지 않는다.
        let after: Vec<&str> = got[got.iter().position(|e| e == "state:listening").unwrap() + 1..]
            .iter()
            .map(String::as_str)
            .collect();
        let mut want = vec!["beep:end"];
        for c in ["commit:안녕하세요", "commit: 안녕하세요", "commit: 안녕하세요"] {
            want.extend(["state:processing", c, "result:안녕하세요:true"]);
        }
        want.push("state:idle");
        assert_eq!(after, want, "{got:?}");
        assert_eq!(got.iter().filter(|e| *e == "beep:end").count(), 1, "{got:?}");
    }

    /// 끄는 중(남은 구간 인식)에 켜기와 `Quit` 이 차례로 오면, 끈 말은 커밋하고 다시 켜지 않고 끝낸다.
    #[test]
    fn quit_while_draining_drops_deferred_start() {
        let log: Log = Arc::default();
        let cancel = Arc::new(AtomicBool::new(false));
        let (tx, rx) = mpsc::channel::<Msg>();
        tx.send(Msg::Cmd(Cmd::Start)).unwrap();
        for c in [tone(0.2, 0.0005), tone(0.5, 0.3)] {
            for piece in c.chunks(1600) {
                tx.send(Msg::Audio { session: 1, pcm: piece.to_vec() }).unwrap();
            }
        }
        tx.send(Msg::Cmd(Cmd::Toggle)).unwrap(); // 끄기 → 남은 구간 인식을 기다린다
        tx.send(Msg::Cmd(Cmd::Toggle)).unwrap(); // 그동안 온 켜기 — 미뤄진다
        tx.send(Msg::Cmd(Cmd::Quit)).unwrap(); // 미룬 켜기를 버린다
        let link = FakeLink { log: log.clone(), commit_result: Ok(true) };
        let host = FakeHost {
            log: log.clone(),
            has_model: true,
            cancel_in_transcribe: None,
            cancel_on_open: None,
            open_error: None,
            load_fails: false,
            text: "안녕하세요",
            options: unim::config::VoiceModelOptions::default(),
        };
        run(Box::new(link), Box::new(host), &rx, tx, cancel, opts(Some("/fake.gguf"))).unwrap();
        let got = log.lock().unwrap().clone();
        assert_eq!(got.iter().filter(|e| *e == "mic:open").count(), 1, "{got:?}");
        assert!(got.iter().any(|e| e.starts_with("commit:")), "끈 말은 커밋한다: {got:?}");
        assert_eq!(got.last().map(String::as_str), Some("state:idle"));
    }

    /// 듣는 중에 `Quit` 이 오면 쌓인 구간도 커밋하지 않고, 끝 신호음 없이 끝난다.
    #[test]
    fn quit_while_listening_discards_pending_segments() {
        let log: Log = Arc::default();
        let cancel = Arc::new(AtomicBool::new(false));
        let (tx, rx) = mpsc::channel::<Msg>();
        tx.send(Msg::Cmd(Cmd::Start)).unwrap();
        for c in [
            tone(0.2, 0.0005),
            tone(0.5, 0.3),
            tone(0.5, 0.0005),
            tone(0.4, 0.3),
        ] {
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
            commit_result: Ok(true),
        };
        let host = FakeHost {
            log: log.clone(),
            has_model: true,
            cancel_in_transcribe: None,
            cancel_on_open: None,
            open_error: None,
            load_fails: false,
            text: "안녕하세요",
            options: unim::config::VoiceModelOptions::default(),
        };
        run(
            Box::new(link),
            Box::new(host),
            &rx,
            tx,
            cancel.clone(),
            opts(Some("/fake.gguf")),
        )
        .unwrap();
        let got = log.lock().unwrap().clone();
        assert!(
            !got.iter()
                .any(|e| e.starts_with("commit:") || e == "beep:end"),
            "{got:?}"
        );
        assert_eq!(got.last().map(String::as_str), Some("state:idle"));
        assert!(
            cancel.load(Ordering::SeqCst),
            "Quit 은 버림 플래그를 세운다"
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
            text: "안녕하세요",
            options: unim::config::VoiceModelOptions::default(),
        };
        run(
            Box::new(link),
            Box::new(host),
            &rx,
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
            text: "안녕하세요",
            options: unim::config::VoiceModelOptions::default(),
        };
        run(
            Box::new(link),
            Box::new(host),
            &rx,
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
            text: "안녕하세요",
            options: unim::config::VoiceModelOptions::default(),
        };
        run(
            Box::new(link),
            Box::new(host),
            &rx,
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
