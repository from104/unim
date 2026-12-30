//! 누르기·머물기·떨림 거르기. 칸 번호와 시각만 받아 "이 칸을 입력한다" 를 돌려준다.

use super::Ms;

/// 창이 뜬 직후 머물기를 세지 않는 시간. 포인터가 움직이면 그 전에 풀린다.
const DWELL_GUARD_MS: Ms = 3000;
/// 창이 뜨거나 옮겨진 직후에는 포인터가 가만있어도 움직임이 온다. 이만큼은 그 자리를 기준점으로 삼는다.
const SETTLE_MS: Ms = 300;
/// 기준점에서 이보다 멀어져야 사람이 움직인 것으로 본다(논리 픽셀).
const MOVE_PX: f32 = 4.0;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PointerConfig {
    /// 뗄 때가 아니라 누를 때 입력한다.
    pub on_press: bool,
    /// 이만큼 눌러야 입력한다(0 = 바로).
    pub hold_ms: Ms,
    /// 같은 칸을 이 안에 다시 누르면 무시한다(0 = 끔).
    pub debounce_ms: Ms,
    pub repeat: bool,
    pub repeat_delay_ms: Ms,
    pub repeat_interval_ms: Ms,
    pub dwell: bool,
    pub dwell_ms: Ms,
    /// 머문 채로 다시 입력하기까지의 시간. `None` 이면 나갔다 와야 다시 입력한다.
    pub dwell_again_ms: Option<Ms>,
    /// 거듭 눌러 글자를 고르는 칸은 위와 무관하게 이 간격으로 이어 입력한다.
    pub cycle_again_ms: Ms,
}

/// 칸의 성질. 화면이 정해 넘긴다.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Target {
    pub cell: usize,
    /// 누르고 있으면 되풀이하는 글쇠인가(조합 글쇠·단추는 아니다).
    pub repeats: bool,
    /// 「누를 때 입력」을 켜도 뗄 때 입력하는 칸(끌 수 있는 「옮기기」).
    pub on_release: bool,
    /// 머물기로 누를 수 있는가(쉬는 동안에는 「쉬기」 칸만).
    pub dwell: Dwell,
}

/// 머물렀을 때 하는 일.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Dwell {
    Never,
    Fires,
    /// 거듭 눌러 글자를 고르는 칸(키패드 자판)이라 머문 채로 이어 입력한다.
    Cycles,
}

#[derive(Debug, Clone, Copy)]
struct Press {
    target: Target,
    at: Ms,
    inside: bool,
    /// 이번 누름으로 이미 입력했는가.
    fired: bool,
    next_repeat: Ms,
}

#[derive(Debug, Clone, Copy)]
struct Hover {
    target: Target,
    since: Ms,
    /// 이번 머묾으로 입력한 적이 있는가.
    fired: bool,
    /// 직접 눌렀다 — 이 머묾으로는 더 입력하지 않는다.
    spent: bool,
}

impl Hover {
    /// 이 칸이 머묾으로 입력되기까지의 시간. 더 입력하지 않으면 `None`.
    fn wait(&self, config: &PointerConfig) -> Option<Ms> {
        if self.spent || self.target.dwell == Dwell::Never {
            None
        } else if self.fired {
            if self.target.dwell == Dwell::Cycles { Some(config.cycle_again_ms) } else { config.dwell_again_ms }
        } else {
            Some(config.dwell_ms)
        }
    }
}

#[derive(Debug)]
pub struct Pointer {
    pub config: PointerConfig,
    press: Option<Press>,
    hover: Option<Hover>,
    last_fire: Option<(usize, Ms)>,
    /// 이때까지 머물기를 세지 않는다. 포인터가 움직이면 바로 풀린다.
    guard_until: Ms,
    settle_until: Ms,
    /// 움직임을 재는 기준점. 자리가 잡힌 뒤 처음 온 위치일 수도 있다.
    anchor: Option<(f32, f32)>,
}

