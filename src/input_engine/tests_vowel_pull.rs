//! 순아래 두벌식(`ko_2bul_noshift`) 모음 끌어오기의 엔진 단위 시험.
//!
//! 조합기 단위 시험은 `src/hangul/input_context/vowel_pull.rs` 에 있다.
//! 여기서는 `press_key` 경로(Shift 표시, 단어 모드, 자판 선택)를 본다.

use super::InputEngine;
use crate::config::{Config, ContentPurpose, InputCategory};
use crate::keycode::{KeyCode, ModifierState};

fn noshift_engine(word_mode: bool) -> (InputEngine, Config) {
    let mut config = Config::default();
    config.engine.korean.layout = "ko_2bul_noshift".into();
    let mut engine = InputEngine::new(&config);
    engine.set_input_category(InputCategory::Korean);
    engine.set_word_mode(word_mode);
    (engine, config)
}

fn press(engine: &mut InputEngine, config: &Config, keys: &[KeyCode]) {
    let m = ModifierState::default();
    for k in keys {
        engine.press_key(*k, m, config);
    }
}

#[test]
fn word_mode_pulls_double_initial() {
    let (mut e, c) = noshift_engine(true);
    // ㅎㅏㄱㄱㅛㅛ → 하꾜 (같은 모음을 한 번 더 치면 끌어온다)
    press(&mut e, &c, &[KeyCode::G, KeyCode::K, KeyCode::R, KeyCode::R, KeyCode::Y, KeyCode::Y]);
    assert_eq!(e.preedit_str(), "하꾜");
}

#[test]
fn word_mode_backspace_restores_final() {
    let (mut e, c) = noshift_engine(true);
    press(&mut e, &c, &[KeyCode::G, KeyCode::K, KeyCode::R, KeyCode::R, KeyCode::Y, KeyCode::Y]);
    e.press_key(KeyCode::Backspace, ModifierState::default(), &c);
    assert_eq!(e.preedit_str(), "학교");
}

#[test]
fn word_mode_plain_rules_untouched() {
    let (mut e, c) = noshift_engine(true);
    // ㅎㅏㄱㄱㅗㅏ: 모음을 거듭 치지 않았으므로 학과 그대로다.
    press(
        &mut e,
        &c,
        &[KeyCode::G, KeyCode::K, KeyCode::R, KeyCode::R, KeyCode::H, KeyCode::K],
    );
    assert_eq!(e.preedit_str(), "학과");
}

#[test]
fn shift_double_is_not_pulled() {
    let (mut e, c) = noshift_engine(true);
    let shift = ModifierState {
        shift: true,
        ..ModifierState::default()
    };
    let plain = ModifierState::default();
    // ㅎㅏ Shift+ㄱ(ㄲ) ㅛ 는 두벌식 규칙대로 하꾜. 이어 친 ㅛ 는 끌어오기
    // 대상(ㄱ ㄱ 모음)이 아니므로 낱자로 붙는다.
    e.press_key(KeyCode::G, plain, &c);
    e.press_key(KeyCode::K, plain, &c);
    e.press_key(KeyCode::R, shift, &c);
    e.press_key(KeyCode::Y, plain, &c);
    e.press_key(KeyCode::Y, plain, &c);
    assert_eq!(e.preedit_str(), "하꾜ㅛ");
}

#[test]
fn syllable_mode_without_retract_keeps_typed_text() {
    // 음절 모드에서 앞 음절은 이미 확정됐다. 3단계 배선 전에는 되돌리기가 허용되지
    // 않으므로 끌어오지 않고 친 그대로 둔다.
    let (mut e, c) = noshift_engine(false);
    press(&mut e, &c, &[KeyCode::G, KeyCode::K, KeyCode::R, KeyCode::R, KeyCode::Y, KeyCode::Y]);
    let shown = format!("{}{}", e.commit_str(), e.preedit_str());
    assert_eq!(shown, "학교ㅛ");
}

