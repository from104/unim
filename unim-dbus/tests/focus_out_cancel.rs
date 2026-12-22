//! 포커스 이탈 정리 순서 시험 (Wayland 프런트엔드 경로).
//!
//! `unim-wayland` 은 입력란을 떠날 때 `CancelHanja` → `CancelSpecialChar` → `FocusOut` 순으로
//! 부른다. 특수문자 모드가 아닐 때 `CancelSpecialChar` 가 조합 글자를 지워 `FocusOut` 이 빈
//! 확정을 돌려주던 결함(KWin·Sway 에서 조합 중 창을 옮기면 글자가 사라짐)을 고정한다.
//! 하네스는 `external_commit.rs` 와 같다.

use std::sync::OnceLock;
use tokio::net::UnixStream;
use tokio::sync::mpsc;
use unim::config::Config;
use unim_dbus::engine_worker::spawn_engine_worker;
use unim_dbus::service::InputMethodService;
use unim_dbus::INPUT_METHOD_PATH;
use zbus::connection::Builder;
use zbus::Message;

const IM_IFACE: &str = "org.atit.unim.InputMethod";
const IC_IFACE: &str = "org.atit.unim.InputContext";
const READY_PATH: &str = "/org/atit/unim/test/ready";

static HOME: OnceLock<tempfile::TempDir> = OnceLock::new();

struct ObjectServerReady;

#[zbus::interface(name = "org.atit.unim.test.Ready")]
impl ObjectServerReady {}

struct Harness {
    _server: zbus::Connection,
    client: zbus::Connection,
}

async fn setup() -> zbus::Result<Harness> {
    let _ = HOME.get_or_init(|| {
        let tmp = tempfile::tempdir().expect("tempdir");
        // SAFETY: 서버와 연결을 띄우기 전에 프로세스에서 한 번만 부른다.
        unsafe { std::env::set_var("HOME", tmp.path()) };
        unsafe { std::env::set_var("XDG_CONFIG_HOME", tmp.path().join("config")) };
        unsafe { std::env::set_var("XDG_DATA_HOME", tmp.path().join("data")) };
        tmp
    });

    let (a, b) = UnixStream::pair().expect("socketpair");
    let guid = zbus::Guid::generate();
    let (server, client) = tokio::try_join!(
        async {
            Builder::unix_stream(a)
                .server(guid)?
                .p2p()
                .serve_at(READY_PATH, ObjectServerReady)?
                .build()
                .await
        },
        async { Builder::unix_stream(b).p2p().build().await },
    )?;

    let (notify_tx, _notify_rx) = mpsc::channel(16);
    let engine_tx = spawn_engine_worker(Config::default(), notify_tx);
    let svc = InputMethodService::new(Config::default(), engine_tx, server.clone());
    server.object_server().at(INPUT_METHOD_PATH, svc).await?;

    Ok(Harness { _server: server, client })
}

impl Harness {
    async fn im_call<B>(&self, member: &str, body: &B) -> zbus::Result<Message>
    where
        B: serde::Serialize + zbus::zvariant::DynamicType,
    {
        self.client
            .call_method(None::<&str>, INPUT_METHOD_PATH, Some(IM_IFACE), member, body)
            .await
    }

    async fn ic_call<B>(&self, path: &str, member: &str, body: &B) -> zbus::Result<Message>
    where
        B: serde::Serialize + zbus::zvariant::DynamicType,
    {
        self.client
            .call_method(None::<&str>, path, Some(IC_IFACE), member, body)
            .await
    }

    /// 컨텍스트를 만들고 포커스를 줘서 `last_active` 로 만든다. 한글 모드.
    async fn focused_context(&self) -> String {
        let reply = self.im_call("CreateInputContext", &("test", "w1")).await.unwrap();
        let path: String = reply.body().deserialize().unwrap();
        self.im_call("SetGlobalMode", &(true,)).await.unwrap();
        self.ic_call(&path, "FocusIn", &("w1",)).await.unwrap();
        path
    }

}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn cancel_requests_keep_composition_for_focus_out() {
    let h = setup().await.unwrap();
    let path = h.focused_context().await;
    // 두벌식 ㅎ·ㅏ·ㄴ (g·k·s) — "한" 조합 중.
    for kc in [34u32, 37, 31] {
        h.ic_call(&path, "ProcessKeyEvent", &(0u32, kc, 0u32)).await.unwrap();
    }

    let hanja: String = h.ic_call(&path, "CancelHanja", &()).await.unwrap().body().deserialize().unwrap();
    let special: String =
        h.ic_call(&path, "CancelSpecialChar", &()).await.unwrap().body().deserialize().unwrap();
    assert_eq!((hanja.as_str(), special.as_str()), ("", ""), "모드가 아니면 돌려줄 글자가 없다");

    let commit: String = h.ic_call(&path, "FocusOut", &()).await.unwrap().body().deserialize().unwrap();
    assert_eq!(commit, "한", "조합 글자는 FocusOut 이 확정해야 한다");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn cancel_special_char_still_cancels_in_special_mode() {
    let h = setup().await.unwrap();
    let path = h.focused_context().await;
    // 두벌식 ㄱ (r) 뒤 한자 키(KEY_HANJA=123) — ㄱ 에는 한자가 없어 특수문자 모드로 넘어간다.
    h.ic_call(&path, "ProcessKeyEvent", &(0u32, 19u32, 0u32)).await.unwrap();
    h.ic_call(&path, "ProcessKeyEvent", &(0u32, 123u32, 0u32)).await.unwrap();

    let special: String =
        h.ic_call(&path, "CancelSpecialChar", &()).await.unwrap().body().deserialize().unwrap();
    assert_eq!(special, "ㄱ", "특수문자 모드 취소는 원래 초성을 돌려줘야 한다");

    let commit: String = h.ic_call(&path, "FocusOut", &()).await.unwrap().body().deserialize().unwrap();
    assert_eq!(commit, "", "취소한 초성은 FocusOut 이 다시 확정하지 않는다");
}