impl Pointer {
    pub fn new(config: PointerConfig) -> Self {
        Self { config, press: None, hover: None, last_fire: None, guard_until: 0, settle_until: 0, anchor: None }
    }

    /// 창이 떴다 — 포인터 밑에 저절로 생긴 칸이 바로 눌리지 않게 한다.
    pub fn appeared(&mut self, now: Ms) {
        self.replaced(now);
        self.guard_until = now + DWELL_GUARD_MS;
    }

    /// 누름으로 판이 바뀌었다 — 포인터가 움직이기 전에는 새 칸에서 머물기를 세지 않는다.
    /// 그러지 않으면 「다음 쪽」에 머문 사람은 쪽이 끝없이 넘어간다.
    pub fn replaced(&mut self, now: Ms) {
        self.press = None;
        self.hover = None;
        self.last_fire = None;
        self.guard_until = Ms::MAX;
        self.settle_until = now + SETTLE_MS;
        self.anchor = None;
    }

    /// 칸은 그대로인데 창의 자리나 크기가 바뀌었다. 이미 움직임을 기다리는 중이면 그대로 둔다.
    pub fn shifted(&mut self, now: Ms) {
        if now >= self.guard_until {
            self.replaced(now);
        }
    }

    /// 포인터가 `at`(논리 픽셀)으로 옮겨졌다. 칸 밖이면 `None`.
    pub fn moved(&mut self, target: Option<Target>, at: (f32, f32), now: Ms) {
        if now < self.guard_until {
            let anchor = self.anchor.filter(|_| now >= self.settle_until);
            let from = anchor.unwrap_or(at);
            self.anchor = Some(from);
            if (at.0 - from.0).hypot(at.1 - from.1) >= MOVE_PX {
                self.guard_until = 0;
                self.hover = None;
            }
        }
        if let Some(p) = &mut self.press {
            p.inside = target.is_some_and(|t| t.cell == p.target.cell);
        }
        self.set_hover(target, now);
    }

    fn set_hover(&mut self, target: Option<Target>, now: Ms) {
        match (&mut self.hover, target) {
            (Some(h), Some(t)) if h.target.cell == t.cell => h.target = t,
            (_, t) => self.hover = t.map(|target| Hover { target, since: now, fired: false, spent: false }),
        }
    }

    pub fn pressed(&mut self, target: Option<Target>, now: Ms) -> Option<usize> {
        self.set_hover(target, now);
        let target = target?;
        if self.config.debounce_ms > 0
            && self.last_fire.is_some_and(|(c, at)| c == target.cell && now < at + self.config.debounce_ms)
        {
            // 떨림으로 다시 누른 것도 "마지막 누름" 으로 센다 — 연달아 떨어도 한 번만 들어간다.
            self.last_fire = Some((target.cell, now));
            return None;
        }
        self.press = Some(Press {
            target,
            at: now,
            inside: true,
            fired: false,
            next_repeat: now + self.config.repeat_delay_ms.max(self.config.hold_ms),
        });
        (self.config.on_press && !target.on_release && self.config.hold_ms == 0).then(|| self.fire_press(now)).flatten()
    }

    pub fn released(&mut self, target: Option<Target>, now: Ms) -> Option<usize> {
        let press = self.press?;
        let inside = target.is_some_and(|t| t.cell == press.target.cell);
        let at_release = !self.config.on_press || press.target.on_release;
        let fire = inside && !press.fired && at_release && now >= press.at + self.config.hold_ms;
        let fired = if fire { self.fire_press(now) } else { None };
        if fired.is_some() || press.fired {
            self.last_fire = Some((press.target.cell, now));
        }
        self.press = None;
        // 누르고 난 자리에 그대로 머물러도 머물기가 또 누르지 않는다. 칸을 나갔다 오면 풀린다.
        if let Some(h) = &mut self.hover {
            h.spent = true;
        }
        fired
    }

