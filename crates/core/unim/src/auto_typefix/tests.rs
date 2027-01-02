use super::*;
use crate::config::AutoTypeFixConfig;
use crate::keycode::{KeyCode, ModifierState};
use crate::typefix_blacklist::{Blacklist, Direction};
use crate::typefix_userdict::EmptyUserDict;

/// 테스트용: blacklist는 기본(빈) 상태. 기존 동작과 동일하게 검사.
fn empty_bl() -> Blacklist {
    Blacklist::default()
}

#[test]
fn test_forward_gksrmf() {
    // "gksrmf" → "한글" (2음절)
    let mut buf = KeystrokeBuffer::new();
    for key in [
        KeyCode::G,
        KeyCode::K,
        KeyCode::S,
        KeyCode::R,
        KeyCode::M,
        KeyCode::F,
    ] {
        buf.push(key, ModifierState::default());
    }

    let config = AutoTypeFixConfig {
        enabled: true,
        kor_syllable_threshold: 2,
        eng_word_min_length: 5,
        forward_time_window_ms: 2000,
        reverse_time_window_ms: 2000,
        forward: true,
        reverse: true,
        ..AutoTypeFixConfig::default()
    };

    let result = check_forward(&buf, &config, "ko_2bulstd", "qwerty", &empty_bl());
    assert!(result.is_some());
    let r = result.unwrap();
    assert_eq!(r.corrected, "한글");
    assert_eq!(r.delete_chars, 6);
}

#[test]
fn test_forward_skip_real_english() {
    // "hello" 는 사전에 있으므로 스킵
    let mut buf = KeystrokeBuffer::new();
    for key in [KeyCode::H, KeyCode::E, KeyCode::L, KeyCode::L, KeyCode::O] {
        buf.push(key, ModifierState::default());
    }

    let config = AutoTypeFixConfig::default();
    let result = check_forward(&buf, &config, "ko_2bulstd", "qwerty", &empty_bl());
    assert!(result.is_none());
}

#[test]
fn test_reverse_not_in_dictionary() {
    // "gksrmf" — 사전에 없음
    let mut buf = KeystrokeBuffer::new();
    for key in [
        KeyCode::G,
        KeyCode::K,
        KeyCode::S,
        KeyCode::R,
        KeyCode::M,
        KeyCode::F,
    ] {
        buf.push(key, ModifierState::default());
    }
    buf.committed_chars = 2;

    let config = AutoTypeFixConfig::default();
    let result = check_reverse(
        &buf,
        &config,
        "ko_2bulstd",
        "qwerty",
        &empty_bl(),
        &EmptyUserDict,
    );
    assert!(result.is_none());
}

#[test]
fn test_reverse_skip_on_complete_syllable_on_suppresses() {
    // 완성 음절만 있고 preedit 없음 → ON이면 억제되어야 한다.
    let mut buf = KeystrokeBuffer::new();
    for key in [KeyCode::H, KeyCode::E, KeyCode::L, KeyCode::L, KeyCode::O] {
        buf.push(key, ModifierState::default());
    }
    buf.committed_chars = 4;
    buf.has_preedit = false; // 모두 완성 음절

    let on = AutoTypeFixConfig {
        suppress: crate::config::AtfSuppress { complete_syllable: true, ..crate::config::AtfSuppress::default() },
        eng_word_min_length: 5,
        // 기존 테스트는 사전 hit 즉시 발화하는 종전 동작을 가정한다.
        ..AutoTypeFixConfig::default()
    };
    assert!(
        check_reverse(
            &buf,
            &on,
            "ko_2bulstd",
            "qwerty",
            &empty_bl(),
            &EmptyUserDict
        )
        .is_none(),
        "모두 완성 음절(preedit 없음)이면 ON에서 억제되어야 함"
    );
}

// ── 다중 영문 키맵 테스트 ──

// === Phase 2: 학습형 Blacklist 억제 게이트 ===

