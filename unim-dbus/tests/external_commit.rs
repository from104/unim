//! 외부 입력원 커밋(`org.atit.unim.InputMethod.CommitExternalText`) p2p 시험.
//!
//! 음성 입력(unim-voice)이 받아쓴 글을 마지막 활성 입력 컨텍스트로 보내는 경로다.
//! 하네스는 `surrounding_word.rs` 와 같다(`ObjectServerReady` — zbus 등록 경합 회피,
//! HOME·XDG 임시 디렉터리 격리). 클라이언트 `MessageStream` 으로 시그널을 수집한다.
//!
//! 확인하는 것:
//! - 빈 텍스트·활성 컨텍스트 없음 → false, `CommitText` 없음
//! - 비밀번호 필드·FocusOut 뒤 → false, `CommitText` 없음
//! - 일반 필드 → true, `CommitText` 정확히 1회
//! - 조합 중 → 조합분 `CommitText` → 빈 preedit → 음성 `CommitText` 순서

use std::sync::OnceLock;
use std::time::Duration;
use tokio::net::UnixStream;
use tokio::sync::mpsc;
use futures_util::StreamExt;
use unim::config::Config;
use unim_dbus::engine_worker::spawn_engine_worker;
use unim_dbus::service::InputMethodService;
use unim_dbus::INPUT_METHOD_PATH;
use zbus::connection::Builder;
use zbus::message::Type;
use zbus::{Message, MessageStream};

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
    signals: MessageStream,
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

    let signals = MessageStream::from(&client);
    Ok(Harness { _server: server, client, signals })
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

    async fn commit_external(&self, text: &str) -> bool {
        let reply = self.im_call("CommitExternalText", &(text, "voice")).await.unwrap();
        reply.body().deserialize().unwrap()
    }

    /// 지금까지 도착한 시그널을 짧은 유휴 시간까지 모두 수집한다.
    async fn drain_signals(&mut self) -> Vec<Message> {
        let mut out = vec![];
        while let Ok(Some(Ok(msg))) =
            tokio::time::timeout(Duration::from_millis(300), self.signals.next()).await
        {
            if msg.message_type() == Type::Signal {
                out.push(msg);
            }
        }
        out
    }
}

fn member(m: &Message) -> String {
    m.header().member().map(std::string::ToString::to_string).unwrap_or_default()
}

/// 컨텍스트 경로로 간 시그널만 (이름, `CommitText` 본문 또는 preedit 본문) 으로 정리한다.
fn events_on(msgs: &[Message], path: &str) -> Vec<(String, String)> {
    msgs.iter()
        .filter(|m| m.header().path().is_some_and(|p| p.as_str() == path))
        .map(|m| {
            let name = member(m);
            let text = match name.as_str() {
                "CommitText" => m.body().deserialize::<(String,)>().unwrap().0,
                "UpdatePreeditText" => m.body().deserialize::<(String, u32, bool)>().unwrap().0,
                _ => String::new(),
            };
            (name, text)
        })
        .collect()
}

