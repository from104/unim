//! Wayland 입력기 상태 관리 및 Dispatch 구현
//!
//! input-method-v2 프로토콜의 모든 이벤트를 처리합니다.
//! kime 한국어 IME의 state.rs를 참조하여 UNIM `DBus` 모델에 맞게 구현했습니다.
//!
//! 핵심 프로토콜 흐름:
//!   1. compositor → activate → done: 입력 활성화, `grab_active=true`
//!   2. `keyboard_grab` → key: 키 이벤트 수신 → `DBus`로 처리
//!   3. 소비된 키: `im.commit_string/set_preedit_string` + im.commit(serial)
//!   4. 미소비 키: `virtual_keyboard.key()`로 포워딩
//!   5. 키 반복: timerfd 기반 delay → interval 타이머로 재처리
//!
//! `KWin` 은 input-method-v2 를 지원하지 않고 input-method-v1 만 지원한다(KWin 6.6.7 실측).
//! v1 은 `v1.rs` 의 Dispatch 가 같은 상태 기계(`on_activate/on_deactivate/on_key`…)를
//! 부른다. 프로토콜별 요청은 `im_*` 헬퍼가 갈라 보낸다.

use std::os::fd::AsFd;
use std::sync::mpsc as std_mpsc;
use tokio::sync::mpsc;
use unim::hangul::HangulCharExt;
use unim::keycode::{UNIM_KEY_REPEAT_MASK, UNIM_REPEAT_AWARE_MASK};
use unim::unim_log;
use wayland_client::{
    globals::GlobalListContents,
    protocol::{
        wl_keyboard::{KeyState, KeymapFormat, WlKeyboard},
        wl_registry::WlRegistry,
        wl_seat::{self, WlSeat},
    },
    Connection, Dispatch, QueueHandle, WEnum,
};
use wayland_protocols::wp::input_method::zv1::client::{
    zwp_input_method_context_v1::ZwpInputMethodContextV1, zwp_input_method_v1::ZwpInputMethodV1,
};
use wayland_protocols::wp::text_input::zv3::client::zwp_text_input_v3::ContentPurpose as WlContentPurpose;
use wayland_protocols_misc::zwp_input_method_v2::client::{
    zwp_input_method_keyboard_grab_v2::{self, ZwpInputMethodKeyboardGrabV2},
    zwp_input_method_manager_v2::ZwpInputMethodManagerV2,
    zwp_input_method_v2::{self, ZwpInputMethodV2},
};
use wayland_protocols_misc::zwp_virtual_keyboard_v1::client::{
    zwp_virtual_keyboard_manager_v1::ZwpVirtualKeyboardManagerV1,
    zwp_virtual_keyboard_v1::ZwpVirtualKeyboardV1,
};

use crate::dbus_client::{DbusRequest, DbusResponse, PopupEvent};
use crate::keymap::KeymapHandler;
use crate::repeat::{PressState, RepeatInfo, RepeatTimer};

/// text-input-v1 `preedit_style` 의 underline 값.
const V1_PREEDIT_STYLE_UNDERLINE: u32 = 5;

/// Wayland 애플리케이션 전체 상태
/// `commit_tail` 상한(글자). 교체가 지우는 글자는 한 낱말 안이라 이 정도면 넉넉하다.
const COMMIT_TAIL_MAX: usize = 64;

/// 교체가 예상되는 응답 뒤 `AutoTypeFix` 시그널을 기다리는 상한.
const REPLACE_SIGNAL_WAIT: std::time::Duration = std::time::Duration::from_millis(20);

/// `tail` 끝 `chars` 글자의 UTF-8 바이트 수를 돌려주고 그만큼 뗀다. 꼬리가 모자라면
/// (지울 글자 일부가 우리 확정문이 아님) `None` 이고 꼬리를 비운다.
/// 앱으로 넘긴 키가 커서 앞 글을 바꿀 수 있는가(확정 꼬리를 버려야 하는가). 키 뗌과 수식키
/// 단독은 글을 바꾸지 않는다 — 이들까지 꼬리를 버리면 보통 속도로 칠 때 앞 키의 뗌이 꼬리를
/// 지워 교체 바이트 수가 늘 휴리스틱으로 떨어진다.
fn forward_changes_text(key: u32, state: u32) -> bool {
    const MODIFIERS: [u32; 9] = [29, 42, 54, 56, 58, 97, 100, 125, 126];
    state == KeyState::Pressed as u32 && !MODIFIERS.contains(&key)
}

fn take_tail_bytes(tail: &mut String, chars: u32) -> Option<u32> {
    let n = tail.chars().count();
    let chars = chars as usize;
    if chars == 0 || chars > n {
        tail.clear();
        return None;
    }
    let cut = tail.char_indices().nth(n - chars).map_or(0, |(i, _)| i);
    let bytes = u32::try_from(tail.len() - cut).unwrap_or(u32::MAX);
    tail.truncate(cut);
    Some(bytes)
}

/// 입력 방식 활성화 상태. Activate·Deactivate 는 쌓아 두었다가 Done 에서 `current` 로 반영한다.
#[derive(Debug, Default)]
pub(crate) struct Activation {
    /// 이번 사이클에 Activate 를 받았다.
    pending_activate: bool,
    /// 이번 사이클에 Deactivate 를 받았다.
    pending_deactivate: bool,
    /// 지금 활성 상태다.
    pub(crate) current: bool,
}

/// 키보드 grab 상태.
#[derive(Debug, Default)]
struct GrabState {
    /// 키를 잡고 있다(활성 상태).
    active: bool,
    /// grab 한 키보드의 keymap 을 받아 xkb 를 준비했다.
    keymap_init: bool,
}

pub struct AppState {
    // Wayland 글로벌 오브젝트
    pub seat: Option<WlSeat>,
    pub im_manager: Option<ZwpInputMethodManagerV2>,
    pub vk_manager: Option<ZwpVirtualKeyboardManagerV1>,

    // 프로토콜 오브젝트
    pub input_method: Option<ZwpInputMethodV2>,
    pub keyboard_grab: Option<ZwpInputMethodKeyboardGrabV2>,
    pub virtual_keyboard: Option<ZwpVirtualKeyboardV1>,

    // input-method-v1 (KWin). v2 와 동시에 쓰이지 않는다.
    pub im_v1: Option<ZwpInputMethodV1>,
    /// 활성 컨텍스트. activate 로 생기고 deactivate 에서 destroy 한다.
    pub(crate) v1_ctx: Option<ZwpInputMethodContextV1>,
    /// 컨텍스트에서 grab 한 키보드. 컨텍스트와 수명이 같다.
    pub(crate) v1_keyboard: Option<WlKeyboard>,
    /// 마지막 `commit_state` 의 serial. v1 `commit_string·preedit_string` 이 이 값을 싣는다.
    pub(crate) v1_serial: u32,
    /// v1: 잡은 `wl_keyboard` 의 마지막 key·modifiers 이벤트 serial (key·modifiers 되돌림용)
    pub(crate) v1_key_serial: u32,

