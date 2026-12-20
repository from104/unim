//! XIM 핸들러 모듈
//!
//! XIM 프로토콜 이벤트를 처리하고 DBus를 통해 UNIM 데몬과 연동합니다.

use std::ffi::CString;
use std::num::NonZeroU32;
use std::os::raw::c_int;
use std::sync::atomic::{AtomicBool, Ordering};

use ahash::AHashMap;
use tokio::sync::mpsc;
use x11rb::connection::Connection;
use x11rb::protocol::xproto::{ConfigureNotifyEvent, KeyPressEvent};

use unim::config::Config;
use unim::unim_log;

use xim::{
    x11rb::{HasConnection, X11rbServer},
    InputContext, InputStyle, Server, ServerError, ServerHandler, UserInputContext, XimConnections,
};

use crate::dbus_client::{DbusRequest, DbusResponse, PopupEvent};
use crate::pe_window::PeWindow;

/// 단독으로 눌렸을 때 조합에 영향을 줄 수 없는 수식키 keysym 인가.
///
/// Shift/Control/Alt/Meta/Super/Hyper/AltGr(ISO_Level3_Shift)/Mode_switch/
/// CapsLock/NumLock 등. 이 키들은 눌림만으로는 글자도 조합 변화도 만들지
/// 않는다(조합에 반영되는 건 *다음* 글자키의 state 비트다).
fn is_pure_modifier_keysym(keysym: u32) -> bool {
    matches!(
        keysym,
        0xffe1..=0xffee // Shift_L..Hyper_R (Shift/Control/Caps/ShiftLock/Meta/Alt/Super/Hyper)
            | 0xfe03 // ISO_Level3_Shift (AltGr)
            | 0xff7e // Mode_switch
            | 0xff7f // Num_Lock
    )
}

/// 엔진 응답이 "수식키 단독 눌림에 변화 없음" 이면 true — 이때 preedit 을
/// 건드리지 말고 키만 앱으로 통과시켜야 한다.
///
/// 데몬은 수식키 단독 눌림에 `(consumed=false, preedit="", commit="")` 를
/// 돌려준다. 빈 preedit 은 "변화 없음" 이지 "조합 종료" 가 아니므로, 이를
/// 그대로 그리면 조합 중이던 preedit 이 지워지고(`preedit_cache` 가 비어
/// idle 로 오인) 뒤이어 앱이 보내는 스팟 갱신이 "기대되지 않은 점프" 로
/// 판정돼 Reset 이 조합(ㄱ·가)을 조기 확정한다 — rkT␣ 가 "갔" 이 아니라
/// "가ㅆ" 가 되던 원인. 스팟 판정 쪽에서 시간창으로 걸러내는 대신 원인
/// (빈 preedit 오해석)을 막으므로 진짜 클릭 점프 판정은 그대로 유지된다.
fn is_modifier_noop(keysym: u32, consumed: bool, commit: &str, preedit: &str) -> bool {
    !consumed && commit.is_empty() && preedit.is_empty() && is_pure_modifier_keysym(keysym)
}

/// KeyCode 이름에서 X11 keysym으로 변환
fn keycode_name_to_keysym(name: &str) -> Option<u32> {
    match name {
        "Hanja" => Some(0xff34),  // XK_Hangul_Hanja
        "Korean" => Some(0xff31), // XK_Hangul
        "F1" => Some(0xffbe),
        "F2" => Some(0xffbf),
        "F3" => Some(0xffc0),
        "F4" => Some(0xffc1),
        "F5" => Some(0xffc2),
        "F6" => Some(0xffc3),
        "F7" => Some(0xffc4),
        "F8" => Some(0xffc5),
        "F9" => Some(0xffc6),
        "F10" => Some(0xffc7),
        "F11" => Some(0xffc8),
        "F12" => Some(0xffc9),
        "RightAlt" => Some(0xffea),     // XK_Alt_R
        "LeftAlt" => Some(0xffe9),      // XK_Alt_L
        "RightControl" => Some(0xffe4), // XK_Control_R
        "LeftControl" => Some(0xffe3),  // XK_Control_L
        "RightShift" => Some(0xffe2),   // XK_Shift_R
        "LeftShift" => Some(0xffe1),    // XK_Shift_L
        "Space" => Some(0x0020),
        "Escape" => Some(0xff1b),
        "CapsLock" => Some(0xffe5),
        _ => None,
    }
}

/// 입력 컨텍스트별 상태
pub struct UnimInputContext {
    /// DBus 컨텍스트 경로
    context_path: String,
    /// preedit 윈도우 ID (Over-The-Spot 스타일일 때만 사용)
    pe_window: Option<NonZeroU32>,
    /// preedit 윈도우를 표시할지 여부
    show_preedit_window: bool,
    /// 현재 preedit 문자열 (캐시)
    preedit_cache: String,
}

impl UnimInputContext {
    fn new(context_path: String, input_style: InputStyle) -> Self {
        // CALLBACKS(ON-THE-SPOT) 를 광고하지 않으므로(input_styles() 참조) GTK3 는
        // PREEDIT_NOTHING 으로 협상해 온다 — GTK 의 ALLOWED_MASK(gtkimcontextxim.c:
        // 183-184) 에 PREEDIT_POSITION 이 없기 때문이다. 그런 NOTHING 클라이언트도
        // preedit 을 볼 수 있어야 하므로 서버 자체 PeWindow 렌더링을 켠다 — GTK 는
        // 협상된 스타일과 무관하게 spot 좌표를 XSetICValues 로 계속 보내 온다
        // (gtkimcontextxim.c:771-796), 그 좌표로 PeWindow 를 띄울 수 있다.
        let show_preedit_window = !input_style.contains(InputStyle::PREEDIT_CALLBACKS);

        Self {
            context_path,
            pe_window: None,
            show_preedit_window,
            preedit_cache: String::new(),
        }
    }
}

/// X11 이벤트 마스크 (KeyPress)
const EVENT_MASK: u32 = 1;

/// UNIM XIM 핸들러
pub struct UnimHandler {
    #[allow(dead_code)]
    config: Config,
    /// preedit 윈도우들 (윈도우 ID -> PeWindow)
    preedit_windows: AHashMap<NonZeroU32, PeWindow>,
    /// Xlib Display (단일 연결, 핸들러가 소유)
    display: *mut x11::xlib::Display,
    /// 스크린 번호 (c_int)
    screen: c_int,
    /// DBus 클라이언트 (요청 전송 채널)
    dbus_tx: mpsc::Sender<DbusRequest>,
    /// 한자/특수문자 키 keysym 목록 (설정 기반)
    hanja_keysyms: Vec<u32>,
    /// 마지막 포커스된 IC 정보 (AutoTypeFix commit용)
    /// (client_win, input_method_id, input_context_id)
    last_focused_ic_info: Option<(u32, std::num::NonZeroU16, std::num::NonZeroU16)>,
    /// 마지막 포커스된 앱 윈도우 (AutoTypeFix BackSpace 전송용)
    last_focused_app_window: Option<u64>,
    /// 마지막 포커스된 IC의 DBus 컨텍스트 경로 (AutoTypeFix Reset용)
    last_focused_context_path: Option<String>,
    /// AutoTypeFix 자가 주입 BackSpace 카운터
    /// XTestFakeKeyEvent로 주입한 BackSpace가 XIM 서버로 재진입할 때
    /// 엔진 처리 없이 그대로 앱에 통과시키기 위한 카운터.
    /// 주입 직전에 delete_chars 만큼 증가, handle_forward_event에서 BackSpace
    /// 감지 시 감소시키고 Ok(false)로 반환하여 클라이언트에 전달.
    self_backspace_pending: u32,
    /// 다음 자가 주입 BackSpace 를 메인 루프 복귀 시(`process_deferred_autofix`) 넣어야 하는지.
    ///
    /// BS 는 **한 번에 1개씩**, 직전 BS 의 ForwardEvent 가 앱으로 되돌아간 뒤에 주입한다.
    /// 한꺼번에 넣으면 되돌린 이벤트가 앱 큐에 겹쳐 쌓이는데, libX11 은 "IM 이 되돌린
    /// 이벤트" 표시를 IM 단위 단일 플래그(FABRICATED — imDefLkup.c `_XimProcEvent` 가
    /// 세우고 imDefFlt.c 필터가 한 번 통과시키며 지움)로 관리해 첫 개만 앱에 주고 나머지는
    /// 새 키로 보고 IM 에 다시 보낸다 → 카운터가 이미 0 이라 commit 뒤에 앱에 도착해 확정
    /// 텍스트를 지운다(2026-09 docker L3 실측: 한자 단어 교체 "대한민국" → "대한大韓").
    self_backspace_inject_next: bool,
    /// AutoTypeFix 지연 교정 (commit_text, preedit_text)
    /// N+1번째(마지막) BS의 handle_forward_event에서 pending==0 시
    /// 진짜 user_ic.ic로 commit+preedit 실행하고 Ok(true)로 소비.
    deferred_autofix: Option<(String, String)>,
    /// AutoTypeFix 시그널 수신 시점의 DBus 컨텍스트 경로
    autofix_context_path: Option<String>,
    /// 교체(BS 체인) 중에 사용자가 친 키 이벤트. 체인이 끝나면 이 핸들러에 그대로 다시
    /// 넣는다(X 서버를 거치지 않는다 — XTest 재주입은 아직 눌린 키의 press 를 반복으로 바꾸고
    /// 뒤따르는 실제 release 와 얽혀 키를 잃었다, L3 키 겹침 실측). 체인 중에 엔진에 보내면 엔진은 이미 교체 뒤 상태라 그 키의 preedit 이
    /// 먼저 그려지고, 체인 끝의 지연 preedit(교체 시점 값)이 그것을 덮어쓴다. 모음 끌어오기
    /// (낱말 한가운데서 교체)는 다음 키가 체인 도중에 오는 것이 보통이다.
    held_keys: Vec<KeyPressEvent>,
    /// 정지로 포기한 체인의, 이미 주입돼 아직 돌아오지 않은 자가 BS. 돌아오면 사용자 ⌫ 로
    /// 엔진에 넣지 않고 흡수한다. 값은 그 BS 가 체인의 마지막(N+1번째, 앱에 안 보냄)인지.
    stale_self_bs: Option<(std::time::Instant, String)>,
    /// 교체 체인을 시작한 시각. BS 가 끝내 돌아오지 않으면 일정 시간 뒤 포기하고 보류 키를 푼다.
    autofix_started: Option<std::time::Instant>,
    /// 자가 BS 주입을 사용자의 물리 BackSpace 가 떼질 때까지 미루는 중인가. 교체 신호는 ⌫ 되돌리기
    /// 때 그 키가 아직 눌린 동안 도착하는데, 눌린 키와 같은 키코드의 XTest press 는 X 서버가
    /// 버린다. 메인 루프 유휴 틱이 뗌을 확인해 주입한다(GTK 모듈의 `autofix_inject_bs_cb` 와 같다).
    bs_inject_waiting: bool,
    /// 뗌 확인 횟수. [`Self::BS_RELEASE_MAX_TRIES`] 를 넘으면 눌린 채로 주입한다.
    bs_inject_tries: u32,
    /// 확정과 함께 앱으로도 가야 하는 키(대표적으로 조합 중 Enter)를 XTest 로
    /// 재주입할 때, 되돌아온 그 키를 알아보기 위한 1회용 표시.
    /// 없으면 재주입 → 또 확정 판정 → 재주입 … 으로 돌 수 있다.
    replayed_key: Option<u8>,
    /// AutoTypeFix commit/preedit 처리 중 재진입 방지 플래그.
    /// XIM crate가 server.commit()/preedit_draw() 시 keycode=0 가상 이벤트를
    /// handle_forward_event로 재진입시키므로, 이를 무시하기 위한 가드.
    autofix_commit_guard: bool,
    /// dedupe: `handle_reset_ic` 가 `ResetIcReply` 로 커밋 문자열을 동기 반환한
    /// 직후 데몬이 같은 값을 `CommitText` 시그널로 또 발행하므로, 그 값을
    /// 기억해 두었다가 1회만 skip 한다.
    ///
    /// 배경: `handle_reset_ic` 는 XIM 계약대로 preedit 을 동기 반환하고,
    /// 클라이언트는 그 문자열을 **조합이 시작된 자리**에 커밋한다. 그런데 같은
    /// 경로에서 보낸 `DbusRequest::Reset` 때문에 데몬이
    /// (`unim-dbus/src/service.rs` 의 `reset()`) 비운 조합을 `CommitText`
    /// 시그널로도 발행하고, 이게 팝업 커밋용 구독을 타고 들어와
    /// `server.commit()` 으로 한 번 더 들어간다. 시그널은 비동기라 앱이 이미
    /// 캐럿을 옮긴 뒤에 도착하므로 두 번째 글자가 클릭한 자리에 박힌다.
    ///
    /// GTK 모듈의 `pending_skip_commit`
    /// (`unim-frontends/gtk-common/src/unim_dbus_client.c`) 과 같은 방식이다.
    /// 만료 시각을 두지 않는 것도 의도적이다 — XIM 은 `dbus_tx` 채널 →
    /// `proxy.reset().await` → 데몬 → 시그널로 돌아오느라 왕복이 길어서
    /// (실측 로그에서 1초 가까이) 시한을 두면 늦은 메아리를 놓친다.
    pending_skip_commit: Option<String>,
    /// 한자 단어 입력 — XIM 스팟 점프 Reset([Q9](a), 계획 §4 XIM 행 (b)).
    ///
    /// XIM 은 surrounding 개념이 없어 §2.2.3 접두 검증을 건너뛰므로, 마우스
    /// 클릭으로 캐럿이 옮겨간 뒤 한자키를 누르면 엉뚱한 자리의 글자를
    /// 지운다(오삭제). 앱이 캐럿 이동마다 `SetICValues` 로 스팟 위치를
    /// 보고하는 걸 이용해, "IM 자신이 유발하지 않은 스팟 갱신" 을 사용자
    /// 클릭으로 간주하고 idle 이면 엔진을 `Reset` 한다(리셋은 값싸지 않으므로
    /// 판정은 보수적으로 — 오탐은 재파싱 1회 비용, 미탐은 오삭제).
    ///
    /// 우리가 스스로 commit/preedit_draw 를 보낸 직후에는 그로 인한 스팟
    /// 보고가 뒤따를 것을 안다 — 그 1회는 "기대된 갱신" 으로 소비하고
    /// Reset 을 걸지 않는다.
    spot_update_expected: bool,
    /// 위 판정으로 이번 idle 구간에 이미 Reset 을 보냈으면 true.
    /// 다음 commit/preedit_draw(=새 idle 구간의 시작)에서 해제한다 —
    /// "idle 구간당 1회" 디바운스.
    spot_reset_sent: bool,
    /// 직전에 관찰한 절대 스팟 좌표(화면 기준 `(x, y)`) — 판정 결과와
    /// 무관하게 매 보고마다 갱신한다. 보조 판정 — 다음 갱신이 이 좌표보다 y 가
    /// 다르거나 x 가 작아지면(같은 줄에서 왼쪽으로 후퇴) `expect` 여부와
    /// 무관하게 무조건 Reset. 앱은 커밋마다 스팟을 전진 보고하므로, 후퇴는
    /// 커밋이 유발할 수 없는 신호다.
    last_ime_spot: Option<(i32, i32)>,
}

