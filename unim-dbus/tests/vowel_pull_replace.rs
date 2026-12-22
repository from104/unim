//! 순아래 두벌식 모음 끌어오기의 음절 모드 교체 p2p 시험.
//!
//! 기본 음절 모드에서는 앞 음절이 이미 앱에 확정돼 있어, 끌어오기는
//! `AutoTypefixApply(지울 수, 확정문, preedit)` 로 앞 글자를 고친다(한자 단어 교체와 같은 통로).
//! 응답은 preedit "" · 확정 없음이고 시그널이 화면을 바꾼다. `atf_boundary.rs` 와 같은 하네스.

use futures_util::StreamExt;
use std::sync::OnceLock;
use std::time::Duration;
use tokio::net::UnixStream;
use tokio::sync::mpsc;
use unim::config::{Config, InputCategory};
use unim_dbus::engine_worker::spawn_engine_worker;
use unim_dbus::service::InputMethodService;
use unim_dbus::INPUT_METHOD_PATH;
use zbus::connection::Builder;
use zbus::message::{Message, Type};
use zbus::MessageStream;

const IM_IFACE: &str = "org.atit.unim.InputMethod";
const IC_IFACE: &str = "org.atit.unim.InputContext";
const KEY_SPACE: u32 = 57;
const KEY_BS: u32 = 14;

static HOME: OnceLock<tempfile::TempDir> = OnceLock::new();

struct ObjectServerReady;

#[zbus::interface(name = "org.atit.unim.test.Ready")]
impl ObjectServerReady {}

const READY_PATH: &str = "/org/atit/unim/test/ready";

struct Harness {
    #[allow(dead_code)]
    server: zbus::Connection,
    client: zbus::Connection,
    path: String,
    signals: MessageStream,
}

async fn setup() -> zbus::Result<Harness> {
    let tmp = HOME.get_or_init(|| {
        let tmp = tempfile::tempdir().expect("tempdir");
        // SAFETY: 서버와 연결을 띄우기 전에 프로세스에서 한 번만 부른다.
        unsafe { std::env::set_var("HOME", tmp.path()) };
        unsafe { std::env::set_var("XDG_CONFIG_HOME", tmp.path().join("config")) };
        unsafe { std::env::set_var("XDG_DATA_HOME", tmp.path().join("data")) };
        tmp
    });
    let _ = tmp;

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

    let mut config = Config::default();
    config.engine.default_category = InputCategory::Korean;
    config.engine.korean.layout = "ko_2bul_noshift".into();
    let (notify_tx, _notify_rx) = mpsc::channel(16);
    let engine_tx = spawn_engine_worker(config.clone(), notify_tx);
    let svc = InputMethodService::new(config, engine_tx, server.clone());
    server.object_server().at(INPUT_METHOD_PATH, svc).await?;

    let signals = MessageStream::from(&client);
    let reply = client
        .call_method(
            None::<&str>,
            INPUT_METHOD_PATH,
            Some(IM_IFACE),
            "CreateInputContext",
            &("test", "w1"),
        )
        .await?;
    let path: String = reply.body().deserialize()?;
    Ok(Harness { server, client, path, signals })
}

impl Harness {
    /// 반환: (consumed, preedit, commit)
    async fn process_key(&self, keycode: u32) -> zbus::Result<(bool, String, String)> {
        let reply = self
            .client
            .call_method(
                None::<&str>,
                self.path.as_str(),
                Some(IC_IFACE),
                "ProcessKeyEvent",
                &(0u32, keycode, 0u32),
            )
            .await?;
        reply.body().deserialize()
    }

    /// 키를 차례로 누르고, 마지막 키의 응답을 돌려준다. (consumed, preedit, commit)
    async fn type_keys(&self, keys: &[u32]) -> (bool, String, String) {
        let mut last = (false, String::new(), String::new());
        for &k in keys {
            last = self.process_key(k).await.expect("ProcessKeyEvent");
        }
        last
    }

    /// 도착하는 `AutoTypefixApply` 를 유휴 시간까지 모두 모은다.
    async fn atf_signals(&mut self) -> Vec<(u32, String, String)> {
        let mut out = vec![];
        while let Ok(Some(Ok(msg))) =
            tokio::time::timeout(Duration::from_millis(300), self.signals.next()).await
        {
            if msg.message_type() == Type::Signal
                && msg.header().member().map(zbus::names::MemberName::as_str) == Some("AutoTypefixApply")
            {
                let m: &Message = &msg;
                out.push(m.body().deserialize().expect("AutoTypefixApply 본문"));
            }
        }
        out
    }
}

// evdev 키코드
const G: u32 = 34;
const K: u32 = 37;
const R: u32 = 19;
const Y: u32 = 21;
const H: u32 = 35;
const E: u32 = 18;
const L: u32 = 38;
const O: u32 = 24;

/// ㅎㅏㄱㄱㅛㅛ: 확정된 "학" 을 지우고 "하" + preedit "꾜". ⌫ 는 "학" + "교" 로 되돌린다.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn pull_replaces_committed_syllable_and_backspace_undoes() {
    let mut h = setup().await.expect("setup");
    let (_, preedit, _) = h.type_keys(&[G, K, R, R, Y]).await;
    assert_eq!(preedit, "교");
    assert_eq!(h.atf_signals().await, [] as [(u32, std::string::String, std::string::String); 0]);

    let (consumed, preedit, commit) = h.process_key(Y).await.expect("Y");
    assert!(consumed);
    assert_eq!((preedit.as_str(), commit.as_str()), ("", ""), "화면은 시그널이 바꾼다");
    assert_eq!(h.atf_signals().await, vec![(1, "하".to_string(), "꾜".to_string())]);

    h.process_key(KEY_BS).await.expect("BS");
    assert_eq!(h.atf_signals().await, vec![(1, "학".to_string(), "교".to_string())]);
}

/// 끌어온 뒤 바로 이어 친 키는 평소대로 처리되고, 역방향 ATF 가 끌기 전 글자까지 지우지 않는다.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn pull_then_reverse_atf_does_not_reach_replaced_text() {
    let mut h = setup().await.expect("setup");
    h.type_keys(&[G, K, R, R, Y, Y]).await;
    assert_eq!(h.atf_signals().await.len(), 1);
    // 한글 모드에서 hello 를 친다(ㅗㄷㅣㅣㅐ). 역방향 교정이 나와도 끌어오기 전 글자는 못 지운다.
    h.type_keys(&[KEY_SPACE, H, E, L, L, O, KEY_SPACE]).await;
    let sigs = h.atf_signals().await;
    for (del, _, _) in &sigs {
        assert!(*del <= 5, "끌어오기 앞 글자까지 지우면 안 된다: {sigs:?}");
    }

    // 띄우지 않고 바로 이어 쳐도 같다.
    let mut h = setup().await.expect("setup");
    h.type_keys(&[G, K, R, R, Y, Y]).await;
    assert_eq!(h.atf_signals().await.len(), 1);
    h.type_keys(&[H, E, L, L, O, KEY_SPACE]).await;
    let sigs = h.atf_signals().await;
    for (del, _, _) in &sigs {
        assert!(*del <= 5, "끌어오기 앞 글자까지 지우면 안 된다: {sigs:?}");
    }
}