    // 입력 방식 상태 (더블버퍼)
    serial: u32,
    /// 활성화 상태(더블버퍼: Activate·Deactivate 는 Done 에서 반영).
    pub(crate) activation: Activation,
    /// 키보드 grab 상태.
    grab: GrabState,
    /// 이번 더블버퍼 사이클에 수신한 `ContentType` 목적(UNIM `ContentPurpose` u32).
    ///
    /// text-input-v3 는 `content_type` 을 필드 목적이 기본이 아닐 때만 보낸다. 즉시
    /// 송신하면 (a) `FocusIn` 보다 먼저 도달할 수 있고, (b) 비번 필드→목적 미송신 앱으로
    /// 이동 시 Password 가 잔존한다. 그래서 이벤트는 여기 보관하고 Done(활성화 커밋)에서
    /// `FocusIn` 뒤에 송신하되, 사이클에 `ContentType` 이 없었으면 Normal 을 명시 송신해
    /// 잔존을 차단한다(fail-safe). 각 Done 에서 `take` 로 소비된다.
    pending_content_purpose: Option<u32>,
    /// 엔진에 마지막으로 보낸 입력 목적. 비밀번호·PIN 칸이면 surrounding 을 비워 보낸다.
    sent_content_purpose: u32,
    /// 이번 더블버퍼 사이클에 받은 `surrounding_text` 원본(텍스트, 커서, 앵커).
    ///
    /// 프로토콜상 이 값도 더블버퍼라 `done` 전까지는 확정이 아니다(중간 값을 보내면
    /// 엔진이 앱 문서와 어긋난 스냅샷으로 접두 검증·선택 판정을 한다). 그래서
    /// 이벤트에서는 보관만 하고 Done 에서 문자 오프셋으로 바꿔 송신한다.
    /// 오프셋 단위는 **바이트**(엔진 계약은 문자 단위 → Done 에서 변환).
    pending_surrounding: Option<(String, u32, u32)>,
    /// 이 활성화 구간에서 `surrounding_text` 를 한 번이라도 받았는가.
    ///
    /// 프로토콜은 "첫 `done` 이전에 이 이벤트가 오지 않으면 텍스트 입력이 기능을
    /// 지원하지 않는 것으로 봐도 된다" 고 규정한다. 미지원 앱에서는 엔진이 지울
    /// 접두를 대조할 방법이 없어 한자 단어 교체가 무관 텍스트를 지울 수 있으므로,
    /// 활성화 커밋에서 빈 값 마커를 보내 엔진이 단음절 변환으로 퇴화하게 한다
    /// (`HANJA_WORD_SPEC` §0 Q9(b)).
    saw_surrounding: bool,

    // 키 처리
    keymap_handler: KeymapHandler,
    last_preedit: String,

    // 키 반복
    pub repeat_timer: RepeatTimer,
    pub(crate) repeat_info: Option<RepeatInfo>,
    press_state: PressState,

    // DBus 통신
    dbus_tx: mpsc::Sender<DbusRequest>,
    context_path: String,
    /// 데몬 신호 수신단(`attach_popup_rx` 로 연결). 키 처리 전후에도 이 큐를 비워 순서를 맞춘다.
    popup_rx: Option<std_mpsc::Receiver<PopupEvent>>,
    /// v1 에서 마지막으로 엔진에 보낸 목적·surrounding. `KWin` 은 키마다 같은 값을
    /// 두세 번씩 보내므로 같은 값은 다시 보내지 않는다. 활성화·비활성화 때 비운다.
    v1_sent_purpose: Option<u32>,
    v1_sent_surrounding: Option<(String, u32, u32)>,
    /// 이 활성화 구간에서 우리가 확정한 글의 꼬리(최대 `COMMIT_TAIL_MAX` 자). 교체 시그널이
    /// 지울 글자가 모두 여기 있으면 그 바이트 수를 정확히 안다(한→한 교체: 모음 끌어오기).
    /// 앱으로 넘긴 키·리셋·비활성화 뒤에는 커서 앞 글이 우리 것이 아닐 수 있어 비운다.
    commit_tail: std::cell::RefCell<String>,

    // 종료 플래그
    pub should_exit: bool,
}

impl AppState {
    pub fn new(dbus_tx: mpsc::Sender<DbusRequest>) -> Self {
        // DBus 컨텍스트 생성
        let context_path = create_dbus_context(&dbus_tx);

        Self {
            seat: None,
            im_manager: None,
            vk_manager: None,
            input_method: None,
            keyboard_grab: None,
            virtual_keyboard: None,
            im_v1: None,
            v1_ctx: None,
            v1_keyboard: None,
            v1_serial: 0,
            v1_key_serial: 0,
            serial: 0,
            activation: Activation::default(),
            grab: GrabState::default(),
            pending_content_purpose: None,
            sent_content_purpose: unim::config::ContentPurpose::Normal as u32,
            pending_surrounding: None,
            saw_surrounding: false,
            keymap_handler: KeymapHandler::new(),
            last_preedit: String::new(),
            repeat_timer: RepeatTimer::new(),
            repeat_info: None,
            press_state: PressState::NotPressing,

            dbus_tx,
            context_path,
            popup_rx: None,
            v1_sent_purpose: None,
            v1_sent_surrounding: None,
            commit_tail: std::cell::RefCell::new(String::new()),
            should_exit: false,
        }
    }

    /// 입력 방식 셋업: `input_method` + `keyboard_grab` + `virtual_keyboard` 생성
    pub fn setup(&mut self, qh: &QueueHandle<Self>) -> bool {
        let (Some(seat), Some(im_manager)) = (&self.seat, &self.im_manager) else {
            unim_log!("WAYLAND", "seat 또는 im_manager가 없습니다");
            return false;
        };

        // input_method 생성
        let im = im_manager.get_input_method(seat, qh, ());
        unim_log!("WAYLAND", "zwp_input_method_v2 생성");

        // keyboard grab 시작
        let grab = im.grab_keyboard(qh, ());
        unim_log!("WAYLAND", "keyboard_grab 시작");

        // virtual keyboard 생성 (옵션)
        if let Some(ref vk_manager) = self.vk_manager {
            let vk = vk_manager.create_virtual_keyboard(seat, qh, ());
            unim_log!("WAYLAND", "virtual_keyboard 생성");
            self.virtual_keyboard = Some(vk);
        } else {
            unim_log!(
                "WAYLAND",
                "virtual_keyboard_manager 없음 - 키 바이패스 불가"
            );
        }

        self.input_method = Some(im);
        self.keyboard_grab = Some(grab);

        true
    }

