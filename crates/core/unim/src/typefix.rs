//! `TypeFix` 모듈
//!
//! 한/영 오타 변환 기능을 제공합니다.
//! - `eng_to_kor`: 영문 타이핑을 한글로 변환 ("gksrmf" → "한글")
//! - `kor_to_eng`: 한글을 영문 키스트로크로 변환 ("한글" → "gksrmf")

use crate::hangul::input_context::{ComposerType, HangulInputContext};
use crate::hangul::jamo::JamoEnum;
use crate::keystroke::korean_to_keystrokes::korean_to_keystrokes;
use std::collections::HashMap;

/// 영문 키스트로크 → 한글 조합 시뮬레이터.
///
/// 실제 엔진(`InputEngine`)과 **같은 방식**으로 한글을 조합한다.
/// - 컨텍스트: `build_korean_context` (자판 프로필의 `combinations`·활성 `rule_sets`,
///   config 의 `active_rule_sets` override, `bidirectional_combine` 반영)
/// - 키별 메타: 자판의 `key_meta` (`vowel_combine_head`, `context_alt` 등)를 키마다 적용
///
/// 한계: 모아치기(chord) 동시 입력은 키 사이 시간 정보가 필요해 키 목록만으로는 재현할 수
/// 없다. 순차(non-chord) 입력 결과만 시뮬레이션하며, `bidirectional_combine=true`의
/// 순차 역순 재결합은 컨텍스트가 그대로 처리한다.
pub struct KoreanSimulator {
    keyboard_map: HashMap<char, JamoEnum>,
    key_meta: HashMap<char, crate::keystroke::profile::KeyMeta>,
    symbols: HashMap<char, char>,
    context: HangulInputContext,
    /// 자판 프로필의 조합 규칙 `(앞, 뒤, 결과)` — 키열 탐색의 가지치기용.
    combos: Vec<(String, String, String)>,
}

thread_local! {
    /// 사용자 자판 폴더 지문의 마지막 확인 시각과 값 — 키마다 `stat`·`read_dir` 을 하지 않도록 1초에 한 번만 본다.
    static FP_CHECK: std::cell::RefCell<Option<(std::time::Instant, String)>> =
        const { std::cell::RefCell::new(None) };
    static SIM_CACHE: std::cell::RefCell<Vec<(String, KoreanSimulator)>> =
        const { std::cell::RefCell::new(Vec::new()) };
}

/// [`KoreanSimulator::cached`] 가 빌려준 시뮬레이터. 다 쓰면(Drop) 스레드 캐시로 되돌린다.
pub struct CachedSimulator {
    key: String,
    sim: Option<KoreanSimulator>,
}

impl std::ops::Deref for CachedSimulator {
    type Target = KoreanSimulator;
    fn deref(&self) -> &KoreanSimulator {
        self.sim.as_ref().expect("CachedSimulator 는 Drop 전까지 시뮬레이터를 갖는다")
    }
}

impl std::ops::DerefMut for CachedSimulator {
    fn deref_mut(&mut self) -> &mut KoreanSimulator {
        self.sim.as_mut().expect("CachedSimulator 는 Drop 전까지 시뮬레이터를 갖는다")
    }
}

impl Drop for CachedSimulator {
    fn drop(&mut self) {
        if let Some(sim) = self.sim.take() {
            let key = std::mem::take(&mut self.key);
            SIM_CACHE.with(|c| {
                let mut c = c.borrow_mut();
                c.retain(|(k, _)| *k != key);
                c.truncate(SIM_CACHE_SLOTS - 1);
                c.insert(0, (key, sim));
            });
        }
    }
}

/// 스레드마다 기억하는 시뮬레이터 수. QWERTY 아닌 영문 자판에서 한/영 판정이 QWERTY 자리 것을 하나 더 쓴다.
const SIM_CACHE_SLOTS: usize = 2;

/// 사용자 자판 폴더 지문을 최대 1초에 한 번만 다시 계산한다(그 사이엔 직전 값).
fn throttled_user_fingerprint() -> String {
    throttled_fingerprint_with(|| format!("{:?}", crate::keystroke::profile::user_dir_fingerprint()))
}

