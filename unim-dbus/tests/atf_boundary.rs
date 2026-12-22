//! 순방향 `AutoTypeFix` 의 단어 경계(Space) 판정 p2p 시험.
//!
//! 영어 단어의 앞부분과 겹치는 오타(thro=소개·antl=무시·rheo=고대)는 글자 키 판정이 다음 키를
//! 기다리느라 교정하지 못하므로, 경계 키(Space)에서 대기 없이 한 번 더 판정한다. 교정은
//! `AutoTypefixApply(delete, commit, preedit)` 시그널로 나가며, 공백은 교정 단어 뒤에 붙어 한 번에
//! 확정되어야 한다(공백이 먼저 앱에 닿아 삭제에 휘말리지 않게). `surrounding_word.rs` 와 같은 하네스.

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
const KEY_ENTER: u32 = 28;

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
    config.engine.default_category = InputCategory::English;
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
const T: u32 = 20;
const H: u32 = 35;
const R: u32 = 19;
const O: u32 = 24;
const A: u32 = 30;
const N: u32 = 49;
const L: u32 = 38;
const E: u32 = 18;
const K: u32 = 37;

/// thro=소개: 글자 키에서는 기다리다가 Space 에서 한 번에 교정 — 공백은 교정 단어 뒤에 붙는다.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn thro_is_corrected_at_space_with_trailing_space() {
    let mut h = setup().await.expect("setup");
    let (_, _, commit) = h.type_keys(&[T, H, R, O]).await;
    assert_eq!(commit, "o", "마지막 글자는 영문으로 확정(아직 교정 없음)");
    assert!(h.atf_signals().await.is_empty(), "글자 키 판정은 영어 단어 앞부분이라 기다린다");

    let (consumed, preedit, commit) = h.process_key(KEY_SPACE).await.expect("space");
    assert!(consumed, "경계 키는 소비된다");
    assert_eq!(commit, "", "공백은 교정 시그널에 실려 나가므로 응답에서는 억제");
    assert_eq!(preedit, "");
    let sigs = h.atf_signals().await;
    assert_eq!(sigs, vec![(4, "소개 ".to_string(), String::new())]);

    // 교정 뒤 한글 모드 — 이어 치면 한글.
    let (_, preedit, _) = h.type_keys(&[K]).await;
    assert_eq!(preedit, "ㅏ");
}

/// antl=무시 도 같은 방식으로 교정된다.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn antl_is_corrected_at_space() {
    let mut h = setup().await.expect("setup");
    h.type_keys(&[A, N, T, L]).await;
    assert_eq!(h.atf_signals().await, [] as [(u32, std::string::String, std::string::String); 0]);
    h.process_key(KEY_SPACE).await.expect("space");
    assert_eq!(h.atf_signals().await, vec![(4, "무시 ".to_string(), String::new())]);
}

/// 완전한 영어 단어·한 음절은 경계에서도 그대로 — 공백은 평소처럼 확정된다.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn real_words_are_left_alone_at_space() {
    let mut h = setup().await.expect("setup");
    // "the"(T,H,E) — 사전에 있는 완전한 영어 단어
    h.type_keys(&[T, H, E]).await;
    let (consumed, _, commit) = h.process_key(KEY_SPACE).await.expect("space");
    assert!(consumed);
    assert_eq!(commit, " ");
    assert_eq!(h.atf_signals().await, [] as [(u32, std::string::String, std::string::String); 0]);
}

/// Enter 는 소비되지 않고 앱으로 전달되는 키라 경계 교정 대상이 아니다(버퍼만 비운다).
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn enter_is_not_a_correction_boundary() {
    let mut h = setup().await.expect("setup");
    h.type_keys(&[T, H, R, O]).await;
    let (consumed, _, _) = h.process_key(KEY_ENTER).await.expect("enter");
    assert!(!consumed, "Enter 는 앱으로 통과");
    assert_eq!(h.atf_signals().await, [] as [(u32, std::string::String, std::string::String); 0]);
}
