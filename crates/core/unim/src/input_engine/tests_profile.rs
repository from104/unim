//! v1 프로필 / `active_rule_sets` hot-rebuild 회귀 + 룰 B(`/`키 컨텍스트 분기) +
//! 룰 A(`vowel_combine_head` 결합 키 제한) 테스트.
//!
//! 모두 `build_korean_context` 또는 한국어 자판 프로필 시스템을 검증한다.

use super::InputEngine;
use crate::config::{Config, InputCategory};
use crate::keycode::{KeyCode, ModifierState};

// === v1 프로필/active_rule_sets hot-rebuild 회귀 방지 ===

/// T2-C: `rebuild_korean_context`가 layout 변경도 정상 처리한다.
#[test]
fn test_rebuild_korean_context_handles_layout_change() {
    let mut config = Config::default();
    config.engine.korean.layout = "ko_2bulstd".to_string();
    let mut engine = InputEngine::new(&config);
    assert_eq!(engine.korean_layout, "ko_2bulstd");

    config.engine.korean.layout = "ko_3bul_qwerty".to_string();
    engine.rebuild_korean_context(&config);
    assert_eq!(engine.korean_layout, "ko_3bul_qwerty");
}

// 룰 B (schema v2 `key_meta.context_alt`) — `/` 키 컨텍스트 분기

fn make_3bul390_engine_no_auto_english() -> (InputEngine, Config) {
    let mut config = Config::default();
    config.engine.korean.layout = "ko_3bul390".to_string();
    // 룰 B 검증을 위해 auto_english 비활성 — 기본 trigger_keys에 char:/가 있어
    // 활성 시 / 키가 auto-english 트리거로 먼저 잡힌다.
    config.engine.auto_english.enabled = false;
    let mut engine = InputEngine::new(&config);
    engine.set_input_category(InputCategory::Korean);
    (engine, config)
}

// 룰 A — 이중모음 결합 키 제한 (vowel_combine_head)
//
// 세벌식 390/391의 lower row4 4번째(v 키 ㅗ)·5번째(b 키 ㅜ)는
// `vowel_combine_head=false`로 명시되어 단순 모음만. 후속 ㅏ/ㅐ/ㅣ/ㅓ/ㅔ가
// 와도 ㅘ/ㅙ/ㅚ/ㅝ/ㅞ/ㅟ로 합용 시도 안 함, 새 음절로 분리.
// 같은 자판의 `/` 키 ㅗ(룰 B로 진입)와 `9` 키 ㅜ는 결합 가능.

/// 룰 A negative: ㄱ + v(ㅗ`_simple`) + ㅏ → "고" commit + 새 음절 "ㅏ" 시작
#[test]
fn test_rule_a_v_key_o_does_not_combine_with_a() {
    let (mut engine, config) = make_3bul390_engine_no_auto_english();
    let none = ModifierState::default();
    // ㄱ → preedit "ㄱ"
    engine.press_key(KeyCode::K, none, &config);
    // v 키 → ㅗ (vowel_combine_head=false). preedit "고".
    engine.press_key(KeyCode::V, none, &config);
    assert_eq!(engine.preedit_str(), "고");
    // ㅏ → 합용 거부. "고" commit + 새 음절 "ㅏ".
    engine.press_key(KeyCode::F, none, &config);
    assert!(
        engine.commit_str().ends_with('고'),
        "expected '고' committed, got commit='{}'",
        engine.commit_str()
    );
    assert_eq!(engine.preedit_str(), "\u{314F}"); // ㅏ
}

