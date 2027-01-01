//! p2p 시험 공용 하네스 — 버스 데몬 없이 `UnixStream::pair()` 로 서버와 클라이언트를 잇는다.

use futures_util::StreamExt;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;
use tokio::net::UnixStream;
use tokio::sync::mpsc;
use unim::config::Config;
use unim_dbus::INPUT_METHOD_PATH;
use unim_dbus::context_registry::ContextRegistry;
use unim_dbus::engine_worker::{TestClock, spawn_engine_worker_with_clock};
use unim_dbus::service::{EngineRequest, InputMethodService};
use zbus::connection::Builder;
use zbus::message::{Message, Type};
use zbus::{Connection, MessageStream};

pub const IM_IFACE: &str = "org.atit.unim.InputMethod";
pub const IC_IFACE: &str = "org.atit.unim.InputContext";

/// 서버 연결을 `Builder::serve_at` 으로 만들기 위한 빈 인터페이스.
///
/// zbus 의 `Connection::object_server()` 는 수신 구독(`add_match`)이 끝나기를 기다리지 않아, 그 사이
/// 도착한 첫 `CreateInputContext` 가 응답 없이 버려지고 시험이 영원히 멈춘다. `Builder` 는 인터페이스가
/// 하나라도 있으면 구독 완료를 기다린 뒤 소켓 읽기를 시작한다.
struct ObjectServerReady;

#[zbus::interface(name = "org.atit.unim.test.Ready")]
impl ObjectServerReady {}

/// 호스트의 `~/.config/unim` 에 닿지 않도록 HOME·XDG 를 임시 디렉터리로 돌린다(프로세스에서 한 번).
pub fn isolate_home() {
    static HOME: OnceLock<tempfile::TempDir> = OnceLock::new();
    HOME.get_or_init(|| {
        let tmp = tempfile::tempdir().expect("tempdir");
        // SAFETY: 서버와 연결을 띄우기 전에 프로세스에서 한 번만 부른다.
        unsafe { std::env::set_var("HOME", tmp.path()) };
        unsafe { std::env::set_var("XDG_CONFIG_HOME", tmp.path().join("config")) };
        unsafe { std::env::set_var("XDG_DATA_HOME", tmp.path().join("data")) };
        tmp
    });
}

pub struct P2p {
    pub server: Connection,
    pub client: Connection,
    pub engine_tx: mpsc::Sender<EngineRequest>,
    pub registry: ContextRegistry,
    pub last_active: Arc<Mutex<Option<String>>>,
}

impl P2p {
    pub async fn new(config: Config, clock: Option<Arc<TestClock>>) -> zbus::Result<Self> {
        isolate_home();
        let (a, b) = UnixStream::pair().expect("socketpair");
        let guid = zbus::Guid::generate();
        let (server, client) = tokio::try_join!(
            async {
                Builder::unix_stream(a)
                    .server(guid)?
                    .p2p()
                    .serve_at("/org/atit/unim/test/ready", ObjectServerReady)?
                    .build()
                    .await
            },
            async { Builder::unix_stream(b).p2p().build().await },
        )?;
        let (notify_tx, _notify_rx) = mpsc::channel(16);
        let engine_tx = spawn_engine_worker_with_clock(config.clone(), notify_tx, clock.clone());
        let mut svc = InputMethodService::new(config, engine_tx.clone(), server.clone());
        if let Some(c) = clock {
            svc = svc.with_test_clock(c);
        }
        let registry = svc.context_registry();
        let last_active = svc.last_active_input_context_path();
        server.object_server().at(INPUT_METHOD_PATH, svc).await?;
        Ok(Self { server, client, engine_tx, registry, last_active })
    }

    pub async fn im_call<B>(&self, member: &str, body: &B) -> zbus::Result<Message>
    where
        B: serde::Serialize + zbus::zvariant::DynamicType,
    {
        self.client.call_method(None::<&str>, INPUT_METHOD_PATH, Some(IM_IFACE), member, body).await
    }

    pub async fn ic_call<B>(&self, path: &str, member: &str, body: &B) -> zbus::Result<Message>
    where
        B: serde::Serialize + zbus::zvariant::DynamicType,
    {
        self.client.call_method(None::<&str>, path, Some(IC_IFACE), member, body).await
    }

    pub async fn create_context(&self) -> zbus::Result<String> {
        self.im_call("CreateInputContext", &("test", "w1")).await?.body().deserialize()
    }

    /// 컨텍스트를 만들고 포커스를 줘서 `last_active` 로 만든다. 한글 모드.
    pub async fn focused_context(&self) -> String {
        let path = self.create_context().await.unwrap();
        self.im_call("SetGlobalMode", &(true,)).await.unwrap();
        self.ic_call(&path, "FocusIn", &("w1",)).await.unwrap();
        path
    }

    /// 반환: (consumed, preedit, commit)
    pub async fn process_key(&self, path: &str, keycode: u32) -> zbus::Result<(bool, String, String)> {
        self.process_key_with(path, keycode, 0).await
    }

    /// 수정자 비트(X11 마스크)와 함께 누른다.
    pub async fn process_key_with(
        &self,
        path: &str,
        keycode: u32,
        mask: u32,
    ) -> zbus::Result<(bool, String, String)> {
        self.ic_call(path, "ProcessKeyEvent", &(0u32, keycode, mask)).await?.body().deserialize()
    }

    /// 키를 차례로 누르고, 마지막 키의 응답을 돌려준다.
    pub async fn type_keys(&self, path: &str, keys: &[u32]) -> (bool, String, String) {
        let mut last = (false, String::new(), String::new());
        for &k in keys {
            last = self.process_key(path, k).await.expect("ProcessKeyEvent");
        }
        last
    }
}

pub fn member(m: &Message) -> String {
    m.header().member().map(std::string::ToString::to_string).unwrap_or_default()
}

/// 지금까지 도착한 시그널을 짧은 유휴 시간까지 모두 수집한다.
pub async fn drain(stream: &mut MessageStream) -> Vec<Message> {
    let mut out = vec![];
    while let Ok(Some(Ok(msg))) = tokio::time::timeout(Duration::from_millis(300), stream.next()).await {
        if msg.message_type() == Type::Signal {
            out.push(msg);
        }
    }
    out
}

/// 도착한 `AutoTypefixApply(지울 수, 확정문, preedit)` 를 모두 모은다.
pub async fn atf_signals(stream: &mut MessageStream) -> Vec<(u32, String, String)> {
    let msgs = drain(stream).await;
    msgs.iter()
        .filter(|m| member(m) == "AutoTypefixApply")
        .map(|m| m.body().deserialize().expect("AutoTypefixApply 본문"))
        .collect()
}
