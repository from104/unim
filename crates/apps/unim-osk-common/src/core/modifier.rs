//! 조합 글쇠. 실제로 눌러 두지 않고 걸어 두었다가 다음 글쇠와 한 묶음으로 보낸다 —
//! 앱이 갑자기 죽어도 Ctrl 이 눌린 채 남지 않는다.

use super::{down, up, KeyBurst, Ms};

/// 「누른 채 두기」가 저절로 풀리는 시간과, 풀리기 전에 알리는 시간.
pub const HOLD_MS: Ms = 30_000;
pub const HOLD_WARN_MS: Ms = 5_000;

const KEY_TAB: u16 = 15;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Modifier {
    Ctrl,
    Alt,
    Shift,
    Super,
}

/// 누르는 차례. 떼는 것은 거꾸로다.
pub const ORDER: [Modifier; 4] = [Modifier::Ctrl, Modifier::Alt, Modifier::Shift, Modifier::Super];

impl Modifier {
    #[must_use]
    pub fn code(self) -> u16 {
        match self {
            Self::Ctrl => 29,
            Self::Alt => 56,
            Self::Shift => 42,
            Self::Super => 125,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Latch {
    #[default]
    Off,
    /// 다음 글쇠 하나에만.
    Once,
    /// 풀 때까지.
    Locked,
}

#[derive(Debug, Default)]
struct Hold {
    codes: Vec<u16>,
    until: Ms,
    /// 창 바꾸기(Alt 를 누른 채 Tab)인가.
    switching: bool,
}

#[derive(Debug, Default)]
pub struct Modifiers {
    state: [Latch; 4],
    hold: Option<Hold>,
}

impl Modifiers {
    #[must_use]
    pub fn get(&self, m: Modifier) -> Latch {
        self.state[m as usize]
    }

    /// 조합 글쇠를 눌렀다: 한 번 → 잠금 → 풀림.
    pub fn press(&mut self, m: Modifier) {
        let s = &mut self.state[m as usize];
        *s = match s {
            Latch::Off => Latch::Once,
            Latch::Once => Latch::Locked,
            Latch::Locked => Latch::Off,
        };
    }

    #[must_use]
    pub fn any(&self) -> bool {
        self.state.iter().any(|s| *s != Latch::Off)
    }

    /// 걸린 조합 글쇠와 함께 글쇠 하나를 치는 묶음. 한 번만 거는 것은 여기서 풀린다.
    pub fn tap(&mut self, code: u16) -> KeyBurst {
        let mut out = self.end_switching();
        let held = self.hold.as_ref().map(|h| h.codes.clone()).unwrap_or_default();
        let mods: Vec<u16> = ORDER
            .into_iter()
            .filter(|m| self.get(*m) != Latch::Off)
            .map(Modifier::code)
            .filter(|c| !held.contains(c))
            .collect();
        out.extend(mods.iter().map(|c| down(*c)));
        out.extend([down(code), up(code)]);
        out.extend(mods.iter().rev().map(|c| up(*c)));
        for s in &mut self.state {
            if *s == Latch::Once {
                *s = Latch::Off;
            }
        }
        out
    }

    /// 누르고 있는 채로 마우스를 쓰기 위한 「누른 채 두기」. 켜져 있으면 풀고, 시간이 얼마 안
    /// 남았으면 늘린다. 걸린 조합 글쇠가 없으면 아무 일도 하지 않는다.
    pub fn toggle_hold(&mut self, now: Ms) -> KeyBurst {
        let mut out = self.end_switching();
        if let Some(h) = &mut self.hold {
            if h.until.saturating_sub(now) <= HOLD_WARN_MS {
                h.until = now + HOLD_MS;
                return out;
            }
            out.extend(self.release());
            return out;
        }
        let codes: Vec<u16> =
            ORDER.into_iter().filter(|m| self.get(*m) != Latch::Off).map(Modifier::code).collect();
        if codes.is_empty() {
            return out;
        }
        out.extend(codes.iter().map(|c| down(*c)));
        self.state = Default::default();
        self.hold = Some(Hold { codes, until: now + HOLD_MS, switching: false });
        out
    }

    /// 창 바꾸기: Alt 를 누른 채 Tab. 이어서 부르면 Tab 만 더 친다. 다른 칸을 누르거나 시간이 지나면
    /// Alt 를 떼어 고른 창으로 간다.
    pub fn switch_window(&mut self, now: Ms) -> KeyBurst {
        let alt = Modifier::Alt.code();
        let tab = [down(KEY_TAB), up(KEY_TAB)];
        if let Some(h) = self.hold.as_mut().filter(|h| h.switching) {
            h.until = now + HOLD_MS;
            return tab.to_vec();
        }
        let mut out = self.release();
        out.push(down(alt));
        out.extend(tab);
        self.hold = Some(Hold { codes: vec![alt], until: now + HOLD_MS, switching: true });
        out
    }

    /// 창 바꾸기 중이었으면 끝낸다.
    pub fn end_switching(&mut self) -> KeyBurst {
        if self.switching() { self.release() } else { KeyBurst::new() }
    }

    #[must_use]
    pub fn switching(&self) -> bool {
        self.hold.as_ref().is_some_and(|h| h.switching)
    }

    #[must_use]
    pub fn holding(&self) -> bool {
        self.hold.as_ref().is_some_and(|h| !h.switching)
    }

    /// 눌러 둔 것을 모두 뗀다.
    pub fn release(&mut self) -> KeyBurst {
        self.hold.take().map(|h| h.codes.iter().rev().map(|c| up(*c)).collect()).unwrap_or_default()
    }

    /// 시간이 다 된 누름을 푼다.
    pub fn tick(&mut self, now: Ms) -> KeyBurst {
        if self.hold.as_ref().is_some_and(|h| now >= h.until) { self.release() } else { KeyBurst::new() }
    }

    /// 곧 풀리면 남은 초(알림용).
    #[must_use]
    pub fn hold_warning(&self, now: Ms) -> Option<u64> {
        let left = self.hold.as_ref().filter(|h| !h.switching)?.until.saturating_sub(now);
        (left <= HOLD_WARN_MS).then(|| left.div_ceil(1000))
    }

    #[must_use]
    pub fn needs_tick(&self) -> bool {
        self.hold.is_some()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use Modifier::{Alt, Ctrl, Shift};

    fn codes(b: &[super::super::KeyEvent]) -> Vec<i32> {
        b.iter().map(|e| if e.down { i32::from(e.code) } else { -i32::from(e.code) }).collect()
    }

    #[test]
    fn once_lock_off_cycle() {
        let mut m = Modifiers::default();
        m.press(Ctrl);
        assert_eq!(codes(&m.tap(46)), [29, 46, -46, -29]);
        assert_eq!(codes(&m.tap(46)), [46, -46], "한 번만");
        m.press(Shift);
        m.press(Shift);
        m.tap(30);
        assert_eq!(codes(&m.tap(30)), [42, 30, -30, -42], "잠금은 남는다");
        m.press(Shift);
        assert!(!m.any());
    }

    #[test]
    fn every_burst_is_balanced_and_releases_in_reverse() {
        let mut m = Modifiers::default();
        m.press(Shift);
        m.press(Ctrl);
        m.press(Alt);
        assert_eq!(codes(&m.tap(20)), [29, 56, 42, 20, -20, -42, -56, -29]);
    }

    #[test]
    fn hold_expires_warns_and_extends() {
        let mut m = Modifiers::default();
        assert!(m.toggle_hold(0).is_empty(), "걸린 것이 없으면 아무것도 누르지 않는다");
        m.press(Ctrl);
        assert_eq!(codes(&m.toggle_hold(0)), [29]);
        assert_eq!(codes(&m.tap(46)), [46, -46], "이미 누른 글쇠는 다시 누르지 않는다");
        assert_eq!(m.hold_warning(24_000), None);
        assert_eq!(m.hold_warning(25_500), Some(5));
        assert!(m.toggle_hold(26_000).is_empty(), "알림 중에 누르면 늘어난다");
        assert_eq!(m.tick(30_000), KeyBurst::new());
        assert_eq!(codes(&m.tick(56_000)), [-29]);
        assert!(!m.needs_tick());
    }

    #[test]
    fn window_switching_keeps_alt_until_another_key() {
        let mut m = Modifiers::default();
        assert_eq!(codes(&m.switch_window(0)), [56, 15, -15]);
        assert_eq!(codes(&m.switch_window(10)), [15, -15]);
        assert_eq!(codes(&m.tap(30)), [-56, 30, -30]);
        m.press(Ctrl);
        m.toggle_hold(0);
        assert_eq!(codes(&m.switch_window(0)), [-29, 56, 15, -15], "누른 채 두기와 겹치지 않는다");
        assert_eq!(codes(&m.tick(HOLD_MS)), [-56]);
    }
}