fn commits(msgs: &[Message]) -> Vec<String> {
    msgs.iter()
        .filter(|m| member(m) == "CommitText")
        .map(|m| m.body().deserialize::<(String,)>().unwrap().0)
        .collect()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn no_active_context_returns_false() {
    let mut h = setup().await.unwrap();
    assert!(!h.commit_external("안녕하세요").await);
    assert_eq!(commits(&h.drain_signals().await), [] as [std::string::String; 0]);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn empty_text_returns_false() {
    let mut h = setup().await.unwrap();
    let _path = h.focused_context().await;
    h.drain_signals().await;
    assert!(!h.commit_external("").await);
    assert_eq!(commits(&h.drain_signals().await), [] as [std::string::String; 0]);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn normal_field_commits_once() {
    let mut h = setup().await.unwrap();
    let path = h.focused_context().await;
    h.drain_signals().await;

    assert!(h.commit_external("안녕하세요.").await);
    let msgs = h.drain_signals().await;
    assert_eq!(commits(&msgs), vec!["안녕하세요.".to_string()], "{:?}", events_on(&msgs, &path));
    // 모든 시그널이 활성 컨텍스트 경로로 갔다.
    assert!(msgs.iter().all(|m| m.header().path().is_some_and(|p| p.as_str() == path)));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn password_field_is_refused() {
    let mut h = setup().await.unwrap();
    let path = h.focused_context().await;
    h.ic_call(&path, "SetContentType", &(1u32,)).await.unwrap(); // 1 = Password
    h.drain_signals().await;

    assert!(!h.commit_external("비밀번호에 들어가면 안 됨").await);
    let msgs = h.drain_signals().await;
    assert!(commits(&msgs).is_empty(), "{:?}", events_on(&msgs, &path));

    // 일반 필드로 돌아오면 다시 커밋된다.
    h.ic_call(&path, "SetContentType", &(0u32,)).await.unwrap();
    h.drain_signals().await;
    assert!(h.commit_external("이제 됨").await);
    assert_eq!(commits(&h.drain_signals().await), vec!["이제 됨".to_string()]);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn composing_syllable_is_flushed_first() {
    let mut h = setup().await.unwrap();
    let path = h.focused_context().await;
    // 두벌식 ㅎ·ㅏ·ㄴ (g·k·s) — "한" 조합 중.
    for kc in [34u32, 37, 31] {
        h.ic_call(&path, "ProcessKeyEvent", &(0u32, kc, 0u32)).await.unwrap();
    }
    h.drain_signals().await;

    assert!(h.commit_external(" 음성").await);
    let ev = events_on(&h.drain_signals().await, &path);
    // 조합 글자와 외부 글자를 **한 번에** 확정한다 — 둘로 나누면 XIM(libX11)이 읽지 않은 확정을
    // 거꾸로 쌓아 " 음성한" 이 된다. 조합창 비우기는 그 뒤.
    let commit = ev.iter().position(|e| e == &("CommitText".into(), "한 음성".into()));
    let preedit_clear = ev.iter().position(|e| e == &("UpdatePreeditText".into(), String::new()));
    match (commit, preedit_clear) {
        (Some(a), Some(b)) => assert!(a < b, "순서 위반: {ev:?}"),
        _ => panic!("필요한 시그널 누락: {ev:?}"),
    }
    assert_eq!(ev.iter().filter(|e| e.0 == "CommitText").count(), 1, "{ev:?}");
}

/// `FocusOut` 뒤(UNIM 을 쓰지 않는 창으로 옮김)에는 `last_active` 가 남아 있어도 커밋하지 않는다.
/// 다시 `FocusIn` 하면 커밋된다.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn focused_out_context_is_refused() {
    let mut h = setup().await.unwrap();
    let path = h.focused_context().await;
    h.ic_call(&path, "FocusOut", &()).await.unwrap();
    h.drain_signals().await;

    assert!(!h.commit_external("직전 창으로 새면 안 됨").await);
    assert_eq!(commits(&h.drain_signals().await), [] as [std::string::String; 0]);

    h.ic_call(&path, "FocusIn", &("w1",)).await.unwrap();
    h.drain_signals().await;
    assert!(h.commit_external("돌아옴").await);
    assert_eq!(commits(&h.drain_signals().await), vec!["돌아옴".to_string()]);
}

impl Harness {
    async fn new_context(&self, window: &str) -> String {
        let reply = self.im_call("CreateInputContext", &("test", window)).await.unwrap();
        reply.body().deserialize().unwrap()
    }
}

fn commits_on(msgs: &[Message], path: &str) -> Vec<String> {
    events_on(msgs, path)
        .into_iter()
        .filter(|(n, _)| n == "CommitText")
        .map(|(_, t)| t)
        .collect()
}

/// 두 컨텍스트: A·B 차례로 `FocusIn` 후 A 만 `FocusOut` — 대상(`last_active` = B)은 커밋된다.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn other_context_focus_out_does_not_block() {
    let mut h = setup().await.unwrap();
    let a = h.new_context("wa").await;
    let b = h.new_context("wb").await;
    h.ic_call(&a, "FocusIn", &("wa",)).await.unwrap();
    h.ic_call(&b, "FocusIn", &("wb",)).await.unwrap();
    h.ic_call(&a, "FocusOut", &()).await.unwrap();
    h.drain_signals().await;

    assert!(h.commit_external("비로").await);
    let msgs = h.drain_signals().await;
    assert_eq!(commits_on(&msgs, &b), vec!["비로".to_string()]);
    assert_eq!(commits_on(&msgs, &a), [] as [std::string::String; 0]);
}

/// GNOME 확장 + 앱 IM 모듈처럼 두 컨텍스트가 함께 포커스를 가진 상태에서 `ReportCursorRect` 로
/// `last_active` 가 먼저 `FocusIn` 한 쪽(A)으로 바뀌어도 커밋된다.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn both_focused_cursor_rect_retarget_commits() {
    let mut h = setup().await.unwrap();
    let a = h.new_context("wa").await;
    let b = h.new_context("wb").await;
    h.ic_call(&a, "FocusIn", &("wa",)).await.unwrap();
    h.ic_call(&b, "FocusIn", &("wb",)).await.unwrap();
    h.ic_call(&a, "ReportCursorRect", &(10i32, 20i32, 1i32, 16i32)).await.unwrap();
    h.drain_signals().await;

    assert!(h.commit_external("에이로").await);
    let msgs = h.drain_signals().await;
    assert_eq!(commits_on(&msgs, &a), vec!["에이로".to_string()]);
    assert_eq!(commits_on(&msgs, &b), [] as [std::string::String; 0]);
}

/// GTK4 실측(L3): 포커스 없는 입력칸도 `ReportCursorRect` 를 보내 `last_active` 를 덮어쓴다.
/// 그때는 지금 포커스 중인(마지막 `FocusIn`) 컨텍스트로 커밋한다.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn unfocused_cursor_rect_falls_back_to_focused_context() {
    let mut h = setup().await.unwrap();
    let a = h.new_context("wa").await;
    let b = h.new_context("wb").await;
    h.ic_call(&a, "FocusIn", &("wa",)).await.unwrap();
    h.ic_call(&b, "ReportCursorRect", &(10i32, 20i32, 1i32, 16i32)).await.unwrap(); // B 는 포커스 없음
    h.drain_signals().await;

    assert!(h.commit_external("포커스 칸으로").await);
    let msgs = h.drain_signals().await;
    assert_eq!(commits_on(&msgs, &a), vec!["포커스 칸으로".to_string()]);
    assert_eq!(commits_on(&msgs, &b), [] as [std::string::String; 0]);
}
