//! 타자 연습 코어 — 5차 단순화.
//!
//! 4차까지는 키 단위로 한글 합성을 시뮬레이션하고 음절 commit을 추적했다.
//! 5차부터 입력은 입력칸(지금은 Slint `TextInput`)이 native 로 처리한다 — IME(unim) 가 한글 조합·
//! 한자 변환·백스페이스·스페이스를 모두 운영체제 수준에서 처리하므로 본 모듈은
//! **순수 통계만** 책임진다.
//!
//! 외부에서 호출하는 것:
//! - `new(profile, target)` — 첫 줄 target 으로 세션 시작.
//! - `advance_to_line(target)` — 다음 줄로 전환 (target 만 교체, 통계 유지).
//! - `evaluate(text)` — 현재 입력 텍스트를 받아 target 과 prefix 비교 → 색칠/통계.
//! - `commit_line()` — 줄 완료 시점 호출, 누적 통계로 흘려보냄.
//! - `tick()` — UI 타이머에서 elapsed 갱신.
//!
//! UI 의존이 없어 단위 테스트 가능.

use std::collections::HashMap;
use std::time::Instant;

use unim::keystroke::profile::LayoutProfile;

use crate::keyboard::KeyStat;

use crate::text_norm::nfc_hangul;

#[derive(Debug, Default, Clone, Copy)]
pub struct Stats {
    /// 정확도 분모 = 정타 + 오류(바꿔 침·더 침·빠뜨림) — 음절/글자 단위, 공백 제외.
    pub total_input_chars: u32,
    /// 사용자가 실제로 친 글자 수(공백 제외) — 결과 화면 "친 글자".
    pub typed_chars: u32,
    pub correct_chars: u32,
    pub error_chars: u32,
    /// CPM/WPM 계산용 — 키 단위 (한글 음절은 자모 키스트로크 수로 분해).
    /// 예: '정' 정타 = +3타 (ㅈ+ㅓ+ㅇ), 영문 'a' 정타 = +1타.
    pub correct_keystrokes: u32,
    pub elapsed_secs: f64,
}

impl Stats {
    pub fn wpm(&self) -> f64 {
        if self.elapsed_secs <= 0.0 {
            return 0.0;
        }
        // 1초 미만이어도 0 으로 두지 않는다 — 분모만 1초로 하한.
        let secs = self.elapsed_secs.max(1.0);
        // 영문 5타 = 1단어 표준. 한글 음절도 자모 키스트로크 합으로 환산.
        (f64::from(self.correct_keystrokes) / 5.0) / (secs / 60.0)
    }
    pub fn cpm(&self) -> f64 {
        if self.elapsed_secs <= 0.0 {
            return 0.0;
        }
        let secs = self.elapsed_secs.max(1.0);
        // 분당 타수 — 한글 한 음절은 자모 수만큼 가산 (한국 표준 측정 방식).
        f64::from(self.correct_keystrokes) / (secs / 60.0)
    }
    pub fn accuracy(&self) -> f64 {
        if self.total_input_chars == 0 {
            return 100.0;
        }
        (f64::from(self.correct_chars) / f64::from(self.total_input_chars)) * 100.0
    }
    pub fn error_rate(&self) -> f64 {
        100.0 - self.accuracy()
    }
}

/// 현재 줄의 입력 텍스트 vs target 평가 결과.
#[derive(Debug, Clone, Copy)]
#[allow(dead_code)] // target_chars 는 테스트 / 외부 진단용 — UI 측은 input/correct 만 사용.
pub struct LineEval {
    /// prefix 일치 글자 수 (앞에서부터 같은 글자).
    pub correct_prefix: usize,
    /// 입력 텍스트 총 글자 수.
    pub input_chars: usize,
    /// target 총 글자 수.
    pub target_chars: usize,
    /// target == input — 줄 완료 신호.
    pub line_complete: bool,
    /// 입력 진행률 0..=1 (현재 줄 기준).
    pub progress: f64,
}

pub struct PracticeSession {
    target: Vec<char>,
    /// 현재 줄의 마지막 평가 — paint·통계 계산 공유용.
    last_eval: LineEval,
    profile: LayoutProfile,
    /// 한글 자판 코드 (예: "`ko_2bulstd`", "`ko_3bul390`") — 히트맵에서 한글 음절을
    /// 영문 키스트로크로 분해할 때 사용.
    layout_code: String,
    /// 누적 통계 — 여러 줄에 걸쳐 누적.
    pub stats: Stats,
    /// 키 히트맵 입력 — target 글자 위치(셀)별 오타 카운트.
    /// 줄 완료 시점에 mismatched 글자의 셀 좌표를 카운트.
    pub key_stats: HashMap<(u8, u8), KeyStat>,
    /// 줄별 누적 WPM — Sparkline 입력 (DESIGN.md §15.3).
    pub wpm_per_line: Vec<f64>,
    /// 백스페이스 카운트 — `KeyCountCard`.
    pub backspace_count: u32,
    /// 현재 줄의 마지막 입력 텍스트 (preedit 포함). paint 의 word-by-word 비교용.
    last_input: String,
    /// 이미 commit 된 줄들의 final input — done 줄의 오타/정타 표시 회고용.
    pub line_inputs: Vec<String>,
    started_at: Option<Instant>,
    /// 셀 계산용 설정 — 줄마다 한 번만 읽는다(`advance_to_line` 이 비움).
    spec: std::cell::RefCell<Option<CellSpec>>,
}

