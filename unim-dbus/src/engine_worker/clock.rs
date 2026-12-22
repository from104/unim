//! 단조 시계와 시험용 시계

use std::sync::Arc;
use std::time::{Duration, Instant};

/// 코어에 넘기는 단조 ms — 프로세스 시작 기준(`Instant`). 코어는 시계를 읽지 않는다.
///
/// 가상 시계([`TestClock`])를 단 워커 스레드에서는 그 시계 값을 돌려준다(시험 전용 — 실서비스는 항상 실시계).
pub(crate) fn mono_ms() -> u64 {
    static START: std::sync::OnceLock<Instant> = std::sync::OnceLock::new();

    if let Some(ms) = WORKER_CLOCK.with(|c| c.borrow().as_ref().map(|c| c.now_ms())) {
        return ms;
    }
    u64::try_from(START.get_or_init(Instant::now).elapsed().as_millis()).unwrap_or(u64::MAX)
}

/// 시험 전용 가상 시계. 한자키 판정 보류(150ms)·클릭 안정(300ms)처럼 **시간 창이 판정을 가르는**
/// 경로를 실시간 sleep 없이 결정적으로 시험하려는 것이다 — 실시계 시험은 CPU 가 붐비면 스케줄이
/// 밀려 기한이 먼저 지나 간헐 실패했다.
///
/// 시계는 스스로 흐르지 않는다. [`TestClock::advance`] 로만 앞으로 가며, 워커(`mono_ms`)와 서비스의
/// 보류 타이머(`arm_defer`)가 같은 시계를 본다. `spawn_engine_worker_with_clock` 과
/// `InputMethodService::with_test_clock` 에 같은 인스턴스를 넘겨 쓴다.
pub struct TestClock {
    pub(super) now: std::sync::atomic::AtomicU64,
    pub(super) tick: tokio::sync::watch::Sender<u64>,
}

impl TestClock {
    /// 새 가상 시계. 0 이 아닌 값에서 시작해 `saturating_sub` 류 경계가 0 에 붙지 않게 한다.
    #[must_use]
    pub fn new() -> Arc<Self> {
        const START_MS: u64 = 1_000_000;
        let (tick, _) = tokio::sync::watch::channel(START_MS);
        Arc::new(Self { now: std::sync::atomic::AtomicU64::new(START_MS), tick })
    }

    /// 현재 가상 시각(ms).
    pub fn now_ms(&self) -> u64 {
        self.now.load(std::sync::atomic::Ordering::SeqCst)
    }

    /// 시계를 `ms` 만큼 앞으로 보내고, 기한을 기다리던 타이머를 깨운다.
    pub fn advance(&self, ms: u64) {
        let v = self.now.fetch_add(ms, std::sync::atomic::Ordering::SeqCst) + ms;
        let _ = self.tick.send(v);
    }
}

thread_local! {
    /// 이 스레드(엔진 워커)가 쓰는 가상 시계. 없으면 실시계.
    pub(super) static WORKER_CLOCK: std::cell::RefCell<Option<Arc<TestClock>>> =
        const { std::cell::RefCell::new(None) };
}

/// 단조 ms `deadline_ms` 가 될 때까지 잔다. 가상 시계가 있으면 시계가 그 시각까지 `advance` 될 때만
/// 깨어난다(실시간으로는 흐르지 않음). 없으면 실시계 남은 시간만큼 `tokio::time::sleep`.
pub(crate) async fn sleep_until_ms(clock: Option<&Arc<TestClock>>, deadline_ms: u64) {
    match clock {
        None => {
            let now = mono_ms();
            if deadline_ms > now {
                tokio::time::sleep(Duration::from_millis(deadline_ms - now)).await;
            }
        }
        Some(c) => loop {
            // 구독 뒤에 시각을 다시 본다 — 그 사이 `advance` 가 와도 `changed()` 가 즉시 돌아온다.
            let mut rx = c.tick.subscribe();
            if c.now_ms() >= deadline_ms {
                return;
            }
            if rx.changed().await.is_err() {
                return;
            }
        },
    }
}

/// 서비스 쪽에서 쓰는 현재 단조 ms — 가상 시계가 있으면 그 값.
pub(crate) fn mono_ms_with(clock: Option<&Arc<TestClock>>) -> u64 {
    clock.map_or_else(mono_ms, |c| c.now_ms())
}
