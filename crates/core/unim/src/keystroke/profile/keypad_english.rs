//! 숫자패드 영문 배열 — 휴대폰 글쇠판(ITU-T E.161)처럼 거듭 눌러 고른다.
//!
//! 배열이 하나뿐인 표준이라 자판 파일로 두지 않는다. 한글 키패드 자판([`super::keypad`])과 글쇠 자리
//! ([`PadPos`])를 함께 쓴다. 차례의 끝에는 그 글쇠의 숫자가 붙는다.

use super::keypad::PadPos;

/// 배열의 화면 이름. 우리말과 영어가 같다.
pub const ENGLISH_KEYPAD_LABEL: &str = "ABC";

/// 대소문자를 바꾸는 글쇠(숫자패드 `*`).
pub const CASE_KEY: PadPos = PadPos { row: 3, col: 0 };

/// 글쇠를 거듭 누르면 나오는 글자(숫자는 뺀다). 대소문자 글쇠는 빈 글.
#[must_use]
pub fn letters(pos: PadPos) -> &'static str {
    match (pos.row, pos.col) {
        (0, 0) => "'-@/:_\"()",
        (0, 1) => "abc",
        (0, 2) => "def",
        (1, 0) => "ghi",
        (1, 1) => "jkl",
        (1, 2) => "mno",
        (2, 0) => "pqrs",
        (2, 1) => "tuv",
        (2, 2) => "wxyz",
        (3, 1) => " ",
        (3, 2) => ".,?!",
        _ => "",
    }
}

/// 글쇠에 적을 글. 띄어쓰기 글쇠는 빈 글이다(화면이 제 말로 적는다).
#[must_use]
pub fn label(pos: PadPos) -> &'static str {
    match pos {
        CASE_KEY => "a/A",
        PadPos { row: 0, col: 0 } => "'-@",
        PadPos { row: 3, col: 1 } => "",
        _ => letters(pos),
    }
}

/// 치는 중인 영문 글자 하나.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LatinTap {
    pub pos: PadPos,
    order: Vec<char>,
    at: usize,
    upper: bool,
}

impl LatinTap {
    /// 글쇠 `pos` 의 첫 글자. `digit` 은 그 글쇠에 적힌 글자이고 이미 차례에 있으면 덧붙이지 않는다.
    #[must_use]
    pub fn new(pos: PadPos, digit: char, upper: bool) -> Self {
        let mut order: Vec<char> = letters(pos).chars().collect();
        if !order.contains(&digit) {
            order.push(digit);
        }
        Self { pos, order, at: 0, upper }
    }

    #[must_use]
    pub fn ch(&self) -> char {
        let c = self.order[self.at];
        if self.upper { c.to_ascii_uppercase() } else { c }
    }

    pub(crate) fn advance(&mut self) {
        self.at = (self.at + 1) % self.order.len();
    }

    /// 대소문자를 바꾼다. 글자가 아니면 그대로 두고 `false`.
    pub(crate) fn swap_case(&mut self) -> bool {
        let letter = self.ch().is_ascii_alphabetic();
        self.upper ^= letter;
        letter
    }
}