fn throttled_fingerprint_with(compute: impl FnOnce() -> String) -> String {
    FP_CHECK.with(|c| {
        let mut c = c.borrow_mut();
        if let Some((at, fp)) = c.as_ref()
            && at.elapsed() < crate::keystroke::FP_RECHECK {
                return fp.clone();
            }
        let fp = compute();
        *c = Some((std::time::Instant::now(), fp.clone()));
        fp
    })
}

impl KoreanSimulator {
    /// 사용자 설정(`layout`, `active_rule_sets`, `bidirectional_combine` 등)을 그대로 반영해 만든다.
    #[must_use]
    pub fn new(config: &crate::config::Config) -> Self {
        let korean_layout = &config.engine.korean.layout;
        // 키맵·key_meta·3벌식 여부는 엔진(`InputEngine::create_keymaps`)과 같은 해석을 쓴다 —
        // 사용자 자판도 내장과 똑같이 시뮬레이션되어야 ATF 가 맞는다.
        let en_keymap = crate::config::english_layout_keymap_name(&config.engine.english.layout);
        let registry = crate::keystroke::profile::ProfileRegistry::new();
        let resolved = crate::keystroke::resolve_korean_keymap_with_rules(
            &registry,
            korean_layout,
            &en_keymap,
            config.engine.korean.active_rule_sets.as_deref(),
        );
        let composer_type = if resolved.is_three_bul {
            ComposerType::ThreeBul
        } else {
            ComposerType::TwoBul
        };
        let keyboard_map = resolved.keyboard_map;
        let key_meta = resolved.key_meta;
        let symbols = resolved.symbols;
        let combos = resolved.combos;

        let mut context = crate::input_engine::build_korean_context(&registry, config, composer_type);
        // 시뮬레이터는 확정 글자를 자기 버퍼에 쥐고 있으므로 끌어오기(순아래)가 앞 글자를 바로
        // 고칠 수 있다. 엔진과 같은 결과를 내야 ATF 의 글자 수 계산이 화면과 맞는다.
        context.set_vowel_pull_retract_allowed(true);
        Self {
            keyboard_map,
            key_meta,
            symbols,
            context,
            combos,
        }
    }

    /// 설정이 같으면 스레드마다 한 번 만든 시뮬레이터를 다시 빌려준다.
    /// 자판 프로필 파싱·컨텍스트 구성은 수 ms 라, 영문 모드 키마다 새로 만들지 않으려는 것이다.
    /// 키는 `engine.korean` 전체와 영문 자판이라 설정이 바뀌면 저절로 새로 만든다.
    #[must_use]
    pub fn cached(config: &crate::config::Config) -> CachedSimulator {
        // 사용자 자판 파일이 바뀌면(저장·복사) 캐시도 무효화되도록 폴더 지문을 키에 넣는다.
        let key = format!(
            "{:?}|{:?}|{:?}",
            config.engine.korean,
            config.engine.english.layout,
            throttled_user_fingerprint()
        );
        let hit = SIM_CACHE.with(|c| {
            let mut c = c.borrow_mut();
            let at = c.iter().position(|(k, _)| *k == key)?;
            Some(c.remove(at).1)
        });
        let sim = hit.unwrap_or_else(|| Self::new(config));
        CachedSimulator { key, sim: Some(sim) }
    }

    /// 레이아웃 이름만 아는 호출자용. 자판 프로필의 기본 활성 규칙(`rule_sets`)을 쓴다.
    #[must_use]
    pub fn from_layouts(korean_layout: &str, english_layout: &str) -> Self {
        let mut config = crate::config::Config::default();
        config.engine.korean.layout = korean_layout.to_string();
        config.engine.english.layout = english_layout.to_string();
        Self::new(&config)
    }

    /// 받침이 다음 글자의 첫소리로 넘어가는 두벌식인가.
    pub(crate) fn is_two_bul(&self) -> bool {
        self.context.get_composer_type() == ComposerType::TwoBul
    }

