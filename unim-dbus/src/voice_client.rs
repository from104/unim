//! 음성 입력 서비스(`org.atit.unim.Voice`) 호출 — 단축키·CLI 공용.
//!
//! 서비스는 D-Bus 활성화형이라 첫 호출에 모델을 올리느라 수 초가 걸릴 수 있다.
//! 그래서 키 처리 경로(엔진 워커)는 [`call_detached`] 로 **기다리지 않고** 별도 스레드에서
//! 호출한다. 실패(서비스 미설치 등)는 경고 로그만 남기고 삼킨다 — 키는 이미 소비됐다.

use std::sync::atomic::{AtomicBool, AtomicU8, Ordering};
use std::time::Duration;

use unim::unim_log;

/// 음성 입력 서비스 버스 이름.
pub const VOICE_BUS_NAME: &str = "org.atit.unim.Voice";
/// 음성 입력 서비스 객체 경로.
pub const VOICE_PATH: &str = "/org/atit/unim/Voice";
/// 음성 입력 서비스 인터페이스 이름.
pub const VOICE_INTERFACE: &str = "org.atit.unim.Voice";

/// 서비스가 안 떠 있을 때 활성화(모델 로딩 포함)를 기다려 줄 최대 시간.
const CALL_TIMEOUT: Duration = Duration::from_secs(30);

/// 인자 없는 메서드(`Toggle`·`Start`·`Stop`)를 세션 버스로 호출한다 (응답까지 기다림).
///
/// # Errors
///
/// 실패하면 까닭을 적은 문자열을 돌려준다.
pub async fn call(method: &str) -> Result<(), String> {
    let connection = zbus::Connection::session()
        .await
        .map_err(|e| format!("세션 버스 연결 실패: {e}"))?;
    let reply = connection.call_method(
        Some(VOICE_BUS_NAME),
        VOICE_PATH,
        Some(VOICE_INTERFACE),
        method,
        &(),
    );
    match tokio::time::timeout(CALL_TIMEOUT, reply).await {
        Ok(Ok(_)) => Ok(()),
        Ok(Err(e)) => Err(e.to_string()),
        Err(_) => Err(format!("{}초 안에 응답 없음", CALL_TIMEOUT.as_secs())),
    }
}

/// 음성 입력 서비스가 이 세션에 있는가(실행 중이거나 D-Bus 활성화 가능) — [`refresh_available`] 가 채운다.
static AVAILABLE: AtomicBool = AtomicBool::new(false);

/// 마지막으로 확인한 음성 입력 서비스 유무.
///
/// 없으면 데몬은 음성 단축키를 켜지 않는다 — 서비스가 없는 PC 에서 그 조합(기본
/// Ctrl+Shift+Insert)을 먹고 아무 일도 안 하면 앱이 키를 잃는다.
pub fn is_available() -> bool {
    AVAILABLE.load(Ordering::Relaxed)
}

/// 세션 버스에 음성 입력 서비스가 있는지 확인해 [`is_available`] 값을 갱신하고 돌려준다.
///
/// 막는 호출이다(최대 약 2초) — 엔진 워커 시작과 설정 리로드 때만 부른다. 확인에 실패하면
/// "없음"으로 본다(키를 앱에 넘기는 쪽이 안전하다).
pub fn refresh_available() -> bool {
    let found = std::thread::Builder::new()
        .name("unim-voice-probe".into())
        .spawn(|| {
            let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build().ok()?;
            runtime.block_on(async {
                tokio::time::timeout(Duration::from_secs(2), probe()).await.ok().flatten()
            })
        })
        .ok()
        .and_then(|h| h.join().ok().flatten())
        .unwrap_or(false);
    let was = AVAILABLE.swap(found, Ordering::Relaxed);
    if was != found {
        unim_log!(
            "VOICE",
            "[Voice] 음성 입력 서비스 {} — 음성 단축키 {}",
            if found { "있음" } else { "없음" },
            if found { "켬" } else { "끔(키를 앱에 넘김)" }
        );
    }
    found
}

