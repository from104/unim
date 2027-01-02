//! `NumLock` 을 잇달아 두 번 누른 것을 알아본다. 어떤 글쇠가 눌렸는지가 아니라 켜짐·꺼짐이 바뀐 때만 본다.

use unim_osk_common::core::Ms;

/// 켜진 `NumLock` 이 이 안에 꺼졌다 켜지면 두 번 누른 것이다.
const TWICE_MS: Ms = 600;

/// 숫자패드 팝업이 보는 `NumLock`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct NumLock {
    /// 알 수 없으면(표시등이 없는 가상 기계 등) 켜진 것으로 본다.
    off: bool,
    /// 한 번이라도 읽었는가. 처음 읽은 꺼짐은 방금 끈 것이 아니다.
    known: bool,
    off_at: Option<Ms>,
}

impl NumLock {
    /// 상태가 `on` 이 되었다. 두 번 누른 것이면 참.
    pub fn changed(&mut self, on: bool, now: Ms) -> bool {
        let first = !std::mem::replace(&mut self.known, true);
        if on != self.off {
            return false;
        }
        self.off = !on;
        if on {
            self.off_at.take().is_some_and(|at| now < at + TWICE_MS)
        } else {
            self.off_at = (!first).then_some(now);
            false
        }
    }

    /// 기다리던 두 번째 누름을 잊는다.
    pub fn forget(&mut self) {
        self.off_at = None;
    }

    /// 숫자패드로 숫자(한글)를 칠 수 있는가. 막 꺼졌으면 두 번째 누름을 기다리느라 아직 켜진 것으로 친다.
    pub fn on(&self, now: Ms) -> bool {
        !self.off || self.waiting(now)
    }

    /// 두 번째 누름을 기다리는 중인가.
    pub fn waiting(&self, now: Ms) -> bool {
        self.off && self.off_at.is_some_and(|at| now < at + TWICE_MS)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn two_quick_presses_are_told_from_one() {
        let mut n = NumLock::default();
        assert!(n.on(0) && !n.changed(true, 5), "처음 읽은 켜짐은 누른 것이 아니다");
        assert!(!n.changed(false, 1000));
        assert!(n.on(1200), "두 번째를 기다리는 동안 깜박이지 않는다");
        assert!(n.changed(true, 1300) && n.on(1300));
        // 하나씩 천천히.
        assert!(!n.changed(false, 5000));
        assert!(!n.on(5700));
        assert!(!n.changed(true, 6000) && n.on(6000));
        // 한 번 끈 사이에 창이 스스로 켠 것은 누른 것이 아니다.
        assert!(!n.changed(false, 7000));
        n.forget();
        assert!(!n.changed(true, 7100));
        // 꺼진 채로 시작하고 곧 한 번 켠다.
        let mut n = NumLock::default();
        assert!(!n.changed(false, 0) && !n.on(1) && !n.changed(true, 300));
        // 꺼진 채로 시작해 두 번 누르면 도로 꺼진다. 숨길 창도 없다.
        let mut n = NumLock::default();
        n.changed(false, 0);
        assert!(!n.changed(true, 9000) && !n.changed(false, 9200) && !n.on(9900));
    }
}