    /// 영문 키스트로크를 한글로 변환한다. 호출마다 조합 상태를 비우고 시작한다.
    pub fn convert(&mut self, text: &str) -> String {
        use crate::keystroke::profile::ContextCondition as C;

        self.context.clear();

        for c in text.chars() {
            let mut alt_jamo: Option<JamoEnum> = None;
            // 엔진 룰 B (`key_meta.context_alt`): 조건 불충족이면 조합을 닫고 리터럴 commit.
            if let Some(alt) = self.key_meta.get(&c).and_then(|m| m.context_alt.clone()) {
                let ctx = &mut self.context;
                let cond_ok = match alt.when {
                    C::Empty => !ctx.is_composing(),
                    C::Composing => ctx.is_composing(),
                    C::ChoseongOnly => ctx.is_only_cho_filled(),
                    C::JungseongOnly => ctx.is_only_jung_filled(),
                    C::ChoJungFilled => ctx.is_cho_jung_filled(),
                    C::JongseongFilled => ctx.is_jong_filled(),
                    C::LastIsCho => ctx.last_jamo_is_cho(),
                    C::LastIsJung => ctx.last_jamo_is_jung(),
                    C::LastIsJong => ctx.last_jamo_is_jong(),
                };
                if !cond_ok {
                    ctx.commit();
                    for fc in alt.fallback.chars() {
                        ctx.append_to_committed(fc);
                    }
                    continue;
                }
                // 엔진과 같이 `to` 단일 자모가 있으면 그 자모로 처리한다.
                alt_jamo = crate::input_engine::resolve_context_alt_jamo(
                    &alt.to,
                    self.context.get_composer_type(),
                    self.keyboard_map.get(&c).copied(),
                );
            }

            // 갈마들이 (`key_meta.galma`): 엔진과 같은 판정 함수로 모음·받침을 고른다.
            if let Some(g) = self.key_meta.get(&c).and_then(|m| m.galma.as_ref()).filter(|g| !g.is_empty()) {
                alt_jamo = self.context.resolve_galma(g, self.keyboard_map.get(&c).copied());
            }
            match alt_jamo.or_else(|| self.keyboard_map.get(&c).copied()) {
                Some(JamoEnum::Special(special)) => {
                    self.context.commit();
                    self.context.append_to_committed(special);
                }
                Some(jamo) => {
                    let meta = self
                        .key_meta
                        .get(&c)
                        .map(super::keystroke::profile::schema::KeyMeta::to_jamo_meta)
                        .unwrap_or_default();
                    self.context.process_jamo_with_meta(jamo, meta);
                }
                None => {
                    // 자모가 없는 자리는 엔진처럼 QWERTY 자리의 글자를 낸다. 글쇠가 아닌 글자는 그대로 통과한다.
                    self.context.commit();
                    self.context.append_to_committed(self.symbols.get(&c).copied().unwrap_or(c));
                }
            }
        }

        self.context.commit();
        self.context.get_committed().to_string()
    }
}

/// 영문 키스트로크를 한글로 변환합니다.
///
/// 사용자가 한글 모드를 켜지 않고 영문으로 입력한 경우의 변환입니다.
/// 예: "gksrmf" → "한글"
///
/// 자판 프로필의 기본 활성 규칙(`rule_sets`)·`key_meta`를 엔진과 같게 적용합니다.
/// 사용자 config 의 `active_rule_sets` 등을 반영하려면 [`KoreanSimulator::new`] 를 쓰세요.
///
/// # Arguments
/// * `text` - 영문 키스트로크 문자열
/// * `korean_layout` - 한국어 키보드 레이아웃
/// * `english_layout` - 영어 키보드 레이아웃
#[must_use]
pub fn eng_to_kor(text: &str, korean_layout: &str, english_layout: &str) -> String {
    KoreanSimulator::from_layouts(korean_layout, english_layout).convert(text)
}