#[test]
fn standard_2bul_never_pulls() {
    let mut c = Config::default();
    c.engine.korean.layout = "ko_2bulstd".into();
    let mut e = InputEngine::new(&c);
    e.set_input_category(InputCategory::Korean);
    e.set_word_mode(true);
    press(&mut e, &c, &[KeyCode::G, KeyCode::K, KeyCode::R, KeyCode::R, KeyCode::Y, KeyCode::Y]);
    assert_eq!(e.preedit_str(), "학교ㅛ");
}

#[test]
fn pull_works_again_after_password_field() {
    let (mut e, c) = noshift_engine(true);
    e.set_content_purpose(ContentPurpose::Password);
    e.set_content_purpose(ContentPurpose::Normal);
    e.set_input_category(InputCategory::Korean);
    e.set_word_mode(true);
    press(&mut e, &c, &[KeyCode::G, KeyCode::K, KeyCode::R, KeyCode::R, KeyCode::Y, KeyCode::Y]);
    assert_eq!(e.preedit_str(), "하꾜");
}


#[test]
fn stretch_cancel_follows_config() {
    // 켜짐(기본): ㅊㅜㄱㄱㅜㅜㅜ → 세 번째 ㅜ 에서 늘여쓰기로 보고 되돌린다.
    let (mut e, c) = noshift_engine(true);
    press(
        &mut e,
        &c,
        &[KeyCode::C, KeyCode::N, KeyCode::R, KeyCode::R, KeyCode::N, KeyCode::N, KeyCode::N],
    );
    assert_eq!(e.preedit_str(), "축구ㅜㅜ");

    let mut c = Config::default();
    c.engine.korean.layout = "ko_2bul_noshift".into();
    c.engine.korean.vowel_pull.stretch_cancel = false;
    let mut e = InputEngine::new(&c);
    e.set_input_category(InputCategory::Korean);
    e.set_word_mode(true);
    press(
        &mut e,
        &c,
        &[KeyCode::C, KeyCode::N, KeyCode::R, KeyCode::R, KeyCode::N, KeyCode::N, KeyCode::N],
    );
    assert_eq!(e.preedit_str(), "추꾸ㅜ");
}

/// 앱 화면 흉내: 호스트가 하듯 지울 수만큼 지우고 이번 키 확정문을 붙인다.
fn press_on_screen(e: &mut InputEngine, c: &Config, app: &mut String, keys: &[KeyCode]) {
    for k in keys {
        e.press_key(*k, ModifierState::default(), c);
        for _ in 0..e.take_pull_retract() {
            app.pop();
        }
        app.push_str(e.commit_str());
        e.clear_commit();
    }
}

#[test]
fn syllable_mode_replaces_committed_syllable_when_host_can() {
    let (mut e, c) = noshift_engine(false);
    e.set_vowel_pull_retract_capable(true);
    let mut app = String::new();
    press_on_screen(
        &mut e,
        &c,
        &mut app,
        &[KeyCode::G, KeyCode::K, KeyCode::R, KeyCode::R, KeyCode::Y, KeyCode::Y],
    );
    assert_eq!(format!("{app}{}", e.preedit_str()), "하꾜");
    // 끌어온 직후 ⌫ 는 되돌린다: 앞 음절을 다시 확정한다.
    press_on_screen(&mut e, &c, &mut app, &[KeyCode::Backspace]);
    assert_eq!(format!("{app}{}", e.preedit_str()), "학교");
}

#[test]
fn syllable_mode_capability_survives_config_rebuild() {
    let (mut e, mut c) = noshift_engine(false);
    e.set_vowel_pull_retract_capable(true);
    c.engine.korean.vowel_pull.stretch_cancel = false;
    e.rebuild_korean_context(&c);
    let mut app = String::new();
    press_on_screen(
        &mut e,
        &c,
        &mut app,
        &[KeyCode::C, KeyCode::N, KeyCode::R, KeyCode::R, KeyCode::N, KeyCode::N, KeyCode::N],
    );
    assert_eq!(format!("{app}{}", e.preedit_str()), "추꾸ㅜ");
}

