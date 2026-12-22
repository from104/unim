//! 한자키 판정 보류와 surrounding 보고

use std::collections::HashMap;
use std::time::Instant;
use crate::replace_verify::ReplaceVerifier;
use crate::service::{
    DeferOutcome, DeferredPopup,
};
use unim::input_engine::{DeferTrigger, InputEngine};
use unim::unim_log;
use super::clock::mono_ms;
use super::rebuild::build_render_state;

/// `CancelHanja` RPC 의 엔진 쪽 처리 — 한자 모드일 때만 정리하고 취소 텍스트를 돌려준다.
///
/// cancel 전에 팝업 진입 당시 preedit 전체를 저장해 즉시 커밋할 수 있도록 반환한다
/// (단어 모드·다음절 preedit 포함). 대상②(선택 영역)는 "" — 커밋 없이 팝업만 닫는다.
/// 한자 모드였으면 빈 문자열이라도 Some 으로 돌려 `HidePopup` 을 보장한다.
///
/// 한자 모드가 아니면 아무것도 건드리지 않는다 — 팝업 서비스의 한자 창 hide 훅이 늦게
/// 보내는 `CancelHanja` 가, 그 사이 열린 이모지 팝업 상태(`popup_state`)까지 지워 Escape 가
/// 앱으로 새던 경합(L3 v1.6 qt5 cursor-exhaust)을 막는다. 이모지 팝업은
/// `CancelEmojiPopup` RPC 가 따로 닫는다.
pub(super) fn cancel_hanja_if_active(engine: &mut InputEngine) -> Option<String> {
    if !engine.is_hanja_mode() {
        return None;
    }
    let t = engine.hanja_cancel_text();
    engine.cancel_hanja();
    if !t.is_empty() {
        engine.mark_surrounding_stale(); // 원문 재커밋 — 문서가 바뀐다
        engine.note_text_committed(); // 낱말 안 앞 글자(홀로 쌍초성 풀어쓰기 판정)
    }
    Some(t)
}

/// pull 경로(`GetHanjaCandidates`)의 한자 변환 시작. 열려 있던 한자 팝업이 이 호출로
/// 닫혔으면(대상③ 후보 소진, I4) true — 서비스가 `HidePopup` 을 내 이어지는 `ProcessKey`
/// 폴백이 팝업(후보 소진이면 이모지)을 열 수 있게 한다. 폴백 `ProcessKey` 가 반드시 이모지를 여는 것은
/// 아니다 — push 컨텍스트면 폴백 쪽도 판정을 보류(`deferred_hanja`)할 수 있다.
pub(super) fn start_hanja_pull(engine: &mut InputEngine) -> bool {
    let was_hanja_mode = engine.is_hanja_mode();
    engine.set_now_ms(mono_ms());
    engine.start_hanja_conversion();
    // pull 경로(`GetHanjaCandidates`)는 응답이 곧 결과라 보류를 서비스에 넘길 수단이 없다. pull 프런트는
    // S 비트를 선언해 Defer 가 나오지 않으므로(push 전용 규칙) 방어로만 두며, 나오면 보류를 취소해
    // 팝업 없음(후보 비어 있음)으로 답한다 — 이어지는 ProcessKey 폴백이 이모지를 연다. (여기서
    // `resume_deferred_hanja` 를 부르면 거절 때 이모지를 직접 열어 폴백과 두 번 열릴 수 있다.)
    // 진짜 보류는 ProcessKey 경로(`deferred_hanja`)만 쓴다.
    engine.cancel_deferred_hanja();
    was_hanja_mode && !engine.is_hanja_mode()
}

/// 판정 보류(R7~R9)를 다시 판정한다 — F2 도착(`Report`)·기한(`Deadline`) 공통.
///
/// 판정이 끝나면 평소 `ProcessKey` 응답이 싣는 것과 같은 팝업 페이로드(`take_popup_action` +
/// `build_render_state`)를 돌려준다. 서비스는 이를 기존 팝업 발행 경로로 내보낸다.
pub(super) fn defer_poll(engine: &mut InputEngine, trigger: DeferTrigger) -> DeferOutcome {
    if engine.deferred_hanja_deadline().is_none() {
        return DeferOutcome::Idle;
    }
    match engine.poll_deferred_hanja(mono_ms(), trigger) {
        None => match engine.deferred_hanja_deadline() {
            Some(deadline_ms) => DeferOutcome::Wait { deadline_ms },
            None => DeferOutcome::Idle,
        },
        Some(_) => DeferOutcome::Resolved(Box::new(DeferredPopup {
            popup_action: engine.take_popup_action(),
            render_state: build_render_state(engine),
        })),
    }
}