/// 한글을 영문 키스트로크로 변환합니다.
///
/// 사용자가 영문 모드를 켜지 않고 한글로 입력한 경우의 변환입니다.
/// 예: "한글" → "gksrmf"
///
/// # Arguments
/// * `text` - 한글 문자열
/// * `korean_layout` - 한국어 키보드 레이아웃
/// * `english_layout` - 영어 키보드 레이아웃
#[must_use]
pub fn kor_to_eng(text: &str, korean_layout: &str, english_layout: &str) -> String {
    KorToEng::new(korean_layout, english_layout).convert(text)
}

/// [`kor_to_eng`] 의 준비된 판. 자판을 한 번만 읽고 찾은 키열을 기억하므로 여러 줄을 바꿀 때 쓴다.
pub struct KorToEng {
    keymap: crate::keystroke::ResolvedKoreanKeymap,
    galma: bool,
    /// 한글 상태에서 나온 부호 → 그 글쇠의 영문 자판 글자(`symbols` 의 반대).
    symbol_keys: HashMap<char, char>,
    sim: KoreanSimulator,
    seen: HashMap<char, String>,
}

impl KorToEng {
    #[must_use]
    pub fn new(korean_layout: &str, english_layout: &str) -> Self {
        let en_keymap = crate::config::english_layout_keymap_name(english_layout);
        let keymap = crate::keystroke::resolve_korean_keymap(korean_layout, &en_keymap);
        let galma = keymap.key_meta.values().any(|m| m.galma.as_ref().is_some_and(|g| !g.is_empty()));
        // 자판이 따로 정한 글쇠로 나오는 부호는 배열 표가 먼저다. 세벌식 순아래의 빈 Shift 자리에서는 영문자도
        // 나오지만, 글에 섞인 영문자는 영문으로 친 것이므로 그대로 둔다.
        let symbol_keys = keymap
            .symbols
            .iter()
            .filter(|&(_, &out)| !out.is_alphabetic() && !keymap.keyboard_map.values().any(|j| *j == JamoEnum::Special(out)))
            .map(|(&key, &out)| (out, key))
            .collect();
        Self { keymap, galma, symbol_keys, sim: KoreanSimulator::from_layouts(korean_layout, english_layout), seen: HashMap::new() }
    }

    pub fn convert(&mut self, text: &str) -> String {
        let mut out = String::new();
        for c in text.chars() {
            if !self.seen.contains_key(&c) {
                let keys = self.keys_for(c);
                self.seen.insert(c, keys);
            }
            out.push_str(&self.seen[&c]);
        }
        out
    }

    fn keys_for(&mut self, c: char) -> String {
        if let Some(key) = self.symbol_keys.get(&c) {
            return key.to_string();
        }
        let by_table = korean_to_keystrokes(&c.to_string(), &self.keymap.keyboard_map, self.keymap.is_three_bul);
        if split_syllable(c).is_none() {
            return by_table;
        }
        // 갈마들이 자판은 받침을 Shift 없는 모음 글쇠로 친다(3-P3 「넣」 = `hrd`). 배열 표를 거꾸로 읽으면
        // `hrD` 가 나오므로 음절마다 실제 키열을 찾는다. 영문으로 치려던 글은 대개 소문자라 Shift 없는
        // 키열을 먼저 찾는다.
        if self.galma && let Some(keys) = syllable_keystrokes_in(&mut self.sim, c, false) {
            return keys;
        }
        // 표로 만든 키열이 그 음절이 되지 않는 자판이 있다(안마태의 `ㅋ`=`ㄱ`+`ㅎ`, 390 의 `왜`). 이때만 찾는다.
        if !self.galma && self.sim.convert(&by_table) == c.to_string() {
            return by_table;
        }
        syllable_keystrokes_with(&mut self.sim, c).unwrap_or(by_table)
    }
}

