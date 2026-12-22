//! 홀로 쌍자음 풀어쓰기(자판 명세 `unpack_lone_double_on_space` + 사용자 설정
//! `engine.korean.unpack_lone_double`)의 엔진 단위 시험.
//!
//! 두벌식 순아래(끌어오기 경로)와 세벌식(조합기 큐 경로)을 함께 본다. 끌어오기 쪽 세부는
//! `tests_vowel_pull.rs` 에 있다.

use super::{build_korean_context, InputEngine};
use crate::config::{Config, InputCategory, UnpackLoneDouble};
use crate::hangul::input_context::ComposerType;
use crate::hangul::jamo::{Cho, JamoEnum};
use crate::keycode::{KeyCode, ModifierState};
use crate::keystroke::profile::ProfileRegistry;
use std::path::PathBuf;

fn engine(layout: &str, mode: UnpackLoneDouble, word_mode: bool) -> (InputEngine, Config) {
    let mut c = Config::default();
    c.engine.korean.layout = layout.into();
    c.engine.korean.unpack_lone_double = mode;
    let mut e = InputEngine::new(&c);
    e.set_input_category(InputCategory::Korean);
    e.set_word_mode(word_mode);
    (e, c)
}

fn press(e: &mut InputEngine, c: &Config, keys: &[KeyCode]) {
    let m = ModifierState::default();
    for k in keys {
        e.press_key(*k, m, c);
    }
}

use KeyCode as K;

/// 자판별 키: (이름, ㄱ 두 번, 모음 ㅏ, 받침 ㄱ).
const LAYOUTS: [(&str, [KeyCode; 2], KeyCode, Option<KeyCode>); 4] = [
    ("ko_3bul390", [K::K, K::K], K::F, Some(K::X)),
    ("ko_3bul391", [K::K, K::K], K::F, Some(K::X)),
    ("3bul_noshift", [K::K, K::K], K::F, Some(K::X)),
    // 순아래 두벌식: ㄱ=R, ㅏ=K. 받침 쌍자음도 같은 ㄱ 키를 거듭 친다.
    ("ko_2bul_noshift", [K::R, K::R], K::K, None),
];

fn commit_of(e: &InputEngine) -> String {
    e.commit_str().to_string()
}

#[test]
fn double_with_vowel_is_untouched() {
    for (name, kk, a, _) in LAYOUTS {
        let (mut e, c) = engine(name, UnpackLoneDouble::On, false);
        press(&mut e, &c, &kk);
        press(&mut e, &c, &[a]);
        assert_eq!(e.preedit_str(), "까", "{name}");
        press(&mut e, &c, &[K::Space]);
        assert_eq!(commit_of(&e), "까 ", "{name}");
    }
}

#[test]
fn final_double_is_untouched() {
    // 세벌식: 가 + 받침 ᆨ ᆨ = 갂 (홀로 초성 쌍자음이 아니다).
    for (name, kk, a, jong) in LAYOUTS {
        let Some(x) = jong else { continue };
        for word in [false, true] {
            let (mut e, c) = engine(name, UnpackLoneDouble::On, word);
            press(&mut e, &c, &[kk[0], a, x, x]);
            assert_eq!(e.preedit_str(), "갂", "{name} word={word}");
            press(&mut e, &c, &[K::Space]);
            assert!(commit_of(&e).ends_with("갂 "), "{name} word={word}: {}", commit_of(&e));
        }
    }
}

#[test]
fn triple_tap_is_untouched() {
    for (name, kk, _, _) in LAYOUTS {
        let (mut e, c) = engine(name, UnpackLoneDouble::On, false);
        press(&mut e, &c, &[kk[0], kk[0], kk[0], K::Space]);
        assert!(!commit_of(&e).contains("ㄱㄱ "), "{name}: {}", commit_of(&e));
    }
}

