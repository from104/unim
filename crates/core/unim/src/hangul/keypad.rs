//! 키패드 조합기 — 숫자패드 글쇠를 이어 눌러 음절을 만든다(천지인·나랏글·스카이).
//!
//! 자음 하나가 나중에 바뀔 수 있어(`만ㅅ` → `많`) 누를 때마다 바로 조합할 수 없다. 자모 토막(`Token`)을
//! 갖고 있다가 누를 때마다 음절로 다시 나눈다. 규칙은 `docs/dev/architecture/LAYOUT_PROFILE_V6.md` 가 정한다.
//!
//! 두벌식 조합기를 쓰지 않는 까닭: 어느 음절이 어느 토막에서 나왔는지 알아야 앞 음절을 붙들거나
//! 확정하는데, 조합기는 완성된 글자만 돌려준다.

use std::sync::Arc;

use super::jamo::{get_cho_by_sequence, get_jong_by_sequence, get_jung_by_sequence};
use super::HangulChar;
use crate::keystroke::profile::keypad::{is_consonant, is_vowel, KeypadProfile, PadKey, PadPos};

const CHO: &str = "ㄱㄲㄴㄷㄸㄹㅁㅂㅃㅅㅆㅇㅈㅉㅊㅋㅌㅍㅎ";
const JUNG: &str = "ㅏㅐㅑㅒㅓㅔㅕㅖㅗㅘㅙㅚㅛㅜㅝㅞㅟㅠㅡㅢㅣ";
const JONG: &str = "ㄱㄲㄳㄴㄵㄶㄷㄹㄺㄻㄼㄽㄾㄿㅀㅁㅂㅄㅅㅆㅇㅈㅊㅋㅌㅍㅎ";

/// 유니코드 음절 차례의 첫소리 번호(0부터).
pub(crate) fn cho_index(c: char) -> Option<usize> {
    CHO.chars().position(|x| x == c)
}

fn jong_index(c: char) -> Option<usize> {
    JONG.chars().position(|x| x == c)
}

/// 두 받침이 이루는 겹받침. 같은 자음 둘(ㄲ·ㅆ)은 한 글쇠의 다른 자모이므로 겹받침으로 보지 않는다.
fn cluster(a: char, b: char) -> Option<char> {
    Some(match (a, b) {
        ('ㄱ', 'ㅅ') => 'ㄳ',
        ('ㄴ', 'ㅈ') => 'ㄵ',
        ('ㄴ', 'ㅎ') => 'ㄶ',
        ('ㄹ', 'ㄱ') => 'ㄺ',
        ('ㄹ', 'ㅁ') => 'ㄻ',
        ('ㄹ', 'ㅂ') => 'ㄼ',
        ('ㄹ', 'ㅅ') => 'ㄽ',
        ('ㄹ', 'ㅌ') => 'ㄾ',
        ('ㄹ', 'ㅍ') => 'ㄿ',
        ('ㄹ', 'ㅎ') => 'ㅀ',
        ('ㅂ', 'ㅅ') => 'ㅄ',
        _ => return None,
    })
}

/// 자모를 고른 글쇠와 차례. 같은 글쇠를 이어 누르면 `order` 의 다음 자모로 바뀐다.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Run {
    pos: PadPos,
    order: Vec<char>,
    at: usize,
}

/// 조합 중인 자모 토막 하나.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Token {
    /// 자음 또는 모음 하나. 바꾸기 글쇠로 바뀐 자모는 `run` 이 없다.
    Jamo { ch: char, run: Option<Run> },
    /// 획으로 쌓는 모음. `vowel` 이 없으면 아직 모음이 되지 않은 `ㆍ`·`ㆍㆍ`.
    Strokes { strokes: String, vowel: Option<char> },
    /// 문장부호.
    Symbol { run: Run },
}

impl Token {
    fn vowel(&self) -> Option<char> {
        match self {
            Token::Jamo { ch, .. } if is_vowel(*ch) => Some(*ch),
            Token::Strokes { vowel, .. } => *vowel,
            _ => None,
        }
    }
    fn consonant(&self) -> Option<char> {
        match self {
            Token::Jamo { ch, .. } if is_consonant(*ch) => Some(*ch),
            _ => None,
        }
    }
    fn plain(ch: char) -> Self {
        Token::Jamo { ch, run: None }
    }
}