/// 두벌식: 받침 뒤 안 붙는 자음 연타는 입력 순서대로 보이고, Space·Enter·한/영 전환·리셋 어느
/// 경로로 확정돼도 같은 순서·같은 글자로 나간다. 뒤따르는 모음은 바로 앞 자음에 붙는다.
#[test]
fn test_two_bul_standalone_jamo_run_keeps_typed_order_on_every_commit_path() {
    use KeyCode::*;

    use crate::config::CommitUnit;
    let new_engine = |unit: CommitUnit| {
        let mut config = Config::default();
        config.engine.korean.layout = "ko_2bulstd".to_string();
        config.engine.korean.commit_unit = unit;
        let mut engine = InputEngine::new(&config);
        engine.set_input_category(InputCategory::Korean);
        (engine, config)
    };
    let feed = |engine: &mut InputEngine, config: &Config, keys: &[(KeyCode, bool)]| {
        let mut out = String::new();
        for &(k, shift) in keys {
            let mods = ModifierState { shift, ..ModifierState::default() };
            engine.press_key(k, mods, config);
            out.push_str(engine.commit_str());
            engine.clear_commit();
        }
        out
    };
    let gksfx = [(G, false), (K, false), (S, false), (F, false), (X, false)];
    let cprrf = [(C, false), (P, false), (R, false), (R, true), (F, false)];
    let wqkqgt = [(W, true), (Q, false), (K, false), (Q, false), (G, false), (T, true)];
    for unit in [CommitUnit::Syllable, CommitUnit::Word] {
        for (keys, want) in [(&gksfx[..], "한ㄹㅌ"), (&cprrf[..], "첵ㄲㄹ"), (&wqkqgt[..], "ㅉ밥ㅎㅆ")] {
            // Space / Enter
            for tail in [Space, Enter] {
                let (mut e, c) = new_engine(unit);
                let mut out = feed(&mut e, &c, keys);
                out += &feed(&mut e, &c, &[(tail, false)]);
                out += e.preedit_str();
                let suffix = if tail == Space { " " } else { "" };
                assert!(out.starts_with(want) && out.len() >= want.len() + suffix.len(),
                    "{unit:?} {tail:?}: {out:?} != {want:?}+tail");
                assert_eq!(out.chars().take(want.chars().count()).collect::<String>(), want);
            }
            // 한/영 전환(flush_preedit)
            let (mut e, c) = new_engine(unit);
            let mut out = feed(&mut e, &c, keys);
            e.set_input_category(InputCategory::English);
            out += e.commit_str();
            assert_eq!(out, want, "{unit:?} 모드 전환");
            // reset(포커스 아웃): 조합 포기 — 미리보기는 순서대로였어야 한다.
            let (mut e, c) = new_engine(unit);
            let _ = feed(&mut e, &c, keys);
            let shown = e.preedit_str().to_string();
            assert!(want.ends_with(&shown), "{unit:?} 미리보기 {shown:?} / {want:?}");
        }
        // 뒤따르는 모음은 바로 앞 자음에 붙는다: 한ㄹ + ㅌㅏ.
        let (mut e, c) = new_engine(unit);
        let mut out = feed(&mut e, &c, &[(G, false), (K, false), (S, false), (F, false), (X, false), (K, false)]);
        out += &feed(&mut e, &c, &[(Space, false)]);
        out += e.preedit_str();
        assert_eq!(out.trim_end(), "한ㄹ타", "{unit:?}");
    }
}

/// 룰 B `to` 의 자모 역할은 자판 종류와 키의 평소 자모로 정해진다.
#[test]
fn test_resolve_context_alt_jamo_role_follows_layout_and_key_class() {
    use super::resolve_context_alt_jamo as r;
    use crate::hangul::input_context::ComposerType::{ThreeBul, TwoBul};
    use crate::hangul::jamo::{Cho, JamoEnum as J, Jong, Jung};
    // 두벌식: 자음은 늘 초성(명시 종성 자모도 초성으로).
    assert_eq!(r("ㅅ", TwoBul, None), Some(J::Cho(Cho::S)));
    assert_eq!(r("\u{11A8}", TwoBul, Some(J::Jung(Jung::A))), Some(J::Cho(Cho::G)));
    // 세벌식: 평소 종성을 내는 키의 호환 자음은 종성.
    assert_eq!(r("ㅅ", ThreeBul, Some(J::Jong(Jong::G))), Some(J::Jong(Jong::S)));
    // 평소 초성·중성 키면 호환 자음은 초성, 명시 종성 자모는 종성.
    assert_eq!(r("ㅅ", ThreeBul, Some(J::Cho(Cho::G))), Some(J::Cho(Cho::S)));
    assert_eq!(r("ㅅ", ThreeBul, Some(J::Jung(Jung::A))), Some(J::Cho(Cho::S)));
    assert_eq!(r("ㅅ", ThreeBul, None), Some(J::Cho(Cho::S)));
    assert_eq!(r("\u{11A8}", ThreeBul, Some(J::Cho(Cho::G))), Some(J::Jong(Jong::G)));
    // 모음은 어느 쪽이든 중성, 한 글자가 아니거나 자모가 아니면 None.
    assert_eq!(r("ㅗ", TwoBul, None), Some(J::Jung(Jung::O)));
    assert_eq!(r("ㅗ", ThreeBul, Some(J::Jong(Jong::G))), Some(J::Jung(Jung::O)));
    assert_eq!(r("ㅗㅏ", ThreeBul, None), None);
    assert_eq!(r("", TwoBul, None), None);
    assert_eq!(r("가", TwoBul, None), None);
}