impl UnimHandler {
    pub fn new(
        screen_num: usize,
        config: Config,
        dbus_tx: mpsc::Sender<DbusRequest>,
    ) -> Result<Self, String> {
        // 단일 Xlib Display 연결 열기
        let display = unsafe {
            let display_name = std::env::var("DISPLAY").unwrap_or_else(|_| ":0".to_string());
            let display_cstr = CString::new(display_name).unwrap();
            x11::xlib::XOpenDisplay(display_cstr.as_ptr())
        };

        if display.is_null() {
            return Err("XOpenDisplay failed: X11 서버에 연결할 수 없습니다".to_string());
        }
        // 비치명 X 에러로 서버가 죽지 않게 기본 핸들러를 기록형으로 바꾼다([`log_x_error`]).
        unsafe {
            x11::xlib::XSetErrorHandler(Some(log_x_error));
        }

        let hanja_keysyms = config
            .engine
            .hanja_keys
            .iter()
            .filter_map(|name| keycode_name_to_keysym(name))
            .collect();

        Ok(Self {
            config,
            preedit_windows: AHashMap::new(),
            display,
            screen: screen_num as c_int,
            dbus_tx,
            hanja_keysyms,
            last_focused_ic_info: None,
            last_focused_app_window: None,
            last_focused_context_path: None,
            self_backspace_pending: 0,
            self_backspace_inject_next: false,
            deferred_autofix: None,
            autofix_context_path: None,
            held_keys: Vec::new(),
            stale_self_bs: None,
            autofix_started: None,
            bs_inject_waiting: false,
            bs_inject_tries: 0,
            replayed_key: None,
            autofix_commit_guard: false,
            pending_skip_commit: None,
            spot_update_expected: false,
            spot_reset_sent: false,
            last_ime_spot: None,
        })
    }

    /// 스팟 점프 Reset 판정의 기준점 갱신 — commit/preedit_draw 로 우리가
    /// 스스로 화면을 바꾼 직후 호출한다. 뒤따르는 스팟 보고 1회는 "기대된
    /// 갱신" 으로 소비되고, idle 구간 디바운스도 새로 연다.
    fn mark_spot_update_expected(&mut self) {
        self.spot_update_expected = true;
        self.spot_reset_sent = false;
    }

    /// `CommitText` 시그널이 방금 동기 반환한 커밋의 메아리인지 판정하고 소비한다.
    fn take_pending_skip_commit(&mut self, text: &str) -> bool {
        if self.pending_skip_commit.as_deref() == Some(text) {
            self.pending_skip_commit = None; // 1회용
            return true;
        }
        false
    }

    /// DBus 요청 전송 (동기적 - 블로킹)
    fn send_dbus_request(&self, request: DbusRequest) -> Option<DbusResponse> {
        let (response_tx, response_rx) = std::sync::mpsc::channel();

        // 요청과 함께 응답 채널 전송
        let request_with_response = match request {
            DbusRequest::ProcessKey {
                context_path,
                keyval,
                keycode,
                state,
                ..
            } => DbusRequest::ProcessKey {
                context_path,
                keyval,
                keycode,
                state,
                response: Some(response_tx),
            },
            DbusRequest::CreateContext {
                client_name,
                window_id,
                ..
            } => DbusRequest::CreateContext {
                client_name,
                window_id,
                response: Some(response_tx),
            },
            DbusRequest::FocusOut { context_path, .. } => DbusRequest::FocusOut {
                context_path,
                response: Some(response_tx),
            },
            DbusRequest::GetHanjaCandidates { context_path, .. } => {
                DbusRequest::GetHanjaCandidates {
                    context_path,
                    response: Some(response_tx),
                }
            }
            DbusRequest::SelectHanja {
                context_path,
                index,
                ..
            } => DbusRequest::SelectHanja {
                context_path,
                index,
                response: Some(response_tx),
            },
            DbusRequest::GetSpecialCharCandidates { context_path, .. } => {
                DbusRequest::GetSpecialCharCandidates {
                    context_path,
                    response: Some(response_tx),
                }
            }
            DbusRequest::SelectSpecialChar {
                context_path,
                index,
                ..
            } => DbusRequest::SelectSpecialChar {
                context_path,
                index,
                response: Some(response_tx),
            },
            DbusRequest::CancelHanja { context_path, .. } => DbusRequest::CancelHanja {
                context_path,
                response: Some(response_tx),
            },
            DbusRequest::CancelSpecialChar { context_path, .. } => DbusRequest::CancelSpecialChar {
                context_path,
                response: Some(response_tx),
            },
            other => other,
        };

        // tokio 채널에 전송 (blocking)
        if self.dbus_tx.blocking_send(request_with_response).is_err() {
            return None;
        }

        // 응답 대기 (타임아웃 500ms)
        response_rx
            .recv_timeout(std::time::Duration::from_millis(500))
            .ok()
    }

    /// Expose 이벤트 처리
    pub fn expose<C: Connection + xim::x11rb::HasConnection>(
        &mut self,
        window: u32,
        _conn: &C,
    ) -> Result<(), x11rb::errors::ConnectionError> {
        if let Some(w) = NonZeroU32::new(window) {
            if let Some(pe) = self.preedit_windows.get_mut(&w) {
                pe.expose(self.display);
            }
        }

        Ok(())
    }

    /// ConfigureNotify 이벤트 처리
    pub fn configure_notify(&mut self, event: &ConfigureNotifyEvent) {
        if let Some(win) = NonZeroU32::new(event.window) {
            if let Some(pe) = self.preedit_windows.get_mut(&win) {
                unim_log!(
                    "XIM_HANDLER",
                    "ConfigureNotify: window={}, width={}, height={}",
                    event.window,
                    event.width,
                    event.height
                );
                pe.configure_notify(*event, self.display);
            }
        }
    }

    /// PeWindow 가 받는 X 이벤트(Expose 등)를 처리한다. 메인 루프가 매 회 부른다.
    ///
    /// PeWindow 는 x11rb 연결이 아니라 Xlib `self.display` 로 만든 창이라, 그 이벤트는
    /// x11rb `poll_for_event` 에 오지 않고 Xlib 큐에 쌓인다. 예전에는 이 큐를 아무도
    /// 읽지 않아 (1) 조합창이 가려졌다 드러나거나 앱이 다시 그려 지워져도 다시 그리지
    /// 않았고 — 다음 키가 올 때까지 조합 중 자모가 안 보였다 — (2) 창을 만들 때마다
    /// MapNotify·ConfigureNotify·Expose 가 큐에 영영 쌓였다.
    pub fn pump_pe_window_events(&mut self) {
        if self.display.is_null() {
            return;
        }
        unsafe {
            // 한 번에 처리할 양을 묶어 둔다 — 남은 것은 다음 회차에.
            let mut budget = 256;
            while budget > 0 && x11::xlib::XPending(self.display) > 0 {
                budget -= 1;
                let mut ev: x11::xlib::XEvent = std::mem::zeroed();
                x11::xlib::XNextEvent(self.display, &mut ev);
                if ev.get_type() == x11::xlib::MappingNotify {
                    // 이 연결의 키맵 캐시(XKeysymToKeycode 등)를 새로 고친다.
                    x11::xlib::XRefreshKeyboardMapping(&mut ev.mapping);
                } else if ev.get_type() == x11::xlib::Expose && ev.expose.count == 0 {
                    if let Some(w) = NonZeroU32::new(ev.expose.window as u32) {
                        if let Some(pe) = self.preedit_windows.get_mut(&w) {
                            pe.expose(self.display);
                        }
                    }
                }
            }
        }
    }