/// 음절 하나: `tokens[start..]` 부터 다음 음절 앞까지가 만든 글.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
struct Syllable {
    start: usize,
    cho: Option<char>,
    jung: Option<char>,
    jong: Vec<char>,
    /// 아직 모음이 아닌 획이나 문장부호.
    rest: String,
}

impl Syllable {
    fn text(&self) -> String {
        let mut out = String::new();
        match (self.cho, self.jung) {
            (Some(c), Some(v)) => {
                let last = match self.jong[..] {
                    [a] => Some(a),
                    [a, b] => cluster(a, b),
                    _ => None,
                };
                out.push(syllable_char(c, v, last));
            }
            (c, v) => out.extend(c.into_iter().chain(v)),
        }
        out.push_str(&self.rest);
        out
    }

    /// 자음 `c` 를 받침으로 더 받을 수 있는가.
    fn takes_final(&self, c: char) -> bool {
        if self.cho.is_none() || self.jung.is_none() || !self.rest.is_empty() {
            return false;
        }
        match self.jong[..] {
            [] => jong_index(c).is_some(),
            [a] => cluster(a, c).is_some(),
            _ => false,
        }
    }
}

fn syllable_char(cho: char, jung: char, last: Option<char>) -> char {
    // 첫소리·가운뎃소리 번호는 0부터, 끝소리는 1부터(0 은 받침 없음).
    let seq = |i: Option<usize>| i.and_then(|i| i32::try_from(i).ok());
    let h = HangulChar::from_jamo_objects(
        seq(cho_index(cho)).and_then(get_cho_by_sequence),
        seq(JUNG.chars().position(|x| x == jung)).and_then(get_jung_by_sequence),
        last.and_then(|j| seq(jong_index(j).map(|i| i + 1))).and_then(get_jong_by_sequence),
    );
    h.get_syllable().unwrap_or(jung)
}

/// 글쇠 하나를 처리한 결과.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PadPress {
    /// 조합이 바뀌었다(확정된 글이 있으면 `take_committed`).
    Changed,
    /// 쓸 데가 없는 글쇠. 아무 일도 하지 않았다.
    Ignored,
}

/// 키패드 조합기.
#[derive(Debug, Clone)]
pub struct KeypadComposer {
    profile: Arc<KeypadProfile>,
    tokens: Vec<Token>,
    /// 누르기 전 상태들. ⌫ 가 마지막 누름 하나를 되돌린다.
    history: Vec<Vec<Token>>,
    committed: String,
    /// 앞 음절을 붙들어 둘 수 있는가(여러 음절 조합이 되는 앱). 끄면 받침이 되는 자음을 먼저 낸다.
    hold: bool,
    /// 단어 모드: 경계까지 확정하지 않는다.
    keep_all: bool,
}

impl KeypadComposer {
    #[must_use]
    pub fn new(profile: Arc<KeypadProfile>) -> Self {
        Self { profile, tokens: Vec::new(), history: Vec::new(), committed: String::new(), hold: true, keep_all: false }
    }

    pub fn set_hold(&mut self, on: bool) {
        self.hold = on;
    }

    pub fn set_keep_all(&mut self, on: bool) {
        self.keep_all = on;
    }

    #[must_use]
    pub fn profile(&self) -> &Arc<KeypadProfile> {
        &self.profile
    }

    #[must_use]
    pub fn is_composing(&self) -> bool {
        !self.tokens.is_empty()
    }

    /// 확정된 글을 꺼낸다.
    pub fn take_committed(&mut self) -> String {
        std::mem::take(&mut self.committed)
    }

    /// 조합 중인 글: (마지막 음절 앞의 글, 마지막 음절).
    #[must_use]
    pub fn parts(&self) -> (String, String) {
        let mut syls: Vec<String> = self.syllables(&self.tokens).iter().map(Syllable::text).collect();
        let last = syls.pop().unwrap_or_default();
        (syls.concat(), last)
    }

