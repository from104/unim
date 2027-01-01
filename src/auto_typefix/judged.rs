//! 판정 모델([`crate::lang_judge`])로 하는 교정. 두 방향을 함께 다루고, 데몬과 TSF 가 같은 함수를 부른다.
//!
//! 낱말은 빈칸까지다. 한 낱말은 한 번만 고치고(영문으로 고친 뒤 붙은 조사만 예외), 사용자가 낱말 중간에 한/영을 바꾸거나 앞부분을 모르게 되면 그 낱말은
//! 더 보지 않는다([`super::buffer::WordState`]).

use crate::config::{Config, ENGLISH_LAYOUT_QWERTY, InputCategory};
use crate::keycode::{KeyCode, ModifierState};
use crate::lang_judge::{self, Judgement, Keys, Kind, Reading};
use crate::typefix::KoreanSimulator;
use crate::typefix_blacklist::{BlacklistGate, Direction};
use crate::typefix_userdict::UserDictGate;

use super::buffer::KeystrokeBuffer;
use super::forward::replayed_fix;
use super::{
    AtfOutcome, AtfSuppressReason, AutoTypeFixResult, check_forward_boundary_outcome_for_config,
    check_forward_outcome_for_config, check_reverse_outcome_for_config, dictionary_contains,
};

/// 낱말 중간에 판정하는 최소 글쇠 수.
const MIN_KEYS_TYPING: usize = 3;
/// 낱말 끝에서 판정하는 최소 글쇠 수.
const MIN_KEYS_ENDED: usize = 2;
/// 사용자가 되돌린 적이 있는 낱말은 한 번마다 이만큼 더 뚜렷해야 고친다(로그 승산).
const CAUTION_PER_UNDO: f64 = 1.0;

fn is_shortcut(modifier: ModifierState) -> bool {
    modifier.control || modifier.alt || modifier.super_key
}

/// 이 글쇠를 낱말에 넣을까. 단축키(Ctrl+C 등)는 글자를 치지 않는다.
#[must_use]
pub fn takes_key(config: &Config, modifier: ModifierState) -> bool {
    !(config.engine.auto_typefix.uses_model() && is_shortcut(modifier))
}

/// 낱말을 끝내는 키, 곧 교정의 마지막 기회인가.
///
/// 맨 Space 가 소비되어 확정문에 빈칸을 남긴 경우만이다. Enter·Tab 은 앱으로 그대로 가는 키라, 나중에 도착하는 교정이
/// 그 키 뒤에 적용되어 엉뚱한 글자를 지운다. 한글 상태에서는 조합하던 글자가 빈칸 앞에 함께 확정된다(판정 모델만).
#[must_use]
pub fn is_boundary_key(
    config: &Config,
    key: KeyCode,
    modifier: ModifierState,
    mode: InputCategory,
    commit: Option<&str>,
) -> bool {
    key == KeyCode::Space
        && !is_shortcut(modifier)
        && match mode {
            InputCategory::English => commit == Some(" "),
            InputCategory::Korean => {
                config.engine.auto_typefix.uses_model() && commit.is_some_and(|c| c.ends_with(' '))
            }
        }
}

/// 글자도 빈칸도 아닌 키 뒤에 버퍼를 문서에 맞춘다. `preedit` 은 그 키를 처리한 뒤의 조합이다.
pub fn note_other_key(
    buffer: &mut KeystrokeBuffer,
    config: &Config,
    key: KeyCode,
    modifier: ModifierState,
    mode: InputCategory,
    preedit: &str,
) {
    if !config.engine.auto_typefix.uses_model() {
        if key.is_modifier() {
            buffer.clear();
        } else if key == KeyCode::Backspace && !is_shortcut(modifier) {
            // 낱말의 끝만 지웠다. 이어 치는 짧은 글쇠를 영어 낱말로 보지 않게 한다.
            buffer.note_app_deletion();
        } else {
            buffer.forget();
        }
        return;
    }
    if key.is_modifier() {
        return;
    }
    buffer.note_key();
    if key != KeyCode::Backspace || is_shortcut(modifier) {
        buffer.forget();
        buffer.word.erased = key == KeyCode::Backspace;
        return;
    }
    if !buffer.word.locked && !buffer.pop_last() {
        // 앞 낱말로 거슬러 지웠다. 이어 치는 글자는 그 낱말의 뒷부분일 수 있다.
        buffer.interrupt_word();
    }
    if !buffer.word.locked && mode == InputCategory::Korean {
        // 한글은 한 번에 지워지는 것이 글쇠 하나가 아닐 수 있다. 남은 글쇠로 다시 만든 글이 화면과 같을 때만 잇는다.
        let left = KoreanSimulator::cached(config)
            .convert(&buffer.to_ascii_string(&config.engine.english.layout));
        if preedit.is_empty() && buffer.committed_chars == 0 {
            buffer.clear();
        } else if preedit.is_empty()
            || !left.ends_with(preedit)
            || left.chars().count() != buffer.committed_chars + preedit.chars().count()
        {
            buffer.interrupt_word();
        }
    }
    buffer.word.fixed_head.clear();
    buffer.word.erased = true;
}