impl PracticeSession {
    pub fn new(profile: LayoutProfile, layout_code: String, target: &str) -> Self {
        let target_chars: Vec<char> = nfc_hangul(target).chars().collect();
        let eval = LineEval {
            correct_prefix: 0,
            input_chars: 0,
            target_chars: target_chars.len(),
            line_complete: target_chars.is_empty(),
            progress: if target_chars.is_empty() { 1.0 } else { 0.0 },
        };
        Self {
            target: target_chars,
            last_eval: eval,
            profile,
            layout_code,
            stats: Stats::default(),
            key_stats: HashMap::new(),
            wpm_per_line: Vec::new(),
            backspace_count: 0,
            last_input: String::new(),
            line_inputs: Vec::new(),
            started_at: None,
            spec: std::cell::RefCell::new(None),
        }
    }

    pub fn last_input(&self) -> &str {
        &self.last_input
    }

    #[allow(dead_code)] // 외부/테스트용 진단 슬롯 — paint/진행은 target_text 사용.
    pub fn target_len(&self) -> usize {
        self.target.len()
    }

    pub fn target_text(&self) -> String {
        self.target.iter().collect()
    }

    #[allow(dead_code)] // 테스트/외부 진단용 — 페이지는 last_eval 만 사용.
    pub fn target(&self) -> &[char] {
        &self.target
    }

    #[allow(dead_code)] // 외부/테스트용 진단 슬롯 — paint 는 last_input 사용.
    pub fn last_eval(&self) -> LineEval {
        self.last_eval
    }

    #[allow(dead_code)] // 외부/테스트용 — Result UI 가 KeyboardView 로 옮기며 직접 호출은 없음.
    pub fn profile(&self) -> &LayoutProfile {
        &self.profile
    }

    pub fn elapsed_secs(&self) -> f64 {
        self.started_at
            .map_or(0.0, |s| s.elapsed().as_secs_f64())
    }

    /// 외부에서 시간을 갱신해 `stats.elapsed_secs`를 최신화 — UI 타이머가 호출.
    pub fn tick(&mut self) {
        self.stats.elapsed_secs = self.elapsed_secs();
    }

    /// 다음 줄로 전환 — target 만 교체. **누적 통계는 유지**.
    pub fn advance_to_line(&mut self, target: &str) {
        let target_chars: Vec<char> = nfc_hangul(target).chars().collect();
        self.last_eval = LineEval {
            correct_prefix: 0,
            input_chars: 0,
            target_chars: target_chars.len(),
            line_complete: target_chars.is_empty(),
            progress: if target_chars.is_empty() { 1.0 } else { 0.0 },
        };
        self.target = target_chars;
        self.last_input.clear();
        *self.spec.borrow_mut() = None;
    }

    /// 현재 입력 텍스트를 받아 target 과 prefix 비교 → `LineEval` 반환.
    ///
    /// 호출자(입력칸 변경 처리, `app.rs` 의 evaluate)는 결과를 보고 색칠을 다시 칠하고, 완료(`line_complete`)
    /// 시점에 `commit_line()` 을 부른다.
    ///
    /// 통계는 **줄 완료 시점에만** 누적되도록 본 함수는 누적을 건드리지 않는다.
    /// 단 `started_at` 은 첫 입력 시점에 한 번 세팅.
    pub fn evaluate(&mut self, text: &str) -> LineEval {
        if self.started_at.is_none() && !text.is_empty() {
            self.started_at = Some(Instant::now());
        }
        // 입력기가 조합형 자모를 내놓아도 NFC 로 맞춰 비교한다.
        let text = nfc_hangul(text);
        self.last_input.clone_from(&text);
        let input: Vec<char> = text.chars().collect();
        let mut correct_prefix = 0usize;
        for (i, ch) in input.iter().enumerate() {
            match self.target.get(i) {
                Some(t) if t == ch => correct_prefix += 1,
                _ => break,
            }
        }
        let target_chars = self.target.len();
        let input_chars = input.len();
        let line_complete = input.len() == target_chars && correct_prefix == target_chars;
        let progress = if target_chars == 0 {
            1.0
        } else {
            unim_num::usize_to_f64(input_chars.min(target_chars)) / unim_num::usize_to_f64(target_chars)
        };
        self.last_eval = LineEval {
            correct_prefix,
            input_chars,
            target_chars,
            line_complete,
            progress,
        };
        self.last_eval
    }

    /// 줄 완료 시점에 호출 — 현재 줄의 텍스트를 한 번 더 받아 누적 통계에 합산.
    ///
    /// target/input 모두 NFC 로 맞추고 공백을 뺀 뒤, 줄 전체를 글자 단위 편집거리로 정렬한다
    /// (`align_edit`). 정타 = 일치 글자, 오류 = 바꿔 침 + 더 친 글자 + 빠뜨린 글자.
    /// 그래서 쓰레기 글자를 덧붙이거나 단어 사이 공백을 빠뜨려도 뒤 단어가 밀리지 않는다.
    /// 공백 자체는 통계 대상에서 제외(표시도 dim).
    ///
    /// 키 히트맵: target 글자마다 attempts++, 일치하지 않으면 errors++.
    pub fn commit_line(&mut self, final_text: &str) {
        let final_text = nfc_hangul(final_text);
        let t_chars: Vec<char> = self.target.iter().copied().filter(|c| !c.is_whitespace()).collect();
        let i_chars: Vec<char> = final_text.chars().filter(|c| !c.is_whitespace()).collect();

        let (_, al) = line_alignment(&t_chars, &i_chars, true);
        let correct = al.matched.iter().filter(|m| **m).count();
        let errors = al.distance;
        let mut correct_keystrokes = 0u32;

        let mut cell_hits: Vec<((u8, u8), bool)> = Vec::new();
        {
            let spec_ref = self.cell_spec();
            let spec = spec_ref.as_ref().expect("cell_spec 이 채움");
            for (t_ch, ok) in t_chars.iter().zip(al.matched.iter()) {
                let cells = target_char_to_cells(&self.profile, spec, *t_ch);
                if *ok {
                    // 한글 음절은 자모 키스트로크 수만큼 가산 (예: '정' = +3타).
                    correct_keystrokes += u32::try_from(cells.len()).unwrap_or(u32::MAX);
                }
                for cell in cells {
                    cell_hits.push((cell, *ok));
                }
            }
        }
        for (cell, ok) in cell_hits {
            let entry = self.key_stats.entry(cell).or_default();
            entry.attempts += 1;
            if !ok {
                entry.errors += 1;
            }
        }

        self.stats.total_input_chars += u32::try_from(correct + errors).unwrap_or(u32::MAX);
        self.stats.typed_chars += u32::try_from(i_chars.len()).unwrap_or(u32::MAX);
        self.stats.correct_chars += u32::try_from(correct).unwrap_or(u32::MAX);
        self.stats.error_chars += u32::try_from(errors).unwrap_or(u32::MAX);
        self.stats.correct_keystrokes += correct_keystrokes;
        self.stats.elapsed_secs = self.elapsed_secs();
        self.wpm_per_line.push(self.stats.wpm());
        self.line_inputs.push(final_text);
        // 합산이 끝난 줄 — 이후 `live_stats` 가 같은 줄을 한 번 더 세지 않게 비운다.
        self.last_input.clear();
    }