#[test]
fn forward_suppressed_by_confirmed_blacklist() {
    let mut buf = KeystrokeBuffer::new();
    for key in [
        KeyCode::G,
        KeyCode::K,
        KeyCode::S,
        KeyCode::R,
        KeyCode::M,
        KeyCode::F,
    ] {
        buf.push(key, ModifierState::default());
    }
    let config = AutoTypeFixConfig::default();

    let mut bl = Blacklist::default();
    bl.add_or_hit_tentative("gksrmf", Direction::Forward, "ko_2bulstd", "qwerty");
    bl.promote_to_confirmed(0);

    let result = check_forward(&buf, &config, "ko_2bulstd", "qwerty", &bl);
    assert!(
        result.is_none(),
        "confirmed blacklist 엔트리는 forward를 억제해야 함"
    );
    let outcome = check_forward_outcome(&buf, &config, "ko_2bulstd", "qwerty", &bl);
    assert_eq!(outcome.suppressed(), Some(AtfSuppressReason::Blacklist));
}

#[test]
fn forward_layout_mismatch_not_suppressed() {
    // blacklist는 Qwerty 기준, 검사는 Dvorak → 매칭 안 됨.
    let mut buf = KeystrokeBuffer::new();
    for key in [
        KeyCode::G,
        KeyCode::K,
        KeyCode::S,
        KeyCode::R,
        KeyCode::M,
        KeyCode::F,
    ] {
        buf.push(key, ModifierState::default());
    }
    let config = AutoTypeFixConfig::default();

    let mut bl = Blacklist::default();
    // Qwerty 기준 "gksrmf" 등록
    bl.add_or_hit_tentative("gksrmf", Direction::Forward, "ko_2bulstd", "qwerty");

    // Dvorak로 같은 물리키 시퀀스 → to_ascii_string 결과가 다름 → 매칭 실패 → 억제되지 않음
    let result = check_forward(&buf, &config, "ko_2bulstd", "dvorak", &bl);
    assert!(result.is_some(), "레이아웃 불일치면 blacklist 억제 안 됨");
}

#[test]
fn reverse_direction_mismatch_not_suppressed() {
    // 같은 ASCII지만 방향이 다르면 매칭 안 됨.
    let mut buf = KeystrokeBuffer::new();
    for key in [KeyCode::H, KeyCode::E, KeyCode::L, KeyCode::L, KeyCode::O] {
        buf.push(key, ModifierState::default());
    }
    buf.committed_chars = 3;
    buf.has_preedit = true;

    let config = AutoTypeFixConfig {
        eng_word_min_length: 5,
        // 기존 테스트는 사전 hit 즉시 발화하는 종전 동작을 가정한다.
        ..AutoTypeFixConfig::default()
    };

    let mut bl = Blacklist::default();
    // Forward로 등록 — Reverse 검사와 방향 불일치
    bl.add_or_hit_tentative("hello", Direction::Forward, "ko_2bulstd", "qwerty");

    let result = check_reverse(&buf, &config, "ko_2bulstd", "qwerty", &bl, &EmptyUserDict);
    assert!(result.is_some(), "방향 불일치면 억제 안 됨");
}

// === 역방향 사용자 사전 (UserDictionary) 통합 (PR #6) ===

#[test]
fn reverse_user_dict_fires_for_non_dictionary_word() {
    // "rustc" — 내장 사전에 없는 CLI 명령어. user dict 등록 시 발화.
    use crate::typefix_userdict::UserDictionary;

    let mut buf = KeystrokeBuffer::new();
    for key in [KeyCode::R, KeyCode::U, KeyCode::S, KeyCode::T, KeyCode::C] {
        buf.push(key, ModifierState::default());
    }
    buf.committed_chars = 2;
    buf.has_preedit = true;

    let config = AutoTypeFixConfig {
        eng_word_min_length: 5,
        suppress: crate::config::AtfSuppress { complete_syllable: false, ..crate::config::AtfSuppress::default() },
        ..AutoTypeFixConfig::default()
    };

    assert!(
        !dictionary_contains("rustc"),
        "전제: 내장 사전에 'rustc' 없음"
    );
    assert!(check_reverse(
        &buf,
        &config,
        "ko_2bulstd",
        "qwerty",
        &empty_bl(),
        &EmptyUserDict
    )
    .is_none());

    let mut ud = UserDictionary::default();
    ud.add("rustc", None);
    let result = check_reverse(&buf, &config, "ko_2bulstd", "qwerty", &empty_bl(), &ud);
    assert!(result.is_some());
    assert_eq!(result.unwrap().corrected, "rustc");
}

