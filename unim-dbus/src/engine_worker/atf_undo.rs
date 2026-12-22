//! `AutoTypeFix` 되돌리기와 롤백 관찰

use std::collections::HashMap;
use std::time::Instant;
use crate::service::EngineResponse;
use unim::auto_typefix::KeystrokeBuffer;
use unim::config::{Config, ContentPurpose, EnglishLayout, KoreanLayout};
use unim::input_engine::InputEngine;
use unim::keycode::{KeyCode, ModifierState};
use unim::typefix_blacklist::Direction;
use unim::unim_log;
use super::word_gate::context_desired_word_mode;

/// Ctrl+Z 되돌리기 전용 상태. `AutoTypeFix` 트리거 직후 생성되며,
/// 다음 이벤트 중 하나로 소멸된다:
/// - Ctrl+Z → 되돌리기 수행 후 제거
/// - 10초 타임아웃 / 포커스 변경 → 제거
pub(super) struct UndoState {
    pub(super) corrected: String,
    pub(super) original: String,
    pub(super) observed_at: Instant,
    /// `corrected` 가 문서에 확정되지 않고 프런트에 **라이브 조합(preedit)** 으로만
    /// 존재하는지 여부. 순방향 word 교정(`replace_composition && Forward`)일 때만 `true`.
    /// `true` 면 되돌리기 시 `delete_surrounding` 대신 엔진 라이브 조합을 폐기해야 한다
    /// (그러지 않으면 조합 이전의 무관한 문서 텍스트를 삭제 — P0 데이터 손실).
    pub(super) corrected_is_live: bool,
}

impl UndoState {
    pub(super) fn is_expired(&self) -> bool {
        self.observed_at.elapsed().as_secs() > 10
    }
}

/// 최근 `AutoTypeFix` 교정 기록. 관찰 창 내에서 사용자가
/// **BS(preedit 삭제 포함) AND 모드 전환**을 모두 수행하면
/// 오탐으로 간주해 blacklist에 tentative로 등록한다.
///
/// 두 이벤트의 순서는 무관(BS→전환, 전환→BS, BS→전환→BS 모두 허용).
/// 각각 단독으로는 정당한 편집/전환일 수 있으므로 AND 게이트로 구분한다.
pub(super) struct RecentCorrection {
    pub(super) ascii: String,
    pub(super) direction: Direction,
    pub(super) korean_layout: KoreanLayout,
    pub(super) english_layout: EnglishLayout,
    pub(super) corrected_at: Instant,
    pub(super) erasure_observed: bool,
    pub(super) mode_switch_observed: bool,
}

/// Ctrl+Z 되돌리기의 삭제 글자 수 — **P0 데이터 손실 가드**([`effective_reverse_delete`] 와 동형).
///
/// 순방향 word(라이브 조합) 교정은 `corrected` 한글 전체가 프런트 preedit 이고 문서
/// 확정분이 0자다(A2). 이때 `corrected` 글자수만큼 `delete_surrounding` 하면 조합 이전의
/// 무관한 문서 텍스트가 삭제된다. 그 외(음절 순방향·역방향)에서는 `corrected` 가 실제
/// 확정문이므로 그 글자 수를 그대로 삭제한다 — 기존 경로와 동일.
pub(super) fn undo_delete_chars(corrected_is_live: bool, corrected: &str) -> u32 {
    if corrected_is_live {
        0
    } else {
        u32::try_from(corrected.chars().count()).unwrap_or(u32::MAX)
    }
}

pub(super) fn atf_active_for_field(atf_enabled: bool, purpose: ContentPurpose) -> bool {
    atf_enabled && !purpose.should_block_hangul()
}