    /// 키 이벤트를 `DBus`로 전송하고 결과 처리
    ///
    /// `is_repeat`: 이 press 가 자체 합성한 키 반복(timerfd)인지 여부. Wayland 는
    /// repeat 를 스스로 구분하므로 aware 프런트로서 `state` 상위 비트에
    /// `UNIM_REPEAT_AWARE_MASK`(항상) + `UNIM_KEY_REPEAT_MASK`(반복 시)를 태깅한다.
    /// 데몬은 `ignore_key_repeat` on 일 때만 이 비트로 억제를 판정한다(off 면 무손상).
    fn process_key_via_dbus(
        &mut self,
        evdev_keycode: u32,
        time: u32,
        key_state_raw: u32,
        is_repeat: bool,
    ) -> bool {
        let keysym = self.keymap_handler.get_keysym(evdev_keycode);
        let mod_state = self.keymap_handler.mod_state;
        // 데몬 ProcessKey 의 keycode 는 **raw evdev** 다 (엔진 from_evdev_keycode
        // 계약: 예 F9=67, A=30). wl_keyboard 는 이미 evdev 스캔코드를 주므로 그대로
        // 보낸다. 종전에 XKB 호환이라며 +8(X11 하드웨어 코드)을 더했으나, 그러면
        // from_evdev_keycode 가 엉뚱한 키로 해석해 **모든 키가 어긋났다**(GTK 는
        // hardware_keycode-8 로 이미 raw evdev 를 보낸다). keysym 조회에만 raw
        // evdev 가 쓰이고(위), +8 은 이 DBus 필드 외엔 미사용이라 안전한 정정.
        let keycode = evdev_keycode;

        /* 팝업 키 처리는 엔진이 담당 (process_popup_key) */

        /* 한자 키도 엔진이 ProcessKey로 처리 */

        // 앞 키가 낸 교체 신호가 큐에 있으면 이 키를 데몬에 보내기 전에 적용한다(순서 보장).
        self.drain_popup_events(None);

        // DBus 동기 호출
        let (response_tx, response_rx) = std_mpsc::channel();
        if self
            .dbus_tx
            .blocking_send(DbusRequest::ProcessKey {
                context_path: self.context_path.clone(),
                keyval: keysym,
                keycode,
                // aware 태깅: AWARE 비트는 항상, REPEAT 비트는 자체 합성 반복일 때만.
                // (모디파이어 파싱은 하위 비트만 소비하므로 상위 비트는 무손상)
                state: mod_state
                    | UNIM_REPEAT_AWARE_MASK
                    | if is_repeat { UNIM_KEY_REPEAT_MASK } else { 0 },
                response: Some(response_tx),
            })
            .is_err()
        {
            return false;
        }

        if let Ok(DbusResponse::KeyProcessed {
                consumed,
                preedit,
                commit,
            }) = response_rx.recv_timeout(std::time::Duration::from_millis(50)) {
            if consumed {
                self.apply_input_result(&commit, &preedit);
                // 교체 프레임(끌어오기·ATF·한자 단어)은 commit·preedit 이 모두 빈 채 소비로 온다.
                // 신호가 아직 큐에 안 닿았을 수 있어 짧게 기다려 다음 키보다 먼저 적용한다.
                if commit.is_empty() && preedit.is_empty() {
                    self.drain_popup_events(Some(REPLACE_SIGNAL_WAIT));
                }
                true
            } else {
                // 확정이 딸린 미소비 키(조합 중 Enter·Ctrl+C 등)는 확정을 먼저 보낸다 —
                // 안 보내면 조합 글자가 증발한다. preedit 도 같은 응답으로 정리된다.
                if !commit.is_empty() {
                    self.apply_input_result(&commit, &preedit);
                }
                // 소비되지 않은 키 → virtual keyboard로 포워딩
                self.forward_key(time, evdev_keycode, key_state_raw);
                false
            }
        } else {
            // DBus 타임아웃 → 키 포워딩
            self.forward_key(time, evdev_keycode, key_state_raw);
            false
        }
    }

    // ------------------------------------------------------------
    // 프로토콜별 요청 헬퍼 (v2 / v1)
    // ------------------------------------------------------------

    /// 입력기 오브젝트가 있는가 (v2 `input_method` 또는 v1 활성 컨텍스트).
    fn has_im(&self) -> bool {
        self.input_method.is_some() || self.v1_ctx.is_some()
    }

    fn im_commit_string(&self, text: &str) {
        if let Some(ref im) = self.input_method {
            im.commit_string(text.to_string());
        } else if let Some(ref ctx) = self.v1_ctx {
            ctx.commit_string(self.v1_serial, text.to_string());
        }
        let mut tail = self.commit_tail.borrow_mut();
        tail.push_str(text);
        let n = tail.chars().count();
        if n > COMMIT_TAIL_MAX {
            let cut = tail.char_indices().nth(n - COMMIT_TAIL_MAX).map_or(0, |(i, _)| i);
            tail.drain(..cut);
        }
    }

    /// 커서 앞 `chars` 글자가 우리가 확정한 꼬리 안에 있으면 그 바이트 수(그리고 꼬리에서 뗀다).
    fn take_tail_bytes(&self, chars: u32) -> Option<u32> {
        take_tail_bytes(&mut self.commit_tail.borrow_mut(), chars)
    }

    fn clear_commit_tail(&self) {
        self.commit_tail.borrow_mut().clear();
    }

    /// preedit 를 `text` 로 바꾼다(빈 문자열이면 지운다). `last_preedit` 도 갱신한다.
    fn im_set_preedit(&mut self, text: &str) {
        if let Some(ref im) = self.input_method {
            let len = i32::try_from(text.len()).unwrap_or(i32::MAX);
            im.set_preedit_string(text.to_string(), 0, len);
        } else if let Some(ref ctx) = self.v1_ctx {
            let len = u32::try_from(text.len()).unwrap_or(u32::MAX);
            if len > 0 {
                // 스타일·커서는 뒤따르는 preedit_string 에 함께 적용된다.
                ctx.preedit_styling(0, len, V1_PREEDIT_STYLE_UNDERLINE);
            }
            ctx.preedit_cursor(i32::try_from(len).unwrap_or(i32::MAX));
            ctx.preedit_string(self.v1_serial, text.to_string(), text.to_string());
        }
        if text.is_empty() {
            self.last_preedit.clear();
        } else {
            self.last_preedit = text.to_string();
        }
    }

    /// 커서 앞 `before_bytes` 바이트를 지운다. v1 은 다음 `commit_string` 과 함께 적용된다.
    fn im_delete_before(&self, before_bytes: u32) {
        if let Some(ref im) = self.input_method {
            im.delete_surrounding_text(before_bytes, 0);
        } else if let Some(ref ctx) = self.v1_ctx {
            ctx.delete_surrounding_text(-(i32::try_from(before_bytes).unwrap_or(i32::MAX)), before_bytes);
        }
    }

    /// 이번 요청 묶음을 확정한다. v2 는 더블버퍼라 commit(serial) 이 필요하고,
    /// v1 은 요청마다 즉시 적용되므로 할 일이 없다.
    fn im_done(&self) {
        if let Some(ref im) = self.input_method {
            im.commit(self.serial);
        }
    }

    /// 엔진 결과를 Wayland 프로토콜로 적용
    fn apply_input_result(&mut self, commit: &str, preedit: &str) {
        if !self.has_im() {
            return;
        }
        if !commit.is_empty() {
            self.im_commit_string(commit);
        }
        if !preedit.is_empty() {
            self.im_set_preedit(preedit);
        } else if !self.last_preedit.is_empty() {
            self.im_set_preedit("");
        }
        self.im_done();
    }

    pub fn attach_popup_rx(&mut self, rx: std_mpsc::Receiver<PopupEvent>) {
        self.popup_rx = Some(rx);
    }

    /// 데몬 신호 큐를 비우며 처리한다. `wait` 가 있으면 `AutoTypeFix` 하나가 올 때까지 그 시간만큼
    /// 기다린다(도착하면 적용하고 남은 것을 마저 비운다). 팝업 표시류는 standalone 모드라 무시한다.
    ///
    /// 데몬은 교체 시그널을 `ProcessKey` 응답보다 먼저 보내지만, 수신 태스크가 응답 전달 태스크와
    /// 따로 돌아 이쪽에서는 응답이 먼저 보일 수 있다. 그래서 키를 보내기 전에 비우고, 교체가 예상되는
    /// 응답 뒤에는 짧게 기다려 다음 키가 낡은 교체 앞서 처리되지 않게 한다.
    pub(crate) fn drain_popup_events(&mut self, wait: Option<std::time::Duration>) {
        // 대기는 마감 시각으로 센다. 무관한 이벤트가 먼저 와도 남은 시간만 기다린다.
        let mut deadline = wait.map(|d| std::time::Instant::now() + d);
        loop {
            let event = {
                let Some(rx) = self.popup_rx.as_ref() else {
                    return;
                };
                match deadline {
                    Some(end) => {
                        let left = end.saturating_duration_since(std::time::Instant::now());
                        match rx.recv_timeout(left) {
                            Ok(e) => e,
                            Err(_) => return,
                        }
                    }
                    None => match rx.try_recv() {
                        Ok(e) => e,
                        Err(_) => return,
                    },
                }
            };
            match event {
                PopupEvent::AutoTypeFix {
                    delete_chars,
                    commit_text,
                    preedit_text,
                } => {
                    unim_log!(
                        "WAYLAND",
                        "AutoTypeFix 적용: delete={}, commit={}자, preedit={}자",
                        delete_chars,
                        commit_text.chars().count(),
                        preedit_text.chars().count()
                    );
                    self.apply_auto_typefix(delete_chars, &commit_text, &preedit_text);
                    // 기다리던 교체가 왔다. 나머지는 기다리지 않고 비운다.
                    deadline = None;
                }
                PopupEvent::SnippetReplace {
                    delete_bytes,
                    commit_text,
                    preedit_text,
                } => {
                    unim_log!(
                        "WAYLAND",
                        "상용구 교체 적용: delete_bytes={}, commit={}자, preedit={}자",
                        delete_bytes,
                        commit_text.chars().count(),
                        preedit_text.chars().count()
                    );
                    self.apply_auto_typefix_bytes(delete_bytes, &commit_text, &preedit_text);
                    deadline = None;
                }
                // 팝업 표시류: standalone 모드라 unim-gui-gtk·GNOME 확장이 전담한다.
                _ => {}
            }
        }
    }