    /// Preedit 표시
    fn preedit<C: Connection + xim::x11rb::HasConnection>(
        &mut self,
        server: &mut X11rbServer<C>,
        user_ic: &mut UserInputContext<UnimInputContext>,
        preedit_str: &str,
    ) -> Result<(), ServerError> {
        // preedit 캐시 업데이트
        user_ic.user_data.preedit_cache = preedit_str.to_string();

        let is_callbacks = user_ic
            .ic
            .input_style()
            .contains(InputStyle::PREEDIT_CALLBACKS);

        // ON-THE-SPOT(PREEDIT_CALLBACKS) 로 명시 협상된 IC 에만 XIM 프로토콜
        // preedit 콜백을 보낸다. CALLBACKS 를 협상 목록에서 뺀 이유는
        // input_styles() 주석 참조 — NOTHING/POSITION IC 는 이 경로 대신 아래
        // PeWindow 자체 렌더링으로 preedit 을 받는다.
        if is_callbacks {
            server.preedit_draw(&mut user_ic.ic, preedit_str)?;
        }

        // PREEDIT_CALLBACKS가 아니면 Over-The-Spot 렌더링도 수행
        if !is_callbacks {
            if !user_ic.user_data.show_preedit_window {
                return Ok(());
            }

            if preedit_str.is_empty() {
                // PeWindow 정리
                if let Some(pe_id) = user_ic.user_data.pe_window.take() {
                    if let Some(pe) = self.preedit_windows.remove(&pe_id) {
                        unim_log!("XIM_HANDLER", "PeWindow 삭제: id={}", pe_id);
                        pe.clean(self.display, self.screen);
                    }
                }
                return Ok(());
            }

            // PeWindow로 렌더링
            if let Some(pe_id) = user_ic.user_data.pe_window {
                if let Some(pe) = self.preedit_windows.get_mut(&pe_id) {
                    pe.set_preedit(preedit_str);
                    pe.refresh(self.display);
                    pe.move_to(self.display, user_ic.ic.preedit_spot());
                }
            } else {
                // 새 PeWindow 생성
                let mut pe = PeWindow::new(
                    self.display,
                    self.screen,
                    user_ic.ic.app_win(),
                    user_ic.ic.preedit_spot(),
                )?;

                let pe_id = pe.window();
                user_ic.user_data.pe_window = Some(pe_id);

                pe.set_preedit(preedit_str);
                pe.refresh(self.display);

                self.preedit_windows.insert(pe_id, pe);
                unim_log!("XIM_HANDLER", "PeWindow 생성: id={}", pe_id);
            }
        }

        Ok(())
    }

    /// Over-The-Spot preedit 윈도우 정리 (PREEDIT_CALLBACKS 에서는 없으므로 noop).
    fn drop_pe_window(&mut self, user_ic: &mut UserInputContext<UnimInputContext>) {
        if let Some(pe_id) = user_ic.user_data.pe_window.take() {
            if let Some(pe) = self.preedit_windows.remove(&pe_id) {
                unim_log!("XIM_HANDLER", "PeWindow 삭제: id={}", pe_id);
                pe.clean(self.display, self.screen);
            }
        }
    }

    fn clear_preedit<C: Connection + xim::x11rb::HasConnection>(
        &mut self,
        server: &mut X11rbServer<C>,
        user_ic: &mut UserInputContext<UnimInputContext>,
    ) -> Result<(), ServerError> {
        user_ic.user_data.preedit_cache.clear();

        // 그리기(send_preedit)와 대칭으로, ON-THE-SPOT 명시 협상 IC 에만 XIM
        // 지우기 콜백을 보낸다. NOTHING/POSITION IC 는 아래 PeWindow 정리가 전부다.
        // (xim 크레이트의 preedit_started 가드 덕에 게이트 없이도 오늘은 no-op 이지만,
        // 그 내부 상태에 안전성을 위임하지 않도록 여기서 명시적으로 막는다.)
        if user_ic
            .ic
            .input_style()
            .contains(InputStyle::PREEDIT_CALLBACKS)
        {
            server.preedit_draw(&mut user_ic.ic, "")?;
        }

        // PeWindow도 정리
        if let Some(pe_id) = user_ic.user_data.pe_window.take() {
            if let Some(pe) = self.preedit_windows.remove(&pe_id) {
                unim_log!("XIM_HANDLER", "PeWindow 삭제: id={}", pe_id);
                pe.clean(self.display, self.screen);
            }
        }

        // clear_preedit 은 handle_reset_ic(캐럿 위치에 동기 커밋 동반)·
        // handle_unset_focus(focus-out 직전 캐럿 위치 커밋 동반) 뒤에서
        // 불린다 — 뒤따를 스팟 보고를 "기대된 갱신" 으로 미리 표시해 둔다.
        self.mark_spot_update_expected();

        Ok(())
    }

    /// commit + preedit 송출 SSOT 헬퍼.
    ///
    /// **XIM 은 다른 프런트엔드와 순서가 반대다** — 새 preedit 을 commit **보다
    /// 먼저** 보낸다. IME_BEHAVIOR.md §8.1 의 commit→preedit 순서에 대한 XIM
    /// 전용 예외이며, 근거는 아래 실측이다.
    ///
    /// ON-THE-SPOT(`PREEDIT_CALLBACKS`) 클라이언트는 하나의 키에 대한 응답을
    /// 처리하다가 **`Commit` 을 만나면 그 뒤에 온 메시지를 더 이상 처리하지
    /// 않는다.** 서버가 한 배치로 내보낸
    /// `PreeditDraw(empty) → PreeditDone → Commit → PreeditStart → PreeditDraw`
    /// 중 클라이언트가 실제로 소화한 것은 앞의 `PreeditDraw(empty)` 와 `Commit`
    /// 뿐이었고, 뒤따르는 `PreeditStart`/`PreeditDraw` 는 `PreeditStartReply`
    /// 조차 오지 않은 채 사라졌다(자체 Xlib 클라이언트·GTK3 XIM 모듈 양쪽에서
    /// 동일). 그래서 커밋 직후의 첫 자모가 화면에 안 나타나고 다음 자모가
    /// 들어와야 보이던 것이다 — 0.3.0 부터 "미해결" 로 적혀 있던 그 증상이다.
    ///
    /// 이 순서로 바꾸면 preedit 이 `Commit` 앞에 있으므로 반드시 처리된다.
    /// 실측: 키마다 `Preedit "ㄹ"` → `입력 "ㄹ"` 이 같은 키 안에서 순서대로
    /// 찍히고, 커밋 수도 정확하다(4타 → 커밋 3 + preedit 1).
    ///
    /// 이전 구현은 commit 직전에 `clear_preedit()` 을 강제 호출했는데,
    /// IME_BEHAVIOR.md §8.1 의 주의사항("commit 전에 `clear_preedit()` 를
    /// 호출하면 안 됨 — PreeditDone 이 먼저 전송되어 일부 클라이언트에서
    /// 세션이 닫힘")을 정면으로 어기는 코드였다. 함께 제거했다.
    ///
    /// AutoTypeFix N+1 BS 분기(handle_forward_event 내 deferred_autofix 처리)는
    /// XTest 가짜 이벤트 주입 + per-key sleep 컨텍스트라 별개 동작 — 본
    /// 함수 변경의 영향 범위 밖.
    fn commit_then_preedit<C: Connection + xim::x11rb::HasConnection>(
        &mut self,
        server: &mut X11rbServer<C>,
        user_ic: &mut UserInputContext<UnimInputContext>,
        commit_text: &str,
        preedit_text: &str,
    ) -> Result<(), ServerError> {
        let has_commit = !commit_text.is_empty();
        let has_preedit = !preedit_text.is_empty();

        // [1단계] preedit 갱신을 먼저. Commit 뒤로 밀면 클라이언트가 버린다.
        if has_preedit {
            self.preedit(server, user_ic, preedit_text)?;
        } else {
            // 조합 종료 — 내용만 비우고 PreeditStart/Done 사이클은 유지한다.
            // 여기서 PreeditDone 까지 보내면 commit 보다 먼저 나가게 되어 일부
            // 클라이언트가 세션을 닫는다(IME_BEHAVIOR.md §8.1 주의사항).
            // 사이클은 focus-out / reset 에서 정상적으로 닫힌다.
            user_ic.user_data.preedit_cache.clear();
            // preedit() 과 대칭 게이트 — ON-THE-SPOT(PREEDIT_CALLBACKS) 로 명시
            // 협상된 IC 에만 XIM 프로토콜 clear 콜백을 보낸다.
            if user_ic
                .ic
                .input_style()
                .contains(InputStyle::PREEDIT_CALLBACKS)
            {
                server.preedit_clear_keep_session(&mut user_ic.ic)?;
            }
            self.drop_pe_window(user_ic);
        }
        server.conn().flush().ok();

        // [2단계] commit
        if has_commit {
            server.commit(&user_ic.ic, commit_text)?;
            server.conn().flush().ok();
        }

        // 커밋·preedit 어느 쪽이든 화면을 바꿨으면 뒤따를 스팟 보고 1회를
        // "기대된 갱신" 으로 미리 표시해 둔다(XIM 스팟 점프 Reset, U5 (b)).
        if has_commit || has_preedit {
            self.mark_spot_update_expected();
        }

        Ok(())
    }