    /// 누름이 끊겼다(창이 숨거나 끌기로 바뀜).
    pub fn cancelled(&mut self) {
        self.press = None;
    }

    pub fn left(&mut self) {
        self.hover = None;
        if let Some(p) = &mut self.press {
            p.inside = false;
        }
    }

    fn fire_press(&mut self, now: Ms) -> Option<usize> {
        let p = self.press.as_mut()?;
        p.fired = true;
        self.last_fire = Some((p.target.cell, now));
        Some(p.target.cell)
    }

    /// 시간이 흘렀다. 누르고 있거나 머무는 칸이 입력될 때가 됐으면 그 칸을 돌려준다.
    pub fn tick(&mut self, now: Ms) -> Option<usize> {
        let config = self.config;
        if let Some(p) = &mut self.press {
            if !p.inside {
                return None;
            }
            if config.on_press && !p.target.on_release && !p.fired && now >= p.at + config.hold_ms {
                return self.fire_press(now);
            }
            if config.repeat && p.target.repeats && now >= p.next_repeat {
                p.next_repeat = now + config.repeat_interval_ms;
                return self.fire_press(now);
            }
            return None;
        }
        if !config.dwell || now < self.guard_until {
            return None;
        }
        let h = self.hover.as_mut()?;
        let wait = h.wait(&config)?;
        // 창이 뜬 자리에 포인터가 그대로 있었다면 보호 시간이 끝난 때부터 센다.
        let since = h.since.max(self.guard_until);
        if now < since + wait {
            return None;
        }
        h.since = now;
        h.fired = true;
        Some(h.target.cell)
    }

    /// 머묾 고리: 칸과 찬 정도(0~1).
    pub fn dwell_progress(&self, now: Ms) -> Option<(usize, f32)> {
        if !self.config.dwell || self.press.is_some() || now < self.guard_until {
            return None;
        }
        let h = self.hover?;
        let wait = h.wait(&self.config)?;
        let done = now.saturating_sub(h.since.max(self.guard_until));
        Some((h.target.cell, (unim_num::u64_to_f32(done) / unim_num::u64_to_f32(wait.max(1))).min(1.0)))
    }

    /// 지금 눌려 있는 칸.
    pub fn pressed_cell(&self) -> Option<usize> {
        self.press.filter(|p| p.inside).map(|p| p.target.cell)
    }