    /// `AutoTypeFix` 교정 적용 (`delete_surrounding_text` + commit + preedit)
    ///
    /// 글자 수만 받는 `AutoTypefixApply` 경로 — 지울 바이트 수를 commit 문자열로 추정한다.
    /// 지울 글의 바이트 수를 아는 상용구 교체는 [`Self::apply_auto_typefix_bytes`] 를 쓴다.
    pub fn apply_auto_typefix(&mut self, delete_chars: u32, commit_text: &str, preedit_text: &str) {
        // 비활성이거나 민감 칸(Password/Pin)이면 적용하지 않는다. 신호가 늦게 도착해 다른
        // 입력란이나 비밀번호 칸에 삭제·삽입하는 것을 막는다.
        let sensitive = self.sent_content_purpose == unim::config::ContentPurpose::Password as u32
            || self.sent_content_purpose == unim::config::ContentPurpose::Pin as u32;
        if !self.activation.current || sensitive {
            unim_log!(
                "WAYLAND",
                "AutoTypeFix 폐기: active={}, sensitive={}",
                self.activation.current,
                sensitive
            );
            return;
        }
        if self.has_im() {
            let mut before_bytes = 0;
            if delete_chars > 0 {
                // 한자 교체 판별자 — 휴리스틱보다 **먼저** 본다.
                // commit_text 에 ASCII 도 한글(음절·자모)도 아닌 문자가 하나라도
                // 있으면 한자 단어 교체다. 이때 삭제 대상은 구성상 항상 완성 음절
                // (UTF-8 3B)이라 추정이 아닌 확정값이다.
                // 이 판별이 없으면 `한자(漢字)` 형식은 첫 글자가 한글이라 아래
                // 휴리스틱이 순방향으로 오판해 1/3 만 지운다.
                // AutoTypeFix 의 commit_text 는 한글(순방향) 아니면 ASCII(역방향)
                // 뿐이라 이 판별자와 서로소다 → 기존 경로 바이트 동일.
                let is_hanja = commit_text.chars().any(|c| !c.is_ascii() && !c.is_hangul());

                // 삭제할 텍스트의 바이트 수 계산
                // 순방향(영→한): commit이 한글 → 삭제 대상은 ASCII (1 byte/char)
                // 역방향(한→영): commit이 ASCII → 삭제 대상은 한글 (3 bytes/char)
                let is_forward = commit_text
                    .chars()
                    .next()
                    .is_some_and(|c| {
                        ('\u{AC00}'..='\u{D7A3}').contains(&c)
                            || ('\u{3131}'..='\u{318E}').contains(&c)
                    });

                // 지울 글자가 우리가 방금 확정한 글이면 그 바이트 수가 정확하다(한→한 교체인
                // 모음 끌어오기는 확정문이 한글이라 아래 휴리스틱이 순방향으로 오판한다).
                let tail_bytes = self.take_tail_bytes(delete_chars);
                before_bytes = if let Some(b) = tail_bytes {
                    b
                } else if is_hanja {
                    delete_chars * 3 // 한자 교체: 삭제 대상은 완성 음절 (UTF-8 3B)
                } else if is_forward {
                    delete_chars // ASCII: 1 byte per char
                } else {
                    delete_chars * 3 // 한글: 3 bytes per char (UTF-8)
                };

                unim_log!(
                    "WAYLAND",
                    "AutoTypeFix delete_surrounding_text: chars={}, bytes={}, forward={}, hanja={}, tail={}",
                    delete_chars,
                    before_bytes,
                    is_forward,
                    is_hanja,
                    tail_bytes.is_some()
                );
            }
            self.apply_replacement(before_bytes, commit_text, preedit_text);
        }
    }

    /// 상용구 교체 적용 — 지울 글의 UTF-8 바이트 수를 데몬이 정확히 알려 준다
    /// (`AutoTypefixApplyBytes`). 한글·ASCII·이모지가 섞여도 추정 없이 그대로 지운다.
    pub fn apply_auto_typefix_bytes(
        &mut self,
        delete_bytes: u32,
        commit_text: &str,
        preedit_text: &str,
    ) {
        // `apply_auto_typefix` 와 같은 이유로 비활성·민감 칸에서는 적용하지 않는다.
        let sensitive = self.sent_content_purpose == unim::config::ContentPurpose::Password as u32
            || self.sent_content_purpose == unim::config::ContentPurpose::Pin as u32;
        if !self.activation.current || sensitive {
            unim_log!(
                "WAYLAND",
                "상용구 교체 폐기: active={}, sensitive={}",
                self.activation.current,
                sensitive
            );
            return;
        }
        // 지운 바이트가 확정 꼬리의 몇 글자인지 따지지 않고 꼬리를 비운다. 뒤의 끌어오기 교체는
        // 꼬리가 없으면 기존 휴리스틱으로 돌아간다.
        self.clear_commit_tail();
        if self.has_im() {
            unim_log!(
                "WAYLAND",
                "상용구 delete_surrounding_text: bytes={}, commit={}자",
                delete_bytes,
                commit_text.chars().count()
            );
            self.apply_replacement(delete_bytes, commit_text, preedit_text);
        }
    }

    /// 커서 앞 `before_bytes` 바이트 삭제 → commit → preedit 갱신 → 확정.
    fn apply_replacement(&mut self, before_bytes: u32, commit_text: &str, preedit_text: &str) {
        if before_bytes > 0 {
            self.im_delete_before(before_bytes);
        }

        if !commit_text.is_empty() {
            self.im_commit_string(commit_text);
        } else if before_bytes > 0 && self.v1_ctx.is_some() {
            // v1 의 delete_surrounding_text 는 다음 commit_string 에 묶여 적용된다.
            // 지우기만 하는 교정도 반영되도록 빈 확정을 보낸다.
            self.im_commit_string("");
        }

        // preedit 업데이트
        if !preedit_text.is_empty() {
            self.im_set_preedit(preedit_text);
        } else if !self.last_preedit.is_empty() {
            self.im_set_preedit("");
        }

        self.im_done();
    }

    // ------------------------------------------------------------
    // 활성화 상태 기계 (v2 Done / v1 activate·deactivate 공용)
    // ------------------------------------------------------------