#[test]
fn reverse_user_dict_respects_blacklist() {
    // blacklist 억제가 user dict 우회보다 우선.
    use crate::typefix_userdict::UserDictionary;

    let mut buf = KeystrokeBuffer::new();
    for key in [KeyCode::G, KeyCode::I, KeyCode::T] {
        buf.push(key, ModifierState::default());
    }
    buf.committed_chars = 1;
    buf.has_preedit = true;

    let config = AutoTypeFixConfig {
        eng_word_min_length: 5,
        ..AutoTypeFixConfig::default()
    };

    let mut ud = UserDictionary::default();
    ud.add("git", None);

    let mut bl = Blacklist::default();
    bl.add_or_hit_tentative("git", Direction::Reverse, "ko_2bulstd", "qwerty");

    assert!(
        check_reverse(&buf, &config, "ko_2bulstd", "qwerty", &bl, &ud).is_none(),
        "blacklist가 user dict보다 우선"
    );
}

/// word 모드의 라이브 조합만 `SetText` 로 치환하고, 음절 모드나 확정이 섞인 버퍼는 삭제 경로를 쓴다.
#[test]
fn replace_composition_only_for_live_word_mode() {
    use KeyCode::{E, F, G, H, K, L, M, O, R, S};
    let config = AutoTypeFixConfig { eng_word_min_length: 5, ..AutoTypeFixConfig::default() };
    let filled = |keys: &[KeyCode], word_mode: bool| {
        let mut buf = KeystrokeBuffer::new();
        for &key in keys {
            buf.push(key, ModifierState::default());
        }
        buf.word_mode = word_mode;
        buf
    };
    for word_mode in [true, false] {
        let buf = filled(&[G, K, S, R, M, F], word_mode);
        let r = check_forward(&buf, &config, "ko_2bulstd", "qwerty", &empty_bl()).unwrap();
        assert_eq!((r.corrected.as_str(), r.replace_composition), ("한글", word_mode));
    }
    // (word_mode, 확정 글자 수, 조합 치환 여부) — 조합 중인 한 글자가 더해져 지울 수는 확정+1.
    for (word_mode, committed, replace) in [(true, 0, true), (true, 3, false), (false, 3, false)] {
        let mut buf = filled(&[H, E, L, L, O], word_mode);
        buf.committed_chars = committed;
        buf.has_preedit = true;
        let r = check_reverse(&buf, &config, "ko_2bulstd", "qwerty", &empty_bl(), &EmptyUserDict).unwrap();
        assert_eq!(r.corrected, "hello");
        assert_eq!((r.delete_chars as usize, r.replace_composition), (committed + 1, replace));
    }
}

// === AtfOutcome: 억제(Suppressed)와 미해당(NoMatch)의 구분 ===

#[test]
fn debug_of_result_and_outcome_never_prints_text() {
    let fix = AutoTypeFixResult {
        delete_chars: 4,
        commit_text: "비밀COMMIT".into(),
        corrected: "비밀CORRECTED".into(),
        original: "ORIGINALxyz".into(),
        clear_preedit: true,
        replay_keys: vec![(KeyCode::A, ModifierState::default())],
        replace_composition: false,
        at_boundary: false,
        mode_after: InputCategory::Korean,
        committed_before_key: None,
    };
    for d in [format!("{fix:?}"), format!("{:?}", AtfOutcome::Fix(fix.clone()))] {
        for secret in ["비밀", "COMMIT", "CORRECTED", "ORIGINAL", "xyz"] {
            assert!(!d.contains(secret), "Debug 에 텍스트 노출({secret}): {d}");
        }
        assert!(d.contains("corrected_chars: 11") && d.contains("replay_keys_len: 1"), "{d}");
    }
    assert!(format!("{:?}", AtfOutcome::NoMatch).contains("NoMatch"));
}