/// 실행 중(`NameHasOwner`)이거나 활성화 가능(`ListActivatableNames`)한가.
async fn probe() -> Option<bool> {
    let connection = zbus::Connection::session().await.ok()?;
    let dbus = zbus::fdo::DBusProxy::new(&connection).await.ok()?;
    let name = zbus::names::BusName::try_from(VOICE_BUS_NAME).ok()?;
    if dbus.name_has_owner(name).await.unwrap_or(false) {
        return Some(true);
    }
    let names = dbus.list_activatable_names().await.ok()?;
    Some(names.iter().any(|n| n.as_str() == VOICE_BUS_NAME))
}

/// 음성 서비스 호출 한 건 — [`call_detached`]·[`call_detached_if_running`] 이 큐에 넣는다.
struct Job {
    method: &'static str,
    /// 서비스가 이미 떠 있을 때만 부른다(D-Bus 활성화로 새로 띄우지 않음).
    only_if_running: bool,
}

/// 호출을 **한 줄로 세워** 차례대로 보내는 전용 스레드.
///
/// 호출마다 스레드를 따로 띄우면 순서가 보장되지 않는다 — 설정 리로드의 `Quit` 과 같은 요청에서
/// 눌린 음성 단축키의 `Toggle` 이 경합해, Toggle 이 끝나가는 옛 프로세스에 닿아 버려지거나
/// 옛 설정으로 켜졌다가 Quit 에 꺼진다. 한 스레드가 차례대로 보내고, `Quit` 뒤에는 옛 프로세스가
/// 버스 이름을 놓을 때까지(최대 [`QUIT_WAIT`]) 기다렸다가 다음 호출(→ 새 설정으로 재기동)을 보낸다.
/// 사람이 누르는 빈도라 큐가 쌓일 일은 없다. 데몬 런타임·워커 스레드와는 완전히 분리된다.
fn queue() -> Option<&'static std::sync::mpsc::Sender<Job>> {
    static TX: std::sync::OnceLock<Option<std::sync::mpsc::Sender<Job>>> = std::sync::OnceLock::new();
    TX.get_or_init(|| {
        let (tx, rx) = std::sync::mpsc::channel::<Job>();
        let spawned = std::thread::Builder::new().name("unim-voice-call".into()).spawn(move || {
            let runtime = match tokio::runtime::Builder::new_current_thread().enable_all().build() {
                Ok(rt) => rt,
                Err(e) => {
                    unim_log!("VOICE", "[Voice] 런타임 생성 실패 — 음성 호출 포기: {}", e);
                    return;
                }
            };
            for job in rx {
                runtime.block_on(run_job(job));
            }
        });
        match spawned {
            Ok(_) => Some(tx),
            Err(e) => {
                unim_log!("VOICE", "[Voice] 호출 스레드 생성 실패: {}", e);
                None
            }
        }
    })
    .as_ref()
}

/// `Quit` 뒤 옛 프로세스가 버스 이름을 놓기를 기다리는 최대 시간.
const QUIT_WAIT: Duration = Duration::from_secs(3);

async fn has_owner() -> Option<bool> {
    let connection = zbus::Connection::session().await.ok()?;
    let dbus = zbus::fdo::DBusProxy::new(&connection).await.ok()?;
    let name = zbus::names::BusName::try_from(VOICE_BUS_NAME).ok()?;
    dbus.name_has_owner(name).await.ok()
}

