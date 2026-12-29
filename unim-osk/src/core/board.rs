//! 판(글쇠 배치). 모든 것을 칸 하나하나로 다룬다 — 도구 단추와 설정 줄도 칸이라 누르기·머물기·주사가
//! 똑같이 통한다. 크기 단위는 글자키 한 칸(1u)이다.

use serde::{Deserialize, Serialize};
use unim_keymap_common::board::{ROWS, SPECIAL_HANGUL, SPECIAL_HANJA, char_key};

use super::modifier::Modifier;
use super::scan::ScanTree;

/// 칸 사이의 빈 곳을 눌러도 이만큼 안에 있으면 가까운 칸으로 본다.
const NEAR_U: f32 = 0.6;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BoardKind {
    /// 기능키와 이동 글쇠까지.
    Full,
    /// 글자판과 화살표.
    #[default]
    Compact,
    /// 왼쪽 절반 아래에 오른쪽 절반을 쌓은 좁은 판.
    OneHand,
    Numpad,
    /// 천지인·나랏글 같은 키패드 자판의 열두 글쇠.
    Keypad,
}

pub const BOARDS: [BoardKind; 5] =
    [BoardKind::Full, BoardKind::Compact, BoardKind::OneHand, BoardKind::Numpad, BoardKind::Keypad];

/// 도구 단추.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tool {
    /// 끌면 옮기고, 누르면 정해진 자리를 돈다.
    Move,
    NextBoard,
    ViewOnly,
    /// 갈마들이 자판의 차례 바꿔 보기(배열 보기에서만).
    Turn,
    /// 배열 보기를 비치게.
    Fade,
    /// 배열 보기에서 누름을 아래 창으로 통과.
    PassThrough,
    RestDwell,
    Settings,
    Hide,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Action {
    /// evdev 번호.
    Key(u16),
    /// 키패드 자판의 글쇠. 휴대폰 글쇠판을 위에서 아래로, 왼쪽에서 오른쪽으로 센 줄과 칸.
    Pad(u8, u8),
    /// 키패드 자판에서 글자를 끊고 다음 글자로(숫자패드 `+`).
    PadNext,
    /// 키패드 자판을 바꾼다.
    PadLayout,
    Modifier(Modifier),
    HoldModifiers,
    SwitchWindow,
    Tool(Tool),
    /// 설정 줄의 이름과 값(누를 것이 없다).
    Label(usize),
    Value(usize),
    /// 설정 줄의 −/+ (항목 번호, 방향).
    Step(usize, i32),
    SettingsPage(i32),
    SettingsBack,
    About,
    OpenUnimSettings,
    Reset,
}