// === 확장 조합(rule_sets / key_meta) 3벌식 순방향 ATF — 엔진과 같은 조합으로 시뮬레이션 ===

/// 테스트용: 문자 → 물리 키 (QWERTY 위치).
fn kc(c: char) -> KeyCode {
    match c {
        'a' => KeyCode::A,
        'b' => KeyCode::B,
        'c' => KeyCode::C,
        'd' => KeyCode::D,
        'e' => KeyCode::E,
        'f' => KeyCode::F,
        'g' => KeyCode::G,
        'h' => KeyCode::H,
        'i' => KeyCode::I,
        'j' => KeyCode::J,
        'k' => KeyCode::K,
        'l' => KeyCode::L,
        'm' => KeyCode::M,
        'n' => KeyCode::N,
        'o' => KeyCode::O,
        'p' => KeyCode::P,
        'q' => KeyCode::Q,
        'r' => KeyCode::R,
        's' => KeyCode::S,
        't' => KeyCode::T,
        'u' => KeyCode::U,
        'v' => KeyCode::V,
        'w' => KeyCode::W,
        'x' => KeyCode::X,
        'y' => KeyCode::Y,
        'z' => KeyCode::Z,
        '/' => KeyCode::Slash,
        '1' => KeyCode::Num1,
        other => panic!("테스트 키 매핑 없음: {other}"),
    }
}

fn forward_buffer(keys: &str) -> KeystrokeBuffer {
    let mut buf = KeystrokeBuffer::new();
    for c in keys.chars() {
        assert!(buf.push(kc(c), ModifierState::default()));
    }
    buf
}

fn atf_forward_config() -> AutoTypeFixConfig {
    AutoTypeFixConfig {
        enabled: true,
        kor_syllable_threshold: 2,
        forward: true,
        ..AutoTypeFixConfig::default()
    }
}

/// 규칙 집합이 없는 자판(두벌식)의 순방향 ATF 는 기존과 동일.
#[test]
fn test_forward_for_config_two_bul_unchanged() {
    let mut config = crate::config::Config::default();
    config.engine.korean.layout = "ko_2bulstd".to_string();
    let r = check_forward_for_config(
        &forward_buffer("gksrmf"),
        &atf_forward_config(),
        &config,
        &empty_bl(),
    )
    .unwrap();
    assert_eq!(r.corrected, "한글");
}

/// 영어 단어의 앞부분과 겹치는 오타(thro=소개, antl=무시, rheo=고대)는 글자 키 판정이 기다리지만,
/// 단어 경계(Space) 판정에서는 기다리지 않고 교정한다.
#[test]
fn test_forward_boundary_ignores_english_prefix_wait() {
    let cfg = atf_forward_config();
    for (keys, expect) in [("thro", "소개"), ("antl", "무시"), ("rheo", "고대")] {
        assert!(super::dictionary::is_english_word_prefix(keys), "{keys} 는 영어 단어 앞부분");
        let buf = forward_buffer(keys);
        // 글자 키 판정은 계속 기다린다.
        assert!(check_forward(&buf, &cfg, "ko_2bulstd", "qwerty", &empty_bl()).is_none(), "{keys}");
        // 경계 판정은 교정한다 — 단어 전체 확정, 이어 쓸 조합 없음.
        let r = check_forward_boundary_outcome(&buf, &cfg, "ko_2bulstd", "qwerty", &empty_bl())
            .into_fix()
            .unwrap_or_else(|| panic!("{keys}: 경계에서 교정이 발동해야 함"));
        assert_eq!(r.corrected, expect, "{keys}");
        assert_eq!(r.commit_text, expect, "{keys}");
        assert_eq!(r.delete_chars, 4, "{keys}");
        assert!(r.replay_keys.is_empty() && r.at_boundary, "{keys}");
    }
}

