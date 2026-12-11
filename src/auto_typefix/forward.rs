//! 순방향 (영어모드 → 한글) 오타 감지

use crate::config::{AutoTypeFixConfig, Config};
use crate::keycode::{KeyCode, ModifierState};
use crate::typefix::KoreanSimulator;
use crate::typefix_blacklist::{BlacklistGate, Direction};

use super::buffer::KeystrokeBuffer;
use super::dictionary::count_korean_syllables;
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
        || KoreanSimulator::cached(config),
    )
}

fn check_forward_outcome_impl<S: std::ops::DerefMut<Target = KoreanSimulator>>(
    buffer: &KeystrokeBuffer,
    config: &AutoTypeFixConfig,
    korean_layout: &str,
    english_layout: &str,
    blacklist: &dyn BlacklistGate,
    make_sim: impl FnOnce() -> S,
) -> AtfOutcome {
    if !config.forward || buffer.len() < 2 {
        return AtfOutcome::NoMatch;
    }

    // keycode → ASCII 문자열 (지정된 영문 레이아웃 기준)
    let ascii = buffer.to_ascii_string(english_layout);
    if ascii.is_empty() {
        return AtfOutcome::NoMatch;
    }

    // 학습형 억제: 해당 시퀀스가 blacklist에서 활성 상태이면 즉시 억제.
    if blacklist.is_suppressed(&ascii, Direction::Forward, korean_layout, english_layout) {
        return AtfOutcome::Suppressed(AtfSuppressReason::Blacklist);
    }

    // 영어 사전에 있으면 진짜 영어 → 스킵 (알파벳으로만 된 경우만 체크).
    // `skip_on_english_word=false`인 경우 이 억제 로직을 건너뛴다.
    if config.skip_on_english_word && ascii.chars().all(|c| c.is_ascii_alphabetic()) {
        let lower = ascii.to_lowercase();
        if DICTIONARY.contains(lower.as_str()) {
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

    // 마지막 음절 분리: commit할 부분 + preedit으로 replay할 부분
    // converted의 앞 (n-1)글자를 target_prefix로 두고,
    // partial eng_to_kor가 정확히 target_prefix와 일치하는 가장 큰 i를 찾는다.
    // 예: "tjrl" → converted="서기" → target="서"
    //   i=3: "tjr"→"석" ≠ "서"
    //   i=2: "tj"→"서" == "서" → last_syllable_start=2 → replay=[R,L] → 기
    let entries = buffer.entries_vec();
    let total_keys = entries.len();
    let conv_chars: Vec<char> = converted.chars().collect();
    let target_prefix: String = if conv_chars.len() > 1 {
        conv_chars[..conv_chars.len() - 1].iter().collect()
    } else {
        String::new()
    };
    let mut last_syllable_start = total_keys;

    for i in (1..total_keys).rev() {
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
            last_syllable_start = i;
            break;
        }
    }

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

        (commit_only, replay)
    } else {
        (converted.clone(), Vec::new())
    };

    AtfOutcome::Fix(AutoTypeFixResult {
        delete_chars: ascii.chars().count() as u32,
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
    })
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