    /// 조합을 버린다.
    pub fn clear(&mut self) {
        self.tokens.clear();
        self.history.clear();
        self.committed.clear();
    }

    /// 거듭 누르기를 끊는다. 다음 누름은 같은 글쇠라도 새 자모가 된다.
    pub fn end_run(&mut self) {
        match self.tokens.last_mut() {
            Some(Token::Jamo { run, .. }) => *run = None,
            // 문장부호는 새 문장부호로 이어지므로 자리를 어긋나게 할 수 없다 — 확정한다.
            Some(Token::Symbol { .. }) => {
                let (a, b) = self.parts();
                self.committed.push_str(&a);
                self.committed.push_str(&b);
                self.tokens.clear();
                self.history.clear();
            }
            _ => {}
        }
    }

    /// 마지막 누름 하나를 되돌린다. 조합 중이 아니면 `false`.
    pub fn backspace(&mut self) -> bool {
        if self.tokens.is_empty() {
            return false;
        }
        self.tokens = self.history.pop().unwrap_or_default();
        true
    }

    /// 글쇠를 누른다. `Action` 글쇠는 엔진이 먼저 처리하므로 여기서는 무시한다.
    pub fn press(&mut self, pos: PadPos) -> PadPress {
        let profile = Arc::clone(&self.profile);
        let mut next = self.tokens.clone();
        let done = match profile.key(pos) {
            Some(PadKey::Cycle(order)) => {
                self.press_cycle(&mut next, pos, order);
                true
            }
            Some(PadKey::Stroke(s)) => {
                press_stroke(&mut next, *s, &profile);
                true
            }
            Some(PadKey::Op(op)) => press_op(&mut next, op, &profile),
            Some(PadKey::Symbols(order)) => {
                press_symbol(&mut next, pos, order);
                true
            }
            Some(PadKey::Action(_)) | None => false,
        };
        if !done || next == self.tokens {
            return PadPress::Ignored;
        }
        self.history.push(std::mem::replace(&mut self.tokens, next));
        self.settle();
        PadPress::Changed
    }

    fn press_cycle(&self, tokens: &mut Vec<Token>, pos: PadPos, order: &[char]) {
        if let Some(Token::Jamo { ch, run: Some(run) }) = tokens.last_mut()
            && run.pos == pos
            && run.order.len() > 1
        {
            run.at = (run.at + 1) % run.order.len();
            *ch = run.order[run.at];
            return;
        }
        let mut order = order.to_vec();
        if !self.hold && order.len() > 1 {
            // 앞 음절을 붙들 수 없으면 앞 음절에 붙는 자모부터 낸다(안정 정렬이라 그 안의 차례는 그대로).
            let before = self.syllables(tokens).len();
            order.sort_by_key(|c| self.count_with(tokens, *c) > before);
        }
        tokens.push(Token::Jamo { ch: order[0], run: Some(Run { pos, order, at: 0 }) });
    }

    /// `tokens` 뒤에 자모 `c` 를 붙였을 때의 음절 수.
    fn count_with(&self, tokens: &[Token], c: char) -> usize {
        let mut t = tokens.to_vec();
        t.push(Token::plain(c));
        self.syllables(&t).len()
    }

    /// 앞쪽 음절 가운데 더 바뀔 수 없는 것을 확정한다.
    fn settle(&mut self) {
        if self.keep_all {
            return;
        }
        let syls = self.syllables(&self.tokens);
        let [.., _, last] = &syls[..] else { return };
        let keep = if self.may_return(&syls) { syls.len() - 2 } else { syls.len() - 1 };
        let last_start = last.start;
        let n = syls[keep].start;
        if n > 0 {
            for s in &syls[..keep] {
                self.committed.push_str(&s.text());
            }
            let gone: Vec<Token> = self.tokens.drain(..n).collect();
            // 확정한 토막을 품은 옛 상태만 남긴다. 확정된 데까지는 되돌리지 않는다.
            self.history.retain_mut(|h| {
                let same = h.len() >= n && h[..n] == gone[..];
                if same {
                    h.drain(..n);
                }
                same
            });
        }
        // 붙들지 못하는 앱에서 앞 음절을 이미 확정했으면, 그 앞 음절에 붙던 자모로는 돌아가지 않는다.
        if !self.hold
            && n == last_start
            && let [Token::Jamo { ch, run: Some(run) }] = &mut self.tokens[..]
            && run.at > 0
        {
            run.order.drain(..run.at);
            run.at = 0;
            *ch = run.order[0];
        }
    }