    /// 입력 활성화: `FocusIn` → `SetContentType` 순서를 고정한다.
    pub(crate) fn on_activate(&mut self) {
        self.ensure_context();
        self.clear_commit_tail();
        self.v1_sent_purpose = None;
        self.v1_sent_surrounding = None;
        self.grab.active = true;
        self.activation.current = true;

        // DBus FocusIn — SetContentType 보다 먼저 보내 순서를 고정한다.
        let _ = self.dbus_tx.blocking_send(DbusRequest::FocusIn {
            context_path: self.context_path.clone(),
            window_id: "unim-wayland".to_string(),
        });

        // 활성화 커밋: 이번 사이클에 ContentType 을 받았으면 그 목적을,
        // 못 받았으면 Normal 을 명시 송신한다. 후자가 비번 필드 → 목적
        // 미송신 앱 이동 시 Password 잔존을 차단하는 fail-safe.
        let purpose = self
            .pending_content_purpose
            .take()
            .unwrap_or(unim::config::ContentPurpose::Normal as u32);
        unim_log!("WAYLAND", "활성화 → SetContentType(purpose={})", purpose);
        self.v1_sent_purpose = Some(purpose);
        self.sent_content_purpose = purpose;
        let _ = self.dbus_tx.blocking_send(DbusRequest::SetContentType {
            context_path: self.context_path.clone(),
            purpose,
        });
    }

    /// 데몬 컨텍스트가 없으면(기동 때 데몬이 아직 안 떠서 로컬 대체 경로를 받은 경우)
    /// 다시 만든다. `KWin` 은 세션 시작과 함께 입력기를 띄우므로, D-Bus 활성화로 뜨는
    /// 데몬보다 먼저 `CreateContext` 를 부를 수 있다.
    fn ensure_context(&mut self) {
        if !self.context_path.starts_with("/local/") {
            return;
        }
        let path = create_dbus_context(&self.dbus_tx);
        if !path.starts_with("/local/") {
            unim_log!("WAYLAND", "데몬 컨텍스트 재생성: {}", path);
            self.context_path = path;
        }
    }

    /// 입력 비활성화: 조합 확정·정리 후 Normal 목적으로 되돌린다.
    pub(crate) fn on_deactivate(&mut self) {
        self.handle_deactivate();
        self.clear_commit_tail();
        // 비활성화 전에 낳은 대기 중 교체 신호는 새 입력란에 적용되면 안 된다.
        if let Some(rx) = self.popup_rx.as_ref() {
            while rx.try_recv().is_ok() {}
        }
        self.grab.active = false;
        self.activation.current = false;
        // 비활성 사이클의 잔여 목적은 폐기(다음 활성화에서 새로 판정).
        self.pending_content_purpose = None;
        self.sent_content_purpose = unim::config::ContentPurpose::Normal as u32;
        // Normal 명시 복귀 — 다른 5개 프런트엔드의 "필드 이탈 시
        // SetContentType(Normal)" 규약(SPEC §13.4)과 동일. 다음 활성화의
        // fail-safe 에만 의존하면 그 사이 엔진에 Password 가 잔존한다.
        let _ = self.dbus_tx.blocking_send(DbusRequest::SetContentType {
            context_path: self.context_path.clone(),
            purpose: unim::config::ContentPurpose::Normal as u32,
        });
    }

    /// 포커스 유지 중 상태 갱신(목적 변경·surrounding)을 엔진에 반영한다.
    pub(crate) fn on_update(&mut self) {
        if let Some(purpose) = self.pending_content_purpose.take() {
            unim_log!(
                "WAYLAND",
                "목적 변경 → SetContentType(purpose={})",
                purpose
            );
            self.sent_content_purpose = purpose;
            let _ = self.dbus_tx.blocking_send(DbusRequest::SetContentType {
                context_path: self.context_path.clone(),
                purpose,
            });
        }
        self.flush_pending_surrounding(false);
    }

    /// 앱이 조합을 리셋했다(v1 `reset`). 엔진의 조합을 확정으로 내보내고 preedit 를 지운다.
    pub(crate) fn on_reset(&mut self) {
        self.clear_commit_tail();
        // 리셋 뒤 앱이 같은 surrounding 을 다시 보내도 엔진에 닿게 한다.
        self.v1_sent_surrounding = None;
        if self.last_preedit.is_empty() {
            return;
        }
        self.repeat_timer.cancel();
        self.press_state = PressState::NotPressing;
        let (tx, rx) = std_mpsc::channel();
        let _ = self.dbus_tx.blocking_send(DbusRequest::FocusOut {
            context_path: self.context_path.clone(),
            response: Some(tx),
        });
        if let Ok(DbusResponse::CommitText { text }) =
            rx.recv_timeout(std::time::Duration::from_millis(500))
        {
            if !text.is_empty() {
                self.im_commit_string(&text);
            }
        }
        self.im_set_preedit("");
        self.im_done();
        // FocusOut 으로 끊긴 엔진 포커스를 되살린다(입력란은 그대로 활성 상태).
        let _ = self.dbus_tx.blocking_send(DbusRequest::FocusIn {
            context_path: self.context_path.clone(),
            window_id: "unim-wayland".to_string(),
        });
    }

    /// v1 `content_type` 의 목적(text-input-v1 enum)을 UNIM 목적으로 바꾼다.
    /// v1 에는 PIN 이 없다(KWin 은 PIN 을 digits 로 보낸다).
    pub(crate) fn v1_purpose_to_unim(purpose: u32) -> u32 {
        const V1_PURPOSE_PASSWORD: u32 = 8;
        if purpose == V1_PURPOSE_PASSWORD {
            unim::config::ContentPurpose::Password as u32
        } else {
            unim::config::ContentPurpose::Normal as u32
        }
    }

    /// v1 `content_type` 은 즉시 반영한다. v1 에는 activate 뒤 상태 묶음을 닫는
    /// 신호가 보장되지 않아(`commit_state` 는 앱 쪽 commit 에만 따른다) 기다리면
    /// 비밀번호 칸에서 목적 전환이 늦어질 수 있다.
    pub(crate) fn v1_content_type(&mut self, purpose: u32) {
        let unim_purpose = Self::v1_purpose_to_unim(purpose);
        if self.v1_sent_purpose == Some(unim_purpose) {
            return;
        }
        self.v1_sent_purpose = Some(unim_purpose);
        self.sent_content_purpose = unim_purpose;
        unim_log!("WAYLAND", "v1 ContentType → SetContentType(purpose={})", unim_purpose);
        let _ = self.dbus_tx.blocking_send(DbusRequest::SetContentType {
            context_path: self.context_path.clone(),
            purpose: unim_purpose,
        });
    }

    /// v1 `surrounding_text` 도 즉시 반영한다(오프셋은 바이트 → 문자 변환).
    pub(crate) fn v1_surrounding(&mut self, text: String, cursor: u32, anchor: u32) {
        let snap = (text, cursor, anchor);
        if self.v1_sent_surrounding.as_ref() == Some(&snap) {
            return;
        }
        self.v1_sent_surrounding = Some(snap.clone());
        let (text, cursor, anchor) = snap;
        self.pending_surrounding = Some((text, cursor, anchor));
        self.flush_pending_surrounding(false);
    }

    /// v1 활성화 직후: surrounding 을 아직 못 받았으므로 "미지원" 마커를 먼저 보낸다.
    /// 뒤이어 `surrounding_text` 가 오면 그 값으로 덮인다.
    pub(crate) fn v1_after_activate(&mut self) {
        self.saw_surrounding = false;
        self.flush_pending_surrounding(true);
    }

    // ------------------------------------------------------------
    // 키보드 이벤트 (v2 keyboard_grab / v1 grab_keyboard 의 wl_keyboard 공용)
    // ------------------------------------------------------------

    pub(crate) fn on_keymap(&mut self, format: WEnum<KeymapFormat>, fd: std::os::fd::OwnedFd, size: u32) {
        unim_log!(
            "WAYLAND",
            "Keymap 수신 (format={:?}, size={})",
            format,
            size
        );

        // virtual keyboard에 먼저 포워딩 (v2 전용, borrow)
        if !self.grab.keymap_init {
            if let (Some(ref vk), WEnum::Value(fmt)) = (&self.virtual_keyboard, format) {
                vk.keymap(fmt as u32, fd.as_fd(), size);
                unim_log!("WAYLAND", "Keymap → virtual_keyboard 포워딩");
            }
            self.grab.keymap_init = true;
        }

        // xkbcommon state 생성 (fd 소유권 이전)
        if self.keymap_handler.update_keymap(fd, size) {
            unim_log!("WAYLAND", "xkbcommon 키맵 초기화 성공");
        } else {
            unim_log!("WAYLAND", "xkbcommon 키맵 초기화 실패");
        }
    }

