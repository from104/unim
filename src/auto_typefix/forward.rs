//! 순방향 (영어모드 → 한글) 오타 감지

use crate::config::{AutoTypeFixConfig, Config, InputCategory};
use crate::keycode::{KeyCode, ModifierState};
use crate::typefix::KoreanSimulator;
use crate::typefix_blacklist::{BlacklistGate, Direction};

use super::buffer::{KeystrokeBuffer, KeystrokeEntry};
use super::dictionary::{count_korean_syllables, is_english_word_prefix};
use super::{AtfOutcome, AtfSuppressReason, AutoTypeFixResult, DICTIONARY};

/// 순방향: 영어모드에서 한글 오타 감지
///
/// keycode 버퍼 → 한글 조합 시뮬레이션 → 완성 음절 수가 임계값 이상이면 트리거.
/// 초성+중성 이상이면 1음절로 카운트.
///
/// 한글 조합 시뮬레이션은 자판 프로필의 기본 활성 규칙을 쓴다. 사용자 설정(`active_rule_sets`
/// override 등)까지 엔진과 똑같이 반영하려면 [`check_forward_outcome_for_config`] 를 쓴다.
pub fn check_forward_outcome(
    buffer: &KeystrokeBuffer,
    config: &AutoTypeFixConfig,
    korean_layout: &str,
    english_layout: &str,
    blacklist: &dyn BlacklistGate,
) -> AtfOutcome {
    check_forward_outcome_impl(
        buffer,
        config,
        korean_layout,
        english_layout,
        blacklist,
        ForwardTrigger::Key,
        || Box::new(KoreanSimulator::from_layouts(korean_layout, english_layout)),
    )
}

/// [`check_forward_outcome`] 의 **단어 경계(Space) 판정판**.
///
/// 경계 키는 키스트로크 버퍼에 들어가지 않아 일반 판정이 한 번도 보지 못한 마지막 기회다.
/// 글자 키 판정과 달리 "아직 끝나지 않은 영어 단어의 앞부분" 대기 규칙을 적용하지 않는다 —
/// 단어가 방금 끝났으므로 `thro`(throw 의 앞부분)·`antl`·`rheo` 처럼 더 이어질 일이 없다.
/// 완전한 영어 단어(`DICTIONARY`)·블랙리스트·음절 임계값은 그대로 존중한다.
/// 결과는 단어 전체를 확정하는 형태(`at_boundary = true`, `commit_text == corrected`,
/// `replay_keys` 비어 있음)다. 경계 키 자체(공백)를 교정 뒤에 붙이는 일은 호출자의 몫이다.
pub fn check_forward_boundary_outcome(
    buffer: &KeystrokeBuffer,
    config: &AutoTypeFixConfig,
    korean_layout: &str,
    english_layout: &str,
    blacklist: &dyn BlacklistGate,
) -> AtfOutcome {
    check_forward_outcome_impl(
        buffer,
        config,
        korean_layout,
        english_layout,
        blacklist,
        ForwardTrigger::Boundary,
        || Box::new(KoreanSimulator::from_layouts(korean_layout, english_layout)),
    )
}

/// [`check_forward_outcome`] 과 같되, 한글 조합 시뮬레이션을 **엔진과 같은 설정**
/// (`engine.korean.layout`·`active_rule_sets`·`bidirectional_combine`, 자판 `key_meta`)으로 돌린다.
/// 프런트엔드는 이쪽을 써야 실제 한글 모드 입력과 같은 결과로 교정한다.
pub fn check_forward_outcome_for_config(
    buffer: &KeystrokeBuffer,
    atf_config: &AutoTypeFixConfig,
    config: &Config,
    blacklist: &dyn BlacklistGate,
) -> AtfOutcome {
    check_forward_outcome_impl(
        buffer,
        atf_config,
        &config.engine.korean.layout,
        &config.engine.english.layout,
        blacklist,
        ForwardTrigger::Key,
        || KoreanSimulator::cached(config),
    )
}

/// [`check_forward_boundary_outcome`] 의 엔진 설정 반영판 ([`check_forward_outcome_for_config`] 와 짝).
pub fn check_forward_boundary_outcome_for_config(
    buffer: &KeystrokeBuffer,
    atf_config: &AutoTypeFixConfig,
    config: &Config,
    blacklist: &dyn BlacklistGate,
) -> AtfOutcome {
    check_forward_outcome_impl(
        buffer,
        atf_config,
        &config.engine.korean.layout,
        &config.engine.english.layout,
        blacklist,
        ForwardTrigger::Boundary,
        || KoreanSimulator::cached(config),
    )
}

/// 순방향 판정을 일으킨 키의 종류.
#[derive(Clone, Copy, PartialEq, Eq)]
enum ForwardTrigger {
    /// 글자 키 — 영어 단어 앞부분이면 다음 키를 기다린다.
    Key,
    /// 단어 경계(Space) — 대기 없이 마지막으로 한 번 판정한다.
    Boundary,
}