fn unpack_engine(word_mode: bool, on: bool) -> (InputEngine, Config) {
    let mut c = Config::default();
    c.engine.korean.layout = "ko_2bul_noshift".into();
    // 자판 명세 기본은 꺼짐이라 켜려면 사용자 설정 `on` 이 필요하다. 끔은 `off`.
    c.engine.korean.unpack_lone_double = if on {
        crate::config::UnpackLoneDouble::On
    } else {
        crate::config::UnpackLoneDouble::Off
    };
    let mut e = InputEngine::new(&c);
    e.set_input_category(InputCategory::Korean);
    e.set_word_mode(word_mode);
    (e, c)
}

#[test]
fn lone_tap_double_unpacks_on_space_when_enabled() {
    for word in [false, true] {
        let (mut e, c) = unpack_engine(word, true);
        press(&mut e, &c, &[KeyCode::R, KeyCode::R]);
        assert_eq!(e.preedit_str(), "ㄲ");
        e.press_key(KeyCode::Space, ModifierState::default(), &c);
        assert_eq!(e.commit_str(), "ㄱㄱ ", "word={word}");
        assert_eq!(e.preedit_str(), "");
        // 다음 낱말은 평소대로 조합한다(풀어쓰기가 상태를 남기지 않는다).
        press(&mut e, &c, &[KeyCode::R, KeyCode::K]);
        assert_eq!(e.preedit_str(), "가", "word={word}");
    }
}

#[test]
fn lone_tap_double_stays_double_when_disabled() {
    let (mut e, c) = unpack_engine(false, false);
    press(&mut e, &c, &[KeyCode::R, KeyCode::R, KeyCode::Space]);
    assert_eq!(e.commit_str(), "ㄲ ");
}

#[test]
fn unpack_skips_shift_final_and_attached() {
    let shift = ModifierState {
        shift: true,
        ..ModifierState::default()
    };
    let plain = ModifierState::default();
    for word in [false, true] {
        // Shift 로 친 ㄲ 은 그대로.
        let (mut e, c) = unpack_engine(word, true);
        e.press_key(KeyCode::R, shift, &c);
        e.press_key(KeyCode::Space, plain, &c);
        assert_eq!(e.commit_str(), "ㄲ ", "shift word={word}");

        // 받침 쌍자음(밖)은 해당 없음.
        let (mut e, c) = unpack_engine(word, true);
        press(&mut e, &c, &[KeyCode::Q, KeyCode::K, KeyCode::R, KeyCode::R]);
        assert_eq!(e.preedit_str(), "밖", "word={word}");
        e.press_key(KeyCode::Space, plain, &c);
        let all = e.commit_str().to_string();
        assert!(all.ends_with("밖 "), "final word={word}: {all}");

        // 연타 ㄲ 뒤에 자음이 더 붙으면(ㄱㄱㄱ) 해당 없음.
        let (mut e, c) = unpack_engine(word, true);
        press(&mut e, &c, &[KeyCode::R, KeyCode::R, KeyCode::R, KeyCode::R, KeyCode::Space]);
        assert!(!e.commit_str().contains("ㄱㄱ "), "attached word={word}: {}", e.commit_str());
    }
}

#[test]
fn unpack_only_on_space_not_on_reset() {
    let (mut e, c) = unpack_engine(false, true);
    press(&mut e, &c, &[KeyCode::R, KeyCode::R]);
    // 포커스 이탈·리셋 쪽은 기존 확정(쌍자음)을 유지한다.
    e.press_key(KeyCode::Enter, ModifierState::default(), &c);
    assert!(e.commit_str().starts_with('ㄲ'), "{}", e.commit_str());
}

#[test]
fn unpack_skips_when_earlier_syllable_is_still_on_screen() {
    // 음절 모드: 가 확정, 나 → ⌫⌫ 로 조합이 비어도 화면에는 가 가 남는다 → 풀지 않는다.
    let (mut e, c) = unpack_engine(false, true);
    let m = ModifierState::default();
    press(&mut e, &c, &[KeyCode::R, KeyCode::K, KeyCode::S, KeyCode::K]);
    e.press_key(KeyCode::Backspace, m, &c);
    e.press_key(KeyCode::Backspace, m, &c);
    press(&mut e, &c, &[KeyCode::R, KeyCode::R, KeyCode::Space]);
    let first = e.commit_str().to_string();
    assert!(first.ends_with("ㄲ ") && !first.contains("ㄱㄱ"), "{first}");
    // Space 뒤 새 낱말에서는 다시 푼다.
    press(&mut e, &c, &[KeyCode::R, KeyCode::R, KeyCode::Space]);
    assert!(e.commit_str().ends_with("ㄲ ㄱㄱ "), "{}", e.commit_str());
}