#[test]
fn password_field_never_unpacks_and_recovers_after() {
    use crate::config::ContentPurpose;
    for (name, kk, _, _) in LAYOUTS {
        // 비밀번호 칸에서는 풀어쓰지 않는다(영문 강제라 한글 조합 자체가 막힌다).
        let (mut e, c) = engine(name, UnpackLoneDouble::On, false);
        e.set_content_purpose(ContentPurpose::Password);
        press(&mut e, &c, &kk);
        press(&mut e, &c, &[K::Space]);
        assert!(!commit_of(&e).contains("ㄱㄱ"), "{name}: {}", commit_of(&e));
        // 칸을 벗어나면 다시 동작한다.
        e.set_content_purpose(ContentPurpose::Normal);
        e.set_input_category(InputCategory::Korean);
        e.clear_commit();
        press(&mut e, &c, &kk);
        press(&mut e, &c, &[K::Space]);
        assert_eq!(commit_of(&e), "ㄱㄱ ", "{name}");
    }
}

// ── 자판 명세 값 (사용자 자판) ────────────────────────────────────────────

fn temp_dir(tag: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("unim-unpack-{}-{tag}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

fn user_profile(parent: &str, name: &str, ty: &str, field: &str) -> String {
    format!(
        r#"{{"schema_version":4,"language":"korean","name":"{name}","type":"{ty}",
        "inherits":"{parent}","layout":{{"upper":{{}},"lower":{{}}}}{field}}}"#
    )
}

/// 사용자 자판 하나를 레지스트리에 넣고, 설정대로 만든 컨텍스트를 돌려준다.
fn ctx_for(
    tag: &str,
    json: &str,
    name: &str,
    mode: UnpackLoneDouble,
    rule_sets: Option<Vec<String>>,
) -> crate::hangul::input_context::HangulInputContext {
    let dir = temp_dir(tag);
    std::fs::write(dir.join("p.json"), json).unwrap();
    let registry = ProfileRegistry::with_user_dir(dir.clone());
    let mut c = Config::default();
    c.engine.korean.layout = name.into();
    c.engine.korean.unpack_lone_double = mode;
    c.engine.korean.active_rule_sets = rule_sets;
    let ctx = build_korean_context(&registry, &c, ComposerType::TwoBul);
    let _ = std::fs::remove_dir_all(&dir);
    ctx
}

fn tap_double(ctx: &mut crate::hangul::input_context::HangulInputContext) -> bool {
    ctx.process_jamo(JamoEnum::Cho(Cho::G));
    ctx.process_jamo(JamoEnum::Cho(Cho::G));
    ctx.unpack_lone_double()
}

#[test]
fn field_without_double_rules_is_ignored() {
    // ko_2bulstd 에는 X+X=쌍초성 규칙이 없다 → 명세 true 도 무시된다.
    let json = user_profile("ko_2bulstd", "ustd", "2bul", r#","unpack_lone_double_on_space":true"#);
    let mut ctx = ctx_for("std", &json, "ustd", UnpackLoneDouble::Layout, None);
    assert!(!ctx.unpack_lone_double_available());
    assert!(!ctx.unpack_lone_double_effective());
    assert!(!tap_double(&mut ctx));
    // 사용자가 켜도 대상 조합이 없으면 풀지 않는다.
    let mut ctx = ctx_for("std2", &json, "ustd", UnpackLoneDouble::On, None);
    assert!(!ctx.unpack_lone_double_effective());
    assert!(!tap_double(&mut ctx));
}

#[test]
fn disabling_the_double_rule_set_disables_unpack() {
    // 순아래의 쌍자음 규칙(`noshift` 규칙 세트)을 끄면 대상이 사라진다.
    let ctx = ctx_for(
        "rs",
        &user_profile("ko_2bul_noshift", "urs", "2bul", ""),
        "urs",
        UnpackLoneDouble::On,
        Some(Vec::new()),
    );
    assert!(!ctx.unpack_lone_double_available());
    assert!(!ctx.unpack_lone_double_effective());
}

/// 쌍초성 규칙이 기본 꺼진 규칙 세트에 있는 자판: 사용자가 그 세트를 켜면(`active_rule_sets`) 대상이
/// 생겨 `layout` 모드에서도 풀어쓴다. 상속 해석 시점에는 대상이 없어도 값이 지워지면 안 된다.
#[test]
fn double_rule_in_default_off_rule_set_unpacks_once_user_enables_it() {
    let json = r#"{"schema_version":4,"language":"korean","name":"urs2","type":"3bul",
        "inherits":"ko_3bul390","layout":{"upper":{},"lower":{}},
        "combinations":{"cho":[],"jung":[],"jong":[]},
        "rule_sets":{"dbl":{"active":false,"combinations":[
            {"first":"ㄱ","second":"ㄱ","result":"ㄲ"}]}},
        "unpack_lone_double_on_space":true}"#;
    // 세트를 끈 채(기본): 대상이 없어 풀어쓰지 않는다.
    let ctx = ctx_for("rs2off", json, "urs2", UnpackLoneDouble::Layout, None);
    assert!(!ctx.unpack_lone_double_available());
    assert!(!ctx.unpack_lone_double_effective());
    // 사용자가 세트를 켜면 자판 값(true)을 따라 풀어쓴다.
    let mut ctx = ctx_for(
        "rs2on",
        json,
        "urs2",
        UnpackLoneDouble::Layout,
        Some(vec!["dbl".to_string()]),
    );
    assert!(ctx.unpack_lone_double_available());
    assert!(ctx.unpack_lone_double_effective());
    assert!(tap_double(&mut ctx));
    assert_eq!(ctx.get_committed(), "ㄱㄱ");
}