    /// DBus 팝업 시그널 처리 (main.rs 이벤트 루프에서 호출)
    pub fn handle_popup_event<C: Connection + xim::x11rb::HasConnection>(
        &mut self,
        event: PopupEvent,
        server: &mut X11rbServer<C>,
        connections: &mut XimConnections<UnimInputContext>,
    ) -> Result<(), ServerError> {
        match event {
            PopupEvent::Navigate { .. } => {
                // Standalone 모드: unim-gui-gtk가 Navigate 시그널을 직접 수신해서 처리
            }
            PopupEvent::Hide => {
                // Standalone 모드: unim-gui-gtk가 HidePopup 시그널을 직접 수신해서 처리
            }
            PopupEvent::ShowHanja { .. } | PopupEvent::ShowSpecial { .. } => {
                // Standalone 모드: unim-gui-gtk가 Show* 시그널을 직접 수신해서 처리
            }
            PopupEvent::ShowEmoji { .. } => {
                // Standalone 모드: unim-gui-gtk가 ShowEmojiPopupV2 시그널을 직접 수신해서 처리
            }
            PopupEvent::AutoTypeFix {
                delete_chars,
                commit_text,
                preedit_text,
            } => {
                let _ = crate::dbus_client::AUTOFIX_SIGNALS_QUEUED.try_update(
                    Ordering::SeqCst,
                    Ordering::SeqCst,
                    |n| n.checked_sub(1),
                );
                // XIM: 백스페이스 N회 전송 후 교정 텍스트 커밋
                // 순방향(preedit 있음): commit + preedit 분리, 엔진 replay 유지
                // 역방향(preedit 없음): commit만, 엔진 Reset
                if let Some(_app_win) = self.last_focused_app_window {
                    unim_log!(
                        "XIM_HANDLER",
                        "AutoTypeFix: delete={}, commit={}자, preedit={}자",
                        delete_chars,
                        commit_text.chars().count(),
                        preedit_text.chars().count()
                    );

                    // 이전 AutoTypeFix가 미완료 상태면 폐기(보류 키는 새 체인 뒤로 넘긴다).
                    if self.deferred_autofix.is_some() {
                        unim_log!(
                            "XIM_HANDLER",
                            "AutoTypeFix: 이전 교정 미완료, 폐기 (pending_bs={})",
                            self.self_backspace_pending
                        );
                        self.deferred_autofix = None;
                        self.self_backspace_pending = 0;
                        self.self_backspace_inject_next = false;
                        self.autofix_context_path = None;
                    }

                    self.stale_self_bs = None;
                    self.autofix_context_path = self.last_focused_context_path.clone();
                    self.autofix_started = Some(std::time::Instant::now());

                    // 자가 주입 BackSpace 카운터: N+1 (마지막 1개는 commit 트리거로 소비)
                    self.self_backspace_pending = delete_chars + 1;
                    // commit/preedit 분리 저장 (순방향: preedit 있음, 역방향: 없음)
                    self.deferred_autofix = Some((commit_text.clone(), preedit_text.clone()));

                    // 첫 BS 1개만 주입한다. 나머지는 직전 BS 의 ForwardEvent 가 앱으로
                    // 되돌아간 뒤 메인 루프에서 하나씩(`self_backspace_inject_next` 문서).
                    self.self_backspace_inject_next = false;
                    self.bs_inject_tries = 0;
                    self.inject_or_wait();
                } else {
                    unim_log!("XIM_HANDLER", "AutoTypeFix: 활성 IC 없음, 무시");
                }
            }
            PopupEvent::CommitText { text } => {
                // 우리가 보낸 Reset 이 되쏘는 메아리는 여기서 걸러낸다. 이미
                // ResetIcReply 로 같은 글자를 제자리에 커밋했으므로, 이걸 통과시키면
                // 캐럿이 옮겨간 자리에 한 번 더 박힌다. (pending_skip_commit 주석 참조)
                if self.take_pending_skip_commit(&text) {
                    unim_log!("XIM_HANDLER", "CommitText 시그널 dedupe skip: {}자", text.chars().count());
                    return Ok(());
                }
                // Standalone popup 마우스 클릭 시 커밋. last_focused_ic_info에 캐시된
                // (client_win, im_id, ic_id)로 InputContext를 재구성해서 server.commit
                // 호출. server.commit 내부는 client_win + im_id + ic_id만 사용하므로
                // locale은 빈 문자열로 충분.
                if let Some((cw, im_id, ic_id)) = self.last_focused_ic_info {
                    // 외부 입력원(음성 등) 커밋: 데몬은 조합 글자와 외부 글자를 한 덩어리
                    // `CommitText(조합 글자 + 외부 글자)` 로 보낸다(모아치기 유휴 확정은 조합
                    // 글자만). 받은 글이 지금 그려 둔 조합으로 시작하면 조합창을 지우고 한 번에
                    // 커밋한다 — 안 지우면 남은 조합이 다음 Reset 때 한 번 더 커밋된다.
                    // 확정을 두 번 연달아 보내면 앱에서 순서가 뒤집히므로(libX11 이 읽지 않은
                    // XIM_COMMIT 을 목록 앞에 끼워 쌓는다 — LIFO, imDefLkup.c
                    // `_XimRegCommitInfo`) 합치는 일은 데몬이 한다. 예전에는 여기서 둘째
                    // 신호를 80ms 기다려 합쳤는데, 바쁜 기계에서 넘겨 " 음성한" 이 됐다.
                    // 껍데기 IC 로는 조합창을 못 지우므로 살아 있는 IC 를 찾는다.
                    let live_ic = self.last_focused_context_path.as_deref().and_then(|path| {
                        connections
                            .input_contexts_mut()
                            .find(|u| u.user_data.context_path == path)
                    });
                    if let Some(user_ic) = live_ic {
                        let shown = &user_ic.user_data.preedit_cache;
                        if !shown.is_empty() && text.starts_with(shown.as_str()) {
                            unim_log!(
                                "XIM_HANDLER",
                                "CommitText: 조합 글자로 시작 → 조합창 지우고 한 번에 커밋 ({}자 + {}자)",
                                shown.chars().count(),
                                text.chars().count() - shown.chars().count()
                            );
                            self.commit_then_preedit(server, user_ic, &text, "")?;
                            return Ok(());
                        }
                    }
                    let ic = InputContext::new(cw, im_id, ic_id, String::new());
                    match server.commit(&ic, &text) {
                        Ok(()) => {
                            unim_log!(
                                "XIM_HANDLER",
                                "CommitText (Standalone): {}자 → server.commit OK",
                                text.chars().count()
                            );
                            // 팝업 마우스 클릭 확정도 캐럿을 옮긴다 — 뒤따를
                            // 스팟 보고 1회를 기대된 갱신으로 표시(U5 (b)).
                            self.mark_spot_update_expected();
                        }
                        Err(e) => unim_log!(
                            "XIM_HANDLER",
                            "CommitText (Standalone): {}자 → server.commit 실패: {:?}",
                            text.chars().count(),
                            e
                        ),
                    }
                } else {
                    unim_log!(
                        "XIM_HANDLER",
                        "CommitText (Standalone): {}자 → 활성 IC 없음, 무시",
                        text.chars().count()
                    );
                }
            }
            PopupEvent::HanjaBookmarkChanged { .. } => {
                // Standalone 모드: unim-gui-gtk가 처리
            }
            PopupEvent::HanjaCandidatesReordered { .. } => {
                // Standalone 모드: unim-gui-gtk가 처리
            }
        }
        Ok(())
    }

    /// AutoTypeFix 지연 교정 처리 (메인 루프에서 호출)
    ///
    /// AutoTypeFix 자가 주입 BackSpace 1개(KeyPress+KeyRelease)를 XTest 로 넣는다.
    /// XSendEvent 는 send_event=True 라 modern app 이 무시하므로 XTestFakeKeyEvent
    /// (실제 하드웨어 이벤트로 인식)를 쓴다.
    ///
    /// 키코드는 매번 서버에서 새로 읽는다([`fresh_backspace_keycode`]). 찾지 못하면
    /// 주입하지 않고 `false` — 키코드 0 으로 XTestFakeInput 을 보내면 BadValue 다.
    ///
    /// 사용자의 물리 BackSpace 가 눌려 있으면 주입하지 않고 `None` 을 돌려준다(뗌을 기다린다).
    fn inject_self_backspace(&mut self) -> Option<bool> {
        unsafe {
            let bs_keycode = fresh_backspace_keycode(self.display);
            let cached = x11::xlib::XKeysymToKeycode(self.display, 0xff08);
            if cached != bs_keycode {
                unim_log!(
                    "XIM_HANDLER",
                    "BackSpace 키코드 불일치: Xlib 캐시={}, 서버={}",
                    cached,
                    bs_keycode
                );
            }
            if bs_keycode == 0 {
                unim_log!("XIM_HANDLER", "BackSpace 키코드 없음 — 자가 주입 생략");
                return Some(false);
            }
            let mut keys = [0 as std::os::raw::c_char; 32];
            x11::xlib::XQueryKeymap(self.display, keys.as_mut_ptr());
            let down = (keys[bs_keycode as usize / 8] as u8) & (1 << (bs_keycode % 8)) != 0;
            if down && self.bs_inject_tries < Self::BS_RELEASE_MAX_TRIES {
                self.bs_inject_tries += 1;
                return None;
            }
            if self.bs_inject_tries > 0 {
                unim_log!(
                    "XIM_HANDLER",
                    "자가 BackSpace 주입: 뗌 대기 {}회 (눌림 잔존={})",
                    self.bs_inject_tries,
                    down
                );
            }
            if down {
                // 눌린 채 만료됐다. 같은 키의 press 는 X 서버가 버리므로 먼저 release 를 넣는다.
                x11::xtest::XTestFakeKeyEvent(self.display, bs_keycode as u32, 0, 0);
            }
            x11::xtest::XTestFakeKeyEvent(self.display, bs_keycode as u32, 1, 0);
            x11::xtest::XTestFakeKeyEvent(self.display, bs_keycode as u32, 0, 0);
            x11::xlib::XFlush(self.display);
        }
        Some(true)
    }

    /// 뗌 확인 최대 횟수. 틱 간격(10ms)으로 0.5초이며 정지 판정(1.5초)보다 짧다.
    const BS_RELEASE_MAX_TRIES: u32 = 50;

    /// 포기한 체인의 늦은 자가 BS 를 흡수하는 유효 시간.
    const STALE_SELF_BS_TTL: std::time::Duration = std::time::Duration::from_secs(1);

    /// 자가 BS 를 주입하거나, 사용자 BackSpace 가 눌려 있으면 틱으로 미룬다. 주입 실패면 교체를 포기한다.
    fn inject_or_wait(&mut self) {
        match self.inject_self_backspace() {
            Some(true) => self.bs_inject_waiting = false,
            Some(false) => self.abandon_autofix(),
            None => self.bs_inject_waiting = true,
        }
    }

    /// 자가 주입이 불가능할 때 진행 중인 AutoTypeFix 상태를 버린다(교정 포기, 원문 유지).
    fn abandon_autofix(&mut self) {
        self.deferred_autofix = None;
        self.self_backspace_pending = 0;
        self.self_backspace_inject_next = false;
        self.bs_inject_waiting = false;
        self.autofix_context_path = None;
        self.drop_held_keys("교체 포기");
    }

    /// 교체 체인이 진행 중(보류 키 포함)인가.
    fn chain_active(&self) -> bool {
        self.self_backspace_pending > 0 || self.deferred_autofix.is_some() || !self.held_keys.is_empty()
    }

    /// 체인의 IC 가 포커스를 잃거나 파괴·리셋될 때 체인을 버린다. 이미 보낸 자가 BS 의 늦은 도착은
    /// 흡수하도록 표시하고 보류 키는 버린다. 엔진 Reset 은 호출한 경로가 따로 한다.
    fn drop_chain(&mut self) {
        let in_flight = self.self_backspace_pending > 0
            && !self.self_backspace_inject_next
            && !self.bs_inject_waiting;
        let path = self
            .autofix_context_path
            .clone()
            .or_else(|| self.last_focused_context_path.clone());
        self.stale_self_bs = in_flight
            .then(|| path.map(|p| (std::time::Instant::now(), p)))
            .flatten();
        self.abandon_autofix();
    }

    /// 이 IC 가 체인의 IC 인가(체인 경로를 모르면 보류 중인 키가 있는 체인으로 본다).
    fn is_chain_ic(&self, context_path: &str) -> bool {
        self.autofix_context_path
            .as_deref()
            .is_none_or(|p| p == context_path)
    }

    /// 체인이 멈췄다(앱이 오래 바쁘거나 BS 가 사라짐). 체인을 버리고 엔진을 Reset 해 끌어오기
    /// run 을 끊고, 아직 돌아오지 않은 자가 BS 는 돌아올 때 흡수한다. 보류 키는 버린다 —
    /// 교체가 반쯤 적용된 문서에 그 키를 넣으면 엉뚱한 글이 된다.
    fn stall_abandon(&mut self) {
        let path = self.autofix_context_path.clone();
        self.drop_chain();
        if let Some(path) = path {
            let _ = self
                .dbus_tx
                .blocking_send(DbusRequest::Reset { context_path: path });
        }
    }

    /// 보류 키를 버린다(재처리할 IC 문맥이 없는 포기 경로). 개수만 남긴다.
    fn drop_held_keys(&mut self, why: &str) {
        self.autofix_started = None;
        if !self.held_keys.is_empty() {
            unim_log!("XIM_HANDLER", "{} — 보류 키 {}개 버림", why, self.held_keys.len());
            self.held_keys.clear();
        }
    }

