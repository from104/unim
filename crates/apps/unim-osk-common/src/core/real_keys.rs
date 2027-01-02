//! 실제 키보드로 누르고 있는 글쇠. 입력기가 알려 준 것만 알며, 화면에 비추는 동안만 쥐고 있다가 잊는다.

use super::Ms;
use super::board::{Action, Board};
use super::modifier::Modifier;

/// 뗀 때를 모르는 글쇠와 아주 짧게 누른 글쇠도 이만큼은 비춘다.
const TAP_MS: Ms = 180;
/// 떼었다는 소식을 놓쳐도 언제까지나 켜져 있지 않게 한다. 누르고 있으면 되풀이 신호가 이어 준다.
const HELD_MS: Ms = 1000;
/// 조합 글쇠는 되풀이하지 않는다.
const MODIFIER_MS: Ms = 5000;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Stroke {
    Down,
    Up,
    /// 눌렸다는 것만 안다(Linux 데몬).
    #[cfg_attr(windows, allow(dead_code))]
    Tap,
}

#[derive(Debug, Clone, Copy)]
struct Held {
    code: u16,
    since: Ms,
    until: Ms,
}

#[derive(Debug, Default)]
pub struct RealKeys(Vec<Held>);

impl RealKeys {
    pub fn stroke(&mut self, code: u16, stroke: Stroke, now: Ms) {
        self.0.retain(|h| now < h.until);
        let known = self.0.iter_mut().find(|h| h.code == code);
        let until = match stroke {
            Stroke::Down if kind_of(code).is_some() => now + MODIFIER_MS,
            Stroke::Down => now + HELD_MS,
            Stroke::Tap => now + TAP_MS,
            Stroke::Up => {
                if let Some(h) = known {
                    h.until = now.max(h.since + TAP_MS);
                }
                return;
            }
        };
        match known {
            // 누르고 있는 것을 「눌렸다」는 소식이 줄이지 않는다.
            Some(h) => h.until = h.until.max(until),
            None => self.0.push(Held { code, since: now, until }),
        }
    }

    pub fn clear(&mut self) {
        self.0.clear();
    }

    /// 비추는 것이 있는가. 있으면 때맞춰 다시 그려야 한다.
    #[must_use]
    pub fn any(&self) -> bool {
        !self.0.is_empty()
    }

    /// 지금 비출 칸들. `toggles` 는 한/영 전환키로 정한 글쇠다.
    pub fn cells(&mut self, board: &Board, toggles: &[u16], now: Ms) -> Vec<usize> {
        self.0.retain(|h| now < h.until);
        self.0.iter().filter_map(|h| cell_of(board, h.code, toggles)).collect()
    }
}

/// 조합 글쇠와, 그것이 오른쪽 것인가.
fn kind_of(code: u16) -> Option<(Modifier, bool)> {
    Some(match code {
        29 => (Modifier::Ctrl, false),
        97 => (Modifier::Ctrl, true),
        42 => (Modifier::Shift, false),
        54 => (Modifier::Shift, true),
        56 => (Modifier::Alt, false),
        100 => (Modifier::Alt, true),
        125 => (Modifier::Super, false),
        126 => (Modifier::Super, true),
        _ => return None,
    })
}

/// 실제 글쇠의 자리에 있는 칸.
fn cell_of(board: &Board, code: u16, toggles: &[u16]) -> Option<usize> {
    let key = |code| board.cells.iter().position(|c| c.action == Action::Key(code));
    if let Some(i) = key(code) {
        return Some(i);
    }
    // 오른쪽 Alt 처럼 한/영으로 쓰는 글쇠는 판에서 한/영 칸이 그 자리다.
    if toggles.contains(&code) {
        return key(122);
    }
    let (kind, right) = kind_of(code)?;
    let same = |c: &super::board::Cell| c.action == Action::Modifier(kind);
    let (first, last) = (board.cells.iter().position(same)?, board.cells.iter().rposition(same)?);
    Some(if right { last } else { first })
}

#[cfg(test)]
mod tests {
    use super::super::board::{Bar, BoardKind, build, numpad_popup};
    use super::*;

    #[test]
    fn keys_light_while_held_and_go_out_by_themselves() {
        let board = build(BoardKind::Compact, &Bar { tools: &[], view_only: false, foot: false, text: &|_| 0.5 });
        let mut r = RealKeys::default();
        r.stroke(30, Stroke::Down, 0);
        r.stroke(30, Stroke::Tap, 5);
        r.stroke(30, Stroke::Up, 20);
        assert_eq!(r.cells(&board, &[], 100).len(), 1, "짧게 눌러도 보인다");
        assert!(r.cells(&board, &[], 200).is_empty() && !r.any());
        r.stroke(30, Stroke::Down, 1000);
        r.stroke(30, Stroke::Down, 1900);
        assert_eq!(r.cells(&board, &[], 2500).len(), 1);
        assert!(r.cells(&board, &[], 3000).is_empty(), "떼었다는 소식을 놓쳤다");
    }

    #[test]
    fn keys_light_at_their_own_place() {
        let board = build(BoardKind::Full, &Bar { tools: &[], view_only: false, foot: false, text: &|_| 0.5 });
        let at = |code, toggles: &[u16]| cell_of(&board, code, toggles).map(|i| board.cells[i]);
        let (left, right) = (at(42, &[]).unwrap(), at(54, &[]).unwrap());
        assert!(left.x < right.x);
        assert_eq!(at(100, &[122, 100]).unwrap().action, Action::Key(122));
        assert_eq!(at(240, &[]), None);
        let pad = numpad_popup();
        assert_eq!(pad.cells[cell_of(&pad, 79, &[]).unwrap()].action, Action::Key(79));
        assert_eq!(cell_of(&pad, 30, &[]), None);
    }
}