#[test]
fn builtin_3bul_noshift_resolves_the_same_at_schema_v4() {
    // 스키마를 1 에서 4 로 올려도(v1/v2 경로 → v3 경로) 다른 필드 해석이 그대로다.
    // 현재 JSON 에서 v4 표시만 걷어 낸 사본(옛 v1 모양)과 해소 결과를 비교한다.
    use crate::keystroke::profile::{load_builtin_profile, parse_profile_str, resolve_inherits};
    let cur = include_str!("../keystroke/keymap/ko_3bul_noshift.json");
    let old = cur
        .replace("\"schema_version\": 4,", "\"schema_version\": 1,")
        .replace(",\n  \"unpack_lone_double_on_space\": false", "");
    assert_ne!(old, cur);
    assert!(!old.contains("unpack_lone_double_on_space"));
    let reg = ProfileRegistry::new();
    let old = resolve_inherits(&parse_profile_str(&old).unwrap(), &reg).unwrap();
    let new = resolve_inherits(&load_builtin_profile("ko_3bul_noshift").unwrap(), &reg).unwrap();
    assert_eq!(old.schema_version, 1);
    assert_eq!(new.schema_version, 4);
    assert_eq!(new.unpack_lone_double_on_space, Some(false));
    let norm = |p: &crate::keystroke::profile::LayoutProfile| {
        let mut p = p.clone();
        p.schema_version = 0;
        p.unpack_lone_double_on_space = None;
        format!("{p:?}")
    };
    assert_eq!(norm(&old), norm(&new));
    assert!(new.moachigi.is_none());
    assert!(!new.vowel_pull_enabled());
}

// ── "낱말 안 앞 글자 있음" 표시(text_since_boundary) 추적 규칙 ──────────────────────────────
//
// 규칙: 엔진이 앱에 글자를 확정하면 올리고, 명시적 경계 키·리셋·칸 용도 변경이면 내린다.
// 아래 시험은 경로마다 그 규칙이 지켜지는지 고정한다.

/// 앞 글자("가")를 어떻게든 확정한 뒤 쌍자음을 쳐 Space 를 눌러도 풀어쓰지 않는다.
fn assert_double_kept(e: &mut InputEngine, c: &Config, kk: [KeyCode; 2], prefix: &str, why: &str) {
    press(e, c, &kk);
    press(e, c, &[K::Space]);
    let s = commit_of(e);
    assert!(
        s.ends_with(&format!("{prefix}ㄲ ")) && !s.contains("ㄱㄱ"),
        "{why}: {s}"
    );
}

#[test]
fn double_after_composition_flushed_by_toggle_or_capslock_is_untouched() {
    for (name, kk, a, _) in LAYOUTS {
        // 조합 중 한/영 두 번.
        let (mut e, c) = engine(name, UnpackLoneDouble::On, false);
        press(&mut e, &c, &[kk[0], a, K::Korean, K::Korean]);
        assert_eq!(e.input_category(), InputCategory::Korean, "{name}");
        assert_double_kept(&mut e, &c, kk, "가", &format!("{name} 한/영 두 번 뒤"));
        // 조합 중 CapsLock(조합을 확정하고 통과).
        let (mut e, c) = engine(name, UnpackLoneDouble::On, false);
        press(&mut e, &c, &[kk[0], a, K::CapsLock]);
        assert_double_kept(&mut e, &c, kk, "가", &format!("{name} CapsLock 뒤"));
    }
}

