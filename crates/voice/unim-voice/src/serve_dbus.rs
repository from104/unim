//! D-Bus 전송 — 서비스 `org.atit.unim.Voice`. 상태 기계(`serve.rs`)에 [`VoiceLink`] 로 붙는다.
//!
//! 이름·오브젝트 경로·메서드(`Toggle`·`Start`·`Stop`·`Cancel`·`Quit`)·시그널(`StateChanged`·`Result`·
//! `Unrecognized`·`Level`·`ModelMissing`)·프로퍼티 `State` 는 상태 기계를 나누기 전과 같다.
//! 이름은 먼저 잡고 모델은 그 뒤에 올린다(자세한 까닭은 `serve.rs` 머리말).

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Sender};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use zbus::object_server::SignalEmitter;
use zbus::interface;

use crate::serve::{self, Cmd, Msg, ServeOptions, SystemHost, VoiceLink, VoiceState};

pub const BUS_NAME: &str = "org.atit.unim.Voice";
pub const OBJECT_PATH: &str = "/org/atit/unim/Voice";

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
        // 버림 플래그는 여기서 세우지 않는다 — 먼저 와 있던 알림이 그것을 Cancel 로 보고 끝 신호음을 낸다.
        // 상태 기계는 인식을 기다리지 않으니 Quit 을 곧 보고 거기서 세운다.
        self.send(Cmd::Quit);
    }

    /// `loading` · `idle` · `listening` · `processing`
    #[zbus(property)]
    fn state(&self) -> String {
        self.state.lock().map_or("idle", |s| s.as_str()).to_string()
    }

    #[zbus(signal, name = "StateChanged")]
    async fn notify_state(ctxt: &SignalEmitter<'_>, state: &str) -> zbus::Result<()>;

    /// 인식한 글과 실제로 입력됐는지(`false`: 데몬 거부 — 포커스된 입력칸 없음·비밀번호 칸 등).
    #[zbus(signal, name = "Result")]
    async fn notify_result(ctxt: &SignalEmitter<'_>, text: &str, committed: bool) -> zbus::Result<()>;

    /// 말은 들었는데 알아듣지 못해 입력하지 않음 — 막대가 "다시 말해 주세요"를 보인다.
    /// 소리 게이트·알려진 무음 환각으로 버린 구간에는 보내지 않는다(조용히 버린다).
    #[zbus(signal, name = "Unrecognized")]
    async fn notify_unrecognized(ctxt: &SignalEmitter<'_>) -> zbus::Result<()>;

    /// 듣는 중 마이크 소리 크기(0~1, 약 0.1초마다)와 말로 보고 있는지 — 막대의 소리 막대용.
    #[zbus(signal, name = "Level")]
    async fn notify_level(ctxt: &SignalEmitter<'_>, level: f64, speaking: bool) -> zbus::Result<()>;

    /// 켜 달라고 했는데 인식 모델 파일이 없다 — 막대가 "모델 없음"과 설정 안내를 보인다.
    #[zbus(signal, name = "ModelMissing")]
    async fn notify_model_missing(ctxt: &SignalEmitter<'_>) -> zbus::Result<()>;
}

/// 상태 기계의 알림을 D-Bus 시그널로, 커밋을 데몬의 `CommitExternalText` 로 옮긴다.
struct DbusLink {
    rt: Arc<tokio::runtime::Runtime>,
    ctxt: SignalEmitter<'static>,
    state: Arc<Mutex<VoiceState>>,
    client: Mutex<Option<unim_dbus::client::UnimClient>>,
}

impl VoiceLink for DbusLink {
    fn state(&self, s: VoiceState) {
        if let Ok(mut cur) = self.state.lock() {
            *cur = s;
        }
        if let Err(e) = self.rt.block_on(VoiceIface::notify_state(&self.ctxt, s.as_str())) {
            eprintln!("unim-voice: StateChanged 발신 실패: {e}");
        }
    }

    fn level(&self, level: f64, speaking: bool) {
        let _ = self.rt.block_on(VoiceIface::notify_level(&self.ctxt, level, speaking));
    }

    fn result(&self, text: &str, committed: bool) {
        let _ = self.rt.block_on(VoiceIface::notify_result(&self.ctxt, text, committed));
    }

    fn unrecognized(&self) {
        let _ = self.rt.block_on(VoiceIface::notify_unrecognized(&self.ctxt));
    }

    fn model_missing(&self) {
        let _ = self.rt.block_on(VoiceIface::notify_model_missing(&self.ctxt));
    }

    fn commit(&self, text: &str) -> Result<bool, String> {
        let mut slot = self.client.lock().map_err(|_| "클라이언트 잠금 실패".to_string())?;
        if slot.is_none() {
            let c = self
                .rt
                .block_on(unim_dbus::client::UnimClient::connect())
                .map_err(|e| format!("데몬에 연결하지 못함: {e}"))?;
            *slot = Some(c);
        }
        let client = slot.as_ref().expect("방금 채움");
        let r = self.rt.block_on(async {
            let im = client.input_method().await?;
            im.commit_external_text(text, "voice").await
        });
        r.map_err(|e| {
            // 연결이 끊겼을 수 있으니 다음엔 다시 붙는다.
            *slot = None;
            format!("CommitExternalText 실패: {e}")
        })
    }
}

/// 연결이 끊긴 뒤 상태 기계가 스스로 끝나기를 기다리는 최대 시간.
const QUIT_GRACE: Duration = Duration::from_secs(30);

/// D-Bus 연결이 끊기면 서비스를 끝낸다. 음성 서비스는 부를 때 버스가 띄우므로 스스로 다시 시작하지 않는다 —
/// 끝나서 버스 이름을 놓기만 하면 다음 음성 단축키가 새 프로세스를 띄운다.
fn spawn_bus_watch(rt: &tokio::runtime::Runtime, conn: zbus::Connection, tx: mpsc::Sender<Msg>) {
    rt.spawn(async move {
        conn.closed().await;
        eprintln!("unim-voice: D-Bus 연결이 끊겨 끝냅니다");
        // 듣던 말은 버리지 않는다: 먼저 끄면 남은 구간을 확정한 뒤 끝난다(확정은 따로 연 연결로 간다).
        let _ = tx.send(Msg::Cmd(Cmd::Stop));
        let _ = tx.send(Msg::Cmd(Cmd::Quit));
        tokio::time::sleep(QUIT_GRACE).await;
        std::process::exit(1);
    });
}

pub fn run(opts: ServeOptions) -> Result<(), String> {
    let rt = Arc::new(
        tokio::runtime::Builder::new_multi_thread()
            .worker_threads(1)
            .enable_all()
            .build()
            .map_err(|e| format!("tokio 런타임 생성 실패: {e}"))?,
    );
    let (tx, rx) = mpsc::channel::<Msg>();
    let state = Arc::new(Mutex::new(VoiceState::Loading));
    let cancel = Arc::new(AtomicBool::new(false));
    let iface = VoiceIface { tx: Mutex::new(tx.clone()), state: state.clone(), cancel: cancel.clone() };
    let conn = rt
        .block_on(async {
            zbus::connection::Builder::session()?
                .name(BUS_NAME)?
                // zbus 5 의 기본 플래그는 이름을 내주는 `AllowReplacement` 를 포함한다. 나중에 뜬 프로세스가 이름을
                // 빼앗지 못하게 뺀다.
                .allow_name_replacements(false)
                .serve_at(OBJECT_PATH, iface)?
                .build()
                .await
        })
        .map_err(|e| format!("D-Bus 이름 {BUS_NAME} 을 잡지 못함(이미 실행 중?): {e}"))?;
    let ctxt = SignalEmitter::new(&conn, OBJECT_PATH)
        .map_err(|e| format!("시그널 컨텍스트 실패: {e}"))?
        .into_owned();
    match &opts.model {
        Some(m) => eprintln!("unim-voice: {BUS_NAME} 등록, 모델 {} 로드 중…", m.display()),
        None => eprintln!("unim-voice: {BUS_NAME} 등록, 모델 파일이 없어 켤 때 다시 찾는다"),
    }
    spawn_bus_watch(&rt, conn.clone(), tx.clone());
    let link = DbusLink { rt: rt.clone(), ctxt, state, client: Mutex::new(None) };
    let r = serve::run(Box::new(link), Box::new(SystemHost), &rx, tx, cancel, opts);
    drop(conn);
    drop(rt);
    r
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc::Receiver;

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
        let cmds: Vec<String> = rx
            .try_iter()
            .map(|m| match m {
                Msg::Cmd(c) => format!("{c:?}"),
                _ => "other".into(),
            })
            .collect();
        assert_eq!(cmds, ["Toggle", "Start", "Stop", "Cancel"], "차례 보존");
    }
}
