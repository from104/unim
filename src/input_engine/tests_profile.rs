//! v1 프로필 / `active_rule_sets` hot-rebuild 회귀 + 룰 B(`/`키 컨텍스트 분기) +
//! 룰 A(`vowel_combine_head` 결합 키 제한) 테스트.
//!
//! 모두 `build_korean_context` 또는 한국어 자판 프로필 시스템을 검증한다.

use super::InputEngine;
use crate::config::{Config, InputCategory};
use crate::keycode::{KeyCode, ModifierState};

// === v1 프로필/active_rule_sets hot-rebuild 회귀 방지 ===

/// T2-A: `set_korean_layout` 단독 호출이 v1 builder 경로(`build_korean_context`)를
/// 거쳐 컨텍스트를 새로 만든다. 이전에는 `HangulInputContext::new(composer_type)`로
/// v1 프로필을 우회했음. 본 테스트는 panic 없이 layout이 갱신됨을 보장.
#[test]
fn test_set_korean_layout_routes_through_v1_builder() {
    let mut config = Config::default();
    config.engine.korean.layout = "ko_2bulstd".to_string();
    let mut engine = InputEngine::new(&config);
    assert_eq!(engine.korean_layout, "ko_2bulstd");

    engine.set_korean_layout("ko_3bul_qwerty".to_string());
    assert_eq!(engine.korean_layout, "ko_3bul_qwerty");
    // 컨텍스트가 ThreeBul composer로 재생성되어야 함
    assert!(crate::config::is_sebeolsik_layout(&engine.korean_layout));
}

/// T2-A': `rebuild_korean_context`가 layout 동일 + `active_rule_sets`만 다른 경우에도
/// 컨텍스트를 다시 만든다. 이전에는 hot-reload가 layout-only 비교라 누락됐음.
#[test]
fn test_rebuild_korean_context_applies_active_rule_sets() {
    let mut config = Config::default();
    config.engine.korean.layout = "ko_3bul390".to_string();
    let mut engine = InputEngine::new(&config);
    assert_eq!(engine.korean_layout, "ko_3bul390");

    // active_rule_sets만 변경 — layout은 동일
    config.engine.korean.active_rule_sets = Some(vec!["nonexistent_set".to_string()]);
    // panic 없이 통과해야 하며, rule_set이 없어도 폴백 경로로 컨텍스트가 살아 있어야 함
    engine.rebuild_korean_context(&config);
    assert_eq!(engine.korean_layout, "ko_3bul390");
}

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

/// builder의 3분기(None / Some(vec![]) / Some(vec![name])) 모두 panic 없이
/// 컨텍스트를 만들어야 한다. 의미는 builder 단위 테스트가 따로 검증하지만,
/// 본 테스트는 `build_korean_context` 호출 경로가 Option 타입을 그대로
/// 받아들이는 것을 보장한다.
#[test]
fn test_build_korean_context_accepts_three_active_rule_sets_variants() {
    // None — 미설정, 프로필 기본값 사용
    let mut config = Config::default();
    config.engine.korean.layout = "ko_3bul390".to_string();
    config.engine.korean.active_rule_sets = None;
    let _ = InputEngine::new(&config);

    // Some(vec![]) — 사용자가 모두 OFF
    config.engine.korean.active_rule_sets = Some(Vec::new());
    let _ = InputEngine::new(&config);

    // Some(vec!["unknown"]) — 존재하지 않는 이름은 silently drop, 폴백 안전
    config.engine.korean.active_rule_sets = Some(vec!["__nonexistent__".to_string()]);
    let _ = InputEngine::new(&config);
}

// ====================================================================
// 룰 B (schema v2 `key_meta.context_alt`) — `/` 키 컨텍스트 분기
// ====================================================================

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

/// 룰 B: preedit 빈 상태에서 영어 자판 `/` 키 → 리터럴 '/' commit
#[test]
fn test_rule_b_empty_preedit_commits_slash() {
    let (mut engine, config) = make_3bul390_engine_no_auto_english();
    let none = ModifierState::default();
    let result = engine.press_key(KeyCode::Slash, none, &config);
    assert!(result.consumed);
    assert!(result.commit_changed);
    assert_eq!(engine.commit_str(), "/");
    assert_eq!(engine.preedit_str(), "");
}

