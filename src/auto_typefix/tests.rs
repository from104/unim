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
