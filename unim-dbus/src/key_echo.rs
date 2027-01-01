//! 화면 키보드와 숫자패드 팝업에 「이 글쇠가 눌렸다」를 알린다. 창이 떠 있는 동안 제자리에 비추는 데만 쓴다.
//!
//! 글쇠를 새로 엿듣지 않는다. 입력기가 이미 받은 글쇠의 번호를 두 창의 연결에만(유니캐스트) 넘기며, 이름을 쥔
//! 진짜 `unim-osk` 인지 데몬이 확인한다. 비밀번호·PIN 칸의 글쇠는 넘기지 않는다. 기록도 남기지 않는다.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, OnceLock, PoisonError};
use std::time::{Duration, Instant};

use tokio::sync::mpsc;
use zbus::Connection;
use zbus::names::{BusName, OwnedUniqueName, UniqueName};

use crate::service::popup_trust::is_unim_program;

/// 이 이름을 쥔 연결만 받을 수 있다.
const ALLOWED: [&str; 2] = ["org.atit.unim.ScreenKeyboard", "org.atit.unim.KeypadPopup"];
/// 받는 쪽은 이보다 자주 다시 부탁한다. 죽은 창에 계속 보내지 않게 한다.
const LEASE: Duration = Duration::from_secs(10);

/// 받는 쪽이 있는가. 없을 때 글쇠마다 드는 비용은 이것을 읽는 것뿐이다.
static WATCHED: AtomicBool = AtomicBool::new(false);
static WATCHERS: Mutex<Vec<(OwnedUniqueName, Instant)>> = Mutex::new(Vec::new());
static QUEUE: OnceLock<mpsc::Sender<(u32, u32)>> = OnceLock::new();

/// 받기 시작하거나 그만둔다. 허락되지 않은 연결이면 거짓.
pub async fn watch(conn: &Connection, who: UniqueName<'_>, on: bool) -> bool {
    if on && !may_watch(conn, &who).await {
        return false;
    }
    let mut list = WATCHERS.lock().unwrap_or_else(PoisonError::into_inner);
    list.retain(|(n, _)| *n != who);
    if on {
        list.push((who.to_owned().into(), Instant::now() + LEASE));
        QUEUE.get_or_init(|| start(conn.clone()));
    }
    WATCHED.store(!list.is_empty(), Ordering::Relaxed);
    true
}

async fn may_watch(conn: &Connection, who: &UniqueName<'_>) -> bool {
    for name in ALLOWED {
        if is_unim_program(conn, who, name, "unim-osk").await {
            return true;
        }
    }
    false
}

/// 글쇠 하나를 넘긴다. 키 처리를 막지 않으며, 밀리면 버린다.
pub fn note(keycode: u32, state: u32) {
    if WATCHED.load(Ordering::Relaxed)
        && let Some(queue) = QUEUE.get()
    {
        let _ = queue.try_send((keycode, state));
    }
}

fn start(conn: Connection) -> mpsc::Sender<(u32, u32)> {
    let (tx, mut rx) = mpsc::channel(32);
    tokio::spawn(async move {
        while let Some(key) = rx.recv().await {
            for who in live(Instant::now()) {
                let _ = conn
                    .emit_signal(
                        Some(BusName::from(who)),
                        crate::INPUT_METHOD_PATH,
                        "org.atit.unim.InputMethod",
                        "KeyPressed",
                        &key,
                    )
                    .await;
            }
        }
    });
    tx
}

/// 아직 받고 있는 연결들.
fn live(now: Instant) -> Vec<OwnedUniqueName> {
    let mut list = WATCHERS.lock().unwrap_or_else(PoisonError::into_inner);
    list.retain(|(_, until)| now < *until);
    WATCHED.store(!list.is_empty(), Ordering::Relaxed);
    list.iter().map(|(n, _)| n.clone()).collect()
}