    /// 마지막 토막이 바뀌거나 이어져 앞 음절이 달라질 수 있는가.
    fn may_return(&self, syls: &[Syllable]) -> bool {
        let [.., prev, last] = syls else { return false };
        // 마지막 음절이 토막 하나일 때만 앞 음절로 돌아갈 수 있다.
        if last.start + 1 != self.tokens.len() {
            return false;
        }
        let token = &self.tokens[last.start];
        match token {
            Token::Jamo { ch, run } => {
                let before = &self.tokens[..last.start];
                self.reachable(*ch, run.as_ref())
                    .into_iter()
                    .any(|c| self.count_with(before, c) < syls.len())
            }
            // 모음이 될 획이다 — 앞 음절의 받침이 넘어올 수 있다.
            Token::Strokes { vowel: None, .. } => !prev.jong.is_empty(),
            Token::Strokes { .. } | Token::Symbol { .. } => false,
        }
    }

    /// 지금 자모에서 거듭 누르기와 바꾸기 글쇠로 갈 수 있는 자모.
    fn reachable(&self, ch: char, run: Option<&Run>) -> Vec<char> {
        let mut seen = vec![ch];
        if self.hold && let Some(run) = run {
            seen.extend(run.order.iter().filter(|c| **c != ch));
        }
        let used = |op: &String| self.profile.keypad.keys.values().any(|k| matches!(k, PadKey::Op(o) if o == op));
        let tables: Vec<_> = self.profile.keypad.transforms.iter().filter(|(op, _)| used(op)).map(|(_, t)| t).collect();
        let mut i = 0;
        while i < seen.len() {
            for t in &tables {
                if let Some(to) = t.get(&seen[i]) && !seen.contains(to) {
                    seen.push(*to);
                }
            }
            i += 1;
        }
        seen
    }

    /// 자모 토막을 음절로 나눈다.
    fn syllables(&self, tokens: &[Token]) -> Vec<Syllable> {
        let joins = &self.profile.keypad.vowel_joins;
        let mut out: Vec<Syllable> = Vec::new();
        for (i, token) in tokens.iter().enumerate() {
            let new = |out: &mut Vec<Syllable>| {
                out.push(Syllable { start: i, ..Default::default() });
                out.len() - 1
            };
            if let Some(c) = token.consonant() {
                match out.last_mut() {
                    Some(s) if s.takes_final(c) => s.jong.push(c),
                    _ => {
                        let at = new(&mut out);
                        out[at].cho = Some(c);
                    }
                }
            } else if let Some(v) = token.vowel() {
                match out.last_mut() {
                    // 받침이 다음 음절의 첫소리로 넘어간다.
                    Some(s) if !s.jong.is_empty() => {
                        let c = s.jong.pop();
                        out.push(Syllable { start: i - 1, cho: c, jung: Some(v), ..Default::default() });
                    }
                    Some(s) if s.jung.is_none() && s.rest.is_empty() => s.jung = Some(v),
                    Some(s) if s.rest.is_empty() => {
                        let joined = s.jung.and_then(|a| joins.get(&String::from_iter([a, v])).copied());
                        if joined.is_some() {
                            s.jung = joined;
                        } else {
                            let at = new(&mut out);
                            out[at].jung = Some(v);
                        }
                    }
                    _ => {
                        let at = new(&mut out);
                        out[at].jung = Some(v);
                    }
                }
            } else {
                let rest = match token {
                    Token::Strokes { strokes, .. } => strokes.clone(),
                    Token::Symbol { run } => run.order[run.at].to_string(),
                    Token::Jamo { ch, .. } => ch.to_string(),
                };
                let after_cho = matches!(token, Token::Strokes { .. })
                    && out.last().is_some_and(|s| s.cho.is_some() && s.jung.is_none() && s.rest.is_empty());
                let at = if after_cho { out.len() - 1 } else { new(&mut out) };
                out[at].rest = rest;
            }
        }
        out
    }
}