/// 한글 음절 하나를 치려면 어떤 키를 눌러야 하는지 — 자판의 키→자모 맵에서 **검색**한다.
///
/// 한글을 자모로 쪼개 키로 되돌리는 손계산(`kor_to_eng`)은 Shift 종성(390/391)·안마태 조합
/// 키·`vowel_strict`(예: 390 의 `과` = `k` `/` `f`)·사용자 자판에서 틀린다. 여기서는 엔진과 같은
/// 조합 의미를 가진 [`KoreanSimulator`] 로 키열을 너비 우선 탐색해, 입력하면 **정확히 그 음절이
/// 되는** 가장 짧은 키열을 돌려준다(동률이면 Shift 가 적은 것). 키는 영문 자판에서의 글자
/// (`A`, `!` 처럼 Shift 층 글자 포함)이다. 못 찾으면 `None`.
///
/// 가지치기는 자판 프로필의 조합 규칙으로 목표 자모의 구성 자모를 구해 그 안에서만 탐색하고
/// (안마태 `ㅋ`=`ㄱ`+`ㅎ` 같은 것), 그래도 못 찾으면 제한을 풀고 한 번 더 찾는다.
/// 호출자가 (자판, 음절) 쌍별로 캐시하는 것이 좋다.
#[must_use]
pub fn syllable_keystrokes(
    korean_layout: &str,
    english_layout: &str,
    syllable: char,
) -> Option<String> {
    let mut sim = KoreanSimulator::from_layouts(korean_layout, english_layout);
    syllable_keystrokes_with(&mut sim, syllable)
}

/// [`syllable_keystrokes`] 의 준비된 시뮬레이터 판 — 음절마다 자판을 다시 읽지 않도록
/// 호출자가 [`KoreanSimulator::new`] 한 번으로 만든 것을 재사용한다(사용자 `active_rule_sets` 반영).
pub fn syllable_keystrokes_with(sim: &mut KoreanSimulator, syllable: char) -> Option<String> {
    syllable_keystrokes_in(sim, syllable, true)
}

/// [`syllable_keystrokes_with`] 의 본체. `shift` 가 거짓이면 Shift 없는 키만 쓴다.
fn syllable_keystrokes_in(sim: &mut KoreanSimulator, syllable: char, shift: bool) -> Option<String> {
    let (tc, tj, tt) = split_syllable(syllable)?;

    // 목표 자모의 구성 자모 닫힘(자기 자신 포함) — 조합 규칙 결과를 앞·뒤로 풀어 간다.
    let closure = |seed: char| -> std::collections::HashSet<char> {
        let mut set: std::collections::HashSet<char> = std::collections::HashSet::new();
        set.insert(seed);
        loop {
            let before = set.len();
            for (a, b, r) in &sim.combos {
                let (Some(a), Some(b), Some(r)) = (
                    a.chars().next().map(to_compat_jamo),
                    b.chars().next().map(to_compat_jamo),
                    r.chars().next().map(to_compat_jamo),
                ) else {
                    continue;
                };
                if set.contains(&r) {
                    set.insert(a);
                    set.insert(b);
                }
            }
            if set.len() == before {
                break;
            }
        }
        set
    };
    let strict = Some((closure(tc), closure(tj), tt.map(closure)));

    let mut keys: Vec<char> = sim.keyboard_map.keys().copied().filter(|&k| shift || !is_shifted_key(k)).collect();
    keys.sort_unstable();
    search_syllable_keys(sim, &keys, syllable, (tc, tj, tt), strict.as_ref())
        .or_else(|| search_syllable_keys(&mut *sim, &keys, syllable, (tc, tj, tt), None))
}

type SlotSets = (
    std::collections::HashSet<char>,
    std::collections::HashSet<char>,
    Option<std::collections::HashSet<char>>,
);