    /// 교체 체인이 끝난 뒤 보류 키를 친 순서대로 이 핸들러에 다시 넣는다. 엔진이 소비하지 않은
    /// 키는 xim 서버가 하듯 앱으로 ForwardEvent 로 돌려보낸다.
    fn redispatch_held_keys<C: Connection + HasConnection>(
        &mut self,
        server: &mut X11rbServer<C>,
        user_ic: &mut UserInputContext<UnimInputContext>,
    ) -> Result<(), ServerError> {
        self.autofix_started = None;
        let keys = std::mem::take(&mut self.held_keys);
        if keys.is_empty() {
            return Ok(());
        }
        unim_log!("XIM_HANDLER", "교체 끝 — 보류한 키 {}개 재처리", keys.len());
        let mut rest = keys.into_iter();
        while let Some(xev) = rest.next() {
            let consumed =
                <Self as ServerHandler<X11rbServer<C>>>::handle_forward_event(self, server, user_ic, &xev)?;
            if !consumed {
                let raw = xim::XEvent {
                    response_type: xev.response_type,
                    detail: xev.detail,
                    sequence: xev.sequence,
                    time: xev.time,
                    root: xev.root,
                    event: xev.event,
                    child: xev.child,
                    root_x: xev.root_x,
                    root_y: xev.root_y,
                    event_x: xev.event_x,
                    event_y: xev.event_y,
                    state: xev.state.into(),
                    same_screen: xev.same_screen,
                };
                xim::ServerCore::send_req(
                    server,
                    user_ic.ic.client_win(),
                    xim::Request::ForwardEvent {
                        input_method_id: user_ic.ic.input_method_id().get(),
                        input_context_id: user_ic.ic.input_context_id().get(),
                        serial_number: 0,
                        flag: xim::ForwardEventFlag::empty(),
                        xev: raw,
                    },
                )?;
            }
            // 이 키가 새 교체를 냈으면(시그널은 응답과 다른 태스크로 온다) 남은 키는 그 체인이
            // 끝날 때까지 다시 보류한다. 시그널이 늦게 큐에 들어올 수 있어 잠깐 기다린다.
            if rest.len() > 0 && Self::autofix_signal_arrives() {
                self.held_keys.extend(rest);
                self.autofix_started = Some(std::time::Instant::now());
                unim_log!(
                    "XIM_HANDLER",
                    "재처리 중 새 교체 — 남은 키 {}개 다시 보류",
                    self.held_keys.len()
                );
                return Ok(());
            }
        }
        Ok(())
    }

    /// AutoTypeFix 시그널이 큐에 있거나 곧 들어오는가(최대 5ms 기다림).
    fn autofix_signal_arrives() -> bool {
        use crate::dbus_client::AUTOFIX_SIGNALS_QUEUED;
        for _ in 0..5 {
            if AUTOFIX_SIGNALS_QUEUED.load(Ordering::SeqCst) > 0 {
                return true;
            }
            std::thread::sleep(std::time::Duration::from_millis(1));
        }
        AUTOFIX_SIGNALS_QUEUED.load(Ordering::SeqCst) > 0
    }

    /// 교체 체인이 이 시간 안에 끝나지 않으면 포기한다(BS 가 앱에서 사라진 경우 등).
    const AUTOFIX_STALL: std::time::Duration = std::time::Duration::from_millis(1500);

    /// 메인 루프 유휴 틱: 멈춘 교체 체인을 포기하고 보류 키를 푼다.
    pub fn tick(&mut self) {
        if self.bs_inject_waiting {
            self.inject_or_wait();
        }
        if self
            .autofix_started
            .is_some_and(|t| t.elapsed() > Self::AUTOFIX_STALL)
        {
            unim_log!("XIM_HANDLER", "AutoTypeFix 체인 정지 → 포기");
            self.stall_abandon();
        }
    }

    /// GTK3의 g_idle_add 패턴 적용:
    /// handle_forward_event에서 마지막 BackSpace의 ForwardEvent가
    /// 전송·flush된 후, 메인 루프로 돌아와서 교정 텍스트를 commit.
    /// 이렇게 해야 앱이 BS 처리 → commit 수신 순서를 보장받음.
    pub fn process_deferred_autofix<C: Connection + HasConnection>(
        &mut self,
        server: &mut X11rbServer<C>,
    ) {
        // 직렬 주입: 직전 BS 의 ForwardEvent 를 앱으로 돌려보낸 뒤 다음 BS 를 넣는다.
        // ForwardEvent(x11rb 연결)와 XTest 주입(Xlib 연결)은 서로 다른 X 연결이라, 왕복
        // 1회로 앞의 SendEvent 가 X 서버에서 처리된 것을 확인한 다음 주입한다 — 그래야
        // 앱 큐에 [되돌린 BS → 다음 원시 BS] 순서로 쌓인다.
        if self.self_backspace_inject_next {
            self.self_backspace_inject_next = false;
            if self.self_backspace_pending > 0 {
                use x11rb::protocol::xproto::ConnectionExt as _;
                if let Ok(cookie) = server.conn().get_input_focus() {
                    let _ = cookie.reply();
                }
                self.bs_inject_tries = 0;
                self.inject_or_wait();
            }
            return;
        }

        // BS가 아직 남아있으면 대기
        if self.self_backspace_pending > 0 || self.deferred_autofix.is_none() {
            return;
        }

        // N+1 방식: commit+preedit은 handle_forward_event의 pending==0에서 직접 처리
        // process_deferred_autofix는 더 이상 사용하지 않음 (폴백 정리만)
        if self.deferred_autofix.is_some() {
            unim_log!(
                "XIM_HANDLER",
                "AutoTypeFix: deferred_autofix 폴백 정리 (BS 미도달)"
            );
            self.deferred_autofix = None;
            self.autofix_context_path = None;
        }
    }
}

impl Drop for UnimHandler {
    fn drop(&mut self) {
        // 모든 PeWindow 정리
        for (_, pe) in self.preedit_windows.drain() {
            pe.clean(self.display, self.screen);
        }
        // Display 닫기
        if !self.display.is_null() {
            unsafe { x11::xlib::XCloseDisplay(self.display) };
        }
    }
}

impl<C: Connection + xim::x11rb::HasConnection> ServerHandler<X11rbServer<C>> for UnimHandler {
    type InputStyleArray = [InputStyle; 2];
    type InputContextData = UnimInputContext;

    fn new_ic_data(
        &mut self,
        _server: &mut X11rbServer<C>,
        input_style: InputStyle,
    ) -> Result<Self::InputContextData, ServerError> {
        unim_log!(
            "XIM_HANDLER",
            "새 IC 데이터 생성 (style: {:?})",
            input_style
        );

        // DBus를 통해 InputContext 생성 (재시도 포함)
        let mut context_path = None;
        for attempt in 1..=3 {
            match self.send_dbus_request(DbusRequest::CreateContext {
                client_name: "unim-xim".to_string(),
                window_id: "unim-xim".to_string(),
                response: None,
            }) {
                Some(DbusResponse::ContextCreated { path }) => {
                    context_path = Some(path);
                    break;
                }
                Some(DbusResponse::ContextCreationFailed) => {
                    unim_log!(
                        "XIM_HANDLER",
                        "DBus 컨텍스트 생성 실패 (시도 {}/3)",
                        attempt
                    );
                }
                _ => {
                    unim_log!(
                        "XIM_HANDLER",
                        "DBus 응답 없음 (시도 {}/3) - daemon 실행 여부 확인 필요",
                        attempt
                    );
                }
            }
            // 마지막 시도가 아니면 잠시 대기 후 재시도
            if attempt < 3 {
                std::thread::sleep(std::time::Duration::from_millis(100));
            }
        }

        match context_path {
            Some(path) => Ok(UnimInputContext::new(path, input_style)),
            None => {
                unim_log!(
                    "XIM_HANDLER",
                    "DBus 컨텍스트 생성 최종 실패 - unim-daemon 실행 필요"
                );
                Err(ServerError::Other(Box::new(std::io::Error::new(
                    std::io::ErrorKind::NotConnected,
                    "unim-daemon not running",
                ))))
            }
        }
    }

    fn input_styles(&self) -> Self::InputStyleArray {
        // CALLBACKS(ON-THE-SPOT) 는 의도적으로 광고하지 않는다.
        //
        // GTK3 im-xim + libX11 조합은 서버가 보낸 PreeditStart/Draw 콜백 요청이
        // 트리거하는 재진입 XSetICValues 중첩에서 응답 경합으로 영구 웨지된다.
        // XIM 프로토콜에는 요청-응답 시퀀스 번호가 없어(libX11 imDefIc.c
        // `_XimSetICValuesCheck` 는 imid/icid/opcode 만으로 매치하고, 중첩된
        // `_XimRead` 안의 `_CheckCMEvent`(imTrX.c:477) 는 내용을 보지 않는다)
        // 불일치한 응답 패킷이 `imTransR.c:243,302` 에서 BadProtocol 로 반사·
        // 파괴되며 클라이언트가 그대로 멈춘다. 서버측 순서 조정(fire-and-forget,
        // sync 협상)으로는 회피되지 않음이 실측 반증됐다 — 유일한 서버측 회피는
        // CALLBACKS 스타일을 애초에 협상 목록에 올리지 않는 것뿐이다.
        //
        // GTK3 의 ALLOWED_MASK(gtkimcontextxim.c:183-184) 에는 PREEDIT_POSITION 이
        // 없으므로 이 목록에서 GTK3 는 PREEDIT_NOTHING 으로 협상해 온다. GTK 는
        // 협상된 스타일과 무관하게 spot 좌표를 XSetICValues 로 계속 보내므로
        // (gtkimcontextxim.c:771-796) 서버가 그 좌표로 자체 PeWindow 를 그릴 수
        // 있다 — `UnimInputContext::new` 의 `show_preedit_window` 참조. 이 조합은
        // 4차 실험에서 웨지 0으로 실측 검증됐다.
        //
        // ON-THE-SPOT(PREEDIT_CALLBACKS) 를 협상 없이 명시적으로 요청하는
        // 클라이언트(tests/unim-test-xim 등 자체 Xlib 클라이언트)는 XIM 프로토콜
        // 상 이 목록에 없어도 CreateIc 로 그 스타일을 지정할 수 있고, 그 경우
        // 기존 콜백 경로를 그대로 받는다 — `preedit()`/`commit_then_preedit()` 의
        // 스타일 게이트 참조.
        [
            InputStyle::PREEDIT_NOTHING | InputStyle::STATUS_NOTHING,
            InputStyle::PREEDIT_POSITION | InputStyle::STATUS_NOTHING,
        ]
    }

    fn filter_events(&self) -> u32 {
        EVENT_MASK
    }

    fn handle_connect(&mut self, _server: &mut X11rbServer<C>) -> Result<(), ServerError> {
        unim_log!("XIM_HANDLER", "XIM 클라이언트 연결됨");
        Ok(())
    }

    fn handle_create_ic(
        &mut self,
        server: &mut X11rbServer<C>,
        user_ic: &mut UserInputContext<Self::InputContextData>,
    ) -> Result<(), ServerError> {
        unim_log!(
            "XIM_HANDLER",
            "IC 생성: id={:?}, style={:?}",
            user_ic.ic.input_context_id(),
            user_ic.ic.input_style()
        );
        server.set_event_mask(&user_ic.ic, 1, 0)
    }

    fn handle_destroy_ic(
        &mut self,
        _server: &mut X11rbServer<C>,
        user_ic: UserInputContext<Self::InputContextData>,
    ) -> Result<(), ServerError> {
        unim_log!(
            "XIM_HANDLER",
            "IC 삭제: id={:?}",
            user_ic.ic.input_context_id()
        );

        // 체인 IC 가 파괴되면 체인을 버린다(다른 IC 의 체인은 건드리지 않는다).
        if self.chain_active() && self.is_chain_ic(&user_ic.user_data.context_path) {
            unim_log!("XIM_HANDLER", "IC 삭제: 교체 체인 폐기");
            self.drop_chain();
        }

        // DBus 컨텍스트 파괴
        let _ = self.dbus_tx.blocking_send(DbusRequest::DestroyContext {
            context_path: user_ic.user_data.context_path.clone(),
        });

        if let Some(pe_id) = user_ic.user_data.pe_window {
            if let Some(pe) = self.preedit_windows.remove(&pe_id) {
                pe.clean(self.display, self.screen);
            }
        }

        Ok(())
    }