    pub(crate) fn on_key(&mut self, time: u32, key: u32, key_state: WEnum<KeyState>) {
        let is_pressed = matches!(key_state, WEnum::Value(KeyState::Pressed));

        if is_pressed && self.grab.active {
            // 활성 상태에서 키 눌림 → DBus 엔진에 전달 (실제 press → is_repeat=false)
            let consumed = self.process_key_via_dbus(key, time, KeyState::Pressed as u32, false);

            if consumed {
                // 소비된 키 → 키 반복 시작
                if let Some(ref info) = self.repeat_info {
                    if !self.press_state.is_pressing(key) {
                        self.repeat_timer.set_delay(info.delay);
                        self.press_state = PressState::Pressing {
                            key,
                            is_repeating: false,
                        };
                    }
                }
            } else {
                // 미소비 키 → 반복 취소 (포워딩은 process_key_via_dbus에서 처리)
                self.repeat_timer.cancel();
                self.press_state = PressState::NotPressing;
            }
        } else if matches!(key_state, WEnum::Value(KeyState::Released)) {
            // 키 릴리스 → 반복 취소 + 포워딩
            if self.press_state.is_pressing(key) {
                self.repeat_timer.cancel();
                self.press_state = PressState::NotPressing;
            }
            self.forward_key(time, key, KeyState::Released as u32);
        } else {
            // grab_active=false (비활성): 키 바이패스
            if let WEnum::Value(ks) = key_state {
                self.forward_key(time, key, ks as u32);
            }
        }
    }

    pub(crate) fn on_modifiers(&mut self, depressed: u32, latched: u32, locked: u32, group: u32) {
        // xkbcommon 수정자 상태 업데이트
        self.keymap_handler
            .update_modifiers(depressed, latched, locked, group);
        // 앱 쪽에도 포워딩
        self.forward_modifiers(depressed, latched, locked, group);
    }

    pub(crate) fn on_repeat_info(&mut self, rate: i32, delay: i32) {
        unim_log!("WAYLAND", "RepeatInfo: rate={}, delay={}", rate, delay);
        if rate > 0 {
            self.repeat_info = Some(RepeatInfo { rate, delay });
        } else {
            self.repeat_info = None;
        }
    }

    /// surrounding 의 **바이트** 오프셋을 **문자** 오프셋으로 변환한다.
    ///
    /// input-method-v2 의 `surrounding_text` 오프셋은 UTF-8 바이트지만 엔진 계약
    /// (`SetSurroundingText`)은 문자 단위다. 앱이 어긋난 오프셋을 줘도 슬라이스가
    /// 패닉하지 않도록 길이로 클램프하고 문자 경계까지 내린다.
    /// (`str::floor_char_boundary` 는 선언 MSRV 에서 불안정이라 쓰지 않는다.)
    fn byte_offset_to_chars(text: &str, byte: u32) -> u32 {
        let mut b = (byte as usize).min(text.len());
        while !text.is_char_boundary(b) {
            b -= 1;
        }
        u32::try_from(text[..b].chars().count()).unwrap_or(u32::MAX)
    }

    /// 빈 surrounding 송신 — 엔진의 stale 스냅샷 제거와 "미지원" 마커 공용.
    fn send_empty_surrounding(&self) {
        let _ = self
            .dbus_tx
            .blocking_send(DbusRequest::SetSurroundingText {
                context_path: self.context_path.clone(),
                text: String::new(),
                cursor: 0,
                anchor: 0,
            });
    }

    /// Done(더블버퍼 커밋)에서 이번 사이클의 surrounding 을 엔진에 확정 전달한다.
    ///
    /// `activating` 은 이번 Done 이 활성화 커밋인지 여부다. 활성화 커밋인데 이
    /// 구간에서 surrounding 을 한 번도 못 받았으면 프로토콜상 미지원 앱이므로
    /// 빈 값 마커를 보낸다(§0 Q9(b) — 엔진이 접두 검증 실패로 단음절 퇴화).
    fn flush_pending_surrounding(&mut self, activating: bool) {
        if let Some((text, cursor, anchor)) = self.pending_surrounding.take() {
            let cursor = Self::byte_offset_to_chars(&text, cursor);
            let anchor = Self::byte_offset_to_chars(&text, anchor);
            self.saw_surrounding = true;
            // 비밀번호·PIN 칸의 주변 글은 평문이다 — 세션 버스로 내보내지 않는다(GTK·Qt·GNOME 과 같은 규칙).
            let (text, cursor, anchor) = if matches!(
                unim::config::ContentPurpose::from_u32(self.sent_content_purpose),
                unim::config::ContentPurpose::Password | unim::config::ContentPurpose::Pin
            ) {
                (String::new(), 0, 0)
            } else {
                (text, cursor, anchor)
            };
            let _ = self
                .dbus_tx
                .blocking_send(DbusRequest::SetSurroundingText {
                    context_path: self.context_path.clone(),
                    text,
                    cursor,
                    anchor,
                });
        } else if activating && !self.saw_surrounding {
            unim_log!("WAYLAND", "surrounding 미지원 앱 → 빈 값 마커 송신");
            self.send_empty_surrounding();
        }
    }

    /// 미소비 키를 virtual keyboard로 포워딩
    fn forward_key(&self, time: u32, key: u32, state: u32) {
        // 앱이 직접 처리한 키(영문 통과·⌫·방향키)는 커서 앞 글을 바꾼다.
        if forward_changes_text(key, state) {
            self.clear_commit_tail();
        }
        if let Some(ref vk) = self.virtual_keyboard {
            vk.key(time, key, state);
        } else if let Some(ref ctx) = self.v1_ctx {
            ctx.key(self.v1_key_serial, time, key, state);
        }
    }

    /// 수정자 상태를 앱 쪽으로 넘긴다 (v2: virtual keyboard, v1: 컨텍스트).
    fn forward_modifiers(&self, depressed: u32, latched: u32, locked: u32, group: u32) {
        if let Some(ref vk) = self.virtual_keyboard {
            vk.modifiers(depressed, latched, locked, group);
        } else if let Some(ref ctx) = self.v1_ctx {
            ctx.modifiers(self.v1_key_serial, depressed, latched, locked, group);
        }
    }

    /// 포커스 아웃 시 조합 중인 텍스트 커밋
    fn handle_deactivate(&mut self) {
        // 한자/특수문자 팝업 모드 취소 + 트리거 문자 커밋
        {
            let (tx, rx) = std_mpsc::channel();
            let _ = self.dbus_tx.blocking_send(DbusRequest::CancelHanja {
                context_path: self.context_path.clone(),
                response: Some(tx),
            });
            if let Ok(DbusResponse::CommitText { text }) =
                rx.recv_timeout(std::time::Duration::from_millis(500))
            {
                if !text.is_empty() {
                    self.im_commit_string(&text);
                }
            }
        }
        {
            let (tx, rx) = std_mpsc::channel();
            let _ = self.dbus_tx.blocking_send(DbusRequest::CancelSpecialChar {
                context_path: self.context_path.clone(),
                response: Some(tx),
            });
            if let Ok(DbusResponse::CommitText { text }) =
                rx.recv_timeout(std::time::Duration::from_millis(500))
            {
                if !text.is_empty() {
                    self.im_commit_string(&text);
                }
            }
        }

        // DBus FocusOut으로 조합 중 텍스트 가져오기
        let (response_tx, response_rx) = std_mpsc::channel();
        let _ = self.dbus_tx.blocking_send(DbusRequest::FocusOut {
            context_path: self.context_path.clone(),
            response: Some(response_tx),
        });

        if let Ok(DbusResponse::CommitText { text }) =
            response_rx.recv_timeout(std::time::Duration::from_millis(500))
        {
            if !text.is_empty() {
                self.im_commit_string(&text);
            }
        }

        // preedit 클리어
        if !self.last_preedit.is_empty() {
            self.im_set_preedit("");
        }
        self.im_done();

        // surrounding stale 제거 — 다음 앱이 미지원이어도 이전 앱의 스냅샷이
        // 엔진에 남아 선택 판정·접두 검증을 오염시키지 않게 한다.
        self.pending_surrounding = None;
        self.saw_surrounding = false;
        self.send_empty_surrounding();

        // 키 반복 취소
        self.repeat_timer.cancel();
        self.press_state = PressState::NotPressing;
    }