impl Action {
    pub fn is_static(self) -> bool {
        matches!(self, Self::Label(_) | Self::Value(_))
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Cell {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub action: Action,
    /// 주사 묶음.
    pub group: u8,
    /// 글자키의 QWERTY 글자.
    pub ascii: Option<u8>,
    /// 글자키가 아닐 때의 이름(`@` 로 시작하면 번역한다).
    pub name: &'static str,
}

impl Cell {
    /// 누르고 있으면 되풀이하는 칸인가.
    pub fn repeats(&self) -> bool {
        // 한/영·한자는 되풀이하면 상태가 뒤집히거나 창이 깜박인다.
        matches!(self.action, Action::Key(c) if !matches!(c, 122 | 123 | 58 | 69 | 70 | 1))
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Board {
    pub cells: Vec<Cell>,
    pub width: f32,
    pub height: f32,
}

/// 키패드 자판의 「다음 글자」가 보내는 숫자패드 `+`.
pub const PAD_NEXT: u16 = 78;

/// 키패드 자판의 자리가 보낼 숫자패드 글쇠. `by_digit` 는 엔진 설정 `keypad_arrangement` 가 `digit`,
/// 곧 숫자패드의 1·2·3 이 휴대폰의 맨 윗줄 구실을 하는가이다.
pub fn pad_code(row: u8, col: u8, by_digit: bool) -> u16 {
    if row >= 3 {
        return [55, 82, 83][usize::from(col.min(2))];
    }
    // 숫자패드는 위에서부터 7·8·9(71~), 4·5·6(75~), 1·2·3(79~)이다.
    let line = if by_digit { 2 - row } else { row };
    71 + u16::from(line) * 4 + u16::from(col)
}

/// 숫자패드 글쇠에 적힌 글자.
pub fn pad_digit(code: u16) -> &'static str {
    match code {
        71 => "7",
        72 => "8",
        73 => "9",
        75 => "4",
        76 => "5",
        77 => "6",
        79 => "1",
        80 => "2",
        81 => "3",
        82 => "0",
        83 => ".",
        55 => "*",
        78 => "+",
        _ => "",
    }
}

const TOOLS: u8 = 0;
const KEYS: u8 = 1;
const SIDE: u8 = 2;

struct Builder {
    cells: Vec<Cell>,
    y: f32,
}

impl Builder {
    fn row(&mut self, x0: f32, group: u8, items: &[(Action, f32, Option<u8>, &'static str)]) {
        self.row_at(x0, self.y, group, items);
        self.y += 1.0;
    }

    fn row_at(&mut self, x0: f32, y: f32, group: u8, items: &[(Action, f32, Option<u8>, &'static str)]) {
        let mut x = x0;
        for &(action, w, ascii, name) in items {
            self.cells.push(Cell { x, y, w, action, group, ascii, name });
            x += w;
        }
    }
}

type Item = (Action, f32, Option<u8>, &'static str);

fn key(code: u16, w: f32, name: &'static str) -> Item {
    (Action::Key(code), w, None, name)
}

fn modifier(m: Modifier, w: f32) -> Item {
    let name = match m {
        Modifier::Ctrl => "Ctrl",
        Modifier::Alt => "Alt",
        Modifier::Shift => "Shift",
        Modifier::Super => "@super",
    };
    (Action::Modifier(m), w, None, name)
}

/// 글자키 여럿.
fn chars(s: &str) -> Vec<Item> {
    s.bytes()
        .filter_map(char_key)
        .map(|k| (Action::Key(k.evdev), 1.0, k.ascii, ""))
        .collect()
}

fn joined(parts: &[&[Item]]) -> Vec<Item> {
    parts.concat()
}

/// 공용 106키 표의 한 줄. 조합 글쇠는 걸어 두는 칸으로 바꾼다.
fn table_row(r: usize) -> Vec<Item> {
    ROWS[r]
        .iter()
        .map(|k| {
            let m = match k.evdev {
                42 | 54 => Some(Modifier::Shift),
                29 | 97 => Some(Modifier::Ctrl),
                56 | 100 => Some(Modifier::Alt),
                125 => Some(Modifier::Super),
                _ => None,
            };
            m.map_or_else(|| (Action::Key(k.evdev), k.width, k.ascii, k.special.unwrap_or("")), |m| modifier(m, k.width))
        })
        .collect()
}

const HOLD: Action = Action::HoldModifiers;
const SWITCH: Action = Action::SwitchWindow;

/// 판을 만든다. `tools` 는 맨 위 도구 줄에 놓을 단추들이다.
pub fn build(kind: BoardKind, tools: &[Tool]) -> Board {
    use Modifier::{Alt, Ctrl, Shift, Super};
    let width = match kind {
        BoardKind::Full => 18.0,
        BoardKind::Compact => 15.0,
        BoardKind::OneHand => 8.0,
        BoardKind::Numpad | BoardKind::Keypad => 6.0,
    };
    let mut b = Builder { cells: Vec::new(), y: 0.0 };
    tool_rows(&mut b, width, tools);
    let top = b.y;
    match kind {
        BoardKind::Full => {
            const F: [&str; 12] =
                ["F1", "F2", "F3", "F4", "F5", "F6", "F7", "F8", "F9", "F10", "F11", "F12"];
            const F_CODE: [u16; 12] = [59, 60, 61, 62, 63, 64, 65, 66, 67, 68, 87, 88];
            let f: Vec<Item> = F_CODE.iter().zip(F).map(|(c, n)| key(*c, 1.0, n)).collect();
            b.row(0.0, KEYS, &joined(&[&[key(1, 1.0, "Esc")], &f, &[(SWITCH, 2.0, None, "@switch_window")]]));
            for r in 0..ROWS.len() {
                b.row(0.0, KEYS, &table_row(r));
            }
            let side: [(f32, &[Item]); 6] = [
                (15.0, &[key(99, 1.0, "PrtSc"), key(70, 1.0, "ScrLk"), key(119, 1.0, "Pause")]),
                (15.0, &[key(110, 1.0, "Ins"), key(102, 1.0, "Home"), key(104, 1.0, "PgUp")]),
                (15.0, &[key(111, 1.0, "Del"), key(107, 1.0, "End"), key(109, 1.0, "PgDn")]),
                (15.0, &[(HOLD, 3.0, None, "@hold")]),
                (16.0, &[key(103, 1.0, "↑")]),
                (15.0, &[key(105, 1.0, "←"), key(108, 1.0, "↓"), key(106, 1.0, "→")]),
            ];
            let mut y = top;
            for (x, items) in side {
                b.row_at(x, y, SIDE, items);
                y += 1.0;
            }
        }
        BoardKind::Compact => {
            for r in 0..4 {
                b.row(0.0, KEYS, &table_row(r));
            }
            b.row(0.0, KEYS, &[
                key(1, 1.0, "Esc"),
                modifier(Ctrl, 1.25),
                modifier(Super, 1.25),
                modifier(Alt, 1.25),
                key(123, 1.25, SPECIAL_HANJA),
                key(57, 3.5, "Space"),
                key(122, 1.5, SPECIAL_HANGUL),
                key(105, 1.0, "←"),
                key(108, 1.0, "↓"),
                key(103, 1.0, "↑"),
                key(106, 1.0, "→"),
            ]);
        }
        BoardKind::OneHand => {
            let left: [Vec<Item>; 4] = [
                joined(&[&chars("`123456"), &[key(14, 1.0, "@erase")]]),
                joined(&[&[key(15, 1.0, "Tab")], &chars("qwert"), &[key(111, 1.0, "Del"), key(1, 1.0, "Esc")]]),
                joined(&[&[modifier(Ctrl, 1.0)], &chars("asdfg"), &[key(28, 2.0, "Enter")]]),
                joined(&[&[modifier(Shift, 1.0)], &chars("zxcvb"), &[key(57, 2.0, "Space")]]),
            ];
            let right: [Vec<Item>; 5] = [
                joined(&[&chars("7890-=\\"), &[key(14, 1.0, "@erase")]]),
                joined(&[&chars("yuiop[]"), &[modifier(Alt, 1.0)]]),
                joined(&[&chars("hjkl;'"), &[key(28, 2.0, "Enter")]]),
                joined(&[&chars("nm,./"), &[key(103, 1.0, "↑"), modifier(Shift, 2.0)]]),
                vec![
                    key(122, 1.5, SPECIAL_HANGUL),
                    key(123, 1.5, SPECIAL_HANJA),
                    modifier(Super, 1.0),
                    (SWITCH, 1.0, None, "@switch_window_short"),
                    key(105, 1.0, "←"),
                    key(108, 1.0, "↓"),
                    key(106, 1.0, "→"),
                ],
            ];
            for row in &left {
                b.row(0.0, KEYS, row);
            }
            for row in &right {
                b.row(0.0, SIDE, row);
            }
        }
        BoardKind::Numpad => {
            let rows: [&[Item]; 5] = [
                &[key(69, 1.0, "Num"), key(98, 1.0, "/"), key(55, 1.0, "*"), key(74, 1.0, "-"), key(14, 2.0, "@erase")],
                &[key(71, 1.0, "7"), key(72, 1.0, "8"), key(73, 1.0, "9"), key(78, 1.0, "+"), key(102, 1.0, "Home"), key(104, 1.0, "PgUp")],
                &[key(75, 1.0, "4"), key(76, 1.0, "5"), key(77, 1.0, "6"), key(15, 1.0, "Tab"), key(107, 1.0, "End"), key(109, 1.0, "PgDn")],
                &[key(79, 1.0, "1"), key(80, 1.0, "2"), key(81, 1.0, "3"), key(103, 1.0, "↑"), key(96, 2.0, "Enter")],
                &[key(82, 1.0, "0"), key(83, 1.0, "."), key(105, 1.0, "←"), key(108, 1.0, "↓"), key(106, 1.0, "→"), key(122, 1.0, SPECIAL_HANGUL)],
            ];
            for row in rows {
                b.row(0.0, KEYS, row);
            }
        }
        BoardKind::Keypad => keypad_rows(&mut b),
    }
    Board { cells: b.cells, width, height: b.y }
}

/// 키패드 자판: 열두 글쇠와 오른쪽 기둥, 아랫줄. 떨리는 손과 머물기에 맞게 한 칸 반 폭으로 놓는다.
fn keypad_rows(b: &mut Builder) {
    let side: [Item; 4] = [
        key(14, 1.5, "@erase"),
        (Action::PadNext, 1.5, None, ""),
        key(57, 1.5, "Space"),
        key(28, 1.5, "Enter"),
    ];
    for (row, item) in (0..).zip(side) {
        let keys: Vec<Item> = (0..3).map(|col| (Action::Pad(row, col), 1.5, None, "")).collect();
        b.row_at(4.5, b.y, SIDE, &[item]);
        b.row(0.0, KEYS, &keys);
    }
    b.row(0.0, SIDE, &[
        key(122, 1.5, SPECIAL_HANGUL),
        (Action::PadLayout, 1.5, None, "@pad_layout"),
        key(123, 1.0, SPECIAL_HANJA),
        key(105, 1.0, "←"),
        key(106, 1.0, "→"),
    ]);
}

/// 도구 줄. 칸이 너무 좁아지지 않게 줄을 나누고, 줄마다 폭을 꽉 채운다.
fn tool_rows(b: &mut Builder, width: f32, tools: &[Tool]) {
    let per_row = unim_num::f32_to_usize(width / 1.5).max(1);
    let rows = tools.len().div_ceil(per_row).max(1);
    for chunk in tools.chunks(tools.len().div_ceil(rows).max(1)) {
        let w = width / unim_num::usize_to_f32(chunk.len());
        let items: Vec<Item> = chunk.iter().map(|t| (Action::Tool(*t), w, None, tool_name(*t))).collect();
        b.row(0.0, TOOLS, &items);
    }
}

fn tool_name(t: Tool) -> &'static str {
    match t {
        Tool::Move => "@tool_move",
        Tool::NextBoard => "@tool_board",
        Tool::ViewOnly => "@tool_view",
        Tool::Turn => "@tool_turn",
        Tool::Fade => "@tool_fade",
        Tool::PassThrough => "@tool_pass",
        Tool::RestDwell => "@tool_rest",
        Tool::Settings => "@tool_settings",
        Tool::Hide => "@tool_hide",
    }
}

/// 설정 화면 한 쪽의 줄 수.
pub const SETTINGS_ROWS: usize = 5;

/// 설정 화면: 줄마다 이름 · − · 값 · +. `items` 는 이 쪽에 보일 항목 번호다.
pub fn settings(items: &[usize], pages: usize) -> Board {
    let mut b = Builder { cells: Vec::new(), y: 0.0 };
    b.row(0.0, TOOLS, &[
        (Action::Tool(Tool::Move), 2.5, None, "@tool_move"),
        (Action::SettingsBack, 3.5, None, "@settings_back"),
        (Action::SettingsPage(-1), 3.0, None, "@settings_prev"),
        (Action::SettingsPage(1), 3.0, None, "@settings_next"),
        (Action::Tool(Tool::Hide), 2.0, None, "@tool_hide"),
    ]);
    if pages <= 1 {
        b.cells.retain(|c| !matches!(c.action, Action::SettingsPage(_)));
    }
    for &i in items {
        b.row(0.0, KEYS, &[
            (Action::Label(i), 7.0, None, ""),
            (Action::Step(i, -1), 1.5, None, "−"),
            (Action::Value(i), 4.0, None, ""),
            (Action::Step(i, 1), 1.5, None, "+"),
        ]);
    }
    b.y = unim_num::usize_to_f32(SETTINGS_ROWS + 1);
    b.row(0.0, SIDE, &[
        (Action::About, 4.0, None, "@settings_about"),
        (Action::OpenUnimSettings, 5.0, None, "@settings_unim"),
        (Action::Reset, 5.0, None, "@settings_reset"),
    ]);
    Board { cells: b.cells, width: 14.0, height: b.y }
}

impl Board {
    /// 점에 있는 칸. 글쇠 사이나 가장자리의 빈 곳은 가까운 칸으로 친다.
    pub fn hit(&self, x: f32, y: f32) -> Option<usize> {
        self.cells
            .iter()
            .enumerate()
            .filter(|(_, c)| !c.action.is_static())
            .map(|(i, c)| {
                let dx = (c.x - x).max(x - c.x - c.w).max(0.0);
                let dy = (c.y - y).max(y - c.y - 1.0).max(0.0);
                (i, dx.hypot(dy))
            })
            .filter(|(_, d)| *d <= NEAR_U)
            .min_by(|a, b| a.1.total_cmp(&b.1))
            .map(|(i, _)| i)
    }

    /// 주사할 순서: 묶음 → 줄 → 칸. `allow` 가 거르는 칸(꺼진 단추 등)은 뺀다.
    pub fn scan_tree(&self, allow: impl Fn(&Cell) -> bool) -> ScanTree {
        [KEYS, SIDE, TOOLS]
            .into_iter()
            .map(|g| {
                let mut rows: Vec<(f32, Vec<usize>)> = Vec::new();
                for (i, c) in self.cells.iter().enumerate() {
                    if c.group != g || c.action.is_static() || !allow(c) {
                        continue;
                    }
                    match rows.iter_mut().find(|(y, _)| (*y - c.y).abs() < 0.01) {
                        Some((_, row)) => row.push(i),
                        None => rows.push((c.y, vec![i])),
                    }
                }
                rows.into_iter().map(|(_, r)| r).collect()
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const ALL: [Tool; 7] = [
        Tool::Move,
        Tool::NextBoard,
        Tool::ViewOnly,
        Tool::RestDwell,
        Tool::Settings,
        Tool::Hide,
        Tool::Fade,
    ];

    /// 칸이 겹치거나 판을 넘지 않고, 글자판에는 글자키 47개가 모두 있다.
    #[test]
    fn boards_tile_without_overlap_and_keep_every_character() {
        for kind in BOARDS {
            let b = build(kind, &ALL);
            for (i, c) in b.cells.iter().enumerate() {
                assert!(c.x >= 0.0 && c.x + c.w <= b.width + 0.01 && c.y < b.height, "{kind:?} {c:?}");
                for d in &b.cells[i + 1..] {
                    let overlap = (c.y - d.y).abs() < 0.5 && c.x + 0.01 < d.x + d.w && d.x + 0.01 < c.x + c.w;
                    assert!(!overlap, "{kind:?} {c:?} {d:?}");
                }
            }
            let letters = b.cells.iter().filter(|c| c.ascii.is_some()).count();
            assert_eq!(letters, if matches!(kind, BoardKind::Numpad | BoardKind::Keypad) { 0 } else { 47 }, "{kind:?}");
            for wanted in [Action::Tool(Tool::Settings), Action::Tool(Tool::Hide), Action::Key(122)] {
                assert!(b.cells.iter().any(|c| c.action == wanted), "{kind:?} {wanted:?}");
            }
        }
    }

    /// 자리와 숫자패드 글쇠의 짝이 엔진(`InputEngine::keypad_op`)과 같다.
    #[test]
    fn pad_cells_send_the_keys_the_engine_expects() {
        let sent = |by_digit| -> Vec<&str> {
            (0..4).flat_map(|r| (0..3).map(move |c| pad_digit(pad_code(r, c, by_digit)))).collect()
        };
        assert_eq!(sent(false).concat(), "789456123*0.");
        assert_eq!(sent(true).concat(), "123456789*0.");
    }

    #[test]
    fn hit_uses_the_nearest_cell_in_gaps() {
        let b = build(BoardKind::Full, &ALL);
        let up = b.cells.iter().position(|c| c.action == Action::Key(103)).unwrap();
        let c = b.cells[up];
        assert_eq!(b.hit(c.x + 0.5, c.y + 0.5), Some(up));
        assert_eq!(b.hit(c.x + 1.2, c.y + 0.5), Some(up), "화살표 옆 빈 곳");
        assert_eq!(b.hit(-3.0, 0.5), None);
    }

    #[test]
    fn scan_tree_reaches_every_pressable_cell_once() {
        let b = settings(&[0, 1, 2], 3);
        let tree = b.scan_tree(|_| true);
        let mut seen: Vec<usize> = tree.concat().concat();
        seen.sort_unstable();
        let all: Vec<usize> =
            b.cells.iter().enumerate().filter(|(_, c)| !c.action.is_static()).map(|(i, _)| i).collect();
        assert_eq!(seen, all);
    }
}
