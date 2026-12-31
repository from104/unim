//! `AutoTypeFix` 되돌리기와 롤백 관찰

use std::collections::HashMap;
use std::time::{Duration, Instant};
use crate::service::EngineResponse;
use unim::config::{ContentPurpose, EnglishLayout, KoreanLayout};
use unim::input_engine::InputEngine;
use unim::keycode::{KeyCode, ModifierState};
use unim::typefix_blacklist::Direction;
use unim::unim_log;
use super::WorkerState;
use super::snippet_host::is_wayland_context;

/// Ctrl+Z 되돌리기 전용 상태. `AutoTypeFix` 가 교정한 직후 만들어지고, 수식키가 아닌 다음 키·
/// 포커스 변경·앱 안 클릭·10초 경과 중 하나로 사라진다.
pub(super) struct UndoState {
    /// 교정이 문서에 확정한 글. 되돌리기가 지우는 것은 이만큼이다.
    pub(super) committed: String,
    /// 교정 뒤 조합(preedit)으로 떠 있는 글. 순방향은 마지막 음절(단어 모드는 단어 전체)이다.
    /// 문서에 없는 글이라 지울 글자 수에 넣으면 교정 앞의 글까지 지운다.
    pub(super) live: String,
    /// 교정 전에 화면에 있던 글.
    pub(super) original: String,
    pub(super) observed_at: Instant,
}

/// 교정 직후의 Reset 은 프런트가 교체를 마치며 스스로 보낸 것일 수 있다(XIM). 이보다 늦은 Reset 은
/// 사용자가 캐럿을 옮긴 것으로 본다.
pub(super) const SELF_RESET_WINDOW: Duration = Duration::from_millis(400);

impl UndoState {
    pub(super) fn is_expired(&self) -> bool {
        self.observed_at.elapsed().as_secs() > 10
    }

    /// Reset 을 받은 뒤에는 되돌릴 수 없는가.
    pub(super) fn ends_on_reset(&self) -> bool {
        self.observed_at.elapsed() > SELF_RESET_WINDOW
    }

    /// 화면이 교정 직후 그대로인가. 아니면 글자 수만 믿고 지우다 엉뚱한 글을 지운다.
    ///
    /// 커서 앞 글을 알려 주지 않는 앱(터미널 등)은 문서를 볼 수 없으므로 조합만 견준다.
    fn still_on_screen(&self, engine: &InputEngine) -> Result<(), &'static str> {
        if engine.preedit_str() != self.live {
            return Err("preedit");
        }
        let (text, cursor, anchor) = engine.surrounding_text();
        if text.is_empty() {
            return Ok(());
        }
        if engine.surrounding_stale() {
            return Err("stale");
        }
        if cursor != anchor {
            return Err("selection");
        }
        let before: String = text.chars().take(cursor as usize).collect();
        // 조합 글을 주변 글에 넣어 알리는 앱(LibreOffice 등)도 있다.
        let same = before.ends_with(&self.committed)
            || before.strip_suffix(self.live.as_str()).is_some_and(|b| b.ends_with(&self.committed));
        if same { Ok(()) } else { Err("mismatch") }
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

pub(super) fn atf_active_for_field(atf_enabled: bool, purpose: ContentPurpose) -> bool {
    atf_enabled && !purpose.should_block_hangul()
}

/// 되돌리기 키(맨 Ctrl+Z)인가.
fn is_undo_key(key: KeyCode, modifier: ModifierState) -> bool {
    key == KeyCode::Z && modifier.control && !modifier.shift && !modifier.alt && !modifier.super_key
}

impl WorkerState {
    /// Ctrl+Z: 방금 한 교정을 되돌리는 응답을 만든다. 되돌릴 교정이 없거나 화면이 교정 직후와
    /// 다르면 `None` — 키는 평소처럼 앱의 실행 취소로 간다.
    ///
    /// 응답은 교정과 같은 교체 채널을 쓴다. 떠 있던 조합은 교체의 빈 preedit 이 지우므로 엔진
    /// 조합도 버린다. 남기면 다음 키에 되살아난다.
    pub(super) fn try_autotypefix_undo(
        &mut self,
        engine: &mut InputEngine,
        context_id: u32,
        key: KeyCode,
        modifier: ModifierState,
    ) -> Option<EngineResponse> {
        if !is_undo_key(key, modifier) {
            return None;
        }
        let undo = self.undo_states.remove(&context_id)?;
        if let Err(reason) = undo.still_on_screen(engine) {
            unim_log!(
                "ENGINE_WORKER",
                "[Engine Worker] AutoTypeFix 되돌리기 안 함: reason={} → 앱에 전달",
                reason
            );
            return None;
        }
        self.keystroke_buffers.remove(&context_id);
        self.reset_engine_for_fix(engine, context_id);
        // 되살린 글이 공백 없이 커서 앞에 놓인다(홀로 쌍초성 풀어쓰기 판정).
        if !undo.original.ends_with(char::is_whitespace) {
            engine.note_text_committed();
        }
        // 이 키는 `press_key` 를 거치지 않고 문서를 바꾼다.
        engine.mark_surrounding_stale();
        engine.snippet_reset_after(&undo.original);

        let delete_chars = u32::try_from(undo.committed.chars().count()).unwrap_or(u32::MAX);
        // 순수 Wayland 는 바이트 수로 지운다. 확정문만 보고 추정하면 `안녕 ` 처럼 섞인 글에서 어긋난다.
        let bytes = is_wayland_context(&self.context_frontends, &self.context_windows, context_id)
            .then(|| u32::try_from(undo.committed.len()).unwrap_or(u32::MAX));
        unim_log!(
            "ENGINE_WORKER",
            "[Engine Worker] AutoTypeFix 되돌리기: delete={}, live={}자 → {}자",
            delete_chars,
            undo.live.chars().count(),
            undo.original.chars().count()
        );
        Some(EngineResponse {
            consumed: true,
            auto_typefix: Some((delete_chars, undo.original, String::new())),
            auto_typefix_bytes: bytes,
            ..Default::default()
        })
    }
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
