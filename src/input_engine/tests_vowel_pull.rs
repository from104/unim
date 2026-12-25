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
fn moved_caret_stops_the_pull() {
    let (mut e, c) = noshift_engine(false);
    e.set_vowel_pull_retract_capable(true);
    let mut app = String::new();
    press_on_screen(
        &mut e,
        &c,
        &mut app,
        &[KeyCode::G, KeyCode::K, KeyCode::R, KeyCode::R, KeyCode::Y],
    );
    e.forget_vowel_pull_run();
    press_on_screen(&mut e, &c, &mut app, &[KeyCode::Y]);
    assert_eq!(format!("{app}{}", e.preedit_str()), "학교ㅛ");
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
