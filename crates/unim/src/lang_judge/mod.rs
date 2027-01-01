//! 방금 친 낱말이 한글인지, 영어인지, 영어에 조사를 붙인 것인지, 명령인지 가리는 작은 판정 모델.
//!
//! 같은 글쇠 열을 한글로 읽은 글과 영문으로 읽은 글을 저마다의 언어 모델로 채점하고, 그 점수로 만든 특징 33개를 작은
//! 신경망에 넣는다. 한글 점수는 자판이 만든 **글자**를 자모로 풀어 매기므로 한글 자판이 무엇이든 같은 모델을 쓴다.
//! 부호는 QWERTY 자리의 글자로 본다. 통신은 하지 않고 친 글을 남기지도 않는다(되돌린 낱말의 기록은 [`crate::typefix_blacklist`] 의 일이다).
//!
//! 자동 오타 교정([`crate::auto_typefix`])이 쓴다. 학습 자료와 측정값은 `tools/lang-judge/README.md`.

mod model;

#[cfg(test)]
mod tests;

use crate::config::InputCategory;
use crate::typefix::KoreanSimulator;
use model::{FEATURES, KINDS, Lm, MODEL};

/// 낱말 중간에, 또는 사용자가 방금 고른 언어를 바꾸려면 후보가 지금 상태보다 이만큼 앞서야 한다(로그 승산).
const MARGIN_CERTAIN: f64 = 4.0;
/// 낱말이 끝났을 때의 기준.
const MARGIN_ENDED: f64 = 2.0;

/// 영어 사전에 없는 낱말이 끝났을 때 한글로 바꾸는 기준.
const MARGIN_UNKNOWN: f64 = 0.5;

/// 낱말의 갈래.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Korean,
    English,
    /// 영어 낱말 뒤에 한글 조사·어미(`GUI는`)
    EnglishWithSuffix,
    Command,
}

/// 앞 두 낱말의 갈래(가까운 것부터). 모르면 `None`.
pub type Context = [Option<Kind>; 2];

/// 판정이 권하는 글.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Reading {
    Korean,
    English,
    /// 앞 `usize` 글쇠는 영문, 나머지는 한글
    Split(usize),
}

/// 친 글쇠 열. 두 글은 길이가 같다.
pub struct Keys {
    /// 영문 자판이 내는 글자
    typed: Vec<char>,
    /// 같은 글쇠가 QWERTY 에서 내는 글자. 한글로 읽을 때 쓴다.
    qwerty: Vec<char>,
}

impl Keys {
    /// 글쇠마다 (영문 자판의 글자, QWERTY 자리 글자).
    #[must_use]
    pub fn new(keys: impl IntoIterator<Item = (char, char)>) -> Self {
        let (typed, qwerty) = keys.into_iter().unzip();
        Self { typed, qwerty }
    }
}

/// 한 낱말의 채점 결과.
///
/// 친 글이 들어 있어 `Debug` 를 만들지 않는다.
pub struct Judgement {
    /// 갈래별 점수(로그 승산). 순서는 [`Kind`] 와 같다.
    scores: [f64; KINDS],
    /// 영어+조사로 읽을 때 영어 글쇠 수. 낱말이 끝났을 때만 있다.
    split: Option<usize>,
    /// 한글로 읽어도 영문으로 읽어도 같은 글인가(숫자·부호뿐)
    same: bool,
}

impl Judgement {
    /// 지금 `mode` 로 보이는 글을 바꾸는 편이 나으면 그 글. 낱말이 아직 끝나지 않았거나 쉽게 바꾸지 말아야 하면
    /// `certain` 을 켠다. `caution` 만큼 더 뚜렷해야 바꾼다.
    #[must_use]
    pub fn better(&self, mode: InputCategory, certain: bool, caution: f64) -> Option<Reading> {
        let [korean, _, mixed, _] = self.scores;
        let english = self.english();
        let (stay, flip, flipped) = match mode {
            InputCategory::Korean => (korean, english, Reading::English),
            InputCategory::English => (english, korean, Reading::Korean),
        };
        let margin = if certain {
            MARGIN_CERTAIN
        } else {
            MARGIN_ENDED
        } + caution;
        match self.split {
            Some(at) if mixed > flip => (mixed - stay > margin).then_some(Reading::Split(at)),
            _ => (flip - stay > margin && !self.same).then_some(flipped),
        }
    }