/// [`syllable_keystrokes`] 의 너비 우선 탐색 본체. `allowed` 가 `None` 이면 복합 칸에서 중간 상태를
/// 가리지 않는다(느리지만 더 넓다).
fn search_syllable_keys(
    sim: &mut KoreanSimulator,
    keys: &[char],
    syllable: char,
    (tc, tj, tt): (char, char, Option<char>),
    allowed: Option<&SlotSets>,
) -> Option<String> {
    let target = syllable.to_string();
    // 한 번에 못 치는(복합) 칸은 제한이 없을 때 중간 상태에서 무엇이든 허용한다.
    let flex_c = !"ㄱㄴㄷㄹㅁㅂㅅㅇㅈㅎ".contains(tc);
    let flex_j = !"ㅏㅑㅓㅕㅗㅛㅜㅠㅡㅣ".contains(tj);
    let flex_t = tt.is_some_and(|t| !"ㄱㄴㄷㄹㅁㅂㅅㅇㅈㅎ".contains(t));

    let slot_ok = |o: char, t: char, flex: bool, set: Option<&std::collections::HashSet<char>>| {
        match (&allowed, set) {
            (Some(_), Some(set)) => set.contains(&o),
            _ => flex || o == t,
        }
    };
    let promising = |out: &str| -> bool {
        let mut it = out.chars();
        let (Some(c), None) = (it.next(), it.next()) else {
            return false;
        };
        let (cs, js, ts) = match &allowed {
            Some((c, j, t)) => (Some(c), Some(j), t.as_ref()),
            None => (None, None, None),
        };
        if let Some((oc, oj, ot)) = split_syllable(c) {
            let t_ok = match (ot, tt) {
                (None, _) => true,
                (Some(_), None) => false,
                (Some(a), Some(b)) => slot_ok(a, b, flex_t, ts),
            };
            return slot_ok(oc, tc, flex_c, cs) && slot_ok(oj, tj, flex_j, js) && t_ok;
        }
        // 호환 자모 한 글자(조합 중인 낱자): 목표 어느 칸의 구성 자모이거나(제한 없을 땐 복합 칸이 있으면) 허용.
        if !('\u{3131}'..='\u{3163}').contains(&c) {
            return false;
        }
        match &allowed {
            Some((cset, jset, tset)) => {
                cset.contains(&c) || jset.contains(&c) || tset.as_ref().is_some_and(|s| s.contains(&c))
            }
            None => flex_c || flex_j || flex_t || c == tc || c == tj || Some(c) == tt,
        }
    };

    let mut level: Vec<Vec<char>> = vec![Vec::new()];
    let mut budget: u32 = 30_000;
    for _depth in 0..6 {
        let mut next: Vec<Vec<char>> = Vec::new();
        let mut best: Option<Vec<char>> = None;
        for prefix in &level {
            for &k in keys {
                if budget == 0 {
                    return None;
                }
                budget -= 1;
                let mut seq = prefix.clone();
                seq.push(k);
                let text: String = seq.iter().collect();
                let out = sim.convert(&text);
                if out == target {
                    let better = match &best {
                        None => true,
                        Some(b) => {
                            seq.iter().filter(|&&c| is_shifted_key(c)).count()
                                < b.iter().filter(|&&c| is_shifted_key(c)).count()
                        }
                    };
                    if better {
                        best = Some(seq);
                    }
                } else if promising(&out) {
                    next.push(seq);
                }
            }
        }
        if let Some(b) = best {
            return Some(b.into_iter().collect());
        }
        if next.is_empty() {
            return None;
        }
        level = next;
    }
    None
}

/// Shift 를 눌러야 나오는 글자인지(영문 자판 공통).
fn is_shifted_key(k: char) -> bool {
    !(k.is_ascii_lowercase() || k.is_ascii_digit() || "`-=[];',./\\".contains(k))
}

/// 조합형 자모(초성 U+1100.., 중성 U+1161.., 종성 U+11A8..)를 호환 자모로. 그 외는 그대로.
fn to_compat_jamo(c: char) -> char {
    let u = c as u32;
    let idx = match u {
        0x1100..=0x1112 => Some((0usize, (u - 0x1100) as usize)),
        0x1161..=0x1175 => Some((1, (u - 0x1161) as usize)),
        0x11A8..=0x11C2 => Some((2, (u - 0x11A8) as usize)),
        _ => None,
    };
    match idx {
        Some((0, i)) => JAMO_CHO[i],
        Some((1, i)) => JAMO_JUNG[i],
        Some((_, i)) => JAMO_JONG[i],
        None => c,
    }
}