/// 지금까지 친 낱말을 고칠지 정한다. 방금 친 글자 키나 낱말 경계 키([`is_boundary_key`]) 뒤에 부른다.
pub fn check(
    buffer: &mut KeystrokeBuffer,
    config: &Config,
    mode: InputCategory,
    at_boundary: bool,
    blacklist: &dyn BlacklistGate,
    user_dict: &dyn UserDictGate,
) -> AtfOutcome {
    let atf = &config.engine.auto_typefix;
    let window = match mode {
        InputCategory::English => atf.forward_time_window_ms,
        InputCategory::Korean => atf.reverse_time_window_ms,
    };
    // 오래 쉬었으면 그사이 커서가 옮겨졌을 수 있다.
    if !atf.uses_model() {
        buffer.expire(window);
    } else if !buffer.word.locked && buffer.paused(window) {
        buffer.interrupt_word();
    }
    let word = buffer.to_ascii_string(&config.engine.english.layout);
    // 되돌린 낱말로 이어질 수 있으면 다른 낱말로 갈라질 때까지 기다린다.
    let waits = !at_boundary && {
        let (korean, english) = (&config.engine.korean.layout, &config.engine.english.layout);
        blacklist.may_become_suppressed(&word, Direction::of(mode), korean, english)
    };
    if !atf.uses_model() {
        if waits {
            return AtfOutcome::NoMatch;
        }
        if buffer.word.left_as_typed {
            if at_boundary {
                buffer.word.finish(None);
            }
            return AtfOutcome::NoMatch;
        }
        let outcome = match mode {
            InputCategory::English if at_boundary => {
                check_forward_boundary_outcome_for_config(buffer, atf, config, blacklist)
            }
            InputCategory::English => {
                check_forward_outcome_for_config(buffer, atf, config, blacklist)
            }
            InputCategory::Korean => {
                check_reverse_outcome_for_config(buffer, atf, config, blacklist, user_dict)
            }
        };
        let outcome = buffer.word.tell_once(outcome);
        if at_boundary {
            buffer.word.finish(None);
        } else if matches!(outcome, AtfOutcome::Fix(_)) {
            buffer.word.lock(None);
        }
        return outcome;
    }

    let (outcome, kind) = if buffer.word.locked {
        buffer
            .whole_fixed_word()
            .filter(|w| at_boundary && mode == InputCategory::English && !w.paused(window))
            .and_then(|word| check_suffix(&word, config, blacklist))
            .map_or((AtfOutcome::NoMatch, buffer.word.kind), |fix| {
                (AtfOutcome::Fix(fix), Some(Kind::EnglishWithSuffix))
            })
    } else if waits || (buffer.word.trusted && !at_boundary) {
        return AtfOutcome::NoMatch;
    } else {
        check_word(buffer, config, mode, at_boundary, blacklist, user_dict)
    };
    let outcome = buffer.word.tell_once(outcome);
    if at_boundary {
        buffer.word.finish(kind);
    } else if let AtfOutcome::Fix(fix) = &outcome {
        buffer.word.lock(kind);
        if fix.mode_after == InputCategory::English {
            buffer.keep_fixed_head();
        }
    }
    outcome
}

/// 앞부분을 이미 영문으로 고친 낱말 끝에 조사가 붙어 있으면 그 부분만 한글로 되돌린다. 역방향 교정이 바꿔 놓은 것을
/// 바로잡는 일이라 순방향을 꺼 두었어도 한다.
fn check_suffix(
    word: &KeystrokeBuffer,
    config: &Config,
    blacklist: &dyn BlacklistGate,
) -> Option<AutoTypeFixResult> {
    let mode = InputCategory::English;
    let (korean, english) = (&config.engine.korean.layout, &config.engine.english.layout);
    let ascii = word.to_ascii_string(english);
    let caution = caution(blacklist, &ascii, true, Direction::Forward, config);
    let reading = judge(word, config, Some(mode), true).better(mode, false, caution)?;
    if !matches!(reading, Reading::Split(_))
        || blacklist.is_suppressed(&ascii, Direction::Forward, korean, english)
    {
        return None;
    }
    build_fix(word, config, mode, true, ascii, reading)
}