/// 룰 B: 초성 ㄱ만 채워진 상태에서 `/` → ㄱ + ㅗ로 합성 (preedit "고")
#[test]
fn test_rule_b_choseong_only_keeps_jamo() {
    let (mut engine, config) = make_3bul390_engine_no_auto_english();
    let none = ModifierState::default();
    // ko_3bul390에서 'k' 키는 ㄱ (3rd 행)
    engine.press_key(KeyCode::K, none, &config);
    assert_eq!(engine.preedit_str(), "\u{3131}"); // ㄱ choseong-only

    // 영어 자판 `/` 키 → ko_3bul390 한국어 자판의 ㅗ로 매핑됨
    let result = engine.press_key(KeyCode::Slash, none, &config);
    assert!(result.consumed);
    // commit는 비어있어야 함 (음절 조합 진행 중)
    assert!(
        engine.commit_str().is_empty(),
        "commit='{}'",
        engine.commit_str()
    );
    assert_eq!(engine.preedit_str(), "고");
}

/// 룰 B: 초성+중성 채워진 상태에서 `/` → 리터럴 '/' commit (ㅘ로 합성 안 됨)
#[test]
fn test_rule_b_cho_jung_filled_commits_slash() {
    let (mut engine, config) = make_3bul390_engine_no_auto_english();
    let none = ModifierState::default();
    // ㄱ → preedit "ㄱ"
    engine.press_key(KeyCode::K, none, &config);
    // ko_3bul390에서 'f' 키는 ㅏ (3rd 행)
    engine.press_key(KeyCode::F, none, &config);
    assert_eq!(engine.preedit_str(), "가");

    // 영어 자판 / 입력 → preedit "가" flush + '/' commit (룰 B fallback)
    let result = engine.press_key(KeyCode::Slash, none, &config);
    assert!(result.consumed);
    assert!(result.commit_changed);
    assert!(
        engine.commit_str().ends_with('/'),
        "commit='{}'",
        engine.commit_str()
    );
    assert_eq!(engine.preedit_str(), "");
}

/// 룰 B: 영문 모드에서 `/` → 룰 B 미적용 (한글 분기 진입 안 함)
#[test]
fn test_rule_b_english_mode_unaffected() {
    let (mut engine, config) = make_3bul390_engine_no_auto_english();
    engine.set_input_category(InputCategory::English);
    let none = ModifierState::default();
    let _ = engine.press_key(KeyCode::Slash, none, &config);
    // 영문 모드는 process_english_key 경로 — 룰 B 코드가 실행되지 않음.
    // 패닉 없으면 OK.
}

/// 룰 B 회귀: 두벌식(`ko_2bulstd`)은 `key_meta`가 없어 룰 B 미적용
#[test]
fn test_rule_b_two_bul_no_key_meta_branch() {
    let mut config = Config::default();
    config.engine.korean.layout = "ko_2bulstd".to_string();
    config.engine.auto_english.enabled = false;
    let mut engine = InputEngine::new(&config);
    engine.set_input_category(InputCategory::Korean);
    // 두벌식 키맵에는 key_meta가 없어 key_meta_map이 비어 있어야 함
    assert!(
        engine.key_meta_map.is_empty(),
        "ko_2bulstd should have empty key_meta_map"
    );
}

// ========================================================================
// 룰 A — 이중모음 결합 키 제한 (vowel_combine_head)
//
// 세벌식 390/391의 lower row4 4번째(v 키 ㅗ)·5번째(b 키 ㅜ)는
// `vowel_combine_head=false`로 명시되어 단순 모음만. 후속 ㅏ/ㅐ/ㅣ/ㅓ/ㅔ가
// 와도 ㅘ/ㅙ/ㅚ/ㅝ/ㅞ/ㅟ로 합용 시도 안 함, 새 음절로 분리.
// 같은 자판의 `/` 키 ㅗ(룰 B로 진입)와 `9` 키 ㅜ는 결합 가능.
// ========================================================================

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

/// 룰 A positive: ㄱ + /(룰 B → ㅗ`_head`) + ㅏ → preedit "과" (정상 합용)
#[test]
fn test_rule_a_slash_key_o_combines_with_a_via_rule_b() {
    let (mut engine, config) = make_3bul390_engine_no_auto_english();
    let none = ModifierState::default();
    engine.press_key(KeyCode::K, none, &config); // ㄱ
    engine.press_key(KeyCode::Slash, none, &config); // 룰 B: ㅗ + head=true
    assert_eq!(engine.preedit_str(), "고");
    engine.press_key(KeyCode::F, none, &config); // ㅏ
    // 합용 성공 → preedit "과", commit 비어있음.
    assert!(
        engine.commit_str().is_empty(),
        "expected empty commit, got '{}'",
        engine.commit_str()
    );
    assert_eq!(engine.preedit_str(), "과");
}