// 순아래받침 3타 겹받침 — ㄴ+ㄴ+ㅅ=ㄵ, ㄹ+ㅂ+ㅎ=ㄿ, ㄹ+ㅎ+ㄴ=ㄾ (ㄴ+ㅎ+ㅅ·ㄹ+ㅎ+ㅂ 경로는 제거)
// 390 낱자 키: ㅇ=J ㅏ=F ᆫ=S ᆺ=Q ᆯ=W ᆸ=3 ᇂ=1

fn type_keys(engine: &mut InputEngine, config: &Config, keys: &[KeyCode]) -> String {
    let none = ModifierState::default();
    let mut committed = String::new();
    for &k in keys {
        let r = engine.press_key(k, none, config);
        if r.commit_changed {
            committed.push_str(engine.commit_str());
        }
    }
    committed
}

/// 391 도 같은 순아래받침 규칙을 쓴다(낱자 받침 키 자리가 390 과 같아 같은 키 열로 시험한다).
#[test]
fn test_sun_arae_3bul391_same_rules() {
    let mut config = Config::default();
    config.engine.korean.layout = "ko_3bul391".to_string();
    config.engine.auto_english.enabled = false;
    config.engine.korean.active_rule_sets = Some(vec!["sun_arae_batchim".to_string()]);
    let cases: [(&[KeyCode], char, bool); 5] = [
        (&[KeyCode::J, KeyCode::F, KeyCode::S, KeyCode::S, KeyCode::Q], '앉', true),
        (&[KeyCode::J, KeyCode::F, KeyCode::W, KeyCode::Num3, KeyCode::Num1], '앒', true),
        (&[KeyCode::J, KeyCode::F, KeyCode::W, KeyCode::Num1, KeyCode::S], '앑', true),
        (&[KeyCode::J, KeyCode::F, KeyCode::S, KeyCode::Num1, KeyCode::Q], '앉', false),
        (&[KeyCode::J, KeyCode::F, KeyCode::W, KeyCode::Num1, KeyCode::Num3], '앒', false),
    ];
    // 391 에만 있는 자리로 실제로 391 이 불렸는지 확인한다: Shift+1 은 391 에서 ㄲ 받침(390 은 ㅈ 받침).
    {
        let mut engine = InputEngine::new(&config);
        engine.set_input_category(InputCategory::Korean);
        let none = ModifierState::default();
        let shift = ModifierState { shift: true, ..ModifierState::default() };
        engine.press_key(KeyCode::J, none, &config);
        engine.press_key(KeyCode::F, none, &config);
        engine.press_key(KeyCode::Num1, shift, &config);
        assert_eq!(engine.preedit_str(), "앆", "ko_3bul391 이 불리지 않았다");
    }
    for (keys, ch, expect) in cases {
        let mut engine = InputEngine::new(&config);
        engine.set_input_category(InputCategory::Korean);
        let committed = type_keys(&mut engine, &config, keys);
        let all = format!("{committed}{}", engine.preedit_str());
        if expect {
            assert_eq!(all, ch.to_string(), "391 {keys:?}");
        } else {
            assert!(!all.contains(ch), "391 {keys:?} must not make {ch}, got '{all}'");
            let first = if ch == '앉' { '않' } else { '앓' };
            assert!(all.starts_with(first), "391 {keys:?}: expected '{first}' first, got '{all}'");
        }
    }
}