    /// 셀 계산용 설정을 (없으면 읽어서) 돌려준다.
    fn cell_spec(&self) -> std::cell::Ref<'_, Option<CellSpec>> {
        if self.spec.borrow().is_none() {
            *self.spec.borrow_mut() = Some(CellSpec::load(&self.layout_code));
        }
        self.spec.borrow()
    }

    /// 지금 보여 줄 통계 — 누적 통계 + 진행 중인 줄(`last_input`)을 `commit_line` 과 같은 정렬로
    /// 미리 센 값. 줄이 commit 되면 `last_input` 이 비워지므로 두 번 세지 않는다.
    /// 입력이 닿은 앞부분만 판정한다(`target_char_marks` 와 같다). 경과 시간도 최신으로 채운다.
    pub fn live_stats(&self) -> Stats {
        let mut st = self.stats;
        st.elapsed_secs = self.elapsed_secs();
        let i_chars: Vec<char> = self.last_input.chars().filter(|c| !c.is_whitespace()).collect();
        if i_chars.is_empty() {
            return st;
        }
        let t_chars: Vec<char> = self.target.iter().copied().filter(|c| !c.is_whitespace()).collect();
        let (reach, al) = line_alignment(&t_chars, &i_chars, false);
        let correct = al.matched.iter().filter(|m| **m).count();
        let spec_ref = self.cell_spec();
        let spec = spec_ref.as_ref().expect("cell_spec 이 채움");
        let keystrokes: usize = t_chars[..reach]
            .iter()
            .zip(al.matched.iter())
            .filter(|(_, ok)| **ok)
            .map(|(c, _)| target_char_to_cells(&self.profile, spec, *c).len())
            .sum();
        st.total_input_chars += u32::try_from(correct + al.distance).unwrap_or(u32::MAX);
        st.typed_chars += u32::try_from(i_chars.len()).unwrap_or(u32::MAX);
        st.correct_chars += u32::try_from(correct).unwrap_or(u32::MAX);
        st.error_chars += u32::try_from(al.distance).unwrap_or(u32::MAX);
        st.correct_keystrokes += u32::try_from(keystrokes).unwrap_or(u32::MAX);
        st
    }
}

/// 줄 정렬 — 끝난 줄이면 목표 전체, 진행 중이면 입력이 닿은 앞부분(편집거리 최소, 동률이면 더 긴 쪽)과
/// 맞춘다. 돌려주는 값은 (판정 범위 글자 수, 그 범위의 정렬).
fn line_alignment(t_chars: &[char], i_chars: &[char], done: bool) -> (usize, EditAlignment) {
    let reach = if done {
        t_chars.len()
    } else if i_chars.is_empty() {
        0
    } else {
        // 입력보다 훨씬 긴 앞부분은 후보가 될 수 없다.
        let max_k = t_chars.len().min(i_chars.len() * 2 + 4);
        let mut best = (usize::MAX, 0usize);
        for k in 0..=max_k {
            let d = align_edit(&t_chars[..k], i_chars).distance;
            if d <= best.0 {
                best = (d, k);
            }
        }
        best.1
    };
    (reach, align_edit(&t_chars[..reach], i_chars))
}

/// 편집거리 정렬 결과.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EditAlignment {
    /// target 글자별 일치 여부.
    pub matched: Vec<bool>,
    /// 바꿔 침 + 더 친 글자 + 빠뜨린 글자 수(레벤슈타인 거리).
    pub distance: usize,
}

/// target 과 input 을 글자 단위 레벤슈타인으로 정렬한다. 동률이면 앞쪽 글자부터 일치시킨다.
#[allow(clippy::many_single_char_names, reason = "좌표·크기(x·y·w·h)와 짧은 수식 변수는 관례 이름이 더 읽기 쉽다")]
pub fn align_edit(target: &[char], input: &[char]) -> EditAlignment {
    let (n, m) = (target.len(), input.len());
    // d[i][j] = target[i..] 와 input[j..] 의 편집거리 (접미사 기준 → 앞에서부터 따라가며 복원).
    let mut d = vec![vec![0usize; m + 1]; n + 1];
    for i in (0..=n).rev() {
        for j in (0..=m).rev() {
            d[i][j] = if i == n {
                m - j
            } else if j == m {
                n - i
            } else {
                let sub = d[i + 1][j + 1] + usize::from(target[i] != input[j]);
                sub.min(d[i + 1][j] + 1).min(d[i][j + 1] + 1)
            };
        }
    }
    let mut matched = vec![false; n];
    let (mut i, mut j) = (0, 0);
    while i < n && j < m {
        if target[i] == input[j] && d[i][j] == d[i + 1][j + 1] {
            matched[i] = true;
            i += 1;
            j += 1;
        } else if d[i][j] == d[i + 1][j + 1] + 1 {
            i += 1;
            j += 1;
        } else if d[i][j] == d[i + 1][j] + 1 {
            i += 1;
        } else {
            j += 1;
        }
    }
    EditAlignment {
        matched,
        distance: d[0][0],
    }
}