/// Ctrl+Z `AutoTypeFix` 되돌리기 시도.
/// 해당 컨텍스트에 활성 `UndoState`가 있고 키가 Ctrl+Z이면 되돌리기 응답을 반환한다.
/// 그렇지 않으면 None (일반 키 처리 계속).
///
/// 순방향 word 교정의 되돌리기(`corrected_is_live`)는 삭제를 0으로 두고, 데몬 엔진의
/// 라이브 word 조합을 폐기(reset)한다 — 그러지 않으면 (1) `delete_surrounding` 이 조합
/// 이전 문서 텍스트를 삭제하고(P0), (2) 엔진이 `word_buffer` 를 계속 보유해 다음 키 입력에서
/// '유령' preedit 이 되살아난다. `auto_typefix` 페이로드의 3번째 인자 `""` 가 프런트 preedit
/// 표시를 클리어하므로(immodule `on_auto_typefix`) 별도 preedit 시그널은 불필요하다.
#[allow(clippy::too_many_arguments)]
pub(super) fn try_autotypefix_undo(
    undo_states: &mut HashMap<u32, UndoState>,
    keystroke_buffers: &mut HashMap<u32, KeystrokeBuffer>,
    engine: &mut InputEngine,
    config: &Config,
    context_windows: &HashMap<u32, String>,
    context_id: u32,
    key: KeyCode,
    modifier: ModifierState,
) -> Option<EngineResponse> {
    if key != KeyCode::Z || !modifier.control || modifier.shift || modifier.alt {
        return None;
    }
    let obs = undo_states.remove(&context_id)?;
    keystroke_buffers.remove(&context_id);

    let delete_chars = undo_delete_chars(obs.corrected_is_live, &obs.corrected);
    if obs.corrected_is_live {
        // 라이브 word 조합 폐기(유령 preedit 부활 방지). reset 은 accumulate_word 를
        // 보존하므로 카테고리·word 게이트를 명시 재동기한다.
        let current_category = engine.input_category();
        engine.reset();
        engine.set_input_category(current_category);
        let desired = context_desired_word_mode(config, context_windows, context_id);
        engine.set_word_mode(desired);
    }
    unim_log!(
        "ENGINE_WORKER",
        "[Engine Worker] AutoTypeFix 되돌리기: {}자 → {}자 (delete={}, live_composition={})",
        obs.corrected.chars().count(),
        obs.original.chars().count(),
        delete_chars,
        obs.corrected_is_live
    );
    // R10 — 이 키는 `press_key` 를 거치지 않고 문서를 바꾸므로 판정 보류를 여기서 취소한다.
    engine.cancel_deferred_hanja();
    // 문서가 꼬리 밖에서 바뀌었다 — 상용구 꼬리·되돌리기 상태를 버린다.
    engine.snippet_reset();
    Some(EngineResponse {
        consumed: true,
        preedit: None,
        commit: None,
        mode_changed: None,
        popup_action: None,
        auto_typefix: Some((delete_chars, obs.original, String::new())),
        auto_typefix_bytes: None,
        snippet_replace: false,
        render_state: None,
        chord_pending: None,
        atf_toggled: None,
        atf_config_json: None,
        replace_surrounding: None,
        deferred_hanja: None,
    })
}

/// 방향별 rollback 관찰 게이트.
///
/// 롤백이 "관찰 완료"로 간주되기 위한 조건. 실제 blacklist 등록은 이 함수 결과만으로
/// 일어나지 않고, 동일 ASCII의 `AutoTypeFix` **재트리거** 시점에 일어난다 ([`is_retrigger`]).
///
/// - **Forward**: BS **AND** 모드 전환을 모두 관찰.
///   (순방향은 `replay_keys`로 preedit이 살아있어 BS가 IM → engine까지 forward됨.)
/// - **Reverse**: BS **OR** 모드 전환 중 하나만 관찰되어도 충분.
///   역방향은 `clear_preedit=true` 이후 GTK/Qt IM module이 BS를 consume하지 않아
///   `engine_worker`까지 도달하지 않는 구조적 제약이 있으므로, 관찰창 내의 수동
///   모드 전환만으로도 롤백 시도로 간주한다.
pub(super) fn rollback_threshold_met(r: &RecentCorrection) -> bool {
    match r.direction {
        Direction::Forward => r.erasure_observed && r.mode_switch_observed,
        Direction::Reverse => r.erasure_observed || r.mode_switch_observed,
    }
}