/// 공병우 자판 둘의 윗글쇠 받침. 한글문화원 배열(1990·1991)과 글쇠마다 맞고,
/// 같은 받침이 두 글쇠에 들어 있지 않다.
#[test]
fn sebeolsik_390_and_final_batchim_keys_match_published_layout() {
    const TOP: &str = "~!@#$%^&*()_+|";
    const ROWS: [&str; 4] = [TOP, "QWERTYUIOP{}", "ASDFGHJKL:\"", "ZXCVBNM<>?"];
    type KeyBatchim = (char, &'static str);
    let cases: [(&str, &[KeyBatchim], usize); 2] = [
        ("ko_3bul390", &[('S', "ᆭ"), ('D', "ᆰ"), ('C', "ᆱ"), ('V', "ᆶ")], 21),
        (
            "ko_3bul391",
            &[
                ('$', "ᆵ"),
                ('%', "ᆴ"),
                ('+', "+"),
                ('E', "ᆬ"),
                ('R', "ᆶ"),
                ('S', "ᆭ"),
                ('F', "ᆱ"),
            ],
            27,
        ),
    ];
    for (name, expected, batchim_count) in cases {
        let json: serde_json::Value =
            serde_json::from_str(crate::keystroke::get_keymap_json(name)).unwrap();
        let row = |case: &str, i: usize| -> Vec<String> {
            let key = ["1st", "2nd", "3rd", "4th"][i];
            serde_json::from_value(json["layout"][case][key].clone()).unwrap()
        };
        for &(key, want) in expected {
            let (r, c) = ROWS
                .iter()
                .enumerate()
                .find_map(|(r, keys)| keys.chars().position(|k| k == key).map(|c| (r, c)))
                .unwrap();
            assert_eq!(row("upper", r)[c], want, "{name} 윗글쇠 {key}");
        }
        let mut batchim: Vec<String> = (0..4)
            .flat_map(|i| [row("upper", i), row("lower", i)].concat())
            .filter(|s| s.chars().all(|c| ('\u{11A8}'..='\u{11C2}').contains(&c)))
            .collect();
        let total = batchim.len();
        batchim.sort();
        batchim.dedup();
        assert_eq!(batchim.len(), total, "{name}: 같은 받침이 두 글쇠에 있다");
        assert_eq!(total, batchim_count, "{name}: 받침 글쇠 수");
    }
}

/// 비밀번호 칸이 쓰는 글자 찾기: 고른 영문 자판대로 내고 엔진에는 남기지 않는다.
#[test]
fn english_key_char_follows_layout_and_leaves_nothing() {
    use crate::keycode::{KeyCode as K, ModifierState};
    let mut config = crate::config::Config::default();
    config.engine.english.layout = "colemak".to_string();
    let engine = super::InputEngine::new(&config);
    let m = |shift, caps_lock| ModifierState { shift, caps_lock, ..ModifierState::default() };
    for (key, shift, caps, want) in [
        (K::S, false, false, Some('r')),
        (K::S, true, false, Some('R')),
        (K::S, false, true, Some('R')),
        (K::S, true, true, Some('r')),
        (K::Semicolon, false, true, Some('O')), // 글자 자리가 아니어도 글자를 내면 CapsLock 을 따른다
        (K::P, false, true, Some(';')),
        (K::Num1, false, true, Some('1')),
        (K::Num1, true, false, Some('!')),
        (K::Space, false, false, None),
        (K::Enter, false, false, None),
    ] {
        assert_eq!(engine.english_key_char(key, m(shift, caps)), want, "{key:?} shift={shift} caps={caps}");
    }
    assert!(engine.commit_str().is_empty() && engine.preedit_str().is_empty());
}