#[test]
fn unpack_boundary_follows_idle_space_and_symbols() {
    let m = ModifierState::default();
    // 가나 → ⌫⌫ → Space(조합 없음) 뒤 새 낱말 ㄱㄱ + Space 는 푼다.
    let (mut e, c) = unpack_engine(false, true);
    press(&mut e, &c, &[KeyCode::R, KeyCode::K, KeyCode::S, KeyCode::K]);
    e.press_key(KeyCode::Backspace, m, &c);
    e.press_key(KeyCode::Backspace, m, &c);
    press(&mut e, &c, &[KeyCode::Space, KeyCode::R, KeyCode::R, KeyCode::Space]);
    assert!(e.commit_str().ends_with(" ㄱㄱ "), "{}", e.commit_str());

    // 기호 뒤(가1ㄱㄱ)는 낱말 안이므로 풀지 않는다.
    let (mut e, c) = unpack_engine(false, true);
    press(&mut e, &c, &[KeyCode::R, KeyCode::K, KeyCode::Num1, KeyCode::R, KeyCode::R, KeyCode::Space]);
    let s = e.commit_str().to_string();
    assert!(s.ends_with("1ㄲ ") && !s.contains("ㄱㄱ"), "{s}");
}

#[test]
fn unpack_skips_after_english_letters_and_resets_on_english_space() {
    use crate::config::InputCategory;
    // 영문 ab 뒤 한글로 바꿔 친 ㄱㄱ 는 낱말 안이라 풀지 않는다.
    let (mut e, c) = unpack_engine(false, true);
    e.set_input_category(InputCategory::English);
    press(&mut e, &c, &[KeyCode::A, KeyCode::B]);
    e.set_input_category(InputCategory::Korean);
    press(&mut e, &c, &[KeyCode::R, KeyCode::R, KeyCode::Space]);
    let s = e.commit_str().to_string();
    assert!(s.ends_with("abㄲ "), "{s}");

    // 한글 가 → 영문 Space → 한글 ㄱㄱ + Space 는 새 낱말이라 푼다.
    let (mut e, c) = unpack_engine(false, true);
    press(&mut e, &c, &[KeyCode::R, KeyCode::K]);
    e.set_input_category(InputCategory::English);
    press(&mut e, &c, &[KeyCode::Space]);
    e.set_input_category(InputCategory::Korean);
    press(&mut e, &c, &[KeyCode::R, KeyCode::R, KeyCode::Space]);
    let s = e.commit_str().to_string();
    assert!(s.ends_with(" ㄱㄱ "), "{s}");
}

#[test]
fn double_initial_after_unmergeable_final_composes() {
    // 받침(ㅇ·ㄴ)에 ㄱ 이 겹받침으로 붙지 못하면 앞 음절이 끝나고 ㄱ 은 새 음절의 초성이 된다.
    // 이어 친 ㄱ 과 초성 조합(ㄱ+ㄱ=ㄲ)을 해야 한다(옛 동작: 강ㄱ고).
    for word in [false, true] {
        for (first, want) in [(KeyCode::D, "강꼬"), (KeyCode::S, "간꼬")] {
            let (mut e, c) = noshift_engine(word);
            press(&mut e, &c, &[KeyCode::R, KeyCode::K, first, KeyCode::R, KeyCode::R, KeyCode::H]);
            let shown = format!("{}{}", e.commit_str(), e.preedit_str());
            assert_eq!(shown, want, "word={word}");
        }
        // ㅆ 받침 뒤도 같다: 갔 + ㄱㄱㅗ → 갔꼬.
        let (mut e, c) = noshift_engine(word);
        press(
            &mut e,
            &c,
            &[KeyCode::R, KeyCode::K, KeyCode::T, KeyCode::T, KeyCode::R, KeyCode::R, KeyCode::H],
        );
        let shown = format!("{}{}", e.commit_str(), e.preedit_str());
        assert_eq!(shown, "갔꼬", "word={word}");
    }
}