    fn handle_reset_ic(
        &mut self,
        server: &mut X11rbServer<C>,
        user_ic: &mut UserInputContext<Self::InputContextData>,
    ) -> Result<String, ServerError> {
        unim_log!("XIM_HANDLER", "reset 호출");

        let preedit = user_ic.user_data.preedit_cache.clone();

        // 체인 IC 의 리셋이면 체인을 버린다. 교체 중 앱이 호출하는 리셋이 아니라면 그대로 둔다.
        if self.chain_active() && self.is_chain_ic(&user_ic.user_data.context_path) {
            unim_log!("XIM_HANDLER", "reset: 교체 체인 폐기");
            self.drop_chain();
        }

        // 이 문자열은 아래에서 ResetIcReply 로 동기 반환되고, 클라이언트가 조합이
        // 시작된 자리에 커밋한다. 곧이어 보내는 Reset 때문에 데몬이 같은 글자를
        // CommitText 시그널로 되쏘므로, 그 메아리를 1회 skip 하도록 표시해 둔다.
        if !preedit.is_empty() {
            self.pending_skip_commit = Some(preedit.clone());
        }

        // DBus Reset 호출
        let _ = self.dbus_tx.blocking_send(DbusRequest::Reset {
            context_path: user_ic.user_data.context_path.clone(),
        });

        self.clear_preedit(server, user_ic)?;

        Ok(preedit)
    }

    fn handle_set_focus(
        &mut self,
        _server: &mut X11rbServer<C>,
        user_ic: &mut UserInputContext<Self::InputContextData>,
    ) -> Result<(), ServerError> {
        unim_log!(
            "XIM_HANDLER",
            "포커스 인: id={:?}",
            user_ic.ic.input_context_id()
        );

        // AutoTypeFix: 포커스된 IC 정보 저장
        self.last_focused_ic_info = Some((
            user_ic.ic.client_win(),
            user_ic.ic.input_method_id(),
            user_ic.ic.input_context_id(),
        ));
        self.last_focused_app_window = user_ic.ic.app_win().map(|w| w.get() as u64);
        self.last_focused_context_path = Some(user_ic.user_data.context_path.clone());

        let window_id = format!(
            "xim-win-0x{:x}",
            user_ic.ic.app_win().map(u32::from).unwrap_or(0)
        );
        let _ = self.dbus_tx.blocking_send(DbusRequest::FocusIn {
            context_path: user_ic.user_data.context_path.clone(),
            window_id,
        });

        Ok(())
    }

    fn handle_unset_focus(
        &mut self,
        server: &mut X11rbServer<C>,
        user_ic: &mut UserInputContext<Self::InputContextData>,
    ) -> Result<(), ServerError> {
        unim_log!("XIM_HANDLER", "focus_out 호출");

        // AutoTypeFix 진행 중이면 폐기 (포커스 변경 시 BS가 잘못된 창에 갈 수 있음)
        if self.chain_active() {
            unim_log!(
                "XIM_HANDLER",
                "focus_out: AutoTypeFix 진행 중 폐기 (pending_bs={}, deferred={:?}, 보류 키={})",
                self.self_backspace_pending,
                self.deferred_autofix.is_some(),
                self.held_keys.len()
            );
            self.drop_chain();
        }

        // 로컬 preedit_cache로 즉시 커밋 (DBus 라운드트립 없이)
        let cached_preedit = user_ic.user_data.preedit_cache.clone();
        if !cached_preedit.is_empty() {
            unim_log!(
                "XIM_HANDLER",
                "focus_out: 로컬 캐시 커밋 {}자",
                cached_preedit.chars().count()
            );
            server.commit(&user_ic.ic, &cached_preedit)?;
        }

        // 데몬에 FocusOut 전송 (응답 대기 없이 fire-and-forget)
        // 데몬은 엔진 상태를 리셋하고 입력 모드를 유지함
        let _ = self.dbus_tx.blocking_send(DbusRequest::FocusOut {
            context_path: user_ic.user_data.context_path.clone(),
            response: None,
        });

        self.clear_preedit(server, user_ic)?;

        Ok(())
    }

    fn handle_set_ic_values(
        &mut self,
        _server: &mut X11rbServer<C>,
        user_ic: &mut UserInputContext<Self::InputContextData>,
    ) -> Result<(), ServerError> {
        unim_log!(
            "XIM_HANDLER",
            "IC 값 설정 (spot: {:?})",
            user_ic.ic.preedit_spot()
        );

        // spot_location 변경 시 커서 위치를 데몬에 보고
        let spot = user_ic.ic.preedit_spot();
        let app_win = user_ic.ic.app_win();
        // ⚠️ 죽은 창에 대고 물으면 서버가 통째로 죽는다.
        //
        // 앱이 닫히는 순간에도 마지막 SetIcValues(spot) 가 큐에 남아 들어온다.
        // 그때 `app_win` 은 이미 파괴된 창이고, `XTranslateCoordinates` 는
        // 왕복 요청이라 BadWindow 가 즉시 돌아온다 — Xlib 기본 에러 핸들러는
        // 프로세스를 그대로 종료시키므로, **클라이언트 하나가 닫히는 타이밍에
        // XIM 서버 전체가 죽고** 그 뒤로 뜨는 모든 앱이 XOpenIM 에 실패한다
        // (2026-09-03 실측: 하네스 5앱 연속 실행 중 unim-xim 이
        // "BadWindow ... X_TranslateCoords" 로 종료 → 뒤따르는 세 시나리오가
        // 연쇄 실패). pe_window.rs 의 정리 경로와 같은 요령으로, 이 왕복
        // 동안만 에러를 삼키는 핸들러를 끼운다.
        //
        // 다만 반환값 0 을 전부 '창 없음' 으로 단정하면 안 된다 —
        // `XTranslateCoordinates` 는 두 창이 **다른 스크린**에 있을 때도(에러가
        // 아니다) 0 을 돌려준다. 그 경우 좌표는 못 구해도 spot 보고 자체는
        // 유효하므로 (0,0) 폴백으로 계속 간다. 진짜 X 에러(BadWindow 등)가
        // 왔는지는 삼킴 핸들러가 세우는 `X_ERROR_SEEN` 플래그로만 판정한다.
        //
        // ⚠️ 에러를 봤을 때도 **이 핸들러에서 조기 return 하지 않는다.** 플래그는
        // 이 왕복 중에 배달된 앞선 비동기 에러로도 설 수 있어(거짓 양성) 조기
        // return 하면 아래 pe_window 재배치까지 함께 건너뛰어 preedit 창이 옛 자리에
        // 남는다. 그래서 좌표는 (0,0) 으로 폴백하고 **`ReportCursorRect` 한 건만**
        // 건너뛴다 — 죽은 창의 좌표로 팝업을 엉뚱한 자리에 띄우는 것만 막으면 된다.
        let mut report_cursor_rect = true;
        let (abs_x, abs_y) = if let Some(win) = app_win {
            unsafe {
                let mut child_return: x11::xlib::Window = 0;
                let mut rx = 0i32;
                let mut ry = 0i32;
                X_ERROR_SEEN.store(false, Ordering::SeqCst);
                let old_handler = x11::xlib::XSetErrorHandler(Some(ignore_x_error));
                let ok = x11::xlib::XTranslateCoordinates(
                    self.display,
                    win.get() as x11::xlib::Window,
                    x11::xlib::XRootWindow(self.display, self.screen),
                    0,
                    0,
                    &mut rx,
                    &mut ry,
                    &mut child_return,
                );
                x11::xlib::XSetErrorHandler(old_handler);
                if X_ERROR_SEEN.swap(false, Ordering::SeqCst) {
                    // 진짜 X 에러 — 창이 이미 없다. 좌표 보고만 버리고 나머지 흐름
                    // (pe_window 재배치)은 그대로 간다.
                    unim_log!(
                        "XIM_HANDLER",
                        "spot 좌표 변환 실패(창이 이미 없음) — 커서 보고만 생략: win={:#x}",
                        win.get()
                    );
                    report_cursor_rect = false;
                    (0, 0)
                } else if ok == 0 {
                    // 에러는 없었는데 0 — 두 창이 다른 스크린이다(멀티 스크린 X 서버).
                    // 절대 좌표는 못 구하지만 spot 보고는 계속한다.
                    unim_log!(
                        "XIM_HANDLER",
                        "spot 좌표 변환: 다른 스크린(sameScreen=0) — (0,0) 폴백: win={:#x}",
                        win.get()
                    );
                    (0, 0)
                } else {
                    (rx, ry)
                }
            }
        } else {
            (0, 0)
        };
        if report_cursor_rect {
            let cursor_x = abs_x + spot.x as i32;
            let cursor_y = abs_y + spot.y as i32;
            let _ = self.dbus_tx.blocking_send(DbusRequest::ReportCursorRect {
                context_path: user_ic.user_data.context_path.clone(),
                x: cursor_x,
                y: cursor_y,
                width: 0,
                height: 20,
            });

            // XIM 스팟 점프 Reset ([Q9](a), 계획 §4 XIM 행 (b)) — 이번 보고로
            // 소비(좌표를 못 얻었어도 "기대" 상태는 소비해야 다음 진짜 보고에
            // 잘못 넘어가지 않는다).
            let spot_was_expected = self.spot_update_expected;
            self.spot_update_expected = false;

            // idle = 로컬 preedit 없음. 조합 중에는 캐럿이 원래 자주 움직이므로
            // 이 판정 자체를 걸지 않는다(§2.2.3 이 대신 접두 검증을 맡는 대상은
            // 아니지만, XIM 은 대상② 미지원이라 여기서는 idle 게이트만 본다).
            let idle = user_ic.user_data.preedit_cache.is_empty();
            if idle {
                // 보조 판정: 직전 IM 유발 스팟 대비 y 가 다르거나(줄 이동)
                // x 가 작아지면(같은 줄에서 후퇴) expect 여부와 무관하게 의심.
                // 앱은 커밋마다 스팟을 전진 보고하므로 후퇴는 커밋이 낼 수 없는
                // 신호다 — 거리 임계 대신 이 방향성만 쓴다(폰트 폭을 IM 이
                // 모르므로 거리로는 "같은 줄 짧은 후퇴 클릭" 을 못 잡는다).
                let jumped = self
                    .last_ime_spot
                    .is_some_and(|(px, py)| cursor_y != py || cursor_x < px);

                // AutoTypeFix 교체 중에는 판정하지 않는다 — 자가 주입 BackSpace 가
                // 캐럿을 매번 후퇴시키므로 위 "후퇴" 신호가 그대로 걸려, 교체 도중
                // Reset 이 엔진을 비우고 preedit 을 조기 커밋한다(교정이 'e대ㄴ민' 으로 깨짐).
                let autofix_in_progress =
                    self.self_backspace_pending > 0 || self.deferred_autofix.is_some();
                if (!spot_was_expected || jumped) && !self.spot_reset_sent && !autofix_in_progress
                {
                    unim_log!(
                        "XIM_HANDLER",
                        "스팟 점프 Reset: expected={}, jumped={}, spot=({},{})",
                        spot_was_expected,
                        jumped,
                        cursor_x,
                        cursor_y
                    );
                    let _ = self.dbus_tx.blocking_send(DbusRequest::Reset {
                        context_path: user_ic.user_data.context_path.clone(),
                    });
                    self.spot_reset_sent = true;
                }

                // 판정 결과와 무관하게 이번에 본 스팟을 다음 판정의 기준점으로
                // 삼는다. 점프를 잡은 뒤(=캐럿이 사용자가 클릭한 자리로 옮겨간
                // 뒤)에도 옛 기준점을 남겨두면 그 자리에서 커밋할 때마다
                // "줄이 다르다" 로 보여 Reset(사전 재파싱)이 끝없이 반복된다.
                self.last_ime_spot = Some((cursor_x, cursor_y));
            }
        } else {
            // 좌표를 못 얻어 보고를 건너뛴 경우(죽은 창)에도 "기대" 상태는
            // 소비한다 — 남겨두면 다음의 진짜 사용자 클릭 보고가 기대된 갱신으로
            // 오인돼 미탐(=오삭제)이 된다.
            self.spot_update_expected = false;
        }

        // spot_location 변경 시 preedit 윈도우 재생성
        // 단, preedit이 활성 상태일 때만 (preedit_cache가 비어있지 않을 때)
        // 포커스 해제 후에는 preedit 작업을 하지 않음
        if user_ic.user_data.pe_window.is_some() && !user_ic.user_data.preedit_cache.is_empty() {
            let preedit = user_ic.user_data.preedit_cache.clone();
            // PeWindow만 갱신 (XIM preedit 상태는 건드리지 않음)
            if let Some(pe_id) = user_ic.user_data.pe_window {
                if let Some(pe) = self.preedit_windows.get_mut(&pe_id) {
                    pe.set_preedit(&preedit);
                    pe.refresh(self.display);
                    pe.move_to(self.display, spot);
                }
            }
        }

        Ok(())
    }