/// 서비스 타이머가 깨웠다(`DeferDue`). 기한 전이면(타이머가 일찍 깼거나 보고로 기한이 늦춰짐) 새 기한으로
/// 대기를 이어가라고 답한다. 보류가 없으면(키·포커스·Reset 으로 취소됨) `Idle`.
pub(super) fn defer_due(engine: &mut InputEngine) -> DeferOutcome {
    match engine.deferred_hanja_deadline() {
        None => DeferOutcome::Idle,
        Some(deadline_ms) if deadline_ms > mono_ms() => DeferOutcome::Wait { deadline_ms },
        Some(_) => defer_poll(engine, DeferTrigger::Deadline),
    }
}

/// `SetSurroundingText` 공통 처리 — 교체 검증 관측 + 엔진 반영. 반환: 저장된 글자 수(컨텍스트 없으면 `None`).
pub(super) fn apply_surrounding_text(
    contexts: &mut HashMap<u32, InputEngine>,
    replace_verify: &mut ReplaceVerifier,
    context_id: u32,
    text: String,
    cursor_pos: u32,
    anchor_pos: u32,
) -> Option<usize> {
    // 교체 검증: 발행 뒤 첫 보고를 원래 surrounding 과 비교(관측 전용 — 엔진 저장과 무관).
    if let Some(line) = replace_verify.on_surrounding(context_id, &text, cursor_pos, Instant::now()) {
        unim_log!("ENGINE_WORKER", "{}", line);
    }
    let stored = if let Some(engine) = contexts.get_mut(&context_id) {
        engine.set_now_ms(mono_ms());
        engine.set_surrounding_text(text, cursor_pos, anchor_pos);
        // 비밀번호 필드면 저장 후 0 이 된다. 평문은 남기지 않고 길이만 기록.
        Some(engine.surrounding_text().0.chars().count())
    } else {
        None
    };
    unim_log!(
        "ENGINE_WORKER",
        "[Engine Worker] SetSurroundingText: context_id={}, cursor={}, anchor={}, len={}자, stored={}",
        context_id,
        cursor_pos,
        anchor_pos,
        stored.unwrap_or(0),
        stored.is_some()
    );
    stored
}

/// `SelectHanja` 확정의 채널 결정. 반환 `(결과, 교체 채널 여부)`.
///
/// 교체 페이로드가 없으면 일반 커밋, 있으면 출처로 분기한다 — 대상③(`SurroundingWord`)은
/// `ReplaceSurroundingText`, 대상①은 `AutoTypefixApply` 교체.
pub(super) fn select_hanja_outcome(
    engine: &mut InputEngine,
    index: usize,
) -> (crate::service::SelectHanjaOutcome, bool) {
    use crate::service::{ReplaceSurrounding, SelectHanjaOutcome};
    match engine.select_hanja(index) {
        Some(text) => match engine.take_hanja_replacement() {
            Some(r) if r.source == unim::input_engine::HanjaSource::SurroundingWord => (
                SelectHanjaOutcome::ReplaceSurrounding(ReplaceSurrounding {
                    delete_before: r.delete_chars,
                    delete_after: r.delete_after_chars,
                    commit_text: r.text,
                    expect_text: r.expect_text,
                }),
                true,
            ),
            Some(r) => (
                SelectHanjaOutcome::Replace {
                    delete_chars: r.delete_chars,
                    text: r.text,
                },
                true,
            ),
            None => (SelectHanjaOutcome::Commit(text), false),
        },
        None => (SelectHanjaOutcome::None, false),
    }
}

/// 이 엔진에 팝업(한자·특수문자·이모지)이 열려 있는가 — 컨텍스트 파괴 시 `HidePopup` 판정.
pub(super) fn popup_open(engine: &InputEngine) -> bool {
    engine.is_hanja_mode() || engine.is_special_char_mode() || engine.popup_state().is_some()
}