fn press_stroke(tokens: &mut Vec<Token>, s: char, profile: &KeypadProfile) {
    let table = &profile.keypad.vowel_strokes;
    // 모음이거나 모음의 앞부분이면 쓸 수 있는 획열이다.
    let usable = |t: &str| table.keys().any(|k| k.starts_with(t));
    if let Some(Token::Strokes { strokes, vowel }) = tokens.last_mut() {
        let mut next = strokes.clone();
        next.push(s);
        if !usable(&next) && s == 'ㆍ' && strokes.ends_with("ㆍㆍ") {
            // ㆍ 는 둘까지만 쌓이고 세 번째는 하나로 돌아간다.
            next.clone_from(strokes);
            next.pop();
        }
        if usable(&next) {
            *vowel = table.get(&next).copied();
            *strokes = next;
            return;
        }
    }
    let strokes = s.to_string();
    let vowel = table.get(&strokes).copied();
    tokens.push(Token::Strokes { strokes, vowel });
}

fn press_op(tokens: &mut [Token], op: &str, profile: &KeypadProfile) -> bool {
    let Some(table) = profile.keypad.transforms.get(op) else { return false };
    let Some(Token::Jamo { ch, run }) = tokens.last_mut() else { return false };
    let Some(to) = table.get(ch) else { return false };
    *ch = *to;
    *run = None;
    true
}

