//! input-method-unstable-v1 (KWin) Dispatch
//!
//! KWin 은 input-method-v2 를 내놓지 않고 v1 만 지원한다. v1 global 은 KWin 이
//! 「가상 키보드」 설정(kwinrc `[Wayland] InputMethod=`)으로 직접 띄운 프로세스에만
//! 보인다. 그래서 KDE 에서는 `unim-wayland` 가 KWin 의 자식으로 떠야 한다
//! (`io.github.from104.unim.Wayland.desktop`).
//!
//! 흐름:
//!   1. activate(context) → 컨텍스트 보관, grab_keyboard, FocusIn
//!   2. 잡은 wl_keyboard 의 key → 엔진 → commit_string/preedit_string
//!   3. 미소비 키 → context.key 로 앱에 돌려준다 (virtual keyboard 불필요)
//!   4. deactivate(context) → 조합 확정·정리 후 컨텍스트 destroy
//!
//! v1 은 v2 와 달리 더블버퍼가 없다. commit_string·preedit_string 은 마지막
//! commit_state 의 serial 을 싣고 즉시 적용되며, content_type·surrounding_text 도 받는
//! 즉시 엔진에 넘긴다. 되돌리는 key·modifiers 에는 잡은 wl_keyboard 이벤트의 serial 을 싣는다.

use unim::unim_log;
use wayland_client::{
    event_created_child,
    protocol::wl_keyboard::{self, WlKeyboard},
    Connection, Dispatch, Proxy, QueueHandle,
};
use wayland_protocols::wp::input_method::zv1::client::{
    zwp_input_method_context_v1::{self, ZwpInputMethodContextV1},
    zwp_input_method_v1::{self, ZwpInputMethodV1},
};

use crate::repeat::RepeatInfo;
use crate::state::AppState;

/// v1 에서 잡은 키보드는 버전 1 이라 repeat_info 가 오지 않는다. 조합 중
/// BackSpace 를 누르고 있을 때도 반복되도록 일반적인 기본값을 쓴다.
const V1_DEFAULT_REPEAT: RepeatInfo = RepeatInfo {
    rate: 25,
    delay: 600,
};

impl AppState {
    /// 현재 v1 컨텍스트를 정리한다(엔진 조합 정리 → 키보드·컨텍스트 해제).
    ///
    /// 조합 중 글자의 확정은 KWin 이 맡는다: preedit_string 의 commit 인자에 조합 글자를
    /// 실어 두면 KWin 이 비활성화 때 그 글자를 앱에 넣는다. deactivate 뒤에 보내는
    /// commit_string 은 KWin 이 버리거나, 그사이 포커스를 받은 **다른 앱**으로 보낼 수
    /// 있다(격리 KWin 실측). 그래서 컨텍스트를 먼저 떼어 낸 뒤 엔진만 정리한다 —
    /// `im_*` 헬퍼는 컨텍스트가 없으면 아무 요청도 보내지 않는다.
    fn v1_drop_context(&mut self) {
        let Some(ctx) = self.v1_ctx.take() else {
            return;
        };
        if self.current_active {
            self.on_deactivate();
        }
        // 잡은 키보드는 버전 1 이라 release 요청(v3+)이 없다. 컨텍스트 destroy 로 함께 풀린다.
        self.v1_keyboard = None;
        ctx.destroy();
        self.v1_serial = 0;
        self.v1_key_serial = 0;
    }
}

impl Dispatch<ZwpInputMethodV1, ()> for AppState {
    fn event(
        state: &mut Self,
        _proxy: &ZwpInputMethodV1,
        event: zwp_input_method_v1::Event,
        _data: &(),
        _conn: &Connection,
        qh: &QueueHandle<Self>,
    ) {
        match event {
            zwp_input_method_v1::Event::Activate { id } => {
                unim_log!("WAYLAND", "v1 Activate");
                // 이전 컨텍스트가 남아 있으면(deactivate 누락) 먼저 정리한다.
                state.v1_drop_context();

                let keyboard = id.grab_keyboard(qh, ());
                state.v1_ctx = Some(id);
                state.v1_keyboard = Some(keyboard);
                state.v1_serial = 0;
                state.v1_key_serial = 0;
                if state.repeat_info.is_none() {
                    state.repeat_info = Some(V1_DEFAULT_REPEAT);
                }
                state.on_activate();
                state.v1_after_activate();
            }
            zwp_input_method_v1::Event::Deactivate { context } => {
                let is_current = state
                    .v1_ctx
                    .as_ref()
                    .map(|c| c.id() == context.id())
                    .unwrap_or(false);
                unim_log!("WAYLAND", "v1 Deactivate (current={})", is_current);
                if is_current {
                    state.v1_drop_context();
                } else if context.is_alive() {
                    // Activate 가 먼저 와서 이미 destroy 한 컨텍스트면 다시 부르지 않는다.
                    context.destroy();
                }
            }
            _ => {}
        }
    }

    event_created_child!(AppState, ZwpInputMethodV1, [
        zwp_input_method_v1::EVT_ACTIVATE_OPCODE => (ZwpInputMethodContextV1, ()),
    ]);
}

impl Dispatch<ZwpInputMethodContextV1, ()> for AppState {
    fn event(
        state: &mut Self,
        proxy: &ZwpInputMethodContextV1,
        event: zwp_input_method_context_v1::Event,
        _data: &(),
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
    ) {
        // 이미 버린 컨텍스트에서 늦게 도착한 이벤트는 무시한다.
        let is_current = state
            .v1_ctx
            .as_ref()
            .map(|c| c.id() == proxy.id())
            .unwrap_or(false);
        if !is_current {
            return;
        }
        match event {
            zwp_input_method_context_v1::Event::SurroundingText {
                text,
                cursor,
                anchor,
            } => {
                state.v1_surrounding(text, cursor, anchor);
            }
            zwp_input_method_context_v1::Event::Reset => {
                unim_log!("WAYLAND", "v1 Reset");
                state.on_reset();
            }
            zwp_input_method_context_v1::Event::ContentType { purpose, .. } => {
                state.v1_content_type(purpose);
            }
            zwp_input_method_context_v1::Event::CommitState { serial } => {
                state.v1_serial = serial;
            }
            _ => {}
        }
    }
}

impl Dispatch<WlKeyboard, ()> for AppState {
    fn event(
        state: &mut Self,
        proxy: &WlKeyboard,
        event: wl_keyboard::Event,
        _data: &(),
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
    ) {
        // v1 키보드는 release 가 없어, 버린 컨텍스트의 키보드 이벤트가 늦게 올 수 있다.
        // 지금 잡고 있는 키보드의 이벤트만 처리한다.
        let is_current = state
            .v1_keyboard
            .as_ref()
            .map(|k| k.id() == proxy.id())
            .unwrap_or(false);
        if !is_current {
            return;
        }
        match event {
            wl_keyboard::Event::Keymap { format, fd, size } => {
                state.on_keymap(format, fd, size);
            }
            wl_keyboard::Event::Key {
                serial,
                time,
                key,
                state: key_state,
            } => {
                state.v1_key_serial = serial;
                state.on_key(time, key, key_state);
            }
            wl_keyboard::Event::Modifiers {
                serial,
                mods_depressed,
                mods_latched,
                mods_locked,
                group,
            } => {
                state.v1_key_serial = serial;
                state.on_modifiers(mods_depressed, mods_latched, mods_locked, group);
            }
            wl_keyboard::Event::RepeatInfo { rate, delay } => {
                state.on_repeat_info(rate, delay);
            }
            _ => {}
        }
    }
}