    /// `tick` 을 불러야 하는 상태인가.
    pub fn needs_tick(&self) -> bool {
        self.press.is_some() || (self.config.dwell && self.hover.is_some_and(|h| h.wait(&self.config).is_some()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const BASE: PointerConfig = PointerConfig {
        on_press: false,
        hold_ms: 0,
        debounce_ms: 0,
        repeat: false,
        repeat_delay_ms: 500,
        repeat_interval_ms: 100,
        dwell: false,
        dwell_ms: 1000,
        dwell_again_ms: None,
        cycle_again_ms: 700,
    };

    #[allow(clippy::unnecessary_wraps, reason = "Pointer 가 받는 모양 그대로 쓴다")]
    fn t(cell: usize) -> Option<Target> {
        Some(Target { cell, repeats: true, on_release: false, dwell: Dwell::Fires })
    }

    #[test]
    fn release_inside_fires_and_sliding_out_cancels() {
        let mut p = Pointer::new(BASE);
        assert_eq!(p.pressed(t(1), 0), None);
        assert_eq!(p.released(t(1), 50), Some(1));
        p.pressed(t(1), 100);
        p.moved(t(2), (9.0, 9.0), 120);
        assert_eq!(p.pressed_cell(), None);
        assert_eq!(p.released(t(2), 150), None);
    }

    /// 직접 누른 자리에 머물러 있어도 이어 넣지 않는다.
    #[test]
    fn a_click_does_not_start_dwell_repeat() {
        let mut p = Pointer::new(PointerConfig { dwell: true, dwell_again_ms: Some(500), ..BASE });
        p.pressed(t(1), 0);
        assert_eq!(p.released(t(1), 50), Some(1));
        assert_eq!(p.tick(9000), None);
        assert!(!p.needs_tick());
        p.moved(t(2), (50.0, 0.0), 9000);
        assert_eq!(p.tick(10_000), Some(2));
    }

    /// 거듭 눌러 고르는 칸은 「머문 채 이어 넣기」를 켜지 않아도 머문 채로 다음 글자가 된다.
    #[test]
    fn cycling_cells_keep_firing_while_dwelling() {
        let mut p = Pointer::new(PointerConfig { dwell: true, ..BASE });
        let pad = Some(Target { cell: 3, repeats: false, on_release: false, dwell: Dwell::Cycles });
        p.moved(pad, (0.0, 0.0), 0);
        assert_eq!((p.tick(1000), p.tick(1600), p.tick(1700)), (Some(3), None, Some(3)));
    }

    /// 머물러 누른 칸이 창을 키워 다른 칸이 밑에 와도, 움직이기 전에는 그 칸을 누르지 않는다.
    #[test]
    fn a_resized_window_waits_for_movement() {
        let mut p = Pointer::new(PointerConfig { dwell: true, dwell_again_ms: Some(500), ..BASE });
        p.moved(t(1), (10.0, 10.0), 0);
        assert_eq!(p.tick(1000), Some(1));
        p.shifted(1000);
        p.moved(t(2), (10.0, 14.0), 1050);
        p.moved(t(2), (10.0, 14.0), 1400);
        assert_eq!(p.tick(9000), None);
        p.moved(t(2), (20.0, 14.0), 9000);
        assert_eq!(p.tick(10_000), Some(2));
        // 막 뜬 창의 보호 시간은 늘리지 않는다.
        p.appeared(20_000);
        p.shifted(20_000);
        p.moved(t(1), (0.0, 0.0), 20_100);
        assert_eq!(p.tick(24_000), Some(1));
    }

    /// 끌 수 있는 칸은 「누를 때 입력」을 켜도 뗄 때 입력한다.
    #[test]
    fn a_draggable_cell_fires_on_release() {
        let mut p = Pointer::new(PointerConfig { on_press: true, ..BASE });
        let handle = Some(Target { cell: 0, repeats: false, on_release: true, dwell: Dwell::Fires });
        assert_eq!(p.pressed(handle, 0), None);
        assert_eq!(p.tick(100), None);
        assert_eq!(p.released(handle, 200), Some(0));
    }

    #[test]
    fn hold_time_must_pass() {
        let mut p = Pointer::new(PointerConfig { hold_ms: 300, ..BASE });
        p.pressed(t(1), 0);
        assert_eq!(p.released(t(1), 299), None);
        p.pressed(t(1), 1000);
        assert_eq!(p.released(t(1), 1300), Some(1));
        // 누를 때 입력이면 시간이 찬 순간 한 번만.
        let mut p = Pointer::new(PointerConfig { hold_ms: 300, on_press: true, ..BASE });
        assert_eq!(p.pressed(t(1), 0), None);
        assert_eq!(p.tick(299), None);
        assert_eq!(p.tick(300), Some(1));
        assert_eq!(p.tick(400), None);
        assert_eq!(p.released(t(1), 500), None);
    }

    #[test]
    fn debounce_ignores_only_the_same_cell_and_extends_while_shaking() {
        let mut p = Pointer::new(PointerConfig { debounce_ms: 500, ..BASE });
        p.pressed(t(1), 0);
        assert_eq!(p.released(t(1), 10), Some(1));
        for at in [200, 600, 1000] {
            p.pressed(t(1), at);
            assert_eq!(p.released(t(1), at + 10), None, "{at}");
        }
        p.pressed(t(2), 1050);
        assert_eq!(p.released(t(2), 1060), Some(2));
        p.pressed(t(1), 1600);
        assert_eq!(p.released(t(1), 1610), Some(1));
    }

    #[test]
    fn repeat_starts_after_the_delay_and_release_adds_nothing() {
        let mut p = Pointer::new(PointerConfig { repeat: true, ..BASE });
        p.pressed(t(1), 0);
        assert_eq!(p.tick(499), None);
        assert_eq!(p.tick(500), Some(1));
        assert_eq!(p.tick(550), None);
        assert_eq!(p.tick(600), Some(1));
        assert_eq!(p.released(t(1), 610), None);
        // 반복하지 않는 칸은 뗄 때 한 번.
        let once = Some(Target { cell: 3, repeats: false, on_release: false, dwell: Dwell::Fires });
        p.pressed(once, 1000);
        assert_eq!(p.tick(3000), None);
        assert_eq!(p.released(once, 3001), Some(3));
    }

    #[test]
    fn dwell_fires_once_until_the_pointer_leaves() {
        let mut p = Pointer::new(PointerConfig { dwell: true, ..BASE });
        p.moved(t(1), (9.0, 9.0), 10);
        assert_eq!(p.tick(1009), None);
        assert!(p.dwell_progress(510).is_some_and(|(c, f)| c == 1 && (f - 0.5).abs() < 0.01));
        assert_eq!(p.tick(1010), Some(1));
        assert_eq!(p.tick(9000), None);
        p.moved(None, (9.0, 9.0), 9001);
        p.moved(t(1), (9.0, 9.0), 9002);
        assert_eq!(p.tick(10_002), Some(1));
    }

    #[test]
    fn dwell_can_repeat_in_place_with_its_own_time() {
        let mut p = Pointer::new(PointerConfig { dwell: true, dwell_again_ms: Some(600), ..BASE });
        p.moved(t(1), (9.0, 9.0), 0);
        assert_eq!(p.tick(1000), Some(1));
        assert_eq!(p.tick(1599), None);
        assert_eq!(p.tick(1600), Some(1));
    }

    #[test]
    fn dwell_waits_after_the_window_appears() {
        let mut p = Pointer::new(PointerConfig { dwell: true, ..BASE });
        p.appeared(0);
        p.set_hover(t(1), 0);
        assert_eq!(p.tick(2999), None);
        assert_eq!(p.tick(3999), None, "보호 시간이 끝난 때부터 센다");
        assert_eq!(p.tick(4000), Some(1));
        // 움직이면 보호 시간이 바로 풀린다.
        p.appeared(10_000);
        p.moved(t(1), (9.0, 9.0), 10_100);
        p.moved(t(1), (20.0, 9.0), 10_400);
        assert_eq!(p.tick(11_400), Some(1));
    }

    #[test]
    fn a_new_board_under_a_still_pointer_is_never_pressed() {
        let mut p = Pointer::new(PointerConfig { dwell: true, ..BASE });
        p.replaced(0);
        // 창이 옮겨지며 오는 가짜 움직임과 손 떨림.
        p.moved(t(1), (50.0, 9.0), 100);
        p.moved(t(1), (52.0, 9.0), 5000);
        assert_eq!(p.tick(60_000), None);
        p.moved(t(1), (60.0, 9.0), 60_000);
        assert_eq!(p.tick(61_000), Some(1));
    }

    #[test]
    fn a_click_does_not_dwell_again_and_paused_cells_do_not_dwell() {
        let mut p = Pointer::new(PointerConfig { dwell: true, ..BASE });
        p.moved(t(1), (9.0, 9.0), 0);
        p.pressed(t(1), 100);
        assert_eq!(p.released(t(1), 150), Some(1));
        assert_eq!(p.tick(5000), None);
        p.moved(Some(Target { cell: 2, repeats: true, on_release: false, dwell: Dwell::Never }), (9.0, 9.0), 5001);
        assert_eq!(p.tick(9000), None);
    }
}