#[test]
fn password_field_input_does_not_leak_into_the_next_field() {
    use crate::config::ContentPurpose;
    for (name, kk, _, _) in LAYOUTS {
        for leave_with_enter in [true, false] {
            let (mut e, c) = engine(name, UnpackLoneDouble::On, false);
            e.set_content_purpose(ContentPurpose::Password);
            press(&mut e, &c, &[K::A, K::B]);
            if leave_with_enter {
                press(&mut e, &c, &[K::Enter]);
            }
            e.set_content_purpose(ContentPurpose::Normal);
            assert_eq!(e.input_category(), InputCategory::Korean, "{name}");
            e.clear_commit();
            press(&mut e, &c, &kk);
            press(&mut e, &c, &[K::Space]);
            assert_eq!(commit_of(&e), "ㄱㄱ ", "{name} enter={leave_with_enter}");
        }
    }
}

/// 순방향 `AutoTypeFix` 재생: reset 이 표시를 내린 뒤 앞 음절이 확정돼 있으면 호스트가
/// `note_text_committed` 로 되살린다(unim-dbus `engine_worker.rs`·unim-tsf `auto_typefix.rs`).
#[test]
fn atf_replay_with_committed_prefix_restores_the_mark() {
    use crate::config::ContentPurpose;
    for (name, kk, _, _) in LAYOUTS {
        let (mut e, c) = engine(name, UnpackLoneDouble::On, false);
        e.reset();
        e.note_text_committed();
        assert_double_kept(&mut e, &c, kk, "", &format!("{name} ATF 재생 뒤"));
        // 앞 음절이 없으면(되살리지 않으면) 풀어쓴다.
        let (mut e, c) = engine(name, UnpackLoneDouble::On, false);
        e.reset();
        press(&mut e, &c, &kk);
        press(&mut e, &c, &[K::Space]);
        assert_eq!(commit_of(&e), "ㄱㄱ ", "{name}");
        // 비밀번호 칸에서는 추적하지 않는다.
        let (mut e2, c2) = engine(name, UnpackLoneDouble::On, false);
        e2.set_content_purpose(ContentPurpose::Password);
        e2.note_text_committed();
        e2.set_content_purpose(ContentPurpose::Normal);
        e2.clear_commit();
        press(&mut e2, &c2, &kk);
        press(&mut e2, &c2, &[K::Space]);
        assert_eq!(commit_of(&e2), "ㄱㄱ ", "{name} 비밀번호 칸 추적 안 함");
    }
}

// ── 경계 판정은 키 코드가 아니라 실제 처리 분기에서 정한다 ───────────────────────────────

/// 영문 "hi" 로 앞 글자를 만들고 한글로 돌아온 엔진.
fn english_prefix_engine(name: &str, cfg: impl FnOnce(&mut Config)) -> (InputEngine, Config) {
    let mut c = Config::default();
    c.engine.korean.layout = name.into();
    c.engine.korean.unpack_lone_double = UnpackLoneDouble::On;
    cfg(&mut c);
    let mut e = InputEngine::new(&c);
    e.set_input_category(InputCategory::English);
    e.set_word_mode(false);
    press(&mut e, &c, &[K::H, K::I]);
    e.set_input_category(InputCategory::Korean);
    (e, c)
}

#[test]
fn public_note_word_boundary_clears_the_mark() {
    // 호스트(Windows TSF·IMM32)가 엔진을 거치지 않은 경계 키를 알린다.
    for (name, kk, _, _) in LAYOUTS {
        let (mut e, c) = english_prefix_engine(name, |_| {});
        e.note_word_boundary();
        e.clear_commit();
        press(&mut e, &c, &kk);
        press(&mut e, &c, &[K::Space]);
        assert_eq!(commit_of(&e), "ㄱㄱ ", "{name}");
        // 알리지 않으면 앞 글자 뒤라 풀지 않는다.
        let (mut e, c) = english_prefix_engine(name, |_| {});
        assert_double_kept(&mut e, &c, kk, "hi", &format!("{name} 알리지 않음"));
    }
}