fn press_symbol(tokens: &mut Vec<Token>, pos: PadPos, order: &[char]) {
    if let Some(Token::Symbol { run }) = tokens.last_mut()
        && run.pos == pos
        && order.len() > 1
    {
        run.at = (run.at + 1) % run.order.len();
        return;
    }
    tokens.push(Token::Symbol { run: Run { pos, order: order.to_vec(), at: 0 } });
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;

    use super::*;
    use crate::keystroke::profile::keypad::{get_builtin_keypad_json, parse_keypad_str};

    struct Pad(KeypadComposer, String);

    impl Pad {
        fn new(name: &str) -> Self {
            let p = parse_keypad_str(get_builtin_keypad_json(name).unwrap()).unwrap();
            Pad(KeypadComposer::new(Arc::new(p)), String::new())
        }
        fn no_hold(name: &str) -> Self {
            let mut p = Self::new(name);
            p.0.set_hold(false);
            p
        }
        /// 휴대폰 글쇠 이름(1~9, *, 0, #)으로 친다. `+` 는 「다음」, `<` 는 ⌫, `~` 는 기다림.
        fn typ(&mut self, keys: &str) -> &mut Self {
            for k in keys.chars() {
                match k {
                    '+' => {
                        let (a, b) = self.0.parts();
                        self.1 += &(a + &b);
                        self.0.clear();
                    }
                    '<' => assert!(self.0.backspace()),
                    '~' => self.0.end_run(),
                    ' ' => {}
                    _ => {
                        let i = u8::try_from("123456789*0#".find(k).unwrap()).unwrap();
                        self.0.press(PadPos { row: i / 3, col: i % 3 });
                    }
                }
                self.1 += &self.0.take_committed();
            }
            self
        }
        /// `확정|조합` 꼴.
        fn shown(&self) -> String {
            let (a, b) = self.0.parts();
            format!("{}|{a}{b}", self.1)
        }
    }

    #[track_caller]
    fn check(name: &str, cases: &[(&str, &str)]) {
        for (keys, want) in cases {
            assert_eq!(Pad::new(name).typ(keys).shown(), *want, "{name}: {keys}");
        }
    }

    const CJI: &str = "ko_pad_cheonjiin";
    const NRG: &str = "ko_pad_naratgul";
    const SKY: &str = "ko_pad_sky";

    #[test]
    fn cheonjiin_makes_every_vowel() {
        let table = [
            ("12", 'ㅏ'), ("122", 'ㅑ'), ("21", 'ㅓ'), ("221", 'ㅕ'), ("23", 'ㅗ'), ("223", 'ㅛ'),
            ("32", 'ㅜ'), ("322", 'ㅠ'), ("3", 'ㅡ'), ("1", 'ㅣ'), ("31", 'ㅢ'), ("121", 'ㅐ'),
            ("1221", 'ㅒ'), ("211", 'ㅔ'), ("2211", 'ㅖ'), ("231", 'ㅚ'), ("2312", 'ㅘ'), ("23121", 'ㅙ'),
            ("321", 'ㅟ'), ("3221", 'ㅝ'), ("32211", 'ㅞ'),
        ];
        assert_eq!(table.len(), JUNG.chars().count());
        for (keys, v) in table {
            let want = format!("|{}", syllable_char('ㅇ', v, None));
            assert_eq!(Pad::new(CJI).typ(&format!("0{keys}")).shown(), want, "{keys}");
        }
    }

    #[test]
    fn cheonjiin_words() {
        check(CJI, &[
            // 앞 음절 받침으로 돌아오는 자음
            ("0012 5 8", "|만ㅅ"),
            ("0012 5 88", "|많"),
            ("0012 5 888", "|만ㅆ"),
            ("0012 5 8 21", "만|서"),
            ("0012 5 88 21", "만|허"),
            ("412 666", "|가ㄸ"),
            ("412 4", "|각"),
            ("412 44 1", "가|키"),
            // 다른 글쇠는 앞 음절을 바로 확정한다
            ("412 5 4", "간|ㄱ"),
            ("412 5 9", "|갅"),
            // 받침이 넘어갈지 모르는 획은 앞 음절을 붙든다
            ("412 5 2", "|간ㆍ"),
            ("412 5 21", "가|너"),
            ("412 5 8 2", "간|ㅅㆍ"),
            ("412 4 + 4 1", "각|기"),
            ("412 4 ~ 4 1", "각|기"),
            // 세 번째 ㆍ
            ("222", "|ㆍ"),
            ("0 1222", "|아"),
            // 붙지 못하는 모음 뒤는 새 음절
            ("0 211 2", "에|ㆍ"),
            ("0012 5 + ##", "만|,"),
        ]);
    }

    #[test]
    fn naratgul_words() {
        check(NRG, &[
            ("133 4 7", "|걼"),
            ("13 1 19", "각|기"),
            ("5 3 2 8", "|만ㅇ"),
            ("5 3 2 8 *", "|많"),
            ("13 4 8*", "|갏"),
            ("13 2 7*", "|갅"),
            ("1*", "|ㅋ"),
            ("1**", "|ㄱ"),
            ("2***", "|ㄴ"),
            ("7#", "|ㅆ"),
            ("4#", "|ㄹ"),
            ("7#*", "|ㅆ"),
            ("8 6 3", "|와"),
            ("8 6 3 9", "|왜"),
            ("8 66 3 9", "|웨"),
            ("8 3* 9", "|얘"),
            ("8 0 9", "|의"),
            ("8*32 1 66 1", "한|국"),
        ]);
    }

    #[test]
    fn sky_words() {
        check(SKY, &[
            ("00 3 5 1 # 1", "한|국"),
            ("0 9 3", "|와"),
            ("0 9 33", "|오ㅑ"),
            ("0 9 333", "|와"),
            ("0 # 6 2", "|웨"),
            ("0 222", "|의"),
            ("7 3 5 00", "|많"),
        ]);
    }

    #[test]
    fn backspace_undoes_one_press() {
        check(CJI, &[
            ("444<", "|ㅋ"),
            ("0012 5 888 <", "|많"),
            ("0012 5 888 <<<", "|만"),
            // 이미 확정된 앞 음절로는 가지 않는다
            ("412 5 4 <", "간|"),
            ("412 5 21 <<", "가|ㄴ"),
        ]);
        let mut p = Pad::new(CJI);
        p.typ("4<");
        assert!(!p.0.is_composing() && !p.0.backspace());
    }

    /// 앞 음절을 붙들 수 없는 앱: 받침이 되는 자음을 먼저 내고, 떨어진 뒤에는 돌아오지 않는다.
    #[test]
    fn without_hold_last_candidate_starts_a_new_letter() {
        // 앞 음절을 확정해 남은 자모가 하나뿐이어도 글쇠가 먹통이 되지 않는다.
        assert_eq!(Pad::no_hold(CJI).typ("412666").shown(), "가|ㄸ");
        assert_eq!(Pad::no_hold(CJI).typ("4126666").shown(), "가ㄸ|ㄷ");
    }

    #[test]
    fn without_hold_final_comes_first() {
        for (keys, want) in [
            ("0012 5 8", "|많"),
            ("0012 5 88", "만|ㅅ"),
            ("0012 5 888", "만|ㅆ"),
            ("0012 5 8888", "만|ㅅ"),
            ("412 666", "가|ㄸ"),
            ("412 5 8 21", "간|허"),
            ("8", "|ㅅ"),
        ] {
            assert_eq!(Pad::no_hold(CJI).typ(keys).shown(), want, "{keys}");
        }
        // 바꾸기 글쇠로만 돌아오는 자음은 붙들어 둘 수밖에 없다.
        assert_eq!(Pad::no_hold(NRG).typ("5328*").shown(), "|많");
    }

    /// 모든 첫소리·가운뎃소리·끝소리를 세 자판으로 칠 수 있다.
    /// 글쇠를 하나씩 붙여 가며 `targets` 가 모두 보일 때까지 찾고, 못 찾은 것을 돌려준다.
    fn unreachable(base: &Pad, from: &str, targets: &[String]) -> (Vec<String>, HashMap<String, String>) {
        let mut found: HashMap<String, String> = HashMap::new();
        let mut edge = vec![from.to_string()];
        for _ in 0..7 {
            let mut next = Vec::new();
            for (e, k) in edge.iter().flat_map(|e| "123456789*0#".chars().map(move |k| (e, k))) {
                let keys = format!("{e}{k}");
                let shown = Pad(base.0.clone(), String::new()).typ(&keys).shown();
                // 한 글자, 또는 아직 겹받침이 되지 않은 `간ㄱ` 같은 중간 모습만 이어 간다.
                let last_is_jamo = shown.chars().last().is_some_and(|c| !('가'..='힣').contains(&c));
                if shown.starts_with('|')
                    && (shown.chars().count() == 2 || (shown.chars().count() == 3 && last_is_jamo) || shown.ends_with('ㆍ'))
                    && !found.contains_key(&shown)
                {
                    found.insert(shown, keys.clone());
                    next.push(keys);
                }
            }
            if targets.iter().all(|t| found.contains_key(t)) {
                return (Vec::new(), found);
            }
            edge = next;
        }
        (targets.iter().filter(|t| !found.contains_key(*t)).cloned().collect(), found)
    }

    fn every_jamo(name: &str) {
        for hold in [true, false] {
            let base = if hold { Pad::new(name) } else { Pad::no_hold(name) };
            let all = |chars: &str, f: &dyn Fn(char) -> char| -> Vec<String> {
                chars.chars().map(|c| format!("|{}", f(c))).collect()
            };
            let (missing, cho) = unreachable(&base, "", &all(CHO, &|c| c));
            assert!(missing.is_empty(), "{name} hold={hold}: {missing:?}");
            let (missing, open) = unreachable(&base, &cho["|ㄱ"], &all(JUNG, &|v| syllable_char('ㄱ', v, None)));
            assert!(missing.is_empty(), "{name} hold={hold}: {missing:?}");
            let (missing, _) =
                unreachable(&base, &open["|가"], &all(JONG, &|j| syllable_char('ㄱ', 'ㅏ', Some(j))));
            assert!(missing.is_empty(), "{name} hold={hold}: {missing:?}");
        }
    }

    #[test]
    fn every_jamo_cheonjiin() {
        every_jamo(CJI);
    }

    #[test]
    fn every_jamo_naratgul() {
        every_jamo(NRG);
    }

    #[test]
    fn every_jamo_sky() {
        every_jamo(SKY);
    }
}
