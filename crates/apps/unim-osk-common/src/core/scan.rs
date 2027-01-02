//! 스위치 하나 또는 둘로 칸을 고르는 주사. 묶음 → 줄 → 칸 순으로 좁힌다.

use super::Ms;

/// 아무것도 고르지 않고 이만큼 돌면 멈춘다.
const MAX_LOOPS: usize = 2;

/// 묶음 → 줄 → 칸 번호.
pub type ScanTree = Vec<Vec<Vec<usize>>>;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Level {
    Group,
    Row,
    Cell,
}

#[derive(Debug)]
pub struct Scanner {
    tree: ScanTree,
    /// 저절로 넘어가는 간격. `None` 이면 스위치 둘(다음·고르기)로 직접 넘긴다.
    pub auto_ms: Option<Ms>,
    level: Level,
    group: usize,
    row: usize,
    cell: usize,
    steps: usize,
    stopped: bool,
    next_at: Ms,
}

impl Scanner {
    #[must_use]
    pub fn new(tree: ScanTree, auto_ms: Option<Ms>, now: Ms) -> Self {
        let tree = tree
            .into_iter()
            .map(|g| g.into_iter().filter(|r| !r.is_empty()).collect::<Vec<_>>())
            .filter(|g| !g.is_empty())
            .collect();
        let mut s = Self {
            tree,
            auto_ms,
            level: Level::Group,
            group: 0,
            row: 0,
            cell: 0,
            steps: 0,
            stopped: false,
            next_at: 0,
        };
        s.restart(now);
        s
    }

    pub fn restart(&mut self, now: Ms) {
        (self.group, self.row, self.cell) = (0, 0, 0);
        self.stopped = false;
        self.enter(Level::Group, now);
    }

    fn enter(&mut self, level: Level, now: Ms) {
        self.level = level;
        self.steps = 0;
        self.next_at = now + self.auto_ms.unwrap_or(0);
    }

    fn len(&self) -> usize {
        match self.level {
            Level::Group => self.tree.len(),
            Level::Row => self.tree[self.group].len(),
            Level::Cell => self.tree[self.group][self.row].len(),
        }
    }

    /// 다음 것으로 넘어간다(스위치 둘의 「다음」).
    pub fn next(&mut self, now: Ms) {
        if self.tree.is_empty() {
            return;
        }
        if self.stopped {
            self.restart(now);
            return;
        }
        let len = self.len();
        let at = match self.level {
            Level::Group => &mut self.group,
            Level::Row => &mut self.row,
            Level::Cell => &mut self.cell,
        };
        *at = (*at + 1) % len;
        self.steps += 1;
        self.next_at = now + self.auto_ms.unwrap_or(0);
    }

    /// 지금 것을 고른다. 칸까지 내려갔으면 그 칸을 돌려주고 처음부터 다시 돈다.
    pub fn select(&mut self, now: Ms) -> Option<usize> {
        if self.tree.is_empty() {
            return None;
        }
        if self.stopped {
            self.restart(now);
            return None;
        }
        if self.level == Level::Group {
            self.row = 0;
            self.enter(Level::Row, now);
            // 줄이 하나뿐인 묶음은 줄 고르기를 건너뛴다.
            if self.len() > 1 {
                return None;
            }
        }
        if self.level == Level::Row {
            self.cell = 0;
            self.enter(Level::Cell, now);
            if self.len() > 1 {
                return None;
            }
        }
        let cell = self.tree[self.group][self.row][self.cell];
        self.restart(now);
        Some(cell)
    }

    /// 저절로 넘긴다. 화면이 바뀌어야 하면 참.
    pub fn tick(&mut self, now: Ms) -> bool {
        if self.auto_ms.is_none() || self.stopped || self.tree.is_empty() || now < self.next_at {
            return false;
        }
        if self.steps + 1 >= self.len() * MAX_LOOPS {
            self.stopped = true;
        } else {
            self.next(now);
        }
        true
    }

    /// 지금 밝힐 칸들. 멈췄으면 비어 있다.
    #[must_use]
    pub fn highlighted(&self) -> Vec<usize> {
        if self.stopped || self.tree.is_empty() {
            return Vec::new();
        }
        match self.level {
            Level::Group => self.tree[self.group].concat(),
            Level::Row => self.tree[self.group][self.row].clone(),
            Level::Cell => vec![self.tree[self.group][self.row][self.cell]],
        }
    }

    #[must_use]
    pub fn needs_tick(&self) -> bool {
        self.auto_ms.is_some() && !self.stopped
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tree() -> ScanTree {
        vec![vec![vec![0, 1]], vec![vec![2, 3], vec![4], vec![]]]
    }

    #[test]
    fn one_switch_narrows_group_row_cell() {
        let mut s = Scanner::new(tree(), Some(100), 0);
        assert_eq!(s.highlighted(), [0, 1]);
        assert!(s.tick(100));
        assert_eq!(s.highlighted(), [2, 3, 4]);
        assert_eq!(s.select(110), None);
        assert_eq!(s.highlighted(), [2, 3]);
        assert!(!s.tick(200), "고른 때부터 다시 센다");
        assert_eq!(s.select(205), None);
        assert!(s.tick(305));
        assert_eq!(s.select(310), Some(3));
        assert_eq!(s.highlighted(), [0, 1], "고른 뒤에는 처음부터");
    }

    #[test]
    fn single_choices_are_skipped() {
        let mut s = Scanner::new(tree(), None, 0);
        s.select(0); // 줄이 하나뿐 → 바로 칸
        assert_eq!(s.highlighted(), [0]);
        s.restart(0);
        s.next(0);
        s.select(0);
        s.next(0);
        assert_eq!(s.select(0), Some(4), "칸이 하나뿐인 줄은 바로 그 칸");
    }

    #[test]
    fn stops_after_two_loops_and_one_press_restarts() {
        let mut s = Scanner::new(tree(), Some(100), 0);
        let mut now = 0;
        while s.needs_tick() {
            now += 100;
            s.tick(now);
        }
        assert_eq!(now, 400, "묶음 둘을 두 바퀴");
        assert_eq!(s.highlighted(), Vec::<usize>::new());
        assert_eq!(s.select(now), None);
        assert_eq!(s.highlighted(), [0, 1]);
    }

    #[test]
    fn two_switches_have_no_time_limit() {
        let mut s = Scanner::new(tree(), None, 0);
        assert!(!s.tick(1_000_000));
        for _ in 0..9 {
            s.next(0);
        }
        assert_eq!(s.highlighted(), [2, 3, 4]);
    }

    #[test]
    fn an_empty_board_is_harmless() {
        let mut s = Scanner::new(vec![vec![vec![]]], Some(100), 0);
        s.next(0);
        assert!(!s.tick(500));
        assert_eq!(s.select(0), None);
        assert_eq!(s.highlighted(), Vec::<usize>::new());
    }
}