    /// 한자 팝업 표시 직후 즐겨찾기 상태 fetch (XIM handler.rs:1306 패턴).
    ///
    /// 엔진은 [`HanjaBookmarkChanged`]/[`HanjaCandidatesReordered`] 시그널로 변화만
    /// 알리므로, 첫 표시 시 ☆/★ 페인트를 위해서는 한 번 동기 조회가 필요하다.
    #[allow(dead_code)]
    pub fn fetch_initial_bookmark_states(&mut self) -> Vec<bool> {
        let (tx, rx) = std_mpsc::channel();
        if self
            .dbus_tx
            .blocking_send(DbusRequest::GetHanjaBookmarkStates {
                context_path: self.context_path.clone(),
                response: Some(tx),
            })
            .is_err()
        {
            return Vec::new();
        }
        match rx.recv_timeout(std::time::Duration::from_millis(200)) {
            Ok(DbusResponse::HanjaBookmarkStates { states }) => states,
            _ => Vec::new(),
        }
    }

    /// 키 반복 타이머 만료 처리
    pub fn handle_repeat_timer(&mut self) {
        let count = self.repeat_timer.read().unwrap_or(0);
        if count == 0 {
            return;
        }

        if let PressState::Pressing {
            key,
            is_repeating,
        } = &mut self.press_state
        {
            if !*is_repeating {
                // delay → interval 전환
                if let Some(ref info) = self.repeat_info {
                    unim_log!("WAYLAND", "키 반복 시작: key={}, rate={}", key, info.rate);
                    self.repeat_timer.set_interval(info.rate);
                }
                *is_repeating = true;
            }

            let key = *key;

            // 활성 상태에서만 키 반복 처리 (자체 합성 반복 → is_repeat=true 태깅)
            if self.grab.active {
                let consumed = self.process_key_via_dbus(key, 0, KeyState::Pressed as u32, true);
                if !consumed {
                    // 조합이 비어 키가 앱으로 넘어갔다(예: BackSpace 로 조합을 다 지움).
                    // 넘긴 눌림은 앱이 스스로 반복하므로 여기서 더 쏘지 않는다(on_key 와 같은 처리).
                    self.repeat_timer.cancel();
                    self.press_state = PressState::NotPressing;
                }
            }
        }
    }
}

/// `DBus` 컨텍스트 생성 (초기화 시)
fn create_dbus_context(dbus_tx: &mpsc::Sender<DbusRequest>) -> String {
    let (response_tx, response_rx) = std_mpsc::channel();

    if dbus_tx
        .blocking_send(DbusRequest::CreateContext {
            client_name: "unim-wayland".to_string(),
            window_id: "unim-wayland".to_string(),
            response: Some(response_tx),
        })
        .is_ok()
    {
        match response_rx.recv_timeout(std::time::Duration::from_millis(1000)) {
            Ok(DbusResponse::ContextCreated { path }) => {
                unim_log!("WAYLAND", "DBus 컨텍스트 생성: {}", path);
                return path;
            }
            _ => {
                unim_log!("WAYLAND", "DBus 컨텍스트 생성 타임아웃 - 로컬 경로 사용");
            }
        }
    }

    // 폴백
    let id = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.subsec_nanos());
    format!("/local/context_{id}")
}

impl Drop for AppState {
    fn drop(&mut self) {
        let _ = self.dbus_tx.blocking_send(DbusRequest::DestroyContext {
            context_path: self.context_path.clone(),
        });
    }
}

// ============================================================
// Dispatch 구현들
// ============================================================

// --- WlRegistry ---
impl Dispatch<WlRegistry, GlobalListContents> for AppState {
    fn event(
        _state: &mut Self,
        _proxy: &WlRegistry,
        _event: wayland_client::protocol::wl_registry::Event,
        _data: &GlobalListContents,
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
    ) {
        // registry_queue_init이 처리함
    }
}

// --- WlSeat ---
impl Dispatch<WlSeat, ()> for AppState {
    fn event(
        _state: &mut Self,
        _seat: &WlSeat,
        _event: wl_seat::Event,
        _data: &(),
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
    ) {
        // capabilities 이벤트 수신 (현재 별도 처리 없음)
    }
}

// --- ZwpInputMethodManagerV2 ---
impl Dispatch<ZwpInputMethodManagerV2, ()> for AppState {
    fn event(
        _state: &mut Self,
        _proxy: &ZwpInputMethodManagerV2,
        _event: wayland_protocols_misc::zwp_input_method_v2::client::zwp_input_method_manager_v2::Event,
        _data: &(),
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
    ) {
        // Manager는 이벤트 없음
    }
}

// --- ZwpVirtualKeyboardManagerV1 ---
impl Dispatch<ZwpVirtualKeyboardManagerV1, ()> for AppState {
    fn event(
        _state: &mut Self,
        _proxy: &ZwpVirtualKeyboardManagerV1,
        _event: wayland_protocols_misc::zwp_virtual_keyboard_v1::client::zwp_virtual_keyboard_manager_v1::Event,
        _data: &(),
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
    ) {
        // Manager 이벤트 없음
    }
}

// --- ZwpVirtualKeyboardV1 ---
impl Dispatch<ZwpVirtualKeyboardV1, ()> for AppState {
    fn event(
        _state: &mut Self,
        _proxy: &ZwpVirtualKeyboardV1,
        _event: wayland_protocols_misc::zwp_virtual_keyboard_v1::client::zwp_virtual_keyboard_v1::Event,
        _data: &(),
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
    ) {
        // Virtual keyboard 이벤트 없음
    }
}