/// 룰 A negative: ㄱ + b(ㅜ`_simple`) + ㅓ → "구" commit + 새 음절 "ㅓ"
#[test]
fn test_rule_a_b_key_u_does_not_combine_with_eo() {
    let (mut engine, config) = make_3bul390_engine_no_auto_english();
    let none = ModifierState::default();
    engine.press_key(KeyCode::K, none, &config); // ㄱ
    engine.press_key(KeyCode::B, none, &config); // ㅜ (head=false)
    assert_eq!(engine.preedit_str(), "구");
    // ko_3bul390에서 ㅓ는 't' 키 (lower 2nd 슬롯 5).
    engine.press_key(KeyCode::T, none, &config); // ㅓ
    assert!(
        engine.commit_str().ends_with('구'),
        "expected '구' committed, got commit='{}'",
        engine.commit_str()
    );
    assert_eq!(engine.preedit_str(), "\u{3153}"); // ㅓ
}

/// 룰 A positive: ㄱ + 9(ㅜ`_head`) + ㅓ → preedit "궈" (정상 합용)
#[test]
fn test_rule_a_nine_key_u_combines_with_eo() {
    let (mut engine, config) = make_3bul390_engine_no_auto_english();
    let none = ModifierState::default();
    engine.press_key(KeyCode::K, none, &config); // ㄱ
    engine.press_key(KeyCode::Num9, none, &config); // ㅜ (head=true)
    assert_eq!(engine.preedit_str(), "구");
    engine.press_key(KeyCode::T, none, &config); // ㅓ
    assert!(
        engine.commit_str().is_empty(),
        "expected empty commit, got '{}'",
        engine.commit_str()
    );
    assert_eq!(engine.preedit_str(), "궈");
}

/// 룰 A 회귀: 두벌식(`ko_2bulstd`)은 `key_meta` 부재 → 모든 ㅗ가 결합 가능 → ㅗ+ㅏ→ㅘ
#[test]
fn test_rule_a_two_bul_default_combines_o_a() {
    let mut config = Config::default();
    config.engine.korean.layout = "ko_2bulstd".to_string();
    config.engine.auto_english.enabled = false;
    let mut engine = InputEngine::new(&config);
    engine.set_input_category(InputCategory::Korean);
    let none = ModifierState::default();
    // 두벌식 ㅗ는 'h' 키 (lower 3rd slot 9). qwerty 'h' 슬롯은 KeyCode::H.
    // 두벌식 ㅏ는 'k' 키 (lower 3rd slot 7).
    // 두벌식 ㄱ은 'r' 키 (lower 2nd slot 1).
    engine.press_key(KeyCode::R, none, &config); // ㄱ
    engine.press_key(KeyCode::H, none, &config); // ㅗ
    engine.press_key(KeyCode::K, none, &config); // ㅏ → ㅘ 정상 합용
    assert!(
        engine.commit_str().is_empty(),
        "expected empty commit, got '{}'",
        engine.commit_str()
    );
    assert_eq!(engine.preedit_str(), "과");
}

/// 룰 A: `ko_3bul391`에서도 v/b 키 룰 동일 적용
#[test]
fn test_rule_a_v_key_3bul391_does_not_combine() {
    let mut config = Config::default();
    config.engine.korean.layout = "ko_3bul391".to_string();
    config.engine.auto_english.enabled = false;
    let mut engine = InputEngine::new(&config);
    engine.set_input_category(InputCategory::Korean);
    let none = ModifierState::default();
    engine.press_key(KeyCode::K, none, &config); // ㄱ
    engine.press_key(KeyCode::V, none, &config); // ㅗ_simple
    assert_eq!(engine.preedit_str(), "고");
    engine.press_key(KeyCode::F, none, &config); // ㅏ → 분리
    assert!(
        engine.commit_str().ends_with('고'),
        "expected '고' committed, got commit='{}'",
        engine.commit_str()
    );
    assert_eq!(engine.preedit_str(), "\u{314F}"); // ㅏ
}