/// 목표 문장 글자 하나의 표시 상태.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CharMark {
    /// 공백 — 통계 대상이 아니고 항상 dim.
    Space,
    /// 아직 치지 않은 글자(진행 중인 줄의 입력이 닿지 않은 뒷부분).
    Pending,
    Correct,
    Wrong,
}

/// 목표 문장 글자별 표시 상태. 통계(`commit_line`)와 같은 정렬을 쓴다 — 공백을 뺀 줄 전체를
/// 글자 단위 편집거리로 맞추므로, 단어 사이 공백을 빠뜨려도 뒤 단어가 밀려서 빨개지지 않는다.
///
/// `done` 이 거짓(진행 중인 줄)이면 입력이 닿은 곳까지만 판정하고 그 뒤는 `Pending` 이다.
/// 닿은 곳은 입력과의 편집거리가 가장 작은 목표 앞부분(동률이면 더 긴 쪽)으로 잡는다.
pub fn target_char_marks(target: &str, input: &str, done: bool) -> Vec<CharMark> {
    let t_all: Vec<char> = target.chars().collect();
    let t_chars: Vec<char> = t_all.iter().copied().filter(|c| !c.is_whitespace()).collect();
    let i_chars: Vec<char> = nfc_hangul(input).chars().filter(|c| !c.is_whitespace()).collect();

    let (reach, al) = line_alignment(&t_chars, &i_chars, done);
    let matched = al.matched;

    let mut idx = 0usize;
    t_all
        .iter()
        .map(|c| {
            if c.is_whitespace() {
                return CharMark::Space;
            }
            let i = idx;
            idx += 1;
            if i >= reach {
                CharMark::Pending
            } else if matched[i] {
                CharMark::Correct
            } else {
                CharMark::Wrong
            }
        })
        .collect()
}

/// 단어 하나 단위의 일치 여부 — `align_edit` 의 `matched` 만 돌려준다 (표시·테스트용).
///
/// 예: target=[정,다,운], input=[정,운] → [true, false, true].
///     target=[민,주,주,의], input=[ㅁ,주] → [false, true, false, false].
#[allow(dead_code)] // 테스트 전용 별칭 — 통계는 align_edit 를 직접 쓴다.
pub fn align_input_to_target(target: &[char], input: &[char]) -> Vec<bool> {
    align_edit(target, input).matched
}

/// QWERTY 기준 ASCII 키 → (row, col) 매핑.
pub fn qwerty_position(byte: u8) -> Option<(u8, u8)> {
    // 숫자열 끝(index 13)에 backslash(`\`/`|`) 가 저장된다 (UNIM 키맵 데이터 규약).
    const ROW0: &[u8] = b"`1234567890-=\\";
    const ROW1: &[u8] = b"qwertyuiop[]";
    const ROW2: &[u8] = b"asdfghjkl;'";
    const ROW3: &[u8] = b"zxcvbnm,./";
    let b = if byte.is_ascii_uppercase() {
        byte.to_ascii_lowercase()
    } else {
        byte
    };
    if let Some(i) = ROW0.iter().position(|&c| c == b) {
        return Some((0, u8::try_from(i).unwrap_or(u8::MAX)));
    }
    if let Some(i) = ROW1.iter().position(|&c| c == b) {
        return Some((1, u8::try_from(i).unwrap_or(u8::MAX)));
    }
    if let Some(i) = ROW2.iter().position(|&c| c == b) {
        return Some((2, u8::try_from(i).unwrap_or(u8::MAX)));
    }
    if let Some(i) = ROW3.iter().position(|&c| c == b) {
        return Some((3, u8::try_from(i).unwrap_or(u8::MAX)));
    }
    None
}

/// 영문(QWERTY) 자판에서 글자 → 키 셀 `(row, col)`. Shift 층 글자(`A`, `!` …)도 같은 셀이다.
fn en_char_cell(ch: char) -> Option<(u8, u8)> {
    use std::sync::OnceLock;
    static MAP: OnceLock<HashMap<char, (u8, u8)>> = OnceLock::new();
    let map = MAP.get_or_init(|| {
        let mut m = HashMap::new();
        if let Ok(p) = unim::keystroke::profile::load_builtin_profile("en_qwerty") {
            // 소문자 층을 먼저 넣고 Shift 층은 빈 글자만 채운다.
            for layer in [&p.layout.lower, &p.layout.upper] {
                for (r, row) in [&layer.row1, &layer.row2, &layer.row3, &layer.row4]
                    .iter()
                    .enumerate()
                {
                    for (c, cell) in row.iter().enumerate() {
                        if let Some(k) = cell.chars().next() {
                            m.entry(k).or_insert((u8::try_from(r).unwrap_or(u8::MAX), u8::try_from(c).unwrap_or(u8::MAX)));
                        }
                    }
                }
            }
        }
        m
    });
    map.get(&ch).copied().or_else(|| {
        // 데이터가 없을 때의 보루 — 정적 QWERTY 표.
        let b = u8::try_from(ch).ok()?;
        qwerty_position(b)
    })
}

/// 음절 키 셀 탐색에 쓰는 설정 한 벌 — 줄마다(`commit_line`) 한 번 만든다.
///
/// `key` 는 자판 이름·`engine.korean` 전체(`active_rule_sets` 포함)·사용자 자판 폴더 지문으로,
/// 이 값이 같으면 시뮬레이터와 셀 캐시를 재사용하고 다르면 새로 만든다.
struct CellSpec {
    config: unim::config::Config,
    key: String,
}

