//! 판(글쇠 배치). 모든 것을 칸 하나하나로 다룬다 — 도구 단추와 설정 줄도 칸이라 누르기·머물기·주사가
//! 똑같이 통한다. 크기 단위는 글자키 한 칸(1u)이고, 좌표는 창 왼쪽 위에서 잰다(둘레의 여백 포함).

use serde::{Deserialize, Serialize};
use unim_keymap_common::board::{ROWS, SPECIAL_HANGUL, SPECIAL_HANJA, char_key};

use super::modifier::Modifier;
use super::scan::ScanTree;

/// 칸 사이의 빈 곳을 눌러도 이만큼 안에 있으면 가까운 칸으로 본다.
const NEAR_U: f32 = 0.6;

/// 기준 크기(글자키 48px)에서 잰 픽셀을 칸 단위로.
const fn px(v: f32) -> f32 {
    v / 48.0
}

/// 창 둘레의 여백.
const PAD: f32 = px(10.0);
/// 넓은 판의 도구 줄. 아이콘 옆에 이름을 적는다.
const BAR: f32 = px(52.0);
/// 좁은 판의 도구 줄 하나. 아이콘 아래에 이름을 적는다.
const NARROW_BAR: f32 = px(56.0);
/// 아래 상태 줄.
pub const FOOT: f32 = px(32.0);
/// 설정 화면 한 줄.
const SETTING_ROW: f32 = px(52.0);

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
    /// 없앤 「키패드 한글」 판을 골라 두었던 설정은 이 판으로 읽는다.
    #[serde(alias = "keypad")]
    Numpad,
}

pub const BOARDS: [BoardKind; 4] = [BoardKind::Full, BoardKind::Compact, BoardKind::OneHand, BoardKind::Numpad];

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
    /// 키패드 자판의 목록을 펴고 접는다(숫자패드 팝업).
    PadLayout,
    /// 목록에서 몇째 키패드 자판을 고른다.
    PadChoice(usize),
    Modifier(Modifier),
    HoldModifiers,
    SwitchWindow,
    Tool(Tool),
    /// 이 판으로 바꾼다(넓은 판의 도구 줄).
    Board(BoardKind),
    /// 설정 줄의 이름과 값(누를 것이 없다).
    Label(usize),
    Value(usize),
    /// 설정 줄의 −/+ (항목 번호, 방향).
    Step(usize, i32),
    /// 설정 줄의 켬/끔 단추.
    Toggle(usize),
    /// 설정 줄에서 고르는 단추 (항목 번호, 몇째).
    Choose(usize, usize),
    /// 설정의 이 쪽으로.
    SettingsPage(usize),
    SettingsBack,
    About,
    OpenUnimSettings,
    Reset,
}