    /// 영문 상태에서 끝난 낱말이 한글 쪽으로 조금이라도 기우는가. 영어 사전에 없고 한글로는 온전한 낱말(`thro`=소개)에
    /// [`Self::better`] 대신 쓴다.
    #[must_use]
    pub fn leans_korean(&self, caution: f64) -> bool {
        self.scores[0] - self.english() > MARGIN_UNKNOWN + caution
    }

    /// 지금 상태를 보지 않고 고른 글(한/영 키 없이 쓰기). [`judge`] 에 `mode` 를 주지 않았을 때 쓴다.
    #[must_use]
    pub fn best(&self) -> Reading {
        let [korean, _, mixed, _] = self.scores;
        let english = self.english();
        match self.split {
            Some(at) if mixed > korean && mixed >= english => Reading::Split(at),
            _ if english > korean => Reading::English,
            _ => Reading::Korean,
        }
    }

    /// 영문으로 보이는 낱말의 갈래(영어 아니면 명령).
    #[must_use]
    pub fn latin_kind(&self) -> Kind {
        if self.scores[3] > self.scores[1] {
            Kind::Command
        } else {
            Kind::English
        }
    }

    /// 한글로 읽어도 영문으로 읽어도 같은 글이면 참.
    #[must_use]
    pub fn is_same_either_way(&self) -> bool {
        self.same
    }

    /// 글이 영문으로 보일 점수. 영어와 명령을 합친다.
    fn english(&self) -> f64 {
        log_add(self.scores[1], self.scores[3])
    }
}

/// `keys` 를 채점한다.
///
/// `sim` 은 QWERTY 를 바탕으로 만든 것이어야 한다(`Keys` 가 QWERTY 자리 글자를 준다). `mode` 는 치던 상태로, 한/영
/// 키를 쓰지 않으면 `None`. `ended` 는 낱말이 끝났는가(뒤에 빈칸).
pub fn judge(
    keys: &Keys,
    sim: &mut KoreanSimulator,
    mode: Option<InputCategory>,
    context: Context,
    ended: bool,
) -> Judgement {
    let mut judge = Judge {
        two_bul: sim.is_two_bul(),
        sim,
        ended,
    };
    judge.run(keys, mode, context)
}

fn is_syllable(c: char) -> bool {
    ('가'..='힣').contains(&c)
}

fn is_jamo(c: char) -> bool {
    ('ㄱ'..='ㅣ').contains(&c)
}

fn is_hangul(c: char) -> bool {
    is_syllable(c) || is_jamo(c)
}

fn is_consonant(c: char) -> bool {
    ('ㄱ'..='ㅎ').contains(&c)
}

/// 앞뒤가 정해진 자모 자리에 번호를 더한 글자.
fn jamo_at(base: u32, index: u32) -> char {
    char::from_u32(base + index).unwrap_or(char::REPLACEMENT_CHARACTER)
}

const CHO: u32 = 0x1100;
const JUNG: u32 = 0x1161;
/// 받침 번호는 1부터라 자리 0은 쓰지 않는다.
const JONG: u32 = 0x11a7;

/// 음절을 첫소리·가운뎃소리·끝소리로 푼다.
fn to_jamo(text: impl IntoIterator<Item = char>) -> Vec<char> {
    let mut out = Vec::new();
    for c in text {
        if is_syllable(c) {
            let i = u32::from(c) - 0xac00;
            out.push(jamo_at(CHO, i / 588));
            out.push(jamo_at(JUNG, i % 588 / 28));
            if !i.is_multiple_of(28) {
                out.push(jamo_at(JONG, i % 28));
            }
        } else {
            out.push(c);
        }
    }
    out
}

/// 홀자음 → 첫소리 자모. 첫소리로 못 쓰는 겹받침이면 `None`.
fn as_initial(consonant: char) -> Option<char> {
    let index = "ㄱㄲㄴㄷㄸㄹㅁㅂㅃㅅㅆㅇㅈㅉㅊㅋㅌㅍㅎ"
        .chars()
        .position(|c| c == consonant)?;
    Some(jamo_at(CHO, u32::try_from(index).ok()?))
}

