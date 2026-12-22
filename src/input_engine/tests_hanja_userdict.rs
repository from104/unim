//! 한자 사용자 사전(`HANJA_USERDICT_SPEC` §3) 엔진 통합 시험.
//!
//! 사용자 층은 엔진별로 `pin_hanja_user_layer` 로 주입한다 — 전역 override 를 건드리지
//! 않으므로 병렬 시험이 서로 간섭하지 않는다(시험 빌드의 엔진은 기본으로 층이 고정된 빈 값).
//! 사용자 전용 단어 `서기현→徐基鉉` 은 내장 사전에 없다(아래 시험이 전제로 단언한다).

use super::test_helpers::create_test_engine;
use super::{InputEngine, InputResult};
use crate::config::{Config, InputCategory};
use crate::hanja::{HanjaUserDict, HanjaUserIndex};
use crate::keycode::{KeyCode, ModifierState};
use std::sync::Arc;

/// 즐겨찾기를 메모리 전용 빈 저장소로 바꾼 엔진 — 개발자의 실제 즐겨찾기 파일을
/// 읽지도 쓰지도 않는다.
fn fresh_engine() -> InputEngine {
    let mut e = create_test_engine();
    e.hanja_bookmarks = crate::hanja::HanjaBookmarkStore::default();
    e
}

fn user_index(items: &[(&str, &str, Option<&str>)]) -> Arc<HanjaUserIndex> {
    let mut d = HanjaUserDict::default();
    for (h, j, m) in items {
        d.add(h, j, *m).expect("유효한 시험 항목");
    }
    Arc::new(HanjaUserIndex::from_dict(&d))
}

fn type_keys(e: &mut InputEngine, config: &Config, keys: &[KeyCode]) {
    for &k in keys {
        e.press_key(k, ModifierState::default(), config);
    }
}

fn f9(e: &mut InputEngine) -> InputResult {
    e.press_key(KeyCode::F9, ModifierState::default(), &Config::default())
}

// 두벌식: 서=T,J 기=R,L 현=G,U,S
const SEOGIHYEON: [KeyCode; 7] = [
    KeyCode::T,
    KeyCode::J,
    KeyCode::R,
    KeyCode::L,
    KeyCode::G,
    KeyCode::U,
    KeyCode::S,
];

/// 음절 모드로 "서기"(커밋)+"현"(preedit) 을 만든 엔진.
fn recent_word_engine(user: Arc<HanjaUserIndex>) -> (InputEngine, Config) {
    let config = Config::default();
    let mut e = fresh_engine();
    e.pin_hanja_user_layer(user);
    e.set_input_category(InputCategory::Korean);
    e.set_hanja_word_replace_capable(true);
    type_keys(&mut e, &config, &SEOGIHYEON);
    assert_eq!(e.commit_str(), "서기");
    assert_eq!(e.preedit_str(), "현");
    (e, config)
}

fn hanjas(e: &InputEngine) -> Vec<String> {
    e.get_hanja_candidates().into_iter().map(|(h, _)| h).collect()
}

// ── 무회귀: 빈 층은 내장과 동일 ──

// ── 단음절 ──

// ── ① 방금 입력한 어절 ──

#[test]
fn recent_word_user_entry_precedes_builtin_candidates() {
    let probe = fresh_engine();
    assert!(probe.hanja_dict.contains("서기"), "전제: 내장 '서기'");
    let (mut e, _c) = recent_word_engine(user_index(&[("서기현", "徐基鉉", None), ("현", "鉉", None)]));
    f9(&mut e);
    assert_eq!(e.get_hanja_target(), "서기현");
    // 축소: 서기현 → 기현(내장) → 현 : 사용자 鉉 이 맨 앞, 1회만.
    f9(&mut e);
    assert_eq!(e.get_hanja_target(), "기현");
    f9(&mut e);
    assert_eq!(e.get_hanja_target(), "현");
    let got = hanjas(&e);
    assert_eq!(got[0], "鉉");
    assert_eq!(got.iter().filter(|h| *h == "鉉").count(), 1);
}

// ── ② 선택 영역 ──

#[test]
fn selection_builtin_word_user_entry_first_no_dup() {
    let probe = fresh_engine();
    let builtin = probe.hanja_dict.search("대한민국");
    assert_eq!(builtin[0].hanja, "大韓民國");
    let mut e = fresh_engine();
    e.pin_hanja_user_layer(user_index(&[("대한민국", "大韓民國", Some("우리나라")), ("대한민국", "大韓民国", None)]));
    e.set_surrounding_text("대한민국".to_string(), 0, 4);
    f9(&mut e);
    let got = hanjas(&e);
    assert_eq!(got[0], "大韓民國");
    assert_eq!(got[1], "大韓民国");
    assert_eq!(got.iter().filter(|h| *h == "大韓民國").count(), 1);
    assert_eq!(e.get_hanja_candidates()[0].1, "우리나라");
}
