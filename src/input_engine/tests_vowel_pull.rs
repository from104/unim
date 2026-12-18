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