const JAMO_CHO: [char; 19] = [
    'ㄱ', 'ㄲ', 'ㄴ', 'ㄷ', 'ㄸ', 'ㄹ', 'ㅁ', 'ㅂ', 'ㅃ', 'ㅅ', 'ㅆ', 'ㅇ', 'ㅈ', 'ㅉ', 'ㅊ', 'ㅋ',
    'ㅌ', 'ㅍ', 'ㅎ',
];
const JAMO_JUNG: [char; 21] = [
    'ㅏ', 'ㅐ', 'ㅑ', 'ㅒ', 'ㅓ', 'ㅔ', 'ㅕ', 'ㅖ', 'ㅗ', 'ㅘ', 'ㅙ', 'ㅚ', 'ㅛ', 'ㅜ', 'ㅝ', 'ㅞ',
    'ㅟ', 'ㅠ', 'ㅡ', 'ㅢ', 'ㅣ',
];
const JAMO_JONG: [char; 27] = [
    'ㄱ', 'ㄲ', 'ㄳ', 'ㄴ', 'ㄵ', 'ㄶ', 'ㄷ', 'ㄹ', 'ㄺ', 'ㄻ', 'ㄼ', 'ㄽ', 'ㄾ', 'ㄿ', 'ㅀ', 'ㅁ',
    'ㅂ', 'ㅄ', 'ㅅ', 'ㅆ', 'ㅇ', 'ㅈ', 'ㅊ', 'ㅋ', 'ㅌ', 'ㅍ', 'ㅎ',
];

/// 완성형 음절 → (초성, 중성, 종성) 호환 자모.
fn split_syllable(c: char) -> Option<(char, char, Option<char>)> {
    let u = c as u32;
    if !(0xAC00..=0xD7A3).contains(&u) {
        return None;
    }
    let i = (u - 0xAC00) as usize;
    let t = match i % 28 {
        0 => None,
        n => Some(JAMO_JONG[n - 1]),
    };
    Some((JAMO_CHO[i / 588], JAMO_JUNG[(i % 588) / 28], t))
}

/// 텍스트가 영문 키스트로크(한글로 변환 가능)인지 판별합니다.
///
/// 주어진 텍스트가 한글 키보드 매핑에 속하는 영문 문자로만 구성되어 있으면 true.
#[must_use]
pub fn is_english_keystrokes<S: ::std::hash::BuildHasher>(text: &str, keyboard_map: &HashMap<char, JamoEnum, S>) -> bool {
    if text.is_empty() {
        return false;
    }
    text.chars()
        .all(|c| keyboard_map.contains_key(&c) || c == ' ')
}

/// 텍스트가 한글(영문으로 변환 가능)인지 판별합니다.
#[must_use]
pub fn is_korean_text(text: &str) -> bool {
    if text.is_empty() {
        return false;
    }
    text.chars().all(|c| {
        // 한글 음절 범위: U+AC00 ~ U+D7A3
        // 한글 자모 범위: U+3131 ~ U+3163
        ('\u{AC00}'..='\u{D7A3}').contains(&c) || ('\u{3131}'..='\u{3163}').contains(&c) || c == ' '
    })
}

#[cfg(test)]
mod tests {

    use super::syllable_keystrokes;

    /// 찾은 키열을 시뮬레이터로 다시 쳐서 그 음절이 되는지(왕복) 확인한다.
    fn assert_roundtrip(layout: &str, text: &str) {
        for ch in text.chars() {
            let keys = syllable_keystrokes(layout, "en_qwerty", ch)
                .unwrap_or_else(|| panic!("{layout} {ch}: 키열 없음"));
            assert_eq!(eng_to_kor(&keys, layout, "en_qwerty"), ch.to_string(), "{layout} {ch} {keys}");
        }
    }

    #[test]
    fn syllable_keystrokes_2bulstd() {
        assert_eq!(syllable_keystrokes("ko_2bulstd", "en_qwerty", '정').as_deref(), Some("wjd"));
        assert_roundtrip("ko_2bulstd", "한글닭값읊꿈케채태과");
    }