/// 받침 번호 → (남는 받침 번호, 다음 글자로 넘어갈 첫소리). 두벌식에서 다음 글쇠가 모음일 때의 모습이다.
fn split_final(index: u32) -> (u32, Option<char>) {
    let (rest, moved) = match index {
        1 => (0, 'ㄱ'),
        2 => (0, 'ㄲ'),
        3 => (1, 'ㅅ'),
        4 => (0, 'ㄴ'),
        5 => (4, 'ㅈ'),
        6 => (4, 'ㅎ'),
        7 => (0, 'ㄷ'),
        8 => (0, 'ㄹ'),
        9 => (8, 'ㄱ'),
        10 => (8, 'ㅁ'),
        11 => (8, 'ㅂ'),
        12 => (8, 'ㅅ'),
        13 => (8, 'ㅌ'),
        14 => (8, 'ㅍ'),
        15 => (8, 'ㅎ'),
        16 => (0, 'ㅁ'),
        17 => (0, 'ㅂ'),
        18 => (17, 'ㅅ'),
        19 => (0, 'ㅅ'),
        20 => (0, 'ㅆ'),
        21 => (0, 'ㅇ'),
        22 => (0, 'ㅈ'),
        23 => (0, 'ㅊ'),
        24 => (0, 'ㅋ'),
        25 => (0, 'ㅌ'),
        26 => (0, 'ㅍ'),
        27 => (0, 'ㅎ'),
        _ => return (index, None),
    };
    (rest, as_initial(moved))
}

fn log_add(a: f64, b: f64) -> f64 {
    let m = a.max(b);
    m + ((a - m).exp() + (b - m).exp()).ln()
}

/// 글의 꼴: 글자가 이어진 곳은 `A` 하나로, 부호·숫자는 그대로. 둘째 값은 글자 구간들.
fn shape(
    text: &[char],
    is_letter: impl Fn(char) -> bool,
    apostrophe: bool,
) -> (Vec<char>, Vec<(usize, usize)>) {
    let mut out = Vec::new();
    let mut runs = Vec::new();
    let mut i = 0;
    while i < text.len() {
        if !is_letter(text[i]) {
            out.push(text[i]);
            i += 1;
            continue;
        }
        let start = i;
        while i < text.len()
            && (is_letter(text[i])
                || (apostrophe
                    && text[i] == '\''
                    && text.get(i + 1).is_some_and(|&c| is_letter(c))))
        {
            i += 1;
        }
        out.push('A');
        runs.push((start, i));
    }
    (out, runs)
}

fn latin_shape(text: &[char]) -> (Vec<char>, Vec<(usize, usize)>) {
    shape(text, |c| c.is_ascii_alphabetic(), true)
}

fn hangul_shape(text: &[char]) -> (Vec<char>, Vec<(usize, usize)>) {
    shape(text, is_hangul, false)
}

fn lower(text: &[char]) -> Vec<char> {
    text.iter().map(char::to_ascii_lowercase).collect()
}

#[allow(clippy::cast_precision_loss, reason = "낱말 길이라 작다")]
fn number(n: usize) -> f64 {
    n as f64
}

struct Judge<'a> {
    sim: &'a mut KoreanSimulator,
    two_bul: bool,
    ended: bool,
}