// --- ZwpInputMethodV2 (핵심: 활성화/비활성화/Done) ---
impl Dispatch<ZwpInputMethodV2, ()> for AppState {
    fn event(
        state: &mut Self,
        _proxy: &ZwpInputMethodV2,
        event: zwp_input_method_v2::Event,
        _data: &(),
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
    ) {
        match event {
            zwp_input_method_v2::Event::Activate => {
                unim_log!("WAYLAND", "Activate (pending)");
                state.activation.pending_activate = true;
            }

            zwp_input_method_v2::Event::Deactivate => {
                unim_log!("WAYLAND", "Deactivate (pending)");
                state.activation.pending_deactivate = true;
            }

            zwp_input_method_v2::Event::Done => {
                state.serial += 1;

                let should_activate = !state.activation.current && state.activation.pending_activate;
                let should_deactivate = state.activation.current && state.activation.pending_deactivate;

                if should_activate {
                    unim_log!("WAYLAND", "Done → 활성화 (serial={})", state.serial);
                    state.on_activate();
                    // surrounding 은 FocusIn·SetContentType 뒤에 보낸다(비번 필드면
                    // 엔진이 목적을 먼저 알아야 스냅샷을 버린다).
                    state.flush_pending_surrounding(true);
                } else if should_deactivate {
                    unim_log!("WAYLAND", "Done → 비활성화 (serial={})", state.serial);
                    state.on_deactivate();
                } else if state.activation.current {
                    state.on_update();
                }

                // pending 상태 리셋
                state.activation.pending_activate = false;
                state.activation.pending_deactivate = false;
            }

            zwp_input_method_v2::Event::SurroundingText {
                text,
                cursor,
                anchor,
            } => {
                // 더블버퍼 값이라 done 전에는 확정이 아니다 — 보관만 하고
                // Done 에서 문자 오프셋으로 바꿔 엔진에 보낸다.
                // 한자 단어 교체의 접두 정합성 검증(§2.2.3)과 선택 영역 변환
                // (대상②, §2.4) 판정에 쓰이며, AutoTypeFix 바이트 계산에는 쓰지 않는다.
                state.pending_surrounding = Some((text, cursor, anchor));
            }

            zwp_input_method_v2::Event::ContentType { purpose, .. } => {
                // 프로토콜 생성 enum(password/pin)만 매칭 → UNIM ContentPurpose 로 변환.
                // 그 외 목적은 Normal 로 매핑한다. 즉시 송신하지 않고 pending 에 보관해
                // Done(활성화 커밋)에서 FocusIn 뒤에 송신한다(순서 보장 + 미수신 시 잔존 차단).
                let unim_purpose = match purpose {
                    WEnum::Value(WlContentPurpose::Password) => {
                        unim::config::ContentPurpose::Password as u32
                    }
                    WEnum::Value(WlContentPurpose::Pin) => {
                        unim::config::ContentPurpose::Pin as u32
                    }
                    _ => unim::config::ContentPurpose::Normal as u32,
                };
                unim_log!(
                    "WAYLAND",
                    "ContentType 수신 → pending(purpose={})",
                    unim_purpose
                );
                state.pending_content_purpose = Some(unim_purpose);
            }

            zwp_input_method_v2::Event::Unavailable => {
                unim_log!(
                    "WAYLAND",
                    "Unavailable - 다른 입력기가 이미 실행 중이거나 seat가 제거됨"
                );
                state.should_exit = true;
            }

            // TextChangeCause 등 그 밖의 이벤트는 쓰지 않는다.
            _ => {}
        }
    }
}

// --- ZwpInputMethodKeyboardGrabV2 (핵심: 키 이벤트 수신) ---
impl Dispatch<ZwpInputMethodKeyboardGrabV2, ()> for AppState {
    fn event(
        state: &mut Self,
        _grab: &ZwpInputMethodKeyboardGrabV2,
        event: zwp_input_method_keyboard_grab_v2::Event,
        _data: &(),
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
    ) {
        match event {
            zwp_input_method_keyboard_grab_v2::Event::Keymap { format, fd, size } => {
                state.on_keymap(format, fd, size);
            }
            zwp_input_method_keyboard_grab_v2::Event::Key {
                time,
                key,
                state: key_state,
                ..
            } => {
                state.on_key(time, key, key_state);
            }
            zwp_input_method_keyboard_grab_v2::Event::Modifiers {
                mods_depressed,
                mods_latched,
                mods_locked,
                group,
                ..
            } => {
                state.on_modifiers(mods_depressed, mods_latched, mods_locked, group);
            }
            zwp_input_method_keyboard_grab_v2::Event::RepeatInfo { rate, delay } => {
                state.on_repeat_info(rate, delay);
            }
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 프로토콜의 바이트 오프셋 → 엔진 계약의 문자 오프셋 변환.
    #[test]
    fn byte_offset_to_chars_converts_utf8_offsets() {
        let text = "대한민국 만세";
        // "대한민국" = 4자 × 3B = 12B
        assert_eq!(AppState::byte_offset_to_chars(text, 0), 0);
        assert_eq!(AppState::byte_offset_to_chars(text, 12), 4);
        assert_eq!(AppState::byte_offset_to_chars(text, 13), 5); // 공백 뒤
        assert_eq!(
            AppState::byte_offset_to_chars(text, u32::try_from(text.len()).unwrap_or(u32::MAX)),
            u32::try_from(text.chars().count()).unwrap_or(u32::MAX)
        );
        // ASCII 는 1B/자라 그대로
        assert_eq!(AppState::byte_offset_to_chars("abcd", 3), 3);
    }

    /// 앱이 어긋난 오프셋을 줘도 패닉하지 않고 안전한 값으로 내려앉는다.
    #[test]
    fn byte_offset_to_chars_clamps_out_of_range_and_mid_char() {
        let text = "대한민국";
        // 길이 초과 → 전체 길이로 클램프
        assert_eq!(AppState::byte_offset_to_chars(text, 9999), 4);
        // 문자 중간(3B 음절의 1·2번째 바이트) → 경계까지 내림
        assert_eq!(AppState::byte_offset_to_chars(text, 4), 1);
        assert_eq!(AppState::byte_offset_to_chars(text, 5), 1);
        assert_eq!(AppState::byte_offset_to_chars(text, 6), 2);
        // 빈 텍스트(미지원 마커)
        assert_eq!(AppState::byte_offset_to_chars("", 7), 0);
    }

    /// 한자 교체 판별자 — `한자(漢字)` 서식이 순방향으로 오판되지 않아야 한다.
    /// (`apply_auto_typefix` 는 Wayland 오브젝트가 있어야 돌아가므로 판별식만 검증)
    #[test]
    fn hanja_discriminator_is_disjoint_from_autotypefix_commits() {
        let is_hanja = |s: &str| s.chars().any(|c| !c.is_ascii() && !c.is_hangul());

        // 한자 출력 서식 3종
        assert!(is_hanja("大韓民國"));
        assert!(is_hanja("대한민국(大韓民國)"));
        assert!(is_hanja("大韓民國(대한민국)"));

        // AutoTypeFix 순방향(한글)·역방향(ASCII) 커밋 — 종전 경로 바이트 동일
        assert!(!is_hanja("대한민국"));
        assert!(!is_hanja("ㄷㅐㅎㅏㄴ"));
        assert!(!is_hanja("hello world"));
        assert!(!is_hanja(""));
    }

    #[test]
    fn only_forwarded_non_modifier_press_drops_commit_tail() {
        // ㅎㅏㄱㄱ 의 두 번째 ㄱ 이 '학' 을 확정한 뒤 그 키를 떼면(앱으로 뗌 포워딩) 꼬리가
        // 남아야 다음 ㅛ 의 끌어오기가 '학' 3바이트를 지운다.
        assert!(!forward_changes_text(34, KeyState::Released as u32));
        assert!(!forward_changes_text(42, KeyState::Pressed as u32)); // LeftShift
        assert!(!forward_changes_text(29, KeyState::Pressed as u32)); // LeftCtrl
        assert!(forward_changes_text(14, KeyState::Pressed as u32)); // BackSpace
        assert!(forward_changes_text(57, KeyState::Pressed as u32)); // Space
        let mut tail = String::from("학");
        assert_eq!(take_tail_bytes(&mut tail, 1), Some(3));
    }

    #[test]
    fn tail_bytes_counts_hangul_and_ascii_exactly() {
        let mut t = String::from("ab학");
        assert_eq!(take_tail_bytes(&mut t, 1), Some(3), "한→한 교체: 한글 1자 = 3바이트");
        assert_eq!(t, "ab");
        assert_eq!(take_tail_bytes(&mut t, 2), Some(2));
        assert_eq!(t, "");
        let mut t = String::from("가");
        assert_eq!(take_tail_bytes(&mut t, 2), None, "꼬리 밖 글자는 모른다");
        assert_eq!(t, "", "모르면 꼬리를 비운다");
    }
}