/// 잠기지 않은 낱말의 판정. 둘째 값은 이 낱말이 화면에 보일 갈래다.
fn check_word(
    buffer: &KeystrokeBuffer,
    config: &Config,
    mode: InputCategory,
    at_boundary: bool,
    blacklist: &dyn BlacklistGate,
    user_dict: &dyn UserDictGate,
) -> (AtfOutcome, Option<Kind>) {
    let atf = &config.engine.auto_typefix;
    let layout = &config.engine.english.layout;
    let least = match (at_boundary, atf.keyless) {
        (true, true) => 1,
        (true, false) => MIN_KEYS_ENDED,
        (false, _) => MIN_KEYS_TYPING,
    };
    let skip = (AtfOutcome::NoMatch, None);
    if buffer.is_empty()
        || (!at_boundary && buffer.len() < least)
        || buffer.has_ambiguous_key(layout)
    {
        return skip;
    }
    let ascii = buffer.to_ascii_string(layout);
    if ascii.is_empty() {
        return skip;
    }

    // 한/영 키를 쓰지 않는 사람에게는 지금 상태가 아무 뜻이 없다. 낱말 중간에는 확실할 때만 바꾼다.
    let regardless = atf.keyless && at_boundary;
    let judgement = judge(buffer, config, (!regardless).then_some(mode), at_boundary);
    let stay = shown_kind(&judgement, mode);

    let (direction, enabled) = match mode {
        InputCategory::English => (Direction::Forward, atf.forward),
        InputCategory::Korean => (Direction::Reverse, atf.reverse),
    };
    if !(enabled || atf.keyless) || buffer.len() < least {
        return (AtfOutcome::NoMatch, stay);
    }
    let listed = mode == InputCategory::Korean
        && atf.user_dict.enabled
        && ascii.chars().all(|c| c.is_ascii_alphabetic())
        && user_dict.contains_reverse(&ascii.to_lowercase());
    let reading = if listed {
        Some(Reading::English)
    } else if regardless {
        let current = match mode {
            InputCategory::Korean => Reading::Korean,
            InputCategory::English => Reading::English,
        };
        Some(judgement.best()).filter(|r| *r != current && !judgement.is_same_either_way())
    } else {
        // 방금 한/영을 바꾸고 친 낱말은 끝까지 보고, 잘못 바꾼 것이 뚜렷할 때만 고친다.
        let certain = !at_boundary || buffer.word.trusted;
        let caution = caution(blacklist, &ascii, at_boundary, direction, config);
        judgement.better(mode, certain, caution).or_else(|| {
            let unknown = !certain && mode == InputCategory::English && judgement.leans_korean(caution);
            (unknown && reads_only_as_korean(&ascii, config)).then_some(Reading::Korean)
        })
    };
    let Some(reading) = reading else {
        return (AtfOutcome::NoMatch, stay);
    };
    let kind = Some(match reading {
        Reading::Korean => Kind::Korean,
        Reading::English => judgement.latin_kind(),
        Reading::Split(_) => Kind::EnglishWithSuffix,
    });

    if blacklist.is_suppressed(&ascii, direction, &config.engine.korean.layout, layout) {
        return (AtfOutcome::Suppressed(AtfSuppressReason::Blacklist), stay);
    }
    match build_fix(buffer, config, mode, at_boundary, ascii, reading) {
        Some(fix) => (AtfOutcome::Fix(fix), kind),
        None => (AtfOutcome::NoMatch, stay),
    }
}

/// 되돌린 기록 때문에 더 두는 문턱.
fn caution(
    blacklist: &dyn BlacklistGate,
    ascii: &str,
    ended: bool,
    direction: Direction,
    config: &Config,
) -> f64 {
    let (korean, english) = (&config.engine.korean.layout, &config.engine.english.layout);
    f64::from(blacklist.times_undone(ascii, ended, direction, korean, english)) * CAUTION_PER_UNDO
}