    fn handle_forward_event(
        &mut self,
        server: &mut X11rbServer<C>,
        user_ic: &mut UserInputContext<Self::InputContextData>,
        xev: &KeyPressEvent,
    ) -> Result<bool, ServerError> {
        // ======================================================================
        // [중요] WezTerm 호환성: KeyRelease 이벤트 무시
        // ======================================================================
        // WezTerm(xcb-imdkit 기반)은 KeyPress와 KeyRelease를 모두 ForwardEvent로
        // 전송하여 이중 입력 문제가 발생함. KeyRelease는 문자 입력에 사용되지
        // 않으므로 무시해도 안전함.
        // response_type: 2=KeyPress, 3=KeyRelease
        // ======================================================================
        const KEY_RELEASE: u8 = 3;

        // ======================================================================
        // AutoTypeFix commit/preedit 재진입 가드
        // ======================================================================
        // XIM crate는 server.commit()/preedit_draw() 호출 시 내부적으로
        // keycode=0 가상 KeyPress 이벤트를 handle_forward_event로 재진입시킨다.
        // 이를 그대로 엔진에 넘기면 조합 상태가 오염되므로 소비 처리.
        if self.autofix_commit_guard {
            return Ok(true);
        }

        // ======================================================================
        // AutoTypeFix 자가 주입 BackSpace 패스스루
        // ======================================================================
        // XTestFakeKeyEvent로 쏜 BackSpace는 X 서버가 진짜 키로 간주해 XIM 서버에
        // 재진입한다. 이를 엔진에 넘기면 한글 조합 상태가 오염되므로 여기서
        // 가로채 Ok(false)로 반환하여 클라이언트(앱)가 직접 처리하도록 한다.
        // KeyPress/KeyRelease 쌍 모두 통과시키되, 카운터는 KeyPress에서만 감소.
        let bs_keysym = unsafe { x11::xlib::XKeycodeToKeysym(self.display, xev.detail, 0) as u32 };
        if bs_keysym == 0xff08 && xev.response_type != KEY_RELEASE {
            if let Some((at, path)) = self.stale_self_bs.take() {
                // 짧게만 유효하고 같은 IC 의 BS 일 때만 흡수한다. 아니면 사용자 키다.
                if at.elapsed() < Self::STALE_SELF_BS_TTL && path == user_ic.user_data.context_path {
                    unim_log!("XIM_HANDLER", "포기한 체인의 자가 BackSpace 흡수");
                    return Ok(true);
                }
            }
        }
        // 주입을 미루는 동안 보이는 BackSpace 는 사용자의 물리 키(반복 포함)다. 자가 BS 로 세지 않는다.
        if bs_keysym == 0xff08 && self.self_backspace_pending > 0 && !self.bs_inject_waiting {
            if xev.response_type != KEY_RELEASE {
                // KeyPress: 카운터 감소, 앱에 통과. 남았으면 다음 BS 는 이 ForwardEvent 가
                // 앱으로 되돌아간 뒤 메인 루프에서 주입한다(직렬 주입).
                self.self_backspace_pending -= 1;
                if self.self_backspace_pending > 0 {
                    self.self_backspace_inject_next = true;
                }
                unim_log!(
                    "XIM_HANDLER",
                    "AutoTypeFix self-BackSpace 패스스루 (남은={})",
                    self.self_backspace_pending
                );

                // 마지막 BackSpace KeyPress — 앱에 통과(Ok(false)) 후
                // XIM 응답이 먼저 전송되고 commit 패킷이 뒤따르므로
                // 앱이 BS 처리 → commit 수신 순서가 보장됨.
                // (XIM 클라이언트는 KeyRelease를 forward하지 않아
                //  KeyRelease 대기 방식은 동작하지 않음)
                if self.self_backspace_pending == 0 {
                    // N+1번째(마지막) BS: 앱에 전달하지 않고 소비(Ok(true))
                    // 여기서 진짜 user_ic.ic로 commit+preedit 실행
                    // 앞선 N개 BS는 이미 Ok(false)로 전달+flush 완료 → 순서 보장
                    if let Some((commit_text, preedit_text)) = self.deferred_autofix.take() {
                        let has_preedit = !preedit_text.is_empty();
                        self.autofix_commit_guard = true;

                        // [1단계] commit 전송 + flush
                        if !commit_text.is_empty() {
                            let _ = server.commit(&user_ic.ic, &commit_text);
                            server.conn().flush().ok();
                            unim_log!(
                                "XIM_HANDLER",
                                "AutoTypeFix commit {}자 (진짜 IC)",
                                commit_text.chars().count()
                            );
                        }

                        // [2단계] preedit 전송 (commit과 분리 — 10ms 간격)
                        // Chrome 등 XIM 클라이언트가 commit 처리 시 preedit을 초기화하므로
                        // commit flush 후 간격을 두어 클라이언트가 commit을 완전히 처리한 뒤
                        // 새 preedit을 수신하도록 한다.
                        if has_preedit {
                            std::thread::sleep(std::time::Duration::from_millis(10));
                            self.preedit(server, user_ic, &preedit_text)?;
                            server.conn().flush().ok();
                            unim_log!(
                                "XIM_HANDLER",
                                "AutoTypeFix preedit {}자 (진짜 IC)",
                                preedit_text.chars().count()
                            );
                        }

                        self.autofix_commit_guard = false;

                        // 위 commit/preedit 이 유발할 스팟 보고를 "기대된 갱신"
                        // 으로 미리 표시한다(XIM 스팟 점프 Reset, U5 (b)).
                        self.mark_spot_update_expected();

                        // preedit 없이 끝나는 교정(역방향·한자 교체)은 엔진을 비운다. 체인 중에 친
                        // 키는 보류했다가 아래에서 다시 넣으므로, 이 Reset 이 그 키의 조합을 지우지
                        // 않는다(요청은 같은 DBus 큐로 직렬 처리된다: Reset → 보류 키).
                        if !has_preedit {
                            if let Some(path) = self.autofix_context_path.take() {
                                let _ = self
                                    .dbus_tx
                                    .blocking_send(DbusRequest::Reset { context_path: path });
                            }
                        }
                    }
                    self.autofix_context_path = None;
                    self.redispatch_held_keys(server, user_ic)?;
                    return Ok(true); // N+1번째 BS 소비 (앱에 안 감)
                }
            }
            // BS 1..N: 앱이 실제로 글자를 지우도록 XIM이 소비하지 않음
            return Ok(false);
        }

        if xev.response_type == KEY_RELEASE {
            unim_log!(
                "XIM_HANDLER",
                "KeyRelease 이벤트 무시: type={}, keycode={}",
                xev.response_type,
                unim::logging::evdev_for_log(u32::from(xev.detail.saturating_sub(8)))
            );
            return Ok(true); // 소비된 것으로 처리
        }

        // 교체 체인 중 사용자 키는 보류한다(`held_keys` 문서). 체인이 멈췄으면 먼저 포기한다.
        // 다른 창(IC)의 키는 이 체인과 순서가 얽히지 않으므로 보류하지 않는다.
        let chain_ic = self.is_chain_ic(&user_ic.user_data.context_path);
        let chain_busy = self.chain_active();
        if chain_busy && chain_ic {
            if self
                .autofix_started
                .is_none_or(|t| t.elapsed() > Self::AUTOFIX_STALL)
            {
                self.stall_abandon();
            } else {
                self.held_keys.push(*xev);
                unim_log!(
                    "XIM_HANDLER",
                    "교체 체인 중 키 보류 (보류={})",
                    self.held_keys.len()
                );
                return Ok(true);
            }
        }

        let evdev_code = xev.detail.saturating_sub(8);

        unim_log!(
            "XIM_HANDLER",
            "키 입력: type={}, evdev={}, state={:?}",
            xev.response_type,
            unim::logging::evdev_for_log(u32::from(evdev_code)),
            xev.state
        );

        // ======================================================================
        // 팝업 활성 상태: 모든 키를 엔진(ProcessKeyEvent)에 위임
        // ======================================================================
        // GNOME extension 기준 모델: 팝업은 순수 UI, 키 처리는 엔진이 전담.
        // 엔진이 PopupNavigate/HidePopup 시그널로 팝업 상태를 갱신한다.
        // keysym은 한자키 체크에도 사용.
        //
        // P0-3: XkbKeycodeToKeysym(group, level) — Shift/CapsLock 반영.
        // state 비트에서 level을 산출: ShiftMask(1) 또는 LockMask(2) 적용 시 level=1.
        // group은 일반적으로 0 (다중 키보드 그룹 레이아웃 미사용 시 무해).
        let xstate = u16::from(xev.state) as u32;
        let level = if (xstate & (x11::xlib::ShiftMask | x11::xlib::LockMask)) != 0 {
            1i32
        } else {
            0i32
        };
        let keysym = unsafe {
            let k = x11::xlib::XkbKeycodeToKeysym(self.display, xev.detail, 0, level) as u32;
            // CapsLock 이 켜져 level 이 1 이 되면 ONE_LEVEL 키(수식키·F키·Esc·한/영·한자)는
            // NoSymbol(0) 이 나온다. 그러면 수식키를 못 알아봐 빈 preedit 을 "조합 종료" 로
            // 그려 조합을 지우고, 한자키 판정도 놓치며 데몬에 keyval 0 을 보낸다. level 0 으로
            // 다시 읽는다.
            if k == 0 && level != 0 {
                x11::xlib::XkbKeycodeToKeysym(self.display, xev.detail, 0, 0) as u32
            } else {
                k
            }
        };

        // ======================================================================
        // 한자/특수문자 키 처리 (설정 기반) — Standalone 경로
        // ======================================================================
        // GetHanjaCandidates / GetSpecialCharCandidates RPC 호출로 데몬이
        // ShowHanjaPopup / ShowSpecialPopup 시그널을 발행하고 unim-gui-gtk가 팝업 표시.
        // 특수문자 후보 있음 → 키 consumed (ProcessKey 재위임 금지 — emoji 중첩 방지).
        // 후보 없음 → ProcessKey 위임 → 데몬의 dual-purpose Hanja가 emoji 트리거.

        if self.hanja_keysyms.contains(&keysym) {
            let ctx_path = user_ic.user_data.context_path.clone();

            // 1. 한자 후보 우선 시도
            let response = self.send_dbus_request(DbusRequest::GetHanjaCandidates {
                context_path: ctx_path.clone(),
                response: None,
            });

            if let Some(DbusResponse::HanjaCandidates { target, candidates }) = response {
                if !candidates.is_empty() {
                    unim_log!(
                        "XIM_HANDLER",
                        "한자 후보 있음 (Standalone) → 키 consumed: target={}자, count={}",
                        target.chars().count(),
                        candidates.len()
                    );
                    // ShowHanjaPopup 시그널은 GetHanjaCandidates RPC 응답에서 데몬이 이미 발행.
                    return Ok(true);
                }
            }

            // 2. 한자 후보 없으면 특수문자 후보로 폴백
            let special_response = self.send_dbus_request(DbusRequest::GetSpecialCharCandidates {
                context_path: ctx_path.clone(),
                response: None,
            });

            if let Some(DbusResponse::SpecialCharCandidates {
                target,
                characters,
                top_row: _,
            }) = special_response
            {
                if !characters.is_empty() {
                    unim_log!(
                        "XIM_HANDLER",
                        "특수문자 후보 있음 (Standalone) → 키 consumed: target={}자",
                        target.chars().count()
                    );
                    // ShowSpecialPopup 시그널은 GetSpecialCharCandidates RPC 응답에서 데몬이 이미 발행.
                    return Ok(true);
                }
            }
            unim_log!(
                "XIM_HANDLER",
                "한자/특수문자 후보 없음 → idle Hanja: ProcessKey 위임"
            );
            // fall-through: 엔진의 dual-purpose Hanja 분기가 emoji popup 트리거 →
            // ShowEmojiPopupV2 signal 발행 → unim-gui-gtk가 popup 표시.
        }

        // ======================================================================
        // 일반 키 처리
        // ======================================================================

        // DBus를 통해 키 이벤트 처리.
        // keyval 은 GTK/Qt 와 동일한 X keysym (예: 한자키 0xff34, F9 0xffc6) 을
        // 보내야 한다 — `xev.detail` 은 X11 hardware keycode (예: 131) 이라
        // 데몬이 dual-purpose Hanja 분기를 못 잡아 idle Hanja → emoji popup
        // 트리거가 동작하지 않는다. line 1414 에서 이미 산출한 keysym 사용.
        let response = self.send_dbus_request(DbusRequest::ProcessKey {
            context_path: user_ic.user_data.context_path.clone(),
            keyval: keysym,
            keycode: evdev_code as u32,
            state: u16::from(xev.state) as u32,
            response: None,
        });

        let (consumed, preedit, commit) = match response {
            Some(DbusResponse::KeyProcessed {
                consumed,
                preedit,
                commit,
            }) => (consumed, preedit, commit),
            _ => {
                // DBus 실패 시 키 통과
                return Ok(false);
            }
        };

        // Commit + Preedit 처리
        //
        // 과거에는 commit과 preedit을 같은 frame에서 발사한 뒤 하나의 flush로
        // atomic batch 전송했으나, 일부 XIM 클라이언트(Chrome 등)가 commit 처리
        // 도중 preedit을 초기화하면서 새 preedit을 놓치는 race가 있었다
        // (예: 두벌식 ㄹㄹㄹ 5연타 시 두 번째 ㄹ 시각화 누락).
        //
        // 해결: commit_then_preedit() 헬퍼로 [commit→flush→10ms→preedit→flush]
        // 분리 송출. AutoTypeFix N+1 BS 분기와 동일한 패턴.
        let commit_text = commit.unwrap_or_default();
        let preedit_text = preedit.unwrap_or_default();

        // 수식키 단독 눌림 — 엔진 응답이 빈손이면 preedit 을 그대로 두고 키만 통과.
        if is_modifier_noop(keysym, consumed, &commit_text, &preedit_text) {
            return Ok(false);
        }

        if !commit_text.is_empty() {
            unim_log!("XIM_HANDLER", "커밋: {}자", commit_text.chars().count());
        }
        if !preedit_text.is_empty() {
            unim_log!("XIM_HANDLER", "Preedit: {}자", preedit_text.chars().count());
        }

        self.commit_then_preedit(server, user_ic, &commit_text, &preedit_text)?;

        // ── 확정과 키 전달이 한 키에서 겹칠 때 ──
        //
        // 조합 중 Enter 처럼 "조합을 확정하면서 그 키는 앱으로도 가야 하는"
        // 경우, crate 에 forward 를 맡기면 클라이언트가 그 키를 commit 보다
        // **먼저** 처리한다. Xlib XIM 이 forward 받은 이벤트를 자기 이벤트 큐
        // 앞으로 되돌리기 때문이라, 서버가 commit 을 먼저 보내도 순서로는
        // 이길 수 없다(2026-08-08 실측: 조합 중 Enter → "한\n" 이 아니라
        // "\n한"). 지연을 넣어도 소용없다 — 도착 순서가 아니라 처리 순서다.
        //
        // 그래서 키를 여기서 삼키고(Ok(true)), commit 이 나간 뒤 XTest 로 같은
        // 키를 다시 쏜다. 재주입된 키는 Xlib XIM 을 그대로 통과해 앱이 직접
        // 처리하므로(실측: 앱이 `X 수신 keycode=36` 을 받는다) 확정 뒤에
        // 놓인다.
        //
        // 한계: modifier 는 재현하지 않는다. Shift+Enter 처럼 수식키가 붙은
        // 채 확정하는 조합은 수식키 없이 전달된다 — 빈도가 낮아 단순함을 택했다.
        let keycode = xev.detail;
        if !commit_text.is_empty() && !consumed && self.replayed_key != Some(keycode) {
            server.conn().flush().ok();
            self.replayed_key = Some(keycode);
            unsafe {
                // release 를 먼저 쏴서 눌림 상태를 정리한다. 원본 키가 아직
                // 물리적으로 눌려 있으면 X 서버가 중복 KeyPress 를 버려서
                // 재주입한 press 가 사라지고 release 만 앱에 도착한다
                // (2026-08-09 실측: 앱 로그에 type=3 만 찍혔다).
                x11::xtest::XTestFakeKeyEvent(self.display, keycode as u32, 0, 0);
                x11::xtest::XTestFakeKeyEvent(self.display, keycode as u32, 1, 0);
                x11::xtest::XTestFakeKeyEvent(self.display, keycode as u32, 0, 0);
                x11::xlib::XSync(self.display, 0);
            }
            unim_log!(
                "XIM_HANDLER",
                "확정과 키 전달이 겹침 → 키를 삼키고 XTest 로 재주입 (evdev={})",
                unim::logging::evdev_for_log(u32::from(keycode).saturating_sub(8))
            );
            return Ok(true);
        }
        self.replayed_key = None;

        Ok(consumed)
    }
}