#[test]
fn double_initial_after_final_is_not_unpacked_on_space() {
    // 앞 글자(강)가 있으므로 풀어쓰기 켬·끔과 상관없이 쌍자음 그대로 확정한다.
    for on in [false, true] {
        for word in [false, true] {
            let (mut e, c) = unpack_engine(word, on);
            press(
                &mut e,
                &c,
                &[KeyCode::R, KeyCode::K, KeyCode::D, KeyCode::R, KeyCode::R, KeyCode::Space],
            );
            assert_eq!(e.commit_str(), "강ㄲ ", "on={on} word={word}");
        }
    }
}

#[test]
fn standard_2bul_keeps_separate_initials_after_final() {
    // 표준 두벌식에는 ㄱ+ㄱ 초성 조합이 없다: 강 + ㄱ ㄱ ㅗ → 강ㄱ고 (변함 없음).
    let mut c = Config::default();
    c.engine.korean.layout = "ko_2bulstd".into();
    for word in [false, true] {
        let mut e = InputEngine::new(&c);
        e.set_input_category(InputCategory::Korean);
        e.set_word_mode(word);
        press(&mut e, &c, &[KeyCode::R, KeyCode::K, KeyCode::D, KeyCode::R, KeyCode::R, KeyCode::H]);
        let shown = format!("{}{}", e.commit_str(), e.preedit_str());
        assert_eq!(shown, "강ㄱ고", "word={word}");
        // 강 + ㄱ ⌫ 은 강 으로 돌아간다(새 음절 초성 ㄱ 만 지운다).
        let mut e = InputEngine::new(&c);
        e.set_input_category(InputCategory::Korean);
        e.set_word_mode(word);
        press(&mut e, &c, &[KeyCode::R, KeyCode::K, KeyCode::D, KeyCode::R, KeyCode::Backspace]);
        let shown = format!("{}{}", e.commit_str(), e.preedit_str());
        assert_eq!(shown, "강", "word={word}");
    }
}

#[test]
fn backspace_after_double_initial_following_final() {
    // 강 + ㄱㄱ(ㄲ) 에서 ⌫ 은 뒤 ㄱ 만 지운다.
    let bs = KeyCode::Backspace;
    let m = ModifierState::default();
    for word in [false, true] {
        let (mut e, c) = noshift_engine(word);
        press(&mut e, &c, &[KeyCode::R, KeyCode::K, KeyCode::D, KeyCode::R, KeyCode::R]);
        assert_eq!(format!("{}{}", e.commit_str(), e.preedit_str()), "강ㄲ", "word={word}");
        e.press_key(bs, m, &c);
        assert_eq!(format!("{}{}", e.commit_str(), e.preedit_str()), "강ㄱ", "word={word}");
        // 남은 ㄱ 에 모음이 오면 새 음절이 된다.
        press(&mut e, &c, &[KeyCode::H]);
        assert_eq!(format!("{}{}", e.commit_str(), e.preedit_str()), "강고", "word={word}");
    }
    // ⌫ 뒤 남은 ㄱ 은 처음 친 ㄱ 과 같은 상태여야 한다: 이어 ㅌ ⌫ 을 쳐도 ㄱ 이 살아 있다.
    // (음절 모드 지우기와 단어 모드 재생 지우기가 같은 결과)
    for word in [false, true] {
        for (tail, want) in [
            (&[KeyCode::K][..], "강가"),
            (&[KeyCode::R, KeyCode::H][..], "강꼬"),
        ] {
            let (mut e, c) = noshift_engine(word);
            press(&mut e, &c, &[KeyCode::R, KeyCode::K, KeyCode::D, KeyCode::R, KeyCode::R]);
            e.press_key(bs, m, &c);
            e.press_key(KeyCode::X, m, &c);
            e.press_key(bs, m, &c);
            press(&mut e, &c, tail);
            let shown = format!("{}{}", e.commit_str(), e.preedit_str());
            assert_eq!(shown, want, "word={word}");
        }
    }
}