impl Action {
    #[must_use]
    pub fn is_static(self) -> bool {
        matches!(self, Self::Label(_) | Self::Value(_))
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Cell {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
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
    #[must_use]
    pub fn repeats(&self) -> bool {
        // 한/영·한자는 되풀이하면 상태가 뒤집히거나 창이 깜박인다.
        matches!(self.action, Action::Key(c) if !matches!(c, 122 | 123 | 58 | 69 | 70 | 1))
    }
}

/// 칸 뒤에 까는 바탕.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ShapeKind {
    /// 고르는 단추 여럿이 들어앉는 홈.
    Trough,
    Card,
    Line,
    /// 창이 비칠 때 글의 뒤를 받친다. 비치지 않으면 보이지 않는다.
    Backing,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Shape {
    pub kind: ShapeKind,
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct Board {
    pub cells: Vec<Cell>,
    pub shapes: Vec<Shape>,
    pub width: f32,
    pub height: f32,
    /// 도구 줄의 높이.
    pub bar: f32,
    /// 도구 줄에서 제목을 적을 자리(왼쪽 끝, 폭)와 안내 문구까지 적을 수 있는 폭. 좁은 판에는 없다.
    pub title: Option<(f32, f32, f32)>,
    /// 아래에 상태 줄이 있는가.
    pub foot: bool,
}

/// 도구 줄에 놓을 것.
pub struct Bar<'a> {
    pub tools: &'a [Tool],
    /// 배열만 보는 중이면 판 고르기 대신 도구를 더 놓고, 상태 줄을 둔다.
    pub view_only: bool,
    /// 상태 줄을 둔다. 스위치로 고를 때는 안내 문구가 판 고르개를 가리면 안 된다.
    pub foot: bool,
    /// 이름(번역 열쇠)을 도구 줄 글자 크기로 적은 폭.
    pub text: &'a dyn Fn(&str) -> f32,
}

/// 키패드 자판의 자리가 보낼 숫자패드 글쇠. `by_digit` 는 엔진 설정 `keypad_arrangement` 가 `digit`,
/// 곧 숫자패드의 1·2·3 이 휴대폰의 맨 윗줄 구실을 하는가이다.
#[must_use]
pub fn pad_code(row: u8, col: u8, by_digit: bool) -> u16 {
    if row >= 3 {
        return [55, 82, 83][usize::from(col.min(2))];
    }
    // 숫자패드는 위에서부터 7·8·9(71~), 4·5·6(75~), 1·2·3(79~)이다.
    let line = if by_digit { 2 - row } else { row };
    71 + u16::from(line) * 4 + u16::from(col)
}

/// 숫자패드 글쇠에 적힌 글자.
#[must_use]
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
/// 설정의 쪽 이름들. 세로로 놓이지만 주사는 한 줄로 친다.
const NAV: u8 = 3;

struct Builder {
    cells: Vec<Cell>,
    shapes: Vec<Shape>,
    y: f32,
    /// 줄 높이.
    h: f32,
}

impl Builder {
    fn new() -> Self {
        Self { cells: Vec::new(), shapes: Vec::new(), y: 0.0, h: 1.0 }
    }

    /// `x0` 은 글쇠 자리의 왼쪽 끝에서 잰다.
    fn row(&mut self, x0: f32, group: u8, items: &[Item]) {
        self.row_at(x0, self.y, group, items);
        self.y += self.h;
    }

    fn row_at(&mut self, x0: f32, y: f32, group: u8, items: &[Item]) {
        let mut x = PAD + x0;
        for &(action, w, ascii, name) in items {
            self.cells.push(Cell { x, y, w, h: self.h, action, group, ascii, name });
            x += w;
        }
    }

    fn put(&mut self, group: u8, (x, y, w, h): (f32, f32, f32, f32), action: Action, name: &'static str) {
        self.cells.push(Cell { x, y, w, h, action, group, ascii: None, name });
    }

    fn shape(&mut self, kind: ShapeKind, (x, y, w, h): (f32, f32, f32, f32)) {
        self.shapes.push(Shape { kind, x, y, w, h });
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

/// 도구 줄에 이름을 옆으로 적을 만큼 넓지 않은 판인가.
#[must_use]
pub fn is_narrow(kind: BoardKind) -> bool {
    matches!(kind, BoardKind::OneHand | BoardKind::Numpad)
}

/// 판을 만든다.
#[allow(clippy::too_many_lines, reason = "판마다의 배열표를 한눈에 본다")]
#[must_use]
pub fn build(kind: BoardKind, bar: &Bar) -> Board {
    use Modifier::{Alt, Ctrl, Shift, Super};
    let width = match kind {
        BoardKind::Full => 18.3,
        BoardKind::Compact => 15.0,
        BoardKind::OneHand => 8.0,
        BoardKind::Numpad => 6.0,
    };
    let mut b = Builder::new();
    let title = if is_narrow(kind) {
        narrow_bar(&mut b, width, bar.tools);
        None
    } else {
        Some(wide_bar(&mut b, width, kind, bar))
    };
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
                (15.3, &[key(99, 1.0, "PrtSc"), key(70, 1.0, "ScrLk"), key(119, 1.0, "Pause")]),
                (15.3, &[key(110, 1.0, "Ins"), key(102, 1.0, "Home"), key(104, 1.0, "PgUp")]),
                (15.3, &[key(111, 1.0, "Del"), key(107, 1.0, "End"), key(109, 1.0, "PgDn")]),
                (15.3, &[(HOLD, 3.0, None, "@hold")]),
                (16.3, &[key(103, 1.0, "↑")]),
                (15.3, &[key(105, 1.0, "←"), key(108, 1.0, "↓"), key(106, 1.0, "→")]),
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
            // 두 절반이 눈에 갈리게 조금 띄운다.
            b.y += 0.25;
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
    }
    let foot = is_narrow(kind) || bar.view_only || bar.foot;
    Board {
        cells: b.cells,
        shapes: b.shapes,
        width: width + 2.0 * PAD,
        height: b.y + if foot { FOOT } else { PAD },
        bar: top,
        title,
        foot,
    }
}

/// 좁은 판의 도구 줄. 칸이 너무 좁아지지 않게 줄을 나누고, 줄마다 폭을 꽉 채운다.
fn narrow_bar(b: &mut Builder, width: f32, tools: &[Tool]) {
    const PER_ROW: usize = 5;
    let rows = tools.len().div_ceil(PER_ROW).max(1);
    b.h = NARROW_BAR;
    for chunk in tools.chunks(tools.len().div_ceil(rows).max(1)) {
        let w = width / unim_num::usize_to_f32(chunk.len());
        let items: Vec<Item> = chunk.iter().map(|t| (Action::Tool(*t), w, None, tool_name(*t))).collect();
        b.row(0.0, TOOLS, &items);
    }
    b.h = 1.0;
}

/// 도구 단추의 세로 자리(넓은 판).
const TOOL_Y: f32 = px(4.0);
const TOOL_H: f32 = px(46.0);
const GRIP: f32 = px(40.0);
/// 아이콘과 둘레를 뺀 단추 폭.
const TOOL_EXTRA: f32 = px(46.0);

/// 옮기기는 왼쪽 끝에, 나머지는 오른쪽 끝부터 놓는다. 제목 자리를 돌려준다.
fn bar_buttons(b: &mut Builder, width: f32, buttons: &[(Action, &'static str)], bar: &Bar) -> (f32, f32) {
    b.put(TOOLS, (PAD, TOOL_Y, GRIP, TOOL_H), Action::Tool(Tool::Move), "@tool_move");
    let mut right = PAD + width;
    let at = b.cells.len();
    for &(action, name) in buttons.iter().rev() {
        let w = (bar.text)(&name[1..]) + TOOL_EXTRA;
        right -= w;
        b.put(TOOLS, (right, TOOL_Y, w, TOOL_H), action, name);
    }
    // 주사와 화면 읽기는 왼쪽부터 간다.
    b.cells[at..].reverse();
    b.y = BAR;
    (PAD + GRIP + px(4.0), right)
}

/// 판 이름을 늘어놓을 때도 제목(한글·영문)에 남겨 두는 폭.
const TITLE: f32 = px(60.0);

fn wide_bar(b: &mut Builder, width: f32, kind: BoardKind, bar: &Bar) -> (f32, f32, f32) {
    let buttons = |next: bool| -> Vec<(Action, &'static str)> {
        let shown = bar.tools.iter().filter(|t| **t != Tool::Move && (next || **t != Tool::NextBoard));
        shown.map(|t| (Action::Tool(*t), tool_name(*t))).collect()
    };
    // 단추가 많거나 글이 길어 판 이름을 늘어놓을 자리가 없으면 차례로 바꾸는 단추 하나로 둔다.
    let used: f32 = buttons(false).iter().map(|(_, n)| (bar.text)(&n[1..]) + TOOL_EXTRA).sum();
    let left_over = width - GRIP - px(12.0) - TITLE - used;
    let width_of = |n: &str| ((bar.text)(&n[1..]) + px(24.0)).max(1.0);
    let names = [
        ["@board_full", "@board_compact", "@board_one_hand", "@board_numpad"],
        ["@board_full_short", "@board_compact_short", "@board_one_hand_short", "@board_numpad_short"],
    ];
    let fits = names.into_iter().find(|set| set.iter().map(|n| width_of(n)).sum::<f32>() + px(6.0) <= left_over);
    let names = fits.filter(|_| !bar.view_only);
    let (left, right) = bar_buttons(b, width, &buttons(names.is_none()), bar);
    let room = right - left - px(8.0);
    let Some(names) = names else { return (left, room, room) };
    let widths = names.map(width_of);
    let trough = widths.iter().sum::<f32>() + px(6.0);
    // 넓은 판에서는 가운데쯤에, 좁으면 단추들 바로 왼쪽에.
    let x = (PAD + width / 2.0 - trough / 2.0 - px(40.0)).max(left + TITLE).min(right - trough - px(8.0));
    b.shape(ShapeKind::Trough, (x, px(6.0), trough, px(42.0)));
    let mut at = x + px(3.0);
    let first = b.cells.len();
    for ((board, name), w) in BOARDS.into_iter().zip(names).zip(widths) {
        b.put(TOOLS, (at, px(5.0), w, px(44.0)), Action::Board(board), name);
        at += w;
    }
    debug_assert!(BOARDS.contains(&kind));
    // 옮기기 바로 뒤로.
    let n = b.cells.len() - first;
    b.cells[1..].rotate_right(n);
    (left, x - left - px(6.0), room)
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

/// 설정 줄을 바꾸는 단추의 모양.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Control {
    /// 이만큼의 값을 나란히 놓고 고른다.
    Segments(usize),
    /// − 값 +
    Stepper,
    Switch,
}

/// 설정 화면 한 쪽의 줄 수.
pub const SETTINGS_ROWS: usize = 5;

/// 설정 화면. 왼쪽에 쪽 이름, 오른쪽에 줄마다 이름과 바꾸는 단추. `items` 는 이 쪽에 보일 항목 번호와 모양이다.
#[allow(clippy::many_single_char_names, reason = "좌표와 폭이다")]
#[must_use]
pub fn settings(items: &[(usize, Control)], pages: &[&'static str], bar: &Bar) -> Board {
    const WIDTH: f32 = 14.5;
    const NAV_W: f32 = px(148.0);
    const STEPPER: f32 = px(216.0);
    let mut b = Builder::new();
    let (left, right) = bar_buttons(
        &mut b,
        WIDTH,
        &[(Action::SettingsBack, "@settings_back"), (Action::Tool(Tool::Hide), "@tool_hide")],
        bar,
    );
    let nav_h = SETTING_ROW * unim_num::usize_to_f32(SETTINGS_ROWS) / unim_num::usize_to_f32(pages.len().max(1));
    for (i, name) in pages.iter().enumerate() {
        let y = BAR + nav_h * unim_num::usize_to_f32(i);
        b.put(NAV, (PAD, y, NAV_W, nav_h), Action::SettingsPage(i), name);
    }
    b.shape(ShapeKind::Backing, (PAD, BAR, NAV_W, SETTING_ROW * unim_num::usize_to_f32(SETTINGS_ROWS)));
    let card = PAD + NAV_W + px(8.0);
    let card_w = PAD + WIDTH - card;
    let end = card + card_w - px(10.0);
    if !items.is_empty() {
        b.shape(ShapeKind::Card, (card, BAR, card_w, SETTING_ROW * unim_num::usize_to_f32(SETTINGS_ROWS)));
    }
    for (row, &(i, control)) in items.iter().enumerate() {
        let y = BAR + SETTING_ROW * unim_num::usize_to_f32(row);
        if row > 0 {
            b.shape(ShapeKind::Line, (card + px(16.0), y, card_w - px(32.0), px(1.0)));
        }
        let (cy, ch) = (y + px(4.0), px(44.0));
        let trough = |b: &mut Builder, w: f32| b.shape(ShapeKind::Trough, (end - w, y + px(5.0), w, px(42.0)));
        let used = match control {
            Control::Segments(n) => {
                let count = unim_num::usize_to_f32(n);
                let w = px(match n {
                    0..=3 => 78.0,
                    4 => 70.0,
                    _ => 66.0,
                });
                trough(&mut b, w * count);
                for k in 0..n {
                    let x = end - w * (count - unim_num::usize_to_f32(k));
                    b.put(KEYS, (x, cy, w, ch), Action::Choose(i, k), "");
                }
                w * count
            }
            Control::Stepper => {
                trough(&mut b, STEPPER);
                b.put(KEYS, (end - STEPPER, cy, 1.0, ch), Action::Step(i, -1), "−");
                b.put(KEYS, (end - STEPPER + 1.0, cy, STEPPER - 2.0, ch), Action::Value(i), "");
                b.put(KEYS, (end - 1.0, cy, 1.0, ch), Action::Step(i, 1), "+");
                STEPPER
            }
            Control::Switch => {
                let w = px(112.0);
                b.put(KEYS, (end - w, cy, w, ch), Action::Toggle(i), "");
                w
            }
        };
        let label = card + px(16.0);
        b.put(KEYS, (label, y, end - used - label - px(6.0), SETTING_ROW), Action::Label(i), "");
    }
    let y = BAR + SETTING_ROW * unim_num::usize_to_f32(SETTINGS_ROWS) + px(10.0);
    let foot = [
        (Action::About, "@settings_about"),
        (Action::OpenUnimSettings, "@settings_unim"),
        (Action::Reset, "@settings_reset"),
    ];
    let w = card_w / 3.0;
    let mut x = card;
    for (action, name) in foot {
        b.put(SIDE, (x, y, w, px(48.0)), action, name);
        x += w;
    }
    Board {
        cells: b.cells,
        shapes: b.shapes,
        width: WIDTH + 2.0 * PAD,
        height: y + px(48.0) + PAD,
        bar: BAR,
        title: Some((left, right - left - px(8.0), right - left - px(8.0))),
        foot: false,
    }
}

/// 숫자패드 팝업에서 글쇠 대신 한글 자판의 목록을 편 모습. 창의 크기와 머리 줄은 그대로다.
#[must_use]
pub fn numpad_choices(count: usize) -> Board {
    let mut board = numpad_popup();
    board.cells.retain(|c| c.group == TOOLS);
    let edge = px(8.0);
    let room = board.height - board.bar - edge;
    let h = px(58.0).min(room / unim_num::usize_to_f32(count.max(1)));
    for i in 0..count {
        let y = board.bar + unim_num::usize_to_f32(i) * h;
        let action = Action::PadChoice(i);
        board.cells.push(Cell { x: edge, y, w: board.width - 2.0 * edge, h, action, group: KEYS, ascii: None, name: "" });
    }
    board
}

/// 숫자패드 팝업: 실제 숫자패드와 같은 모양. 머리 줄에는 옮기기·자판 이름·숨기기가 있다.
#[must_use]
pub fn numpad_popup() -> Board {
    const P: f32 = px(8.0);
    const HEAD: f32 = px(46.0);
    // 실제 숫자패드의 자리: (글쇠, 칸, 줄, 폭, 높이).
    const PADS: [(u16, f32, f32, f32, f32); 17] = [
        (69, 0.0, 0.0, 1.0, 1.0),
        (98, 1.0, 0.0, 1.0, 1.0),
        (55, 2.0, 0.0, 1.0, 1.0),
        (74, 3.0, 0.0, 1.0, 1.0),
        (71, 0.0, 1.0, 1.0, 1.0),
        (72, 1.0, 1.0, 1.0, 1.0),
        (73, 2.0, 1.0, 1.0, 1.0),
        (78, 3.0, 1.0, 1.0, 2.0),
        (75, 0.0, 2.0, 1.0, 1.0),
        (76, 1.0, 2.0, 1.0, 1.0),
        (77, 2.0, 2.0, 1.0, 1.0),
        (79, 0.0, 3.0, 1.0, 1.0),
        (80, 1.0, 3.0, 1.0, 1.0),
        (81, 2.0, 3.0, 1.0, 1.0),
        (96, 3.0, 3.0, 1.0, 2.0),
        (82, 0.0, 4.0, 2.0, 1.0),
        (83, 2.0, 4.0, 1.0, 1.0),
    ];
    let u = px(58.0);
    let width = 4.0 * u + 2.0 * P;
    let mut b = Builder::new();
    b.put(TOOLS, (px(4.0), px(1.0), px(44.0), px(44.0)), Action::Tool(Tool::Move), "@tool_move");
    b.put(TOOLS, (px(48.0), px(1.0), width - px(98.0), px(44.0)), Action::PadLayout, "@pad_layout");
    b.put(TOOLS, (width - px(50.0), px(1.0), px(46.0), px(44.0)), Action::Tool(Tool::Hide), "@pad_hide");
    for (code, x, y, w, h) in PADS {
        b.put(KEYS, (P + x * u, HEAD + y * u, w * u, h * u), Action::Key(code), "");
    }
    Board { cells: b.cells, width, height: HEAD + 5.0 * u + P, bar: HEAD, ..Board::default() }
}

/// 숫자패드 글쇠가 맡은 키패드 자판의 자리. 자리가 없는 글쇠면 `None`.
#[must_use]
pub fn pad_place(code: u16, by_digit: bool) -> Option<(u8, u8)> {
    (0..4).flat_map(|r| (0..3).map(move |c| (r, c))).find(|(r, c)| pad_code(*r, *c, by_digit) == code)
}

impl Board {
    /// 점에 있는 칸. 글쇠 사이나 가장자리의 빈 곳은 가까운 칸으로 친다.
    #[must_use]
    pub fn hit(&self, x: f32, y: f32) -> Option<usize> {
        self.cells
            .iter()
            .enumerate()
            .filter(|(_, c)| !c.action.is_static())
            .map(|(i, c)| {
                let dx = (c.x - x).max(x - c.x - c.w).max(0.0);
                let dy = (c.y - y).max(y - c.y - c.h).max(0.0);
                (i, dx.hypot(dy))
            })
            .filter(|(_, d)| *d <= NEAR_U)
            .min_by(|a, b| a.1.total_cmp(&b.1))
            .map(|(i, _)| i)
    }

    /// 잡고 끌면 창이 옮겨지는 곳인가: 도구 줄에서 단추가 아닌 곳. 숫자패드 팝업의 자판 이름은 단추이면서
    /// 제목이라 함께 넣는다. 누름과 달리 가까운 칸으로 치지 않는다.
    #[must_use]
    pub fn grip(&self, x: f32, y: f32) -> bool {
        (0.0..self.bar).contains(&y)
            && self
                .cells
                .iter()
                .find(|c| (c.x..c.x + c.w).contains(&x) && (c.y..c.y + c.h).contains(&y))
                .is_none_or(|c| matches!(c.action, Action::Tool(Tool::Move) | Action::PadLayout))
    }

    /// 주사할 순서: 묶음 → 줄 → 칸. `allow` 가 거르는 칸(꺼진 단추 등)은 뺀다.
    pub fn scan_tree(&self, allow: impl Fn(&Cell) -> bool) -> ScanTree {
        [KEYS, NAV, SIDE, TOOLS]
            .into_iter()
            .map(|g| {
                let mut rows: Vec<(f32, Vec<usize>)> = Vec::new();
                for (i, c) in self.cells.iter().enumerate() {
                    if c.group != g || c.action.is_static() || !allow(c) {
                        continue;
                    }
                    match rows.iter_mut().find(|(y, _)| g == NAV || (*y - c.y).abs() < 0.03) {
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

    fn text(name: &str) -> f32 {
        unim_num::usize_to_f32(name.len()) * 0.1
    }

    fn bar(tools: &[Tool], view_only: bool) -> Bar<'_> {
        Bar { tools, view_only, foot: false, text: &text }
    }

    fn assert_tiled(b: &Board, what: &str) {
        for (i, c) in b.cells.iter().enumerate() {
            let inside = c.x >= 0.0 && c.x + c.w <= b.width + 0.01 && c.y >= 0.0 && c.y + c.h <= b.height + 0.01;
            assert!(inside && c.w > 0.3, "{what} {c:?}");
            for d in &b.cells[i + 1..] {
                let overlap = |a: f32, al: f32, b: f32, bl: f32| a + 0.01 < b + bl && b + 0.01 < a + al;
                assert!(!(overlap(c.x, c.w, d.x, d.w) && overlap(c.y, c.h, d.y, d.h)), "{what} {c:?} {d:?}");
            }
        }
    }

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
            let b = build(kind, &bar(&ALL, true));
            assert_tiled(&b, &format!("{kind:?} 보기"));
            let b = build(kind, &bar(&ALL[2..6], false));
            assert_tiled(&b, &format!("{kind:?}"));
            let short = Bar { tools: &ALL[..6], view_only: false, foot: true, text: &|_| 0.6 };
            let picked = build(kind, &short);
            assert_tiled(&picked, &format!("{kind:?} 짧은 이름"));
            assert_eq!(picked.cells.iter().any(|c| matches!(c.action, Action::Board(_))), !is_narrow(kind));
            let letters = b.cells.iter().filter(|c| c.ascii.is_some()).count();
            assert_eq!(letters, if kind == BoardKind::Numpad { 0 } else { 47 }, "{kind:?}");
            for wanted in [Action::Tool(Tool::Settings), Action::Tool(Tool::Hide), Action::Key(122)] {
                assert!(b.cells.iter().any(|c| c.action == wanted), "{kind:?} {wanted:?}");
            }
        }
        let rows = [(0, Control::Segments(4)), (1, Control::Stepper), (2, Control::Switch)];
        assert_tiled(&settings(&rows, &["@a", "@b"], &bar(&[], false)), "설정");
        assert_tiled(&numpad_popup(), "팝업");
    }

    /// 자리와 숫자패드 글쇠의 짝이 엔진(`InputEngine::keypad_op`)과 같다.
    #[test]
    fn pad_cells_send_the_keys_the_engine_expects() {
        let sent = |by_digit| -> Vec<&str> {
            (0..4).flat_map(|r| (0..3).map(move |c| pad_digit(pad_code(r, c, by_digit)))).collect()
        };
        assert_eq!(sent(false).concat(), "789456123*0.");
        assert_eq!(sent(true).concat(), "123456789*0.");
        assert_eq!((pad_place(71, false), pad_place(71, true), pad_place(96, false)), (Some((0, 0)), Some((2, 0)), None));
    }

    #[test]
    fn hit_uses_the_nearest_cell_in_gaps() {
        let b = build(BoardKind::Full, &bar(&ALL, false));
        let up = b.cells.iter().position(|c| c.action == Action::Key(103)).unwrap();
        let c = b.cells[up];
        assert_eq!(b.hit(c.x + 0.5, c.y + 0.5), Some(up));
        assert_eq!(b.hit(c.x + 1.2, c.y + 0.5), Some(up), "화살표 옆 빈 곳");
        assert_eq!(b.hit(-3.0, 0.5), None);
    }

    #[test]
    fn the_bar_outside_its_buttons_drags_the_window() {
        let b = build(BoardKind::Compact, &bar(&ALL, false));
        let (x, w, _) = b.title.unwrap();
        assert!(b.grip(x + w.min(TITLE) / 2.0, b.bar / 2.0), "제목");
        assert!(!b.grip(x, b.bar + 0.1), "글쇠");
        let middle = |c: &Cell| (c.x + c.w / 2.0, c.y + c.h / 2.0);
        for b in [b, numpad_popup(), numpad_choices(7)] {
            assert!(b.cells.iter().all(|c| c.y + c.h <= b.height), "창 안");
            for c in &b.cells {
                let (x, y) = middle(c);
                let drags = matches!(c.action, Action::Tool(Tool::Move) | Action::PadLayout);
                assert_eq!(b.grip(x, y), drags, "{c:?}");
            }
        }
    }

    #[test]
    fn scan_tree_reaches_every_pressable_cell_once() {
        let b = settings(&[(0, Control::Segments(3)), (1, Control::Stepper)], &["@a", "@b"], &bar(&[], false));
        let tree = b.scan_tree(|_| true);
        let mut seen: Vec<usize> = tree.concat().concat();
        seen.sort_unstable();
        let all: Vec<usize> =
            b.cells.iter().enumerate().filter(|(_, c)| !c.action.is_static()).map(|(i, _)| i).collect();
        assert_eq!(seen, all);
    }
}
