//! 모드 전환·포커스·비밀번호 칸 알림

use std::time::Instant;
use tokio::sync::mpsc;
use crate::notify_task::{build_notify_outs, detect_auto_lang, NotifyOut};
use unim::config::{Config, ContentPurpose};
use unim::notify::{Lang, NotifyEvent, NotifyGate};
use unim::unim_log;

/// 상황 알림 발송 허브 (`NOTIFY_SPEC` §3.2) — 워커 스레드가 단독 소유한다.
///
/// 게이트(`NotifyGate`)와 알림 채널 송신 측을 묶는다. 이벤트는 요청 처리 중 지역 `Vec` 에
/// 모았다가 `dispatch` 로 **정확히 1회** 심사한다(규칙 6 — ATF 교정이 통과하면 같은 묶음의
/// ATF 유발 `mode_changed` 제거). 채널은 `try_send` 라 키 경로를 막지 않는다.
pub(super) struct NotifyHub {
    pub(super) tx: mpsc::Sender<NotifyOut>,
    pub(super) gate: NotifyGate,
    /// `notify.language=auto` 일 때 쓸 로케일 판정 (워커 시작 시 env 에서 1회)
    pub(super) auto_lang: Lang,
}

impl NotifyHub {
    pub(super) fn new(tx: mpsc::Sender<NotifyOut>) -> Self {
        Self {
            tx,
            gate: NotifyGate::new(),
            auto_lang: detect_auto_lang(),
        }
    }

    /// 이벤트 묶음을 심사해 통과분을 알림 채널로 보낸다. 가득 차면 폐기(kind 만 로그).
    pub(super) fn dispatch(&mut self, evs: Vec<NotifyEvent>, purpose: ContentPurpose, config: &Config) {
        if evs.is_empty() {
            return;
        }
        let outs = build_notify_outs(
            &mut self.gate,
            evs,
            purpose,
            &config.engine.notify,
            self.auto_lang,
            Instant::now(),
        );
        for out in outs {
            let kind = out.kind;
            if self.tx.try_send(out).is_err() {
                // title/body 는 남기지 않는다(§2.3).
                unim_log!(
                    "ENGINE_WORKER",
                    "[Engine Worker] 알림 채널 가득 참/닫힘 — 폐기: kind={}",
                    kind
                );
            }
        }
    }

    /// 포커스가 다른 컨텍스트로 옮겨 온 직후 호출: 비밀번호 진입/이탈 알림.
    ///
    /// GTK 처럼 위젯마다 IM 컨텍스트를 갖는 툴킷은 포커스 없는 위젯의 목적(예: 아직 포커스를
    /// 못 받은 비밀번호 칸)도 `SetContentType` 으로 미리 보낸다 — 그 전이는 사용자가 그 칸에
    /// 들어온 것이 아니므로 [`Self::on_content_type_unfocused`] 가 알림을 만들지 않고, 실제
    /// 진입은 여기서 이전 포커스 컨텍스트와의 차단 상태 비교로 잡는다.
    pub(super) fn on_focus_change(
        &mut self,
        config: &Config,
        prev: Option<(u32, ContentPurpose)>,
        new_id: u32,
        new: ContentPurpose,
    ) {
        if let Some(ev) =
            focus_transition_event(prev, new_id, new, config.engine.auto_typefix.enabled)
        {
            self.dispatch(vec![ev], new, config);
        }
    }

    /// 포커스가 없는 컨텍스트의 목적 변경: 규칙 2 리셋만 하고 알림은 만들지 않는다.
    pub(super) fn on_content_type_unfocused(
        &mut self,
        context_id: u32,
        prev: Option<ContentPurpose>,
        new: Option<ContentPurpose>,
    ) {
        if prev.is_some() && new.is_some() && prev != new {
            self.gate.on_purpose_change(context_id);
        }
    }

    /// 필드 목적이 바뀐 직후 호출: 규칙 2 리셋 + 비밀번호 진입/이탈 알림.
    ///
    /// `prev`/`new` 는 `apply_content_type` 호출 **전·후** 의 엔진 목적(컨텍스트 없으면 None).
    /// 엔진 재생성 경로(`reset_engine_and_capture_commit`)는 이 함수를 거치지 않으므로
    /// 전이를 만들지 않는다.
    pub(super) fn on_content_type(
        &mut self,
        config: &Config,
        context_id: u32,
        prev: Option<ContentPurpose>,
        new: Option<ContentPurpose>,
    ) {
        let (Some(prev), Some(new)) = (prev, new) else {
            return;
        };
        if prev != new {
            self.gate.on_purpose_change(context_id);
        }
        if let Some(ev) = purpose_transition_event(
            prev,
            new,
            context_id,
            config.engine.auto_typefix.enabled,
        ) {
            self.dispatch(vec![ev], new, config);
        }
    }
}

/// 포커스 이동에 따른 비밀번호 진입/이탈 알림 이벤트 (`NOTIFY_SPEC` §2.1·§2.2-4).
///
/// 비차단→차단이면 새 컨텍스트의 `password_enter`, 차단→비차단이면 **떠난 컨텍스트**의
/// `password_leave`(게이트의 진입 기록이 그 컨텍스트 키이므로). 이전 포커스가 없으면 비차단으로 본다.
pub(super) fn focus_transition_event(
    prev: Option<(u32, ContentPurpose)>,
    new_id: u32,
    new: ContentPurpose,
    atf_on: bool,
) -> Option<NotifyEvent> {
    let prev_block = prev.is_some_and(|(_, p)| p.should_block_hangul());
    match (prev_block, new.should_block_hangul()) {
        (false, true) => Some(NotifyEvent::password_enter(new_id, atf_on)),
        (true, false) => prev.map(|(id, _)| NotifyEvent::password_leave(id)),
        _ => None,
    }
}

/// 필드 목적 전이 → 알림 이벤트 (`password_enter`: 비차단→차단, `password_leave`: 차단→비차단).
/// 차단 상태(`should_block_hangul`)가 그대로면 None.
pub(super) fn purpose_transition_event(
    prev: ContentPurpose,
    new: ContentPurpose,
    context_id: u32,
    atf_on: bool,
) -> Option<NotifyEvent> {
    match (prev.should_block_hangul(), new.should_block_hangul()) {
        (false, true) => Some(NotifyEvent::password_enter(context_id, atf_on)),
        (true, false) => Some(NotifyEvent::password_leave(context_id)),
        _ => None,
    }
}