/// 고치지 않고 둔 낱말의 갈래. 숫자·부호뿐이면 `None`.
fn shown_kind(judgement: &Judgement, mode: InputCategory) -> Option<Kind> {
    if judgement.is_same_either_way() {
        return None;
    }
    Some(match mode {
        InputCategory::Korean => Kind::Korean,
        InputCategory::English => judgement.latin_kind(),
    })
}

/// 영어 사전에 없고, 한글로는 온전한 음절로만 읽히는 낱말인가.
fn reads_only_as_korean(ascii: &str, config: &Config) -> bool {
    ascii.chars().all(|c| c.is_ascii_alphabetic())
        && !dictionary_contains(&ascii.to_lowercase())
        && KoreanSimulator::cached(config)
            .convert(ascii)
            .chars()
            .all(|c| ('가'..='힣').contains(&c))
}

/// 버퍼의 글쇠를 판정 모델에 넣는다.
fn judge(
    buffer: &KeystrokeBuffer,
    config: &Config,
    mode: Option<InputCategory>,
    ended: bool,
) -> Judgement {
    let layout = &config.engine.english.layout;
    let keys = Keys::new(buffer.entries_vec().iter().filter_map(|e| {
        let on = |name: &str| e.keycode.to_char_for_layout(name, e.modifier.shift);
        Some((on(layout)?, on(ENGLISH_LAYOUT_QWERTY)?))
    }));
    let mut sim = if layout == ENGLISH_LAYOUT_QWERTY {
        KoreanSimulator::cached(config)
    } else {
        let mut by_position = config.clone();
        by_position.engine.english.layout = ENGLISH_LAYOUT_QWERTY.to_string();
        KoreanSimulator::cached(&by_position)
    };
    // 상태를 알 때 앞 낱말은 대개 그 상태의 말이라 새로 알려 주는 것이 없고, 전환을 잊은 첫 낱말을 놓치게만 한다.
    let context = if mode.is_none() {
        buffer.word.context
    } else {
        [None, None]
    };
    lang_judge::judge(&keys, &mut sim, mode, context, ended)
}

/// 판정대로 고칠 내용. 화면과 맞출 수 없으면 `None`.
fn build_fix(
    buffer: &KeystrokeBuffer,
    config: &Config,
    mode: InputCategory,
    at_boundary: bool,
    ascii: String,
    reading: Reading,
) -> Option<AutoTypeFixResult> {
    let mut sim = KoreanSimulator::cached(config);
    let corrected = match reading {
        Reading::Korean => sim.convert(&ascii),
        Reading::English => ascii.clone(),
        Reading::Split(at) => {
            let at = ascii.char_indices().nth(at)?.0;
            format!("{}{}", &ascii[..at], sim.convert(&ascii[at..]))
        }
    };
    let count = |n: usize| u32::try_from(n).unwrap_or(u32::MAX);
    if mode == InputCategory::English && !at_boundary {
        // 끝 글자가 한글이 아니면(부호) 다시 넣어 이을 조합이 없다. 다음 키나 낱말 끝에서 고친다.
        let last = corrected.chars().next_back()?;
        if !matches!(last, 'ㄱ'..='ㅣ' | '가'..='힣') {
            return None;
        }
        return replayed_fix(
            buffer,
            ascii,
            corrected,
            &mut sim,
            &config.engine.english.layout,
        )
        .filter(|fix| !fix.replay_keys.is_empty());
    }
    let mode_after = if reading == Reading::English {
        InputCategory::English
    } else {
        InputCategory::Korean
    };
    let fix = |delete_chars, clear_preedit, replace_composition, committed_before_key| {
        AutoTypeFixResult {
            delete_chars,
            commit_text: corrected.clone(),
            corrected: corrected.clone(),
            original: ascii.clone(),
            clear_preedit,
            replay_keys: Vec::new(),
            replace_composition,
            at_boundary,
            mode_after,
            committed_before_key,
        }
    };
    if mode == InputCategory::English {
        return Some(fix(
            count(ascii.chars().count()),
            false,
            buffer.word_mode,
            None,
        ));
    }
    let committed = buffer.committed_chars;
    if committed == 0 && !buffer.has_preedit {
        return None;
    }
    Some(if at_boundary {
        // 조합하던 글자는 빈칸과 함께 이번 키의 확정문에 있다.
        fix(
            count(committed),
            buffer.has_preedit,
            false,
            Some(count(committed)),
        )
    } else {
        fix(
            count(committed) + u32::from(buffer.has_preedit),
            buffer.has_preedit,
            buffer.word_mode && committed == 0,
            Some(count(buffer.committed_before_last_key())),
        )
    })
}