/// 영문 모드의 단어 경계 키(순방향 ATF 의 마지막 판정 기회)인가.
///
/// 맨 Space 가 영문 모드에서 소비되고 공백 하나를 확정 버퍼에 남긴 경우만이다. Enter·Tab 은
/// 소비되지 않고 앱으로 그대로 전달되는 키라, 비동기로 도착하는 교정 시그널이 그 키 뒤에 적용돼
/// 삭제가 어긋난다 — 경계로 보지 않는다(종전처럼 버퍼만 비운다). 수식 키(Ctrl/Alt/Super)가 붙은
/// Space 는 단축키라 제외한다.
pub(super) fn is_forward_boundary_key(
    key: KeyCode,
    modifier: ModifierState,
    mode: unim::config::InputCategory,
    consumed: bool,
    commit: Option<&str>,
) -> bool {
    key == KeyCode::Space
        && mode == unim::config::InputCategory::English
        && consumed
        && !modifier.control
        && !modifier.alt
        && !modifier.super_key
        && commit == Some(" ")
}

/// 역방향 `AutoTypeFix`의 최종 삭제 글자 수를 결정한다 — **P0 데이터 손실 가드**.
///
/// word(라이브 조합) 모드에서는 한글 전체가 preedit(문서에 확정된 글자 0자)이므로
/// 코어 `check_reverse`가 `replace_composition = true` 를 산출한다
/// ([`unim::auto_typefix`] reverse.rs). 이때 `real_delete`(트리거 전 키스트로크의
/// 한글 글자 수)를 그대로 프런트에 넘기면 `delete_surrounding(-real_delete)` 가
/// **조합 이전부터 있던 무관한 문서 텍스트를 삭제**해 비가역 데이터 손실을 낸다.
/// word 라이브 조합 치환은 응답 preedit 클리어 + 시그널 `commit_text` 만으로
/// 완결되므로 삭제는 0이어야 한다.
///
/// 음절 모드(`replace_composition = false`)에서는 확정 텍스트가 실존하므로
/// `real_delete` 를 그대로 반환한다 — 기존 경로와 바이트 동일.
pub(super) fn effective_reverse_delete(replace_composition: bool, real_delete: u32) -> u32 {
    if replace_composition {
        0
    } else {
        real_delete
    }
}

/// 현재 시도가 "재트리거" 인지 판정하며, 매칭 항목의 레이아웃을 반환한다.
///
/// 관찰창 내 `RecentCorrection` 중 **동일 ASCII + 동일 방향**으로
/// [`rollback_threshold_met`] 이 `true` 인 항목이 있으면 `Some((kl, el))`.
/// 반환된 레이아웃은 사용자가 실제로 타이핑한 당시의 레이아웃이며, blacklist
/// 등록에 그대로 사용된다.
///
/// 재트리거 판정이 나면 2차 `AutoTypeFix`를 억제(None)하고 해당 ASCII를
/// blacklist tentative로 등록한다 — 즉 "롤백 관찰 + 같은 단어 재입력"만이
/// 등록 조건. 롤백 관찰 자체는 플래그로만 남아 있어, 재입력이 없으면
/// `observation_timeout` 이후 자연 만료되어 오탐이 남지 않는다.
pub(super) fn find_retrigger_layouts(
    recent: &[RecentCorrection],
    ascii: &str,
    direction: Direction,
) -> Option<(unim::config::KoreanLayout, unim::config::EnglishLayout)> {
    recent
        .iter()
        .find(|r| r.direction == direction && r.ascii == ascii && rollback_threshold_met(r))
        .map(|r| (r.korean_layout.clone(), r.english_layout.clone()))
}

/// BS / 모드 전환 관찰을 `RecentCorrection` 플래그에 반영한다. 순서 무관.
///
/// 등록은 여기서 하지 않는다 — `find_retrigger_layouts` 기반 재트리거 감지 시점까지 연기된다.
pub(super) fn observe_rollback_event(
    recent_corrections: &mut HashMap<u32, Vec<RecentCorrection>>,
    context_id: u32,
    erasure: bool,
    switch: bool,
) {
    let Some(list) = recent_corrections.get_mut(&context_id) else {
        return;
    };
    for r in list.iter_mut() {
        if erasure {
            r.erasure_observed = true;
        }
        if switch {
            r.mode_switch_observed = true;
        }
    }
}