impl CellSpec {
    /// 사용자의 실제 설정(`active_rule_sets` 등)에 연습 자판 이름만 덮어 만든다.
    fn load(layout_code: &str) -> Self {
        Self::from_config(unim::config::Config::load_from_default_path(), layout_code)
    }

    /// 주어진 설정으로 만든다(시험용 — 사용자 설정 파일에 기대지 않는다).
    fn from_config(mut config: unim::config::Config, layout_code: &str) -> Self {
        config.engine.korean.layout = layout_code.to_string();
        config.engine.english.layout = "en_qwerty".to_string();
        let key = format!(
            "{:?}|{:?}",
            config.engine.korean,
            unim::keystroke::profile::user_dir_fingerprint()
        );
        Self { config, key }
    }
}

struct SimState {
    key: String,
    sim: unim::typefix::KoreanSimulator,
    cells: HashMap<char, Vec<(u8, u8)>>,
}

thread_local! {
    /// 키열 탐색은 음절당 수십 ms 라 (설정 키별) 시뮬레이터와 음절→셀 결과를 한 번만 만든다.
    static SIM_STATE: std::cell::RefCell<Option<SimState>> = const { std::cell::RefCell::new(None) };
}

/// 한글 음절을 치려면 눌러야 하는 키 셀 목록.
///
/// 엔진과 같은 조합 의미로 키열을 탐색한다(`unim::typefix::syllable_keystrokes_with`) — 390/391
/// Shift 종성·안마태 조합·`vowel_strict`·사용자 자판·사용자 `active_rule_sets` 가 모두 맞는다.
/// 탐색이 실패하면(드묾) 옛 손계산(`kor_to_eng`)으로 되돌린다.
fn syllable_cells(spec: &CellSpec, ch: char) -> Vec<(u8, u8)> {
    SIM_STATE.with(|st| {
        let mut st = st.borrow_mut();
        if st.as_ref().is_none_or(|s| s.key != spec.key) {
            *st = Some(SimState {
                key: spec.key.clone(),
                sim: unim::typefix::KoreanSimulator::new(&spec.config),
                cells: HashMap::new(),
            });
        }
        let state = st.as_mut().expect("방금 채웠다");
        if let Some(hit) = state.cells.get(&ch) {
            return hit.clone();
        }
        let layout = &spec.config.engine.korean.layout;
        let keys = unim::typefix::syllable_keystrokes_with(&mut state.sim, ch)
            .unwrap_or_else(|| unim::typefix::kor_to_eng(&ch.to_string(), layout, "en_qwerty"));
        let cells: Vec<(u8, u8)> = keys.chars().filter_map(en_char_cell).collect();
        state.cells.insert(ch, cells.clone());
        cells
    })
}

/// target 글자 → 해당 글자를 입력하기 위해 실제로 눌러야 하는 QWERTY 셀 목록.
///
/// 한글 음절(완성형 가-힣) 은 [`syllable_cells`] 로 키열을 구한 뒤 영문 자판의 셀로 바꾼다.
/// 예: `'정'` (`ko_2bulstd`) → "wjd" → [(1,1),(2,6),(2,2)].
/// 그 밖의 글자는 현재 자판에서 찾고, 한글 자판에 없는 영문·숫자·기호(ASCII)는 **영문 자판**에서
/// 찾는다(라틴 글자가 0타로 집계되던 문제). 공백·탭은 빈 Vec.
fn target_char_to_cells(profile: &LayoutProfile, spec: &CellSpec, ch: char) -> Vec<(u8, u8)> {
    if ch == ' ' || ch == '\t' || ch == '\n' {
        return Vec::new();
    }
    let cp = ch as u32;
    if (0xAC00..=0xD7A3).contains(&cp) {
        return syllable_cells(spec, ch);
    }
    // 현재 자판(영문 자판 연습이면 그 배열)에서 먼저 찾고, 한글 자판에 없는 ASCII 는 영문 QWERTY 로.
    if let Some(cell) = target_char_to_cell(profile, ch) {
        return vec![cell];
    }
    if ch.is_ascii_graphic() {
        return en_char_cell(ch).into_iter().collect();
    }
    Vec::new()
}