async fn run_job(job: Job) {
    if job.only_if_running && has_owner().await != Some(true) {
        return;
    }
    match call(job.method).await {
        Ok(()) => unim_log!("VOICE", "[Voice] {} 호출 완료", job.method),
        Err(e) => {
            unim_log!(
                "VOICE",
                "[Voice] 경고: {} 호출 실패 (음성 입력 서비스 미설치·미기동?): {}",
                job.method,
                e
            );
            return;
        }
    }
    if job.method == "Quit" {
        let deadline = tokio::time::Instant::now() + QUIT_WAIT;
        while has_owner().await == Some(true) && tokio::time::Instant::now() < deadline {
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    }
}

fn enqueue(method: &'static str, only_if_running: bool) {
    if let Some(tx) = queue() {
        if tx.send(Job { method, only_if_running }).is_err() {
            unim_log!("VOICE", "[Voice] 호출 스레드가 없어 {} 호출 포기", method);
        }
    }
}

/// [`call`] 을 호출자를 막지 않고 실행한다 (fire-and-forget, 호출 순서 보존).
/// 실패는 경고 로그만 남긴다. 안 떠 있던 서비스는 D-Bus 활성화로 뜬다.
pub fn call_detached(method: &'static str) {
    enqueue(method, false);
}

/// 서비스가 **이미 떠 있을 때만** `method` 를 호출한다 (fire-and-forget, 호출 순서 보존).
///
/// 설정이 바뀌었다고 알리는 `Quit` 같은 호출이 모델을 올리는 서비스를 새로 띄우면 낭비라,
/// 큐 차례가 왔을 때 `NameHasOwner` 로 확인하고 없으면 조용히 건너뛴다. 서비스는 스스로
/// 끝나지 않고 `Quit` 도 이 큐로만 나가므로, 확인과 호출 사이에 서비스가 사라지는 경합은 없다.
pub fn call_detached_if_running(method: &'static str) {
    enqueue(method, true);
}

/// 서비스가 **이미 떠 있으면** `Quit` 을 보내고 옛 프로세스가 이름을 놓을 때까지 기다린다(최대 약 3초).
///
/// [`call_detached_if_running`] 은 큐 스레드가 하는 일이라 CLI 처럼 곧 끝나는 프로세스에선 일이 끝나기 전에
/// 사라진다 — 모델을 받거나 지운 직후 서비스를 새 모델로 다시 뜨게 하려면 이쪽을 `await` 한다.
/// 서비스가 없으면 조용히 돌아온다(새로 띄우지 않는다).
pub async fn quit_if_running() {
    run_job(Job { method: "Quit", only_if_running: true }).await;
}

/// 음성 입력이 지금 듣는 중인가 — [`spawn_state_watcher`] 가 `StateChanged` 로 채운다.
static ACTIVE: AtomicBool = AtomicBool::new(false);

/// 마지막으로 알려진 음성 입력 "듣는 중" 여부 (엔진이 Esc 를 중지 키로 쓸지 결정한다).
///
/// `listening`·`processing` 이 참이다. 서비스의 `Stop` 은 마이크가 열려 있을 때만 의미가 있고
/// `processing` 은 듣는 도중 한 구간을 인식하는 상태라 `Stop` 이 뒤따라 처리된다. `loading`
/// (모델 올리는 중)은 마이크가 아직 안 열려 `Stop` 이 무동작이라 거짓이다 — 그때 Esc 를 먹으면
/// 앱이 키를 잃을 뿐이다. 서비스가 사라지면 거짓으로 내린다.
pub fn is_active() -> bool {
    ACTIVE.load(Ordering::Relaxed)
}

/// 이쪽에서 `Stop`(Esc·켜진 상태의 Toggle)을 보냈다 — 서비스가 마지막 구간을 인식하는 동안에도
/// `processing` 이 오는데, 그건 "듣는 중"이 아니라 마무리다. 다음 `listening` 이 올 때까지
/// `processing` 을 거짓으로 친다. 안 그러면 끈 직후 누른 Esc(vim normal 모드 등)가 먹힌다.
static STOPPING: AtomicBool = AtomicBool::new(false);

/// 엔진 워커가 음성 입력을 끄는 호출을 보내기 직전에 부른다 — Esc 중지를 즉시 내린다.
pub fn note_stop_requested() {
    STOPPING.store(true, Ordering::Relaxed);
    set_active(false);
}

/// 서비스의 실제 세션 단계 — 0=그 밖(idle·loading·없음), 1=listening, 2=processing.
/// [`is_active`] 와 달리 끈 뒤의 마무리 인식(`processing`)도 그대로 2 다 — 포커스 이동 판정용.
static PHASE: AtomicU8 = AtomicU8::new(0);
const PHASE_LISTENING: u8 = 1;
const PHASE_PROCESSING: u8 = 2;

/// 포커스가 다른 칸·창으로 옮겨 갈 때 음성을 멈춰야(마지막 구간을 버려야) 하는가.
///
/// - `processing`(듣는 중 한 구간 인식이든, Esc·토글로 끈 뒤의 마무리든): 늘 참 — 앞 칸에서 한 말이
///   새로 누른 칸에 들어가지 않게 한다. `key_interrupt = continue` 여도 마찬가지다.
/// - `listening`: `key_interrupt = stop` 일 때만 참(종전 규칙).
pub fn focus_move_should_stop(key_interrupt_stop: bool) -> bool {
    match PHASE.load(Ordering::Relaxed) {
        PHASE_PROCESSING => true,
        PHASE_LISTENING => key_interrupt_stop,
        _ => false,
    }
}

/// `StateChanged` 상태 문자열 반영 (`STOPPING` 과 함께 판정).
fn apply_state(state: &str) {
    PHASE.store(
        match state {
            "listening" => PHASE_LISTENING,
            "processing" => PHASE_PROCESSING,
            _ => 0,
        },
        Ordering::Relaxed,
    );
    match state {
        "listening" => {
            STOPPING.store(false, Ordering::Relaxed);
            set_active(true);
        }
        "processing" => set_active(!STOPPING.load(Ordering::Relaxed)),
        _ => {
            STOPPING.store(false, Ordering::Relaxed);
            set_active(false);
        }
    }
}

fn set_active(active: bool) {
    if ACTIVE.swap(active, Ordering::Relaxed) != active {
        unim_log!("VOICE", "[Voice] 듣는 중 {} — Esc 중지 {}", active, if active { "켬" } else { "끔" });
    }
}

/// 음성 서비스의 `StateChanged` 와 이름 소유자 변화를 구독해 [`is_active`] 를 갱신한다.
///
/// 데몬 tokio 런타임에서 호출한다(상주 태스크 1개). 서비스를 **깨우지 않는다**: 시그널 구독과
/// `NameOwnerChanged` 는 D-Bus 활성화를 일으키지 않고, `State` 읽기는 소유자가 있을 때만 한다.
/// 시작 시 이미 떠 있으면 `State` 를 한 번 읽고, 소유자가 사라지면(서비스 종료·크래시) 거짓으로
/// 내린다 — 안 그러면 죽은 서비스 때문에 Esc 가 영영 소비된다.
pub fn spawn_state_watcher(connection: zbus::Connection) {
    tokio::spawn(async move {
        if let Err(e) = watch_state(connection).await {
            unim_log!("VOICE", "[Voice] 상태 감시 종료: {}", e);
            PHASE.store(0, Ordering::Relaxed);
            set_active(false);
        }
    });
}

/// `State` 한 번 읽기 — **반드시 시간 제한**. zbus 는 기본으로 메서드 호출 제한이 없고, 이 태스크가
/// 응답을 기다리는 동안 구독 대기열이 차면 소켓 읽기가 멈춰 데몬 연결 전체(키 처리 포함)가
/// 교착할 수 있다.
async fn read_state(proxy: &zbus::Proxy<'_>) -> Option<String> {
    tokio::time::timeout(std::time::Duration::from_millis(500), proxy.get_property::<String>("State"))
        .await
        .ok()?
        .ok()
}

async fn watch_state(connection: zbus::Connection) -> zbus::Result<()> {
    use futures_util::StreamExt;

    let dbus = zbus::fdo::DBusProxy::new(&connection).await?;
    // `State` 는 캐시하지 않는다 — 서비스가 PropertiesChanged 를 내지 않아 캐시가 낡는다.
    let proxy = zbus::proxy::Builder::<zbus::Proxy>::new(&connection)
        .destination(VOICE_BUS_NAME)?
        .path(VOICE_PATH)?
        .interface(VOICE_INTERFACE)?
        .cache_properties(zbus::proxy::CacheProperties::No)
        .build()
        .await?;
    // 구독을 먼저 걸고 나서 초기 상태를 읽는다 — 읽는 사이에 온 변화를 놓치지 않는다.
    let mut states = proxy.receive_signal("StateChanged").await?;
    // 이름으로 거른다 — 안 거르면 앱이 접속할 때마다 생기는 `:1.N` 변화가 전부 쌓인다.
    let mut owners = dbus.receive_name_owner_changed_with_args(&[(0, VOICE_BUS_NAME)]).await?;

    let name = zbus::names::BusName::try_from(VOICE_BUS_NAME)?;
    if dbus.name_has_owner(name).await.unwrap_or(false) {
        if let Some(state) = read_state(&proxy).await {
            apply_state(&state);
        }
    }

    loop {
        tokio::select! {
            Some(msg) = states.next() => {
                if let Ok(state) = msg.body().deserialize::<String>() {
                    apply_state(&state);
                }
            }
            Some(sig) = owners.next() => {
                let Ok(args) = sig.args() else { continue };
                if args.name().as_str() != VOICE_BUS_NAME {
                    continue;
                }
                if args.new_owner().is_none() {
                    apply_state("idle"); // 서비스 종료·크래시
                } else if let Some(state) = read_state(&proxy).await {
                    apply_state(&state); // 새로 뜬 서비스 — loading 부터 시작하지만 확인한다
                }
            }
            else => {
                PHASE.store(0, Ordering::Relaxed);
                set_active(false); // 구독이 끊겼다 — 낡은 참값으로 Esc 를 먹지 않게
                return Ok(());
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 상태 판정: listening·processing 은 참, 나머지는 거짓. 이쪽이 끈 뒤의 processing(마무리)은
    /// 다음 listening 전까지 거짓. (전역 상태를 쓰므로 한 테스트 안에서 순서대로 확인한다.)
    #[test]
    fn active_follows_state_and_stop_request() {
        for (state, want) in [("idle", false), ("loading", false), ("listening", true), ("processing", true), ("", false)] {
            apply_state(state);
            assert_eq!(is_active(), want, "{state}");
        }
        apply_state("listening");
        note_stop_requested();
        assert!(!is_active(), "끄기 요청 즉시 거짓");
        apply_state("processing");
        assert!(!is_active(), "끈 뒤 마무리 인식은 듣는 중이 아님");
        apply_state("idle");
        apply_state("processing");
        assert!(is_active(), "새로 켠 뒤의 processing 은 다시 참");
        apply_state("listening");
        assert!(is_active());
        apply_state("idle");

        // 포커스 이동 멈춤: 처리 중(끈 뒤의 마무리 포함)은 설정과 무관하게 참, 듣는 중은 stop 일 때만.
        assert!(!focus_move_should_stop(true));
        apply_state("listening");
        assert!(focus_move_should_stop(true));
        assert!(!focus_move_should_stop(false));
        note_stop_requested();
        apply_state("processing");
        assert!(!is_active());
        assert!(focus_move_should_stop(true), "Esc 뒤 마무리 인식 중 포커스 이동은 멈춤");
        assert!(focus_move_should_stop(false), "계속 듣기 설정이어도 처리 중 구간은 버림");
        apply_state("idle");
        assert!(!focus_move_should_stop(true));
        assert!(!focus_move_should_stop(false));
    }
}