impl Judge<'_> {
    fn hangul(&mut self, qwerty: &[char]) -> Vec<char> {
        self.sim
            .convert(&qwerty.iter().collect::<String>())
            .chars()
            .collect()
    }

    /// 한글 한 구간의 로그 확률. 아직 치는 중이면 마지막 글자가 다음 글쇠로 바뀔 수 있는 꼴을 모두 더한다.
    fn hangul_run(&self, lm: &Lm, run: &[char], ended: bool) -> f64 {
        let jamo = to_jamo(run.iter().copied());
        let mut sum = lm.log_prob(&jamo, ended);
        let Some(&last) = run.last().filter(|_| !ended) else {
            return sum;
        };
        let head = &jamo[..jamo.len() - 1];
        let mut or_with =
            |tail: &[char]| sum = log_add(sum, lm.log_prob(&[head, tail].concat(), false));
        if is_consonant(last) {
            if let Some(initial) = as_initial(last) {
                or_with(&[initial]);
            }
        } else if is_syllable(last) {
            let i = u32::from(last) - 0xac00;
            let (vowel, tail) = (i % 588 / 28, i % 28);
            if tail == 0 {
                // ㅗ·ㅜ·ㅡ 는 겹홀소리가 될 수 있다.
                let grown: &[u32] = match vowel {
                    8 => &[9, 10, 11],
                    13 => &[14, 15, 16],
                    18 => &[19],
                    _ => &[],
                };
                for &j in grown {
                    or_with(&[jamo_at(JUNG, j)]);
                }
            } else {
                let grown: &[u32] = match tail {
                    1 => &[3],
                    4 => &[5, 6],
                    8 => &[9, 10, 11, 12, 13, 14, 15],
                    17 => &[18],
                    _ => &[],
                };
                for &j in grown {
                    or_with(&[jamo_at(JONG, j)]);
                }
                if self.two_bul
                    && let (rest, Some(initial)) = split_final(tail)
                {
                    if rest == 0 {
                        or_with(&[initial]);
                    } else {
                        or_with(&[jamo_at(JONG, rest), initial]);
                    }
                }
            }
        }
        sum
    }

    /// 한글로 읽은 글의 로그 확률(꼴 + 낱말).
    fn hangul_score(&self, lm: &Lm, text: &[char]) -> f64 {
        let (shape, runs) = hangul_shape(text);
        runs.iter().fold(
            MODEL.shape_ko.log_prob(&shape, self.ended),
            |sum, &(from, to)| {
                sum + self.hangul_run(lm, &text[from..to], self.ended || to < text.len())
            },
        )
    }

    /// Shift 를 눌러도 같은 자모가 나오는 글쇠를 대문자로 친 만큼의 벌점. 한글을 치려던 것이면 드물다.
    fn shift_penalty(&mut self, qwerty: &[char]) -> f64 {
        let useless = qwerty
            .iter()
            .filter(|c| c.is_ascii_uppercase())
            .filter(|c| self.hangul(&[**c]) == self.hangul(&[c.to_ascii_lowercase()]))
            .count();
        number(useless) * -5.0
    }

    /// 영문으로 읽은 글의 로그 확률(꼴 + 낱말 + 대문자 벌점).
    fn latin_score(typed: &[char], ended: bool) -> f64 {
        let (shape, runs) = latin_shape(typed);
        runs.iter().fold(
            MODEL.shape_en.log_prob(&shape, ended),
            |sum, &(from, to)| {
                let run = &typed[from..to];
                let upper = run.iter().filter(|c| c.is_ascii_uppercase()).count();
                let penalty = if upper == 0 {
                    0.0
                } else if upper == run.len() || (upper == 1 && run[0].is_ascii_uppercase()) {
                    1.5
                } else {
                    let humps = run
                        .windows(2)
                        .filter(|w| w[0].is_ascii_lowercase() && w[1].is_ascii_uppercase())
                        .count();
                    3.0 + 3.0 * number(humps)
                };
                sum + MODEL.en.log_prob(&lower(run), ended || to < typed.len()) - penalty
            },
        )
    }

    /// 앞은 영어, 뒤는 조사로 읽는 가장 그럴듯한 자리와 그 로그 확률.
    fn best_split(&mut self, keys: &Keys) -> Option<(usize, f64)> {
        let typed = &keys.typed;
        if !typed.iter().all(char::is_ascii) {
            return None;
        }
        let mut best: Option<(usize, f64)> = None;
        for at in 1..typed.len() {
            let head = &typed[..at];
            let edge = head[at - 1];
            if !head.iter().any(char::is_ascii_alphabetic)
                || !(edge.is_ascii_alphanumeric() || matches!(edge, ')' | '"' | '\''))
            {
                continue;
            }
            // 소문자로만 된 모르는 영어는 벌점, 짧으면 아예 보지 않는다(약어는 대문자로 쓴다).
            let unknown = head.iter().all(char::is_ascii_lowercase) && MODEL.en.count(head) < 3.0;
            if unknown && at <= 3 {
                continue;
            }
            let tail = self.hangul(&keys.qwerty[at..]);
            let end = tail
                .iter()
                .rposition(|c| !c.is_ascii_punctuation())
                .map_or(0, |i| i + 1);
            let suffix = &tail[..end];
            if suffix.is_empty()
                || !suffix.iter().copied().all(is_syllable)
                || MODEL.suffix.count(&to_jamo(suffix.iter().copied())) < 5.0
            {
                continue;
            }
            let score = Self::latin_score(head, true)
                + self.hangul_score(&MODEL.suffix, &tail)
                + self.shift_penalty(&keys.qwerty[at..])
                - if unknown { 5.0 } else { 0.0 };
            if best.is_none_or(|(_, b)| score > b) {
                best = Some((at, score));
            }
        }
        best
    }

    fn run(&mut self, keys: &Keys, mode: Option<InputCategory>, context: Context) -> Judgement {
        let ended = self.ended;
        let typed = &keys.typed;
        let korean = self.hangul(&keys.qwerty);
        let split = self.best_split(keys);

        let (latin_shape, latin_runs) = latin_shape(typed);
        let (hangul_shape, hangul_runs) = hangul_shape(&korean);
        let clamp = |x: f64| x.clamp(-120.0, 0.0);
        let gap = |x: f64| x.clamp(-15.0, 15.0);
        let flag = |b: bool| f64::from(u8::from(b));

        let raw_ko = self.hangul_score(&MODEL.ko, &korean) + self.shift_penalty(&keys.qwerty);
        let raw_en = Self::latin_score(typed, ended);
        let (ko, en) = (clamp(raw_ko), clamp(raw_en));
        let mixed = clamp(split.map_or(f64::NEG_INFINITY, |(_, score)| score));
        let shape_ko = MODEL.shape_ko.log_prob(&hangul_shape, ended).max(-40.0);
        let shape_en = MODEL.shape_en.log_prob(&latin_shape, ended).max(-40.0);
        let shape_command = MODEL.shape_command.log_prob(&latin_shape, ended).max(-40.0);
        let command: f64 = latin_runs
            .iter()
            .map(|&(from, to)| {
                MODEL
                    .command
                    .log_prob(&lower(&typed[from..to]), ended || to < typed.len())
            })
            .sum();
        let word_ko = clamp(raw_ko - shape_ko);
        let word_en = clamp(raw_en - shape_en);
        let rarest_latin = |lm: &Lm| {
            latin_runs
                .iter()
                .map(|&(from, to)| lm.log_share(&lower(&typed[from..to])))
                .fold(0.0, f64::min)
        };
        let rarest_ko = hangul_runs
            .iter()
            .map(|&(from, to)| {
                MODEL
                    .ko
                    .log_share(&to_jamo(korean[from..to].iter().copied()))
            })
            .fold(0.0, f64::min);

        let len = number(typed.len());
        let hangul_len = number(korean.iter().filter(|c| is_hangul(**c)).count()).max(1.0);
        // 치는 중에는 마지막 낱자가 아직 글자가 될 수 있으므로 세지 않는다.
        let closed = if ended {
            korean.len()
        } else {
            korean.len().saturating_sub(1)
        };
        let lone = number(korean[..closed].iter().filter(|c| is_jamo(**c)).count());
        let letters = number(typed.iter().filter(|c| c.is_ascii_alphabetic()).count());
        let upper = number(typed.iter().filter(|c| c.is_ascii_uppercase()).count());
        let per_letter = letters.max(1.0);

        let mut features = [0.0; FEATURES];
        let head = [
            flag(ended),
            len,
            gap(ko - en),
            (ko - en) / len,
            gap(mixed - en),
            (mixed - en) / len,
            gap(clamp(command) + shape_command - en),
            word_ko / hangul_len,
            word_en / per_letter,
            command / per_letter,
            word_ko,
            word_en,
            shape_ko,
            shape_en,
            shape_command,
            rarest_latin(&MODEL.en),
            rarest_ko,
            rarest_latin(&MODEL.command),
            lone / hangul_len,
            flag(lone < 0.5),
            upper,
            flag(letters > 1.5 && upper > letters - 0.5),
            letters / len,
            flag(mode == Some(InputCategory::Korean)),
            flag(mode == Some(InputCategory::English)),
        ];
        features[..head.len()].copy_from_slice(&head);
        for (kind, slots) in context
            .iter()
            .zip(features[head.len()..].as_chunks_mut::<KINDS>().0)
        {
            if let Some(kind) = kind {
                slots[*kind as usize] = 1.0;
            }
        }

        Judgement {
            scores: MODEL.score(&features),
            same: korean == *typed,
            split: split.map(|(at, _)| at).filter(|_| ended),
        }
    }
}