/// 삼킴 핸들러가 실제로 X 에러를 한 번이라도 받았는지 알리는 플래그.
///
/// 호출자는 왕복 직전에 `false` 로 내리고, 왕복 직후 `swap(false)` 로 읽는다.
/// XIM 서버의 X 왕복은 전부 이 한 스레드(handler 루프)에서만 일어나므로
/// 전역 플래그로 충분하다.
static X_ERROR_SEEN: AtomicBool = AtomicBool::new(false);

/// X11 에러 삼킴용 핸들러 (일시 설치 전용).
///
/// Xlib 기본 핸들러는 에러를 만나면 프로세스를 종료한다. XIM 서버는 이미
/// 사라진 클라이언트 창을 상대로 요청을 보낼 수밖에 없는 자리가 있어
/// (`handle_set_ic_values` 의 좌표 변환), 그 왕복 동안만 이 핸들러를 끼워
/// 에러를 무시한다. `pe_window.rs` 의 정리 경로와 같은 방식이다.
///
/// 에러를 삼키되 **삼켰다는 사실은 남긴다** — 호출자가 '진짜 에러' 와
/// '에러 아닌 0 반환(다른 스크린)' 을 구별해야 하기 때문이다.
/// BackSpace 키코드를 Xlib 키맵 캐시(`XKeysymToKeycode` 가 쓰는 `dpy->keysyms`)를 거치지
/// 않고 서버에서 새로 읽는다. 이 연결은 이벤트를 읽지 않아 MappingNotify 로 캐시가
/// 갱신되지 않는다 — 키맵이 바뀐 뒤(xdotool 의 임시 키코드 재배치 등)에는 캐시가
/// 낡을 수 있다. 못 찾으면 0.
unsafe fn fresh_backspace_keycode(display: *mut x11::xlib::Display) -> u8 {
    let (mut min, mut max) = (0 as c_int, 0 as c_int);
    x11::xlib::XDisplayKeycodes(display, &mut min, &mut max);
    if min <= 0 || max < min {
        return 0;
    }
    let mut per: c_int = 0;
    let syms = x11::xlib::XGetKeyboardMapping(display, min as u8, max - min + 1, &mut per);
    if syms.is_null() {
        return 0;
    }
    let mut found = 0u8;
    if per > 0 {
        let total = ((max - min + 1) * per) as usize;
        let table = std::slice::from_raw_parts(syms, total);
        if let Some(i) = table.iter().position(|&s| s == 0xff08) {
            found = (min + i as c_int / per) as u8;
        }
    }
    x11::xlib::XFree(syms as *mut _);
    found
}

/// 기본 X 에러 핸들러 — Xlib 기본값은 프로세스를 끝내므로(BadValue 하나에 XIM 서버
/// 전체가 죽고 모든 앱의 입력이 끊긴다) 기록만 하고 계속한다. 국소 처리가 필요한 곳은
/// 기존처럼 잠시 [`ignore_x_error`] 로 바꿨다가 이 핸들러로 되돌린다.
unsafe extern "C" fn log_x_error(
    _display: *mut x11::xlib::Display,
    event: *mut x11::xlib::XErrorEvent,
) -> c_int {
    if let Some(e) = event.as_ref() {
        unim_log!(
            "XIM_HANDLER",
            "X 에러 무시: error_code={}, request={}.{}, resource=0x{:x}",
            e.error_code,
            e.request_code,
            e.minor_code,
            e.resourceid
        );
    }
    0
}

unsafe extern "C" fn ignore_x_error(
    _display: *mut x11::xlib::Display,
    _event: *mut x11::xlib::XErrorEvent,
) -> c_int {
    X_ERROR_SEEN.store(true, Ordering::SeqCst);
    0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn 수식키_keysym_판정() {
        for ks in [0xffe1, 0xffe2, 0xffe3, 0xffe4, 0xffe5, 0xffe9, 0xffeb, 0xfe03, 0xff7e] {
            assert!(is_pure_modifier_keysym(ks), "{ks:#x}");
        }
        // 'a', Space, Enter, BackSpace, 한영(Hangul 0xff31), F9
        for ks in [0x61, 0x20, 0xff0d, 0xff08, 0xff31, 0xffc6] {
            assert!(!is_pure_modifier_keysym(ks), "{ks:#x}");
        }
    }

    #[test]
    fn 수식키_단독_변화없음은_preedit_유지() {
        assert!(is_modifier_noop(0xffe1, false, "", ""));
    }

    #[test]
    fn 수식키라도_엔진이_뭔가_돌려주면_정상_경로() {
        assert!(!is_modifier_noop(0xffe1, false, "", "가"));
        assert!(!is_modifier_noop(0xffe1, false, "가", ""));
        assert!(!is_modifier_noop(0xffe1, true, "", ""));
    }

    #[test]
    fn 일반키의_빈_preedit은_조합_종료로_해석() {
        // 예: 조합 중 BackSpace 로 마지막 자모를 지움 — 빈 preedit 이 정당한 종료
        assert!(!is_modifier_noop(0xff08, false, "", ""));
        assert!(!is_modifier_noop(0x61, false, "", ""));
    }
}