/// 룰 B 의 `to` 는 프로필이 정한 자모로 쓰인다 — 사용자 자판이 `to` 를 바꾸면 따라간다.
#[test]
fn test_context_alt_to_jamo_is_used_by_engine() {
    use crate::keystroke::profile::KeyMeta;
    let mut config = Config::default();
    config.engine.korean.layout = "ko_3bul390".to_string();
    let type_keys = |engine: &mut InputEngine, keys: &str| {
        for c in keys.chars() {
            engine.press_key(tkc(c), ModifierState::default(), &config);
        }
    };

    // 내장: `to` 가 ㅗ — 초성 뒤 `/` 는 "고".
    let mut engine = InputEngine::new(&config);
    engine.set_input_category(InputCategory::Korean);
    type_keys(&mut engine, "k/");
    assert_eq!(engine.preedit_str(), "고");

    // `to` 를 ㅜ 로 바꾼 key_meta → "구".
    let mut engine = InputEngine::new(&config);
    engine.set_input_category(InputCategory::Korean);
    let meta: &mut KeyMeta = engine.key_meta_map.get_mut(&'/').expect("/ key_meta");
    meta.context_alt.as_mut().expect("context_alt").to = "ㅜ".to_string();
    type_keys(&mut engine, "k/");
    assert_eq!(engine.preedit_str(), "구");
}

/// `active_rule_sets` override 는 `key_meta` 에도 같은 해석으로 적용된다.
#[test]
fn test_active_rule_sets_override_applies_to_key_meta() {
    let run = |sets: Option<Vec<String>>| {
        let mut config = Config::default();
        config.engine.korean.layout = "ko_3bul390".to_string();
        config.engine.korean.active_rule_sets = sets;
        let mut engine = InputEngine::new(&config);
        engine.set_input_category(InputCategory::Korean);
        let mut out = String::new();
        for c in "kvf".chars() {
            engine.press_key(tkc(c), ModifierState::default(), &config);
            out.push_str(engine.commit_str());
            engine.clear_commit();
        }
        out.push_str(engine.preedit_str());
        out
    };
    assert_eq!(run(Some(vec![])), "과");
    assert_eq!(run(Some(vec!["vowel_strict".to_string()])), "고ㅏ");
    // None 은 프로필 기본값(390 은 vowel_strict 기본 ON).
    assert_eq!(run(None), "고ㅏ");
}

fn tkc(c: char) -> KeyCode {
    match c {
        'k' => KeyCode::K,
        'v' => KeyCode::V,
        'f' => KeyCode::F,
        '/' => KeyCode::Slash,
        _ => panic!("테스트 키 아님: {c}"),
    }
}

