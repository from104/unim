//! `popup_change_page` 와 `toggle_hanja_bookmark` 반환값 동작 테스트.
//!
//! Phase 1 (mouse-paginate + flash) 의 엔진 측 회귀 방지:
//! - 마우스 ◀/▶ 페이지 이동의 wrap-around 동작
//! - cursor (`sel_row`, `sel_col`) 보존
//! - 단일 페이지에서 no-op
//! - 즐겨찾기 토글 반환값에 직전 상태(`was_bookmarked`) 포함
//!
//! 한자 사전(`HanjaDictionary`)이 환경 yaml 에 의존하므로, 본 테스트들은
//! 직접 `PopupState` 를 조립해 `popup_state` 만 가진 `InputEngine` 을 만들고
//! `popup_change_page` 를 검증한다 (실제 한자 후보 fetch 경로는 별도 시나리오 테스트).

use super::test_helpers::create_test_engine;
use super::PageDirection;
use crate::popup::PopupState;

/// 테스트용 — `popup_state` 에 직접 한자 `PopupState` 를 주입.
///
/// 한자 사전 fetch 를 우회해 페이지 동작만 검증한다. `n_candidates` 후보를 만들고
/// compact 모드 (페이지 9개씩) 로 시작.
fn make_engine_with_hanja_popup(n_candidates: usize) -> super::InputEngine {
    let mut engine = create_test_engine();
    let candidates: Vec<(String, String)> = (0..n_candidates)
        .map(|i| (format!("漢{i}"), format!("뜻{i}")))
        .collect();
    let popup = PopupState::new_hanja("한", &candidates);
    engine.popup_state = Some(popup);
    engine.candidate_mode.hanja = true;
    engine.hanja_target = "한".to_string();
    engine
}

#[test]
fn popup_change_page_prev_wraps_at_first() {
    // 첫 페이지에서 Prev → 마지막 페이지 (wrap-around).
    let mut engine = make_engine_with_hanja_popup(27);
    let r = engine.popup_change_page(PageDirection::Prev);
    assert_eq!(r, Some(2));
    assert_eq!(engine.popup_state().unwrap().current_page(), 2);
}

#[test]
fn popup_change_page_returns_none_when_single_page() {
    // 5개 → 1 페이지. Next/Prev 모두 no-op (None).
    let mut engine = make_engine_with_hanja_popup(5);
    assert_eq!(engine.popup_change_page(PageDirection::Next), None);
    assert_eq!(engine.popup_change_page(PageDirection::Prev), None);
    assert_eq!(engine.popup_state().unwrap().current_page(), 0);
}

#[test]
fn popup_change_page_returns_none_when_no_popup() {
    let mut engine = create_test_engine();
    assert!(engine.popup_state().is_none());
    assert_eq!(engine.popup_change_page(PageDirection::Next), None);
    assert_eq!(engine.popup_change_page(PageDirection::Prev), None);
}

#[test]
fn popup_change_page_preserves_cursor_row_col_compact() {
    // compact 모드(1열). sel_row 가 페이지 이동 후에도 유지되어야 한다.
    let mut engine = make_engine_with_hanja_popup(27);
    if let Some(state) = engine.popup_state_mut() {
        state.set_navigate_state(0, 5, 0);
    }
    assert_eq!(engine.popup_state().unwrap().sel_row(), 5);

    engine.popup_change_page(PageDirection::Next);
    let state = engine.popup_state().unwrap();
    assert_eq!(state.current_page(), 1);
    // 두 번째 페이지도 9개 → row 5 유지.
    assert_eq!(state.sel_row(), 5);
    assert_eq!(state.sel_col(), 0);
}