fn check_forward_outcome_impl<S: std::ops::DerefMut<Target = KoreanSimulator>>(
    buffer: &KeystrokeBuffer,
    config: &AutoTypeFixConfig,
    korean_layout: &str,
    english_layout: &str,
    blacklist: &dyn BlacklistGate,
    trigger: ForwardTrigger,
    make_sim: impl FnOnce() -> S,
) -> AtfOutcome {
    if !config.forward || buffer.len() < 2 {
        return AtfOutcome::NoMatch;
    }

    // keycode → ASCII 문자열 (지정된 영문 레이아웃 기준)
    let ascii = buffer.to_ascii_string(english_layout);
    if ascii.is_empty() || buffer.has_ambiguous_key(english_layout) {
        return AtfOutcome::NoMatch;
    }

    // 학습형 억제: 해당 시퀀스가 blacklist에서 활성 상태이면 즉시 억제.
    if blacklist.is_suppressed(&ascii, Direction::Forward, korean_layout, english_layout) {
        return AtfOutcome::Suppressed(AtfSuppressReason::Blacklist);
    }

    // 영어 사전에 있으면 진짜 영어 → 스킵 (알파벳으로만 된 경우만 체크).
    // `skip_on_english_word=false`인 경우 이 억제 로직을 건너뛴다.
    if config.suppress.english_word && ascii.chars().all(|c| c.is_ascii_alphabetic()) {
        let lower = ascii.to_lowercase();
        if DICTIONARY.contains(lower.as_str()) {
            return AtfOutcome::NoMatch;
        }
        // 아직 끝나지 않은 영어 단어("auth" → "author")도 건드리지 않는다. 영어 단어를 치다가 중간에
        // 한글로 읽히는 순간(예: "auth" = 며쇼)에 고치면 나머지 글자가 엉뚱하게 이어진다.
        // 진짜 한글 오타("dkssudgktpdy"·"gksrmf" 등)는 어떤 영어 단어의 앞부분도 아니라 그대로 교정된다.
        // 단어 경계에서는 더 이어질 키가 없으므로 이 대기를 하지 않는다.
        if trigger == ForwardTrigger::Key && is_english_word_prefix(lower.as_str()) {
            return AtfOutcome::NoMatch;
        }
    }

    // 한글 조합 시뮬레이션
    let mut sim = make_sim();
    let converted = sim.convert(&ascii);

    // 완성 음절 수 카운트 (초성+중성 이상 = 1음절)
    let syllable_count = count_korean_syllables(&converted);

    if syllable_count < config.kor_syllable_threshold as usize {
        return AtfOutcome::NoMatch;
    }

    // 단어 경계: 단어 전체를 확정하므로 마지막 글자까지 완성 음절이어야 한다
    // (조합 중 독립 자모로 끝나는 열은 한글 단어가 아니라 영어 약어·고유명사일 가능성이 크다).
    if trigger == ForwardTrigger::Boundary
        && !converted.chars().all(|c| ('\u{AC00}'..='\u{D7A3}').contains(&c))
    {
        return AtfOutcome::NoMatch;
    }

    // 온전한 한글 검증: 마지막 글자를 제외한 모든 글자가 완성 음절이어야 함.
    // 예: "패ㅕㅕㅣ머" → 중간에 독립 자모(ㅕ,ㅕ,ㅣ)가 있으므로 트리거 안 됨.
    // "서기" → 마지막 '기' 제외하면 '서'만 남고 완성 음절 → OK.
    // 마지막 글자는 조합 중(독립 자모)일 수 있으므로 허용.
    let chars: Vec<char> = converted.chars().collect();
    if chars.len() > 1 {
        for &c in &chars[..chars.len() - 1] {
            if !('\u{AC00}'..='\u{D7A3}').contains(&c) {
                return AtfOutcome::NoMatch;
            }
        }
    }

    if trigger == ForwardTrigger::Boundary {
        return AtfOutcome::Fix(AutoTypeFixResult {
            delete_chars: u32::try_from(ascii.chars().count()).unwrap_or(u32::MAX),
            commit_text: converted.clone(),
            corrected: converted,
            original: ascii,
            clear_preedit: false,
            replay_keys: Vec::new(),
            replace_composition: buffer.word_mode,
            at_boundary: true,
            mode_after: InputCategory::Korean,
            committed_before_key: None,
        });
    }

    replayed_fix(buffer, ascii, converted, &mut sim, english_layout)
        .map_or(AtfOutcome::NoMatch, AtfOutcome::Fix)
}