/// target 문자가 해당 자판에서 어느 QWERTY 셀(row, col) 에 대응되는지 찾는다.
///
/// 자판 lower/upper rows 를 순회하여 첫 글자가 일치하는 셀의 (row, col) 반환.
/// 일치 셀이 여러 개면 첫 매치를 채택. 공백·탭·일치 없음은 None.
fn target_char_to_cell(profile: &LayoutProfile, ch: char) -> Option<(u8, u8)> {
    if ch == ' ' || ch == '\t' || ch == '\n' {
        return None;
    }
    let s = ch.to_string();
    for (rows_kind, layer) in [&profile.layout.lower, &profile.layout.upper].iter().enumerate() {
        let _ = rows_kind;
        for (row_idx, row) in [&layer.row1, &layer.row2, &layer.row3, &layer.row4]
            .iter()
            .enumerate()
        {
            for (col, cell) in row.iter().enumerate() {
                if cell == &s {
                    return Some((u8::try_from(row_idx).unwrap_or(u8::MAX), u8::try_from(col).unwrap_or(u8::MAX)));
                }
            }
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn live_stats_count_in_progress_line_without_double_counting() {
        let mut s = PracticeSession::new(dummy_profile(), "en_qwerty".into(), "ab cd ef");
        // 한 줄을 다 쳤지만 오타 하나 — 아직 commit 전.
        s.evaluate("ab cx ef");
        let live = s.live_stats();
        assert_eq!(live.correct_chars, 5);
        assert_eq!(live.error_chars, 1);
        assert_eq!(live.typed_chars, 6);
        assert!(live.accuracy() < 100.0, "오타가 정확도에 바로 반영돼야 한다");
        assert!(live.correct_keystrokes >= 5);
        assert!(s.stats.total_input_chars == 0, "누적 통계는 commit 전까지 그대로");
        // 1초 미만이어도 치기 시작했으면 WPM/CPM 이 0 이 아니다.
        let mut timed = live;
        timed.elapsed_secs = 0.2;
        assert!(timed.wpm() > 0.0 && timed.cpm() > 0.0);
        // commit 뒤에는 같은 줄을 두 번 세지 않는다.
        s.commit_line("ab cx ef");
        let after = s.live_stats();
        assert_eq!(after.correct_chars, 5);
        assert_eq!(after.error_chars, 1);
        assert_eq!(after.typed_chars, 6);
    }

    #[test]
    fn live_stats_judge_only_reached_part() {
        let mut s = PracticeSession::new(dummy_profile(), "en_qwerty".into(), "ab cd ef");
        s.evaluate("ab");
        let live = s.live_stats();
        assert_eq!((live.correct_chars, live.error_chars), (2, 0), "안 친 뒷부분은 오류가 아니다");
        assert_eq!(live.accuracy(), 100.0);
    }


    #[test]
    fn marks_follow_whole_line_alignment_not_words() {
        use CharMark::*;
        // 공백을 빠뜨린 입력 — 통계는 100% 이므로 칠도 전부 맞음이어야 한다.
        let m = target_char_marks("ab cd ef", "abcd ef", true);
        assert!(m.iter().all(|x| matches!(x, Correct | Space)), "{m:?}");
        // 쓰레기를 덧붙여도 뒤 단어가 밀리지 않는다.
        let m = target_char_marks("ab cd", "abXcd", true);
        assert_eq!(m, vec![Correct, Correct, Space, Correct, Correct]);
        // 틀린 글자만 Wrong.
        let m = target_char_marks("ab cd", "ab cx", true);
        assert_eq!(m, vec![Correct, Correct, Space, Correct, Wrong]);
        // 빠뜨린 글자는 Wrong.
        let m = target_char_marks("abc", "ac", true);
        assert_eq!(m, vec![Correct, Wrong, Correct]);
    }

    #[test]
    fn in_progress_marks_leave_untyped_tail_pending() {
        use CharMark::*;
        let m = target_char_marks("ab cd ef", "abc", false);
        assert_eq!(
            m,
            vec![Correct, Correct, Space, Correct, Pending, Space, Pending, Pending]
        );
        assert!(target_char_marks("ab cd", "", false)
            .iter()
            .all(|x| matches!(x, Pending | Space)));
        // 마지막 글자가 틀려도 거기까지는 판정한다.
        let m = target_char_marks("abc", "abx", false);
        assert_eq!(m, vec![Correct, Correct, Wrong]);
    }

    use unim::keystroke::profile::load_builtin_profile;

    fn dummy_profile() -> LayoutProfile {
        load_builtin_profile("en_qwerty").unwrap()
    }

    #[test]
    fn evaluate_prefix_match() {
        let mut s = PracticeSession::new(dummy_profile(), "en_qwerty".into(), "hello");
        let e = s.evaluate("hel");
        assert_eq!(e.correct_prefix, 3);
        assert_eq!(e.input_chars, 3);
        assert_eq!(e.target_chars, 5);
        assert!(!e.line_complete);
    }

    #[test]
    fn evaluate_full_match_completes() {
        let mut s = PracticeSession::new(dummy_profile(), "en_qwerty".into(), "hi");
        let e = s.evaluate("hi");
        assert!(e.line_complete);
        assert_eq!(e.correct_prefix, 2);
    }

    #[test]
    fn evaluate_mismatch_breaks_prefix() {
        let mut s = PracticeSession::new(dummy_profile(), "en_qwerty".into(), "hello");
        let e = s.evaluate("helXo");
        assert_eq!(e.correct_prefix, 3);
        assert!(!e.line_complete);
    }

    #[test]
    fn commit_line_accumulates_stats() {
        let mut s = PracticeSession::new(dummy_profile(), "en_qwerty".into(), "abc");
        s.evaluate("abc");
        s.commit_line("abc");
        assert_eq!(s.stats.total_input_chars, 3);
        assert_eq!(s.stats.correct_chars, 3);
        assert_eq!(s.stats.error_chars, 0);
    }

    #[test]
    fn commit_line_partial_counts_errors() {
        // greedy: target=[a,b,c], input=[a,X,c] → matched=[T,F,T].
        let mut s = PracticeSession::new(dummy_profile(), "en_qwerty".into(), "abc");
        s.commit_line("aXc");
        assert_eq!(s.stats.total_input_chars, 3);
        assert_eq!(s.stats.correct_chars, 2);
        assert_eq!(s.stats.error_chars, 1);
    }

    #[test]
    fn align_examples_user_provided() {
        // 사용자 제시 4개 케이스 — 표시 로직과 통계가 동일하게 동작해야 함.
        let cases: &[(&str, &str, Vec<bool>)] = &[
            ("정다운", "정운", vec![true, false, true]),
            ("하늘이", "흐늘", vec![false, true, false]),
            ("다홍치마", "다치", vec![true, false, true, false]),
            ("민주주의", "ㅁ주", vec![false, true, false, false]),
        ];
        for (target, input, expected) in cases {
            let t: Vec<char> = target.chars().collect();
            let i: Vec<char> = input.chars().collect();
            assert_eq!(
                align_input_to_target(&t, &i),
                *expected,
                "target={target}, input={input}"
            );
        }
    }

    #[test]
    fn commit_line_greedy_missing_char() {
        // 정다운/정운 → correct=2(정,운), error=1(다).
        let mut s = PracticeSession::new(dummy_profile(), "en_qwerty".into(), "정다운");
        s.commit_line("정운");
        assert_eq!(s.stats.total_input_chars, 3);
        assert_eq!(s.stats.correct_chars, 2);
        assert_eq!(s.stats.error_chars, 1);
        assert!((s.stats.accuracy() - 200.0 / 3.0).abs() < 1e-6);
    }

    #[test]
    fn commit_line_greedy_word_split() {
        // 두 단어: "하늘이 위에" vs "흐늘 위에"
        // 단어1: 하늘이/흐늘 → matched=[F,T,F] (correct=1)
        // 단어2: 위에/위에 → matched=[T,T] (correct=2)
        // total=5, correct=3, error=2.
        let mut s = PracticeSession::new(dummy_profile(), "en_qwerty".into(), "하늘이 위에");
        s.commit_line("흐늘 위에");
        assert_eq!(s.stats.total_input_chars, 5);
        assert_eq!(s.stats.correct_chars, 3);
        assert_eq!(s.stats.error_chars, 2);
    }

    #[test]
    fn commit_line_accumulates_hangul_keystrokes() {
        // '정' = wjd 3타, '다' = ek 2타, '운' = dns 3타. 전부 정타면 +8타.
        let mut s = PracticeSession::new(dummy_profile(), "ko_2bulstd".into(), "정다운");
        s.commit_line("정다운");
        assert_eq!(s.stats.correct_chars, 3);
        assert_eq!(s.stats.correct_keystrokes, 8);
        // '정','운'만 정타(매칭) → 매칭된 음절의 키스트로크만 가산 = 3+3 = 6타.
        let mut s2 = PracticeSession::new(dummy_profile(), "ko_2bulstd".into(), "정다운");
        s2.commit_line("정운");
        assert_eq!(s2.stats.correct_chars, 2);
        assert_eq!(s2.stats.correct_keystrokes, 6);
    }

    #[test]
    fn target_char_to_cells_hangul_decomposes_to_keystrokes() {
        // 2벌식 '정' = ㅈ+ㅓ+ㅇ → "wjd" → 3개 셀.
        let cells = target_char_to_cells(&dummy_profile(), &test_spec("ko_2bulstd"), '정');
        assert_eq!(cells.len(), 3, "정 → wjd 3개 셀");

        // 영문 'a' = 단일 셀.
        let cells_ascii = target_char_to_cells(&dummy_profile(), &test_spec("ko_2bulstd"), 'a');
        assert_eq!(cells_ascii.len(), 1);

        // 공백 = 빈 Vec.
        assert_eq!(target_char_to_cells(&dummy_profile(), &test_spec("ko_2bulstd"), ' '), [] as [(u8, u8); 0]);
    }

    #[test]
    fn commit_line_word_count_mismatch_treats_missing_as_errors() {
        // target 단어 3개, input 단어 1개 → 빠진 단어 글자는 전부 오타.
        let mut s = PracticeSession::new(dummy_profile(), "en_qwerty".into(), "a b c");
        s.commit_line("a");
        // 단어1: a/a → matched=[T]
        // 단어2: b/(없음) → matched=[F]
        // 단어3: c/(없음) → matched=[F]
        // total=3, correct=1, error=2.
        assert_eq!(s.stats.total_input_chars, 3);
        assert_eq!(s.stats.correct_chars, 1);
        assert_eq!(s.stats.error_chars, 2);
    }

    #[test]
    fn garbage_around_target_is_penalized() {
        // 쓰레기 글자를 덧붙여도 100% 가 아니다: 정타 2 + 더 친 글자 9.
        let mut s = PracticeSession::new(dummy_profile(), "en_qwerty".into(), "한글");
        s.commit_line("xxx한yyy글zzz");
        assert_eq!(s.stats.correct_chars, 2);
        assert_eq!(s.stats.error_chars, 9);
        assert_eq!(s.stats.total_input_chars, 11);
        assert_eq!(s.stats.typed_chars, 11);
        assert!(s.stats.accuracy() < 30.0);
    }

    #[test]
    fn missing_space_does_not_shift_later_words() {
        // "ab cd ef" 에서 첫 공백을 빠뜨려도 뒤 단어는 정타다.
        let mut s = PracticeSession::new(dummy_profile(), "en_qwerty".into(), "ab cd ef");
        s.commit_line("abcd ef");
        assert_eq!(s.stats.correct_chars, 6);
        assert_eq!(s.stats.error_chars, 0);
    }

    #[test]
    fn typed_chars_counts_actual_typing_not_target() {
        // 빈 줄을 Enter 로 넘기면 친 글자는 0 이다(목표 글자 수가 아니다).
        let mut s = PracticeSession::new(dummy_profile(), "en_qwerty".into(), "abcdef");
        s.commit_line("");
        assert_eq!(s.stats.typed_chars, 0);
        assert_eq!(s.stats.error_chars, 6);
        assert_eq!(s.stats.correct_chars, 0);
    }

    #[test]
    fn nfc_and_nfd_input_score_the_same() {
        let mut s = PracticeSession::new(dummy_profile(), "en_qwerty".into(), "한");
        // 조합형 자모(ᄒ ᅡ ᆫ)로 들어와도 완성형 target 과 같다.
        let e = s.evaluate("\u{1112}\u{1161}\u{11AB}");
        assert!(e.line_complete);
        s.commit_line("\u{1112}\u{1161}\u{11AB}");
        assert_eq!(s.stats.correct_chars, 1);
        assert_eq!(s.stats.error_chars, 0);
        // target 이 조합형이어도 마찬가지.
        let s2 = PracticeSession::new(dummy_profile(), "en_qwerty".into(), "\u{1112}\u{1161}\u{11AB}");
        assert_eq!(s2.target(), &['한']);
    }

    #[test]
    fn align_edit_counts_sub_ins_del() {
        let t: Vec<char> = "abcd".chars().collect();
        let a = align_edit(&t, &"abXd".chars().collect::<Vec<_>>());
        assert_eq!((a.distance, a.matched.clone()), (1, vec![true, true, false, true]));
        let a = align_edit(&t, &"abcXd".chars().collect::<Vec<_>>());
        assert_eq!(a.distance, 1);
        let a = align_edit(&t, &"ad".chars().collect::<Vec<_>>());
        assert_eq!((a.distance, a.matched), (2, vec![true, false, false, true]));
    }

    #[test]
    fn advance_to_line_preserves_stats() {
        let mut s = PracticeSession::new(dummy_profile(), "en_qwerty".into(), "abc");
        s.commit_line("abc");
        s.advance_to_line("xyz");
        assert_eq!(s.stats.total_input_chars, 3);
        assert_eq!(s.target(), &['x', 'y', 'z']);
    }

    #[test]
    fn stats_wpm_short_session_uses_one_second_floor() {
        let s = Stats {
            total_input_chars: 5,
            typed_chars: 5,
            correct_chars: 5,
            error_chars: 0,
            correct_keystrokes: 5,
            elapsed_secs: 0.5,
        };
        // 1초 하한 — 5타/1초 = CPM 300, WPM 60. 시작 전(0초)만 0.
        assert_eq!(s.cpm(), 300.0);
        assert_eq!(s.wpm(), 60.0);
        assert_eq!(Stats { elapsed_secs: 0.0, ..s }.wpm(), 0.0);
    }

    #[test]
    fn stats_wpm_basic() {
        // 60타 1분 → CPM 60 → WPM 12.
        let s = Stats {
            total_input_chars: 60,
            typed_chars: 60,
            correct_chars: 60,
            error_chars: 0,
            correct_keystrokes: 60,
            elapsed_secs: 60.0,
        };
        assert!((s.wpm() - 12.0).abs() < 1e-9);
        assert!((s.cpm() - 60.0).abs() < 1e-9);
    }

    #[test]
    fn stats_cpm_uses_keystrokes_not_chars() {
        // 한글 시뮬레이션: 5음절 = 15타 (음절당 평균 3타) 1분 → CPM 15.
        let s = Stats {
            total_input_chars: 5,
            typed_chars: 5,
            correct_chars: 5,
            error_chars: 0,
            correct_keystrokes: 15,
            elapsed_secs: 60.0,
        };
        assert!((s.cpm() - 15.0).abs() < 1e-9);
        assert!((s.wpm() - 3.0).abs() < 1e-9);
    }

    #[test]
    fn stats_accuracy_basic() {
        let s = Stats {
            total_input_chars: 10,
            typed_chars: 10,
            correct_chars: 7,
            error_chars: 3,
            correct_keystrokes: 7,
            elapsed_secs: 30.0,
        };
        assert!((s.accuracy() - 70.0).abs() < 1e-9);
        assert!((s.error_rate() - 30.0).abs() < 1e-9);
    }

    #[test]
    fn stats_accuracy_empty_session_is_full() {
        assert_eq!(Stats::default().accuracy(), 100.0);
    }

    // ── 키 셀 분해(한글 음절 → 눌러야 하는 키) ───────────────────────────

    fn test_spec(layout: &str) -> CellSpec {
        CellSpec::from_config(unim::config::Config::default(), layout)
    }

    fn cells(layout: &str, ch: char) -> Vec<(u8, u8)> {
        let p = load_builtin_profile(layout).unwrap();
        target_char_to_cells(&p, &test_spec(layout), ch)
    }

    #[test]
    fn cells_2bulstd_syllable() {
        // 정 = w j d
        assert_eq!(cells("ko_2bulstd", '정'), vec![(1, 1), (2, 6), (2, 2)]);
    }

    #[test]
    fn cells_390_shift_jongseong_not_dropped() {
        // 닭(390) = u f D — Shift 종성(D)도 3타로 센다('!'·'#' 류가 버려지지 않는다).
        assert_eq!(cells("ko_3bul390", '닭').len(), 3);
        // 값 = k f X
        assert_eq!(cells("ko_3bul390", '값').len(), 3);
    }

    #[test]
    fn cells_391_syllables_nonempty() {
        for ch in "닭값읊꿈".chars() {
            let n = cells("ko_3bul391", ch).len();
            assert!((3..=5).contains(&n), "{ch}: {n}");
        }
    }

    #[test]
    fn cells_390_vowel_strict_gwa_is_three_keys() {
        // 과 = k / f (390 의 ㅗ 는 `/` 키 — 결합용 `v` 가 아니다).
        let p = load_builtin_profile("ko_3bul390").unwrap();
        let got = target_char_to_cells(&p, &test_spec("ko_3bul390"), '과');
        assert_eq!(got, en_keys("k/f"));
    }

    fn en_keys(keys: &str) -> Vec<(u8, u8)> {
        keys.chars().filter_map(en_char_cell).collect()
    }

    #[test]
    fn cells_anmatae_compound_keys_not_zero() {
        // 케/채/태 = 안마태 조합 키(ㄱ+ㅎ, ㅓ+ㅣ …) — 예전에는 0타로 집계됐다.
        for ch in "케채태".chars() {
            let n = cells("ko_3bul_anmatae", ch).len();
            assert!(n >= 3, "{ch}: {n}");
        }
        assert_eq!(cells("ko_3bul_anmatae", '케'), en_keys("fthk"));
    }

    #[test]
    fn cells_latin_letters_count_via_english_layout() {
        // 한글 자판 연습 중 라틴 글자도 1타(영문 자판 셀) — 0타가 아니다.
        assert_eq!(cells("ko_2bulstd", 'a'), vec![(2, 0)]);
        assert_eq!(cells("ko_2bulstd", 'A'), vec![(2, 0)]);
        assert_eq!(cells("ko_3bul390", 'q').len(), 1);
    }
}