/// 완성 음절이 못 되는 자모열 조합("ㅋㅋ")이 Space 확정에서 사라지지 않는다 (두벌식·세벌식).
#[test]
fn test_space_commits_whole_standalone_jamo_preedit() {
    let run = |layout: &str, keys: &str| {
        let mut config = Config::default();
        config.engine.korean.layout = layout.to_string();
        let mut engine = InputEngine::new(&config);
        engine.set_input_category(InputCategory::Korean);
        let mut out = String::new();
        for c in keys.chars() {
            let k = match c {
                'g' => KeyCode::G,
                'k' => KeyCode::K,
                's' => KeyCode::S,
                'z' => KeyCode::Z,
                _ => KeyCode::Space,
            };
            engine.press_key(k, ModifierState::default(), &config);
            out.push_str(engine.commit_str());
            engine.clear_commit();
        }
        out.push_str(engine.preedit_str());
        out
    };
    assert_eq!(run("ko_2bulstd", "gkskzzz "), "하낰ㅋㅋ ");
    assert_eq!(run("ko_2bulstd", "zz "), "ㅋㅋ ");
    assert_eq!(run("ko_2bulstd", "gks "), "한 ");
    // 세벌식에서도 자모열이 사라지지 않는다 (같은 키열이 무엇을 내든 Space 앞뒤 글자 수가 같아야 함).
    let before = run("ko_3bul390", "zzz");
    let after = run("ko_3bul390", "zzz ");
    assert_eq!(after, format!("{before} "));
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

/// 사용자 자판 변형: 세벌식 종성 키(`x`=ㄱ 받침)의 `to` 가 호환 자음 `ㅅ` 이면 받침 ㅅ 이 된다
/// ("각" 자리에 "갓"). 엔진과 자동 교정 시뮬레이터가 같은 결과를 낸다.
#[test]
fn test_context_alt_consonant_to_follows_final_key_class_in_3bul() {
    use crate::keystroke::profile::{ContextAlt, ContextCondition, KeyMeta};
    let mut config = Config::default();
    config.engine.korean.layout = "ko_3bul390".to_string();
    let alt = ContextAlt {
        when: ContextCondition::ChoJungFilled,
        to: "ㅅ".to_string(),
        fallback: "x".to_string(),
    };

    let mut engine = InputEngine::new(&config);
    engine.set_input_category(InputCategory::Korean);
    // 기준: 사용자 변형 전에는 x = 받침 ㄱ.
    for c in "kfx".chars() {
        engine.press_key(tkc2(c), ModifierState::default(), &config);
    }
    assert_eq!(engine.preedit_str(), "각");
    engine.reset();
    engine.set_input_category(InputCategory::Korean);
    engine.key_meta_map.insert(
        'x',
        KeyMeta { vowel_combine_head: None, context_alt: Some(alt) },
    );
    let mut out = String::new();
    for c in "kfx".chars() {
        engine.press_key(tkc2(c), ModifierState::default(), &config);
        out.push_str(engine.commit_str());
        engine.clear_commit();
    }
    out.push_str(engine.preedit_str());
    assert_eq!(out, "갓", "받침 키의 `to` 호환 자음은 받침이어야 한다(가+ㅅ 로 갈라지면 안 됨)");
}

fn tkc2(c: char) -> KeyCode {
    match c {
        'k' => KeyCode::K,
        'f' => KeyCode::F,
        'x' => KeyCode::X,
        _ => panic!("테스트 키 아님: {c}"),
    }
}

// ====================================================================
// 순아래받침 3타 겹받침 — ㄴ+ㄴ+ㅅ=ㄵ, ㄹ+ㅂ+ㅎ=ㄿ, ㄹ+ㅎ+ㄴ=ㄾ (ㄴ+ㅎ+ㅅ·ㄹ+ㅎ+ㅂ 경로는 제거)
// 390 낱자 키: ㅇ=J ㅏ=F ᆫ=S ᆺ=Q ᆯ=W ᆸ=3 ᇂ=1
// ====================================================================

fn make_3bul390_sun_arae_engine() -> (InputEngine, Config) {
    let mut config = Config::default();
    config.engine.korean.layout = "ko_3bul390".to_string();
    config.engine.auto_english.enabled = false;
    config.engine.korean.active_rule_sets = Some(vec!["sun_arae_batchim".to_string()]);
    let mut engine = InputEngine::new(&config);
    engine.set_input_category(InputCategory::Korean);
    (engine, config)
}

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

#[test]
fn test_sun_arae_nieun_nieun_siot_makes_nj() {
    let (mut engine, config) = make_3bul390_sun_arae_engine();
    let committed = type_keys(
        &mut engine,
        &config,
        &[KeyCode::J, KeyCode::F, KeyCode::S, KeyCode::S, KeyCode::Q],
    );
    assert!(committed.is_empty(), "unexpected commit '{committed}'");
    assert_eq!(engine.preedit_str(), "앉");
}

#[test]
fn test_sun_arae_rieul_bieup_hieut_makes_lp() {
    let (mut engine, config) = make_3bul390_sun_arae_engine();
    let committed = type_keys(
        &mut engine,
        &config,
        &[KeyCode::J, KeyCode::F, KeyCode::W, KeyCode::Num3, KeyCode::Num1],
    );
    assert!(committed.is_empty(), "unexpected commit '{committed}'");
    assert_eq!(engine.preedit_str(), "앒");
}

#[test]
fn test_sun_arae_nieun_hieut_siot_no_longer_makes_nj() {
    let (mut engine, config) = make_3bul390_sun_arae_engine();
    let committed = type_keys(
        &mut engine,
        &config,
        &[KeyCode::J, KeyCode::F, KeyCode::S, KeyCode::Num1, KeyCode::Q],
    );
    let all = format!("{committed}{}", engine.preedit_str());
    assert!(!all.contains('앉'), "ㄴ+ㅎ+ㅅ must not make ㄵ, got '{all}'");
    assert!(all.starts_with('않'), "expected '않' first, got '{all}'");
}

#[test]
fn test_sun_arae_rieul_hieut_bieup_no_longer_makes_lp() {
    let (mut engine, config) = make_3bul390_sun_arae_engine();
    let committed = type_keys(
        &mut engine,
        &config,
        &[KeyCode::J, KeyCode::F, KeyCode::W, KeyCode::Num1, KeyCode::Num3],
    );
    let all = format!("{committed}{}", engine.preedit_str());
    assert!(!all.contains('앒'), "ㄹ+ㅎ+ㅂ must not make ㄿ, got '{all}'");
    assert!(all.starts_with('앓'), "expected '앓' first, got '{all}'");
}

#[test]
fn test_sun_arae_rieul_hieut_nieun_still_makes_lt() {
    let (mut engine, config) = make_3bul390_sun_arae_engine();
    let committed = type_keys(
        &mut engine,
        &config,
        &[KeyCode::J, KeyCode::F, KeyCode::W, KeyCode::Num1, KeyCode::S],
    );
    assert!(committed.is_empty(), "unexpected commit '{committed}'");
    assert_eq!(engine.preedit_str(), "앑");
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