    use super::*;

    #[test]
    fn test_kor_to_eng_sentence() {
        // "안녕하세요" → "dkssudgktpdy" (두벌식 + QWERTY)
        let result = kor_to_eng("안녕하세요", "ko_2bulstd", "qwerty");
        assert_eq!(result, "dkssudgktpdy");
    }

    #[test]
    fn test_roundtrip_eng_kor_eng() {
        let original = "gksrmf";
        let korean = eng_to_kor(original, "ko_2bulstd", "qwerty");
        let back = kor_to_eng(&korean, "ko_2bulstd", "qwerty");
        assert_eq!(back, original);
    }

    #[test]
    fn test_roundtrip_kor_eng_kor() {
        let original = "한글";
        let english = kor_to_eng(original, "ko_2bulstd", "qwerty");
        let back = eng_to_kor(&english, "ko_2bulstd", "qwerty");
        assert_eq!(back, original);
    }

    #[test]
    fn test_is_korean_text() {
        assert!(is_korean_text("한글"));
        assert!(is_korean_text("안녕하세요"));
        assert!(!is_korean_text("hello"));
        assert!(!is_korean_text("한글hello"));
        assert!(!is_korean_text(""));
    }

    /// 자동 교정 시뮬레이터도 엔진과 같게 룰 B `to` 의 역할을 정한다 — 세벌식 받침 키의 호환 자음
    /// `to` 는 받침이다(`kfx` → "갓").
    #[test]
    fn simulator_context_alt_consonant_to_follows_final_key_class() {
        use crate::keystroke::profile::{ContextAlt, ContextCondition, KeyMeta};
        let mut config = crate::config::Config::default();
        config.engine.korean.layout = "ko_3bul390".to_string();
        let mut sim = super::KoreanSimulator::new(&config);
        assert_eq!(sim.convert("kfx"), "각");
        sim.key_meta.insert(
            'x',
            KeyMeta {
                vowel_combine_head: None,
                context_alt: Some(ContextAlt {
                    when: ContextCondition::ChoJungFilled,
                    to: "ㅅ".to_string(),
                    fallback: "x".to_string(),
                }),
                galma: None,
            },
        );
        assert_eq!(sim.convert("kfx"), "갓");
    }

    #[test]
    fn simulator_follows_vowel_pull_like_the_engine() {
        // 화면(엔진)과 같은 글자 수가 나와야 ATF 의 지울 수가 맞는다.
        assert_eq!(eng_to_kor("gkrryy", "ko_2bul_noshift", "qwerty"), "하꾜");
        assert_eq!(eng_to_kor("sorryy", "ko_2bul_noshift", "qwerty"), "내꾜");
        assert_eq!(eng_to_kor("dkqqkk", "ko_2bul_noshift", "qwerty"), "아빠");
    }

    /// 홀로 쓴 자모가 변환 결과에서 사라지면 선택 영역 바꾸기가 사용자의 글을 지운다.
    #[test]
    fn lone_jamo_is_not_dropped() {
        for (layout, text, keys) in [
            ("ko_2bulstd", "ㅠㅠ ㅋㅋ ㄳ ㅘ ㆍ", "bb zz rt hk ㆍ"),
            ("ko_2bulstd", "ㅗ디ㅣㅐ", "hello"),
            ("ko_3bul390", "ㅠㅠ ㅋㅋ ㄳ", "55 00 xq"),
            ("ko_3bul_p3", "ㅠㅠ ㅋㅋ", "55 00"),
            ("ko_3bul390", "왜", "j/r"),
        ] {
            assert_eq!(crate::typefix::kor_to_eng(text, layout, "en_qwerty"), keys, "{layout}");
        }
        // 안마태는 ㅋ·ㅔ 글쇠가 없어 두 글쇠를 합쳐 친다.
        let keys = crate::typefix::kor_to_eng("카페", "ko_3bul_anmatae", "en_qwerty");
        assert_eq!(crate::typefix::eng_to_kor(&keys, "ko_3bul_anmatae", "en_qwerty"), "카페");
    }
}
