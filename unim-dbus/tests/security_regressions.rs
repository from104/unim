//! 보안 점검(2026-12-15) 회귀 시험.
//!
//! A1: 범위를 벗어난 surrounding 커서·앵커를 받은 뒤 `RegisterUserDictFromSelection` 을
//! 부르면 엔진 워커가 문자 배열을 범위 밖으로 잘라 panic 했다. 배포 빌드는
//! `panic = "abort"` 라 세션 버스의 아무 프로세스나 데몬을 죽일 수 있었다.
//! 시험 빌드는 unwind 라 워커 스레드만 죽으므로, 뒤따르는 호출이 제때 답하는지로 판정한다.

use std::time::Duration;

use tokio::net::UnixStream;
use tokio::sync::mpsc;
use unim::config::Config;
use unim_dbus::engine_worker::spawn_engine_worker;
use unim_dbus::service::InputMethodService;
use unim_dbus::INPUT_METHOD_PATH;
use zbus::connection::Builder;

struct ObjectServerReady;

#[zbus::interface(name = "org.atit.unim.test.Ready")]
impl ObjectServerReady {}

const READY_PATH: &str = "/org/atit/unim/test/ready";
const IM_IFACE: &str = "org.atit.unim.InputMethod";
const IC_IFACE: &str = "org.atit.unim.InputContext";

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn out_of_range_selection_does_not_kill_engine_worker() -> zbus::Result<()> {
    let tmp = tempfile::tempdir().expect("tempdir");
    // SAFETY: 서버와 연결을 띄우기 전에 프로세스에서 한 번만 부른다.
    unsafe { std::env::set_var("HOME", tmp.path()) };
    unsafe { std::env::set_var("XDG_CONFIG_HOME", tmp.path().join("config")) };
    unsafe { std::env::set_var("XDG_DATA_HOME", tmp.path().join("data")) };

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

    client
        .call_method(None::<&str>, path.as_str(), Some(IC_IFACE), "FocusIn", &("w1",))
        .await?;
    // 글은 3자인데 커서·앵커는 100·101 — 문자 범위를 벗어난 선택.
    client
        .call_method(
            None::<&str>,
            path.as_str(),
            Some(IC_IFACE),
            "SetSurroundingText",
            &("abc", 100u32, 101u32),
        )
        .await?;

    let word: String = tokio::time::timeout(
        Duration::from_secs(5),
        client.call_method(
            None::<&str>,
            INPUT_METHOD_PATH,
            Some(IM_IFACE),
            "RegisterUserDictFromSelection",
            &(),
        ),
    )
    .await
    .expect("RegisterUserDictFromSelection 이 답하지 않음")?
    .body()
    .deserialize()?;
    assert!(word.is_empty(), "범위 밖 선택에서 단어가 나옴: {word:?}");

    // 워커가 살아 있으면 다음 요청도 제때 답한다.
    tokio::time::timeout(
        Duration::from_secs(5),
        client.call_method(None::<&str>, path.as_str(), Some(IC_IFACE), "Reset", &()),
    )
    .await
    .expect("엔진 워커가 죽어 Reset 이 답하지 않음")?;
    Ok(())
}
