//! 자동 반복 판정

use std::time::{Duration, Instant};
use unim::keycode::{UNIM_KEY_REPEAT_MASK, UNIM_REPEAT_AWARE_MASK};

/// `ignore_key_repeat` 폴백 판정 창. X/GNOME 기본 반복 interval(30-40ms) < 80ms <
/// 인간 최속 동일키 의도 연타(~100-150ms) 사이에 놓아 오탐을 최소화한다.
const REPEAT_INFER_WINDOW: Duration = Duration::from_millis(80);

/// unaware 프런트용 시간창 폴백: 직전 press 가 동일 keycode 이고 창(`REPEAT_INFER_WINDOW`)
/// 안이면 자동반복으로 추정한다. release 미전달 한계로 "눌린 키 집합"은 못 쓰므로
/// per-context `(keycode, Instant)` 만 본다. 실패 모드는 항상 미억제(현행 유지) 방향(fail-safe).
pub(super) fn infer_repeat_fallback(last: Option<&(u32, Instant)>, keycode: u32, now: Instant) -> bool {
    infer_repeat_within(last, keycode, now, REPEAT_INFER_WINDOW)
}

/// [`infer_repeat_fallback`] 의 창을 지정하는 일반형.
pub(super) fn infer_repeat_within(
    last: Option<&(u32, Instant)>,
    keycode: u32,
    now: Instant,
    window: Duration,
) -> bool {
    matches!(last, Some(&(k, at)) if k == keycode && now.duration_since(at) < window)
}

/// 음성 입력 단축키 반복 추정 창 (unaware 프런트: `GTK3/4·XIM·ibus_compat` 용).
///
/// 80ms(`REPEAT_INFER_WINDOW`)는 반복 **간격**(30~40ms)만 잡는다. 홀드의 첫 반복은 최초 눌림
/// 뒤 반복 지연(GNOME 500ms·X11 기본 660ms, 사용자 설정 최대 약 1초) 뒤에 오므로 그 창으로는
/// 첫 반복이 새 눌림으로 오인돼 `Toggle` 이 두 번 불린다. 음성 단축키는 눌러서 켠 직후 1초 안에
/// 다시 끄는 일이 없으므로 넉넉히 1초로 잡고, 매 이벤트마다 시각을 갱신해 홀드 내내 유지한다.
/// (unaware 프런트는 릴리스를 못 알려 줘서, 떼었다 1초 안에 다시 누르면 반복으로 간주된다.)
pub(super) const VOICE_REPEAT_INFER_WINDOW: Duration = Duration::from_millis(1000);

/// 음성 입력 단축키 눌림이 자동반복인가 — aware 프런트는 `state` 의 반복 비트, 그 외는 추정값.
pub(super) fn voice_key_is_repeat(state: u32, inferred: bool) -> bool {
    if state & UNIM_REPEAT_AWARE_MASK != 0 {
        state & UNIM_KEY_REPEAT_MASK != 0
    } else {
        inferred
    }
}

/// `ignore_key_repeat` 억제 여부 판정 — 순수 함수(단위테스트 대상). Windows
/// `text_service/key_sink.rs` 이식.
///
/// aware 프런트(Qt/GNOME/Wayland)는 무누출 — GNOME 은 vfunc·드레인 큐·X11 captured 세
/// 경로 모두 태깅(T5). unaware(GTK3/4·XIM·`ibus_compat`)는 `inferred` 폴백을 쓰며 첫 반복
/// 1회 누출·80ms 초과 interval 미검출 한계가 있다(fail-safe: 누출은 항상 "반복 통과" 방향).
/// 억제 대상은 토글키 또는 (한글모드 문자키)뿐 — 편집키/영문 직접입력 반복은 통과시킨다.
pub(super) fn should_suppress_repeat(
    ignore_on: bool,
    state: u32,
    inferred: bool,
    kind: RepeatKeyKind,
    korean: bool,
) -> bool {
    if !ignore_on {
        return false;
    }
    let is_repeat = if state & UNIM_REPEAT_AWARE_MASK != 0 {
        state & UNIM_KEY_REPEAT_MASK != 0
    } else {
        inferred
    };
    is_repeat
        && match kind {
            RepeatKeyKind::Toggle => true,
            RepeatKeyKind::Char => korean,
            RepeatKeyKind::Other => false,
        }
}

/// 반복 억제 판정에서 본 키의 갈래. 토글키이면서 문자키인 키는 토글키로 본다.
#[derive(Clone, Copy)]
pub(super) enum RepeatKeyKind {
    /// 한/영 전환키
    Toggle,
    /// 글자 키
    Char,
    /// 그 밖의 키(편집키 등)
    Other,
}

impl RepeatKeyKind {
    pub(super) fn of(is_toggle: bool, is_char: bool) -> Self {
        if is_toggle {
            Self::Toggle
        } else if is_char {
            Self::Char
        } else {
            Self::Other
        }
    }
}