/// 치는 중의 영→한 교정: 마지막 글자는 확정하지 않고, 그 글자를 만든 글쇠를 다시 넣어 조합을 잇게 한다.
/// `converted` 는 `ascii` 를 `sim` 으로 바꾼 글이다. 글쇠를 앞뒤로 나눌 수 없으면 `None`.
pub(super) fn replayed_fix(
    buffer: &KeystrokeBuffer,
    ascii: String,
    converted: String,
    sim: &mut KoreanSimulator,
    english_layout: &str,
) -> Option<AutoTypeFixResult> {
    // 마지막 음절 분리: commit할 부분 + preedit으로 replay할 부분
    // converted의 앞 (n-1)글자를 target_prefix로 두고,
    // partial eng_to_kor가 정확히 target_prefix와 일치하는 가장 큰 i를 찾는다.
    // 예: "tjrl" → converted="서기" → target="서"
    //   i=3: "tjr"→"석" ≠ "서"
    //   i=2: "tj"→"서" == "서" → last_syllable_start=2 → replay=[R,L] → 기
    let entries = buffer.entries_vec();
    let total_keys = entries.len();
    let conv_chars: Vec<char> = converted.chars().collect();
    let last_syllable_start = if let [head @ .., _] = conv_chars.as_slice()
        && !head.is_empty()
    {
        find_last_syllable_start(
            &entries,
            sim,
            &head.iter().collect::<String>(),
            english_layout,
        )
    } else {
        0
    };

    // commit 부분과 replay 키 결정
    // converted(전체 eng_to_kor 결과)에서 마지막 글자를 제외하면 받침 분리가 자연스럽게 반영됨.
    // 예: "tjrl" → converted="서기" → commit="서", replay로 "기" 재생성
    // prefix를 재계산하면 eng_to_kor("tjr")="석"이 되어 받침이 남는 문제 발생.
    let (commit_text, replay_keys) = if last_syllable_start < total_keys {
        let conv_chars: Vec<char> = converted.chars().collect();
        let commit_only: String = conv_chars[..conv_chars.len() - 1].iter().collect();

        // replay: last_syllable_start 이후의 모든 키
        let replay: Vec<(KeyCode, ModifierState)> = entries[last_syllable_start..]
            .iter()
            .map(|e| (e.keycode, e.modifier))
            .collect();

        // 재생 키만으로 마지막 글자가 다시 나와야 한다. 앞 음절을 고치는 규칙(순아래 모음
        // 끌어오기: gkrryy = 하꾜)은 키열을 앞뒤로 나누면 같은 글자가 나오지 않는다(rryy = 꾜ㅛ).
        // 그때는 지금 교정하지 않고 낱말 경계(전체 확정)에 맡긴다.
        let replay_ascii: String = entries[last_syllable_start..]
            .iter()
            .filter_map(|e| e.keycode.to_char_for_layout(english_layout, e.modifier.shift))
            .collect();
        let last: String = conv_chars[conv_chars.len() - 1..].iter().collect();
        if sim.convert(&replay_ascii) != last {
            return None;
        }

        (commit_only, replay)
    } else {
        (converted.clone(), Vec::new())
    };

    Some(AutoTypeFixResult {
        delete_chars: u32::try_from(ascii.chars().count()).unwrap_or(u32::MAX),
        commit_text,
        corrected: converted,
        original: ascii,
        clear_preedit: false,
        replay_keys,
        // word 모드(라이브 조합)면 프런트가 surrounding 삭제 대신 조합 SetText 로 치환한다.
        // 순방향의 라이브 조합은 보유 영문(english_hold, committed 한글 0)이므로 word 모드
        // 자체가 신호다(영문 즉시 commit 로 buffer.committed_chars 는 오염되어 참조 불가).
        // 음절 모드(word_mode=false)면 false → 기존 replace_surrounding 경로 바이트 동일.
        replace_composition: buffer.word_mode,
        at_boundary: false,
        mode_after: InputCategory::Korean,
        committed_before_key: None,
    })
}

/// 앞부분만 변환했을 때 `target_prefix` 가 나오는 가장 긴 자리. 없으면 키 개수.
fn find_last_syllable_start(
    entries: &[KeystrokeEntry],
    sim: &mut KoreanSimulator,
    target_prefix: &str,
    english_layout: &str,
) -> usize {
    for i in (1..entries.len()).rev() {
        let partial_ascii: String = entries[..i]
            .iter()
            .filter_map(|e| {
                e.keycode
                    .to_char_for_layout(english_layout, e.modifier.shift)
            })
            .collect();
        if partial_ascii.is_empty() {
            continue;
        }
        let partial_kor = sim.convert(&partial_ascii);
        if partial_kor == target_prefix {
            return i;
        }
    }
    entries.len()
}

/// 순방향 감지의 교정 결과만 필요한 호출자용 래퍼 ([`check_forward_outcome`] 의 `Fix` 만 반환).
pub fn check_forward(
    buffer: &KeystrokeBuffer,
    config: &AutoTypeFixConfig,
    korean_layout: &str,
    english_layout: &str,
    blacklist: &dyn BlacklistGate,
) -> Option<AutoTypeFixResult> {
    check_forward_outcome(buffer, config, korean_layout, english_layout, blacklist).into_fix()
}

/// [`check_forward_outcome_for_config`] 의 `Fix` 만 반환하는 래퍼.
pub fn check_forward_for_config(
    buffer: &KeystrokeBuffer,
    atf_config: &AutoTypeFixConfig,
    config: &Config,
    blacklist: &dyn BlacklistGate,
) -> Option<AutoTypeFixResult> {
    check_forward_outcome_for_config(buffer, atf_config, config, blacklist).into_fix()
}