/// 낱말의 끝만 지운 Backspace 뒤에는 짧은 영어를 고치지 않고, 낱말을 통째로 지웠거나 시간 창이 지나면 다시 고친다.
#[test]
fn test_reverse_short_word_waits_only_inside_a_word() {
    let cfg = AutoTypeFixConfig { reverse: true, eng_word_min_length: 2, ..AutoTypeFixConfig::default() };
    let us = |buf: &mut KeystrokeBuffer| {
        assert!(buf.push(KeyCode::U, ModifierState::default()));
        assert!(buf.push(KeyCode::S, ModifierState::default()));
        buf.expire(50);
        buf.update_on_preedit("ㄴ");
        buf.update_on_commit("ㅕ");
        check_reverse_outcome(buf, &cfg, "ko_2bulstd", "qwerty", &empty_bl(), &EmptyUserDict).into_fix().is_some()
    };
    let mut config = crate::config::Config::default();
    config.engine.auto_typefix.method = crate::config::AtfMethod::Rules;
    let backspace = |buf: &mut KeystrokeBuffer, control| {
        let modifier = ModifierState { control, ..ModifierState::default() };
        note_other_key(buf, &config, KeyCode::Backspace, modifier, InputCategory::Korean, "");
    };
    let mut buf = KeystrokeBuffer::new();
    backspace(&mut buf, false);
    assert!(!us(&mut buf));
    backspace(&mut buf, true);
    assert!(us(&mut buf));
    backspace(&mut buf, false);
    std::thread::sleep(std::time::Duration::from_millis(60));
    assert!(us(&mut buf));
}

/// 엔진으로 치고, 교정이 나면 Windows 처럼 코어가 준 수만큼 지운 문서를 돌려준다. `,` 는 쉬기다.
fn rules_document(keys: &str, word_mode: bool) -> (String, bool) {
    let mut config = crate::config::Config::default();
    config.engine.auto_typefix.method = crate::config::AtfMethod::Rules;
    config.engine.auto_typefix.reverse_time_window_ms = 400;
    config.engine.korean.layout = "ko_2bulstd".into();
    let mut engine = crate::input_engine::InputEngine::new(&config);
    engine.set_word_mode(word_mode);
    engine.set_input_category(InputCategory::Korean);
    let mut buf = KeystrokeBuffer::new();
    let mut doc = String::new();
    for c in keys.chars() {
        if c == ',' {
            std::thread::sleep(std::time::Duration::from_millis(450));
            continue;
        }
        let key = KeyCode::from_name(&c.to_uppercase().to_string());
        let r = engine.press_key(key, ModifierState::default(), &config);
        buf.push(key, ModifierState::default());
        if r.commit_changed {
            buf.update_on_commit(engine.commit_str());
            doc.push_str(engine.commit_str());
            engine.clear_commit();
        }
        if r.preedit_changed {
            buf.update_on_preedit(engine.preedit_str());
        }
        buf.word_mode = word_mode;
        let fix = super::check(&mut buf, &config, InputCategory::Korean, false, &empty_bl(), &EmptyUserDict).into_fix();
        if let Some(fix) = fix {
            if !fix.replace_composition {
                for _ in 0..fix.delete_chars - u32::from(fix.clear_preedit) {
                    doc.pop();
                }
            }
            return (doc + &fix.commit_text, true);
        }
    }
    (doc + engine.preedit_str(), false)
}

#[test]
fn rules_fix_after_a_pause_keeps_the_text_before_it() {
    // 쉬지 않은 낱말
    assert_eq!(rules_document("pro", false), ("pro".into(), true));
    // 쉬기 전 글이 조합으로 남아 있다가 새 낱말의 첫 글쇠에 확정된다.
    assert_eq!(rules_document("ab,pro", false), ("뮤pro".into(), true));
    // 쉬기 전에 이미 확정된 글도 있다.
    assert_eq!(rules_document("rkskek,pro", false), ("가나다pro".into(), true));
}

#[test]
fn rules_do_not_fix_a_word_that_joined_the_text_before_it() {
    // 첫 글쇠가 앞 글자의 받침이 되면 낱말만 떼어 지울 수 없다.
    let (doc, fixed) = rules_document("rk,str", false);
    assert!(!fixed && doc.starts_with('간'), "{doc}");
    // 단어 모드의 조합은 한 덩어리라 앞 글까지 바뀐다.
    let (doc, fixed) = rules_document("ab,pro", true);
    assert!(!fixed && doc.starts_with('뮤'), "{doc}");
}
