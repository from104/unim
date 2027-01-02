//! UNIM Wayland 입력 방식 프론트엔드
//!
//! Wayland 환경에서 한국어 입력을 제공합니다.
//! input-method-unstable-v2 프로토콜을 사용합니다.
//! `DBus`를 통해 unim-daemon과 통신합니다.
//!
//! input-method-v2: Sway·labwc·Hyprland 등 wlroots 계열
//! input-method-v1: KDE(KWin). `KWin` 이 가상 키보드 설정으로 직접 띄울 때만 global 이 보인다.

mod dbus_client;
mod keymap;
mod repeat;
mod state;
mod v1;

use std::os::fd::{AsFd, AsRawFd};

use unim::unim_log;
use wayland_client::backend::WaylandError;
use wayland_client::globals::{registry_queue_init, GlobalList};
use wayland_client::{Connection, EventQueue, QueueHandle};
use wayland_protocols::wp::input_method::zv1::client::zwp_input_method_v1::ZwpInputMethodV1;
use wayland_protocols_misc::zwp_input_method_v2::client::zwp_input_method_manager_v2::ZwpInputMethodManagerV2;
use wayland_protocols_misc::zwp_virtual_keyboard_v1::client::zwp_virtual_keyboard_manager_v1::ZwpVirtualKeyboardManagerV1;

use dbus_client::DbusClient;
use state::AppState;

const TOKEN_WAYLAND: mio::Token = mio::Token(0);
const TOKEN_TIMER: mio::Token = mio::Token(1);
/// 데몬 신호(팝업 채널)가 도착했음을 알리는 깨우기 토큰
const TOKEN_POPUP: mio::Token = mio::Token(2);

/// 프로그램의 본체. 실행 파일(`main.rs`)이 부른다.
pub fn main() {
    unim_log!("WAYLAND", "UNIM Wayland 입력 방식 시작...");

    // 팝업 이벤트 채널
    let (popup_tx, popup_rx) = std::sync::mpsc::channel::<dbus_client::PopupEvent>();

    // mio Poll 과 깨우기 핸들. 데몬 신호를 보낼 때 루프를 깨워 poll(None) 에서 자던
    // 교체 신호(AutoTypeFix)가 다음 Wayland 이벤트까지 밀리지 않게 한다.
    let mut poll = match mio::Poll::new() {
        Ok(p) => p,
        Err(err) => {
            unim_log!("WAYLAND", "epoll 생성 실패: {}", err);
            std::process::exit(1);
        }
    };
    let waker = match mio::Waker::new(poll.registry(), TOKEN_POPUP) {
        Ok(w) => std::sync::Arc::new(w),
        Err(err) => {
            unim_log!("WAYLAND", "waker 생성 실패: {}", err);
            std::process::exit(1);
        }
    };

    // `connect_to_env` 가 `WAYLAND_SOCKET` 을 환경에서 지우므로 먼저 본다.
    let by_compositor = std::env::var_os("WAYLAND_SOCKET").is_some_and(|v| !v.is_empty());

    // DBus 클라이언트 시작
    let (_dbus_client, dbus_tx) =
        DbusClient::new(dbus_client::PopupSender::new(popup_tx, waker), by_compositor);
    unim_log!("WAYLAND", "DBus 클라이언트 시작됨");

    // Wayland 연결
    let conn = match Connection::connect_to_env() {
        Ok(conn) => conn,
        Err(err) => {
            unim_log!("WAYLAND", "Wayland 연결 실패: {}", err);
            std::process::exit(1);
        }
    };
    unim_log!("WAYLAND", "Wayland 연결 성공");

    // 이벤트 큐 및 레지스트리 초기화
    let (globals, mut event_queue) = match registry_queue_init::<AppState>(&conn) {
        Ok(result) => result,
        Err(err) => {
            unim_log!("WAYLAND", "레지스트리 초기화 실패: {}", err);
            std::process::exit(1);
        }
    };

    let qh = event_queue.handle();
    let mut app = AppState::new(dbus_tx);
    app.attach_popup_rx(popup_rx);

    bind_globals(&globals, &qh, &mut app);

    unim_log!("WAYLAND", "이벤트 루프 시작...");

    // mio Poll 기반 이벤트 루프
    let mut events = mio::Events::with_capacity(8);
    // Wayland fd 등록
    if let Err(err) = poll.registry().register(
        &mut mio::unix::SourceFd(&conn.as_fd().as_raw_fd()),
        TOKEN_WAYLAND,
        mio::Interest::READABLE | mio::Interest::WRITABLE,
    ) {
        unim_log!("WAYLAND", "Wayland fd 등록 실패: {}", err);
        std::process::exit(1);
    }

    // 타이머 fd 등록
    if let Err(err) =
        poll.registry()
            .register(&mut app.repeat_timer, TOKEN_TIMER, mio::Interest::READABLE)
    {
        unim_log!("WAYLAND", "타이머 fd 등록 실패: {}", err);
        std::process::exit(1);
    }

    // 이벤트 루프
    loop {
        // 쓰기 버퍼 플러시
        if let Err(err) = conn.flush()
            && !would_block(&err) {
                unim_log!("WAYLAND", "연결 플러시 오류: {}", err);
                break;
            }

        // 이벤트 대기
        if let Err(err) = poll.poll(&mut events, None) {
            if err.kind() == std::io::ErrorKind::Interrupted {
                continue;
            }
            unim_log!("WAYLAND", "poll 오류: {}", err);
            break;
        }

        for event in &events {
            match event.token() {
                TOKEN_WAYLAND => {
                    if !read_events(&conn, &mut event_queue, &mut app) {
                        break;
                    }
                }
                TOKEN_TIMER => {
                    // 키 반복 타이머 만료
                    app.handle_repeat_timer();
                }
                // TOKEN_POPUP 은 깨우기만 한다. 신호는 루프 끝의 drain_popup_events 가 처리한다.
                _ => {}
            }
        }

        // 데몬 신호 처리 (non-blocking). 키 처리 직전·직후에도 같은 함수가 비운다.
        app.drain_popup_events(None);

        if app.should_exit {
            unim_log!("WAYLAND", "종료 플래그 감지");
            break;
        }
    }

    unim_log!("WAYLAND", "UNIM Wayland 입력 방식 종료");
}

/// 필요한 Wayland 글로벌을 묶는다. 없으면 안 되는 것이 없으면 프로세스를 끝낸다.
fn bind_globals(globals: &GlobalList, qh: &QueueHandle<AppState>, app: &mut AppState) {
    // wl_seat
    match globals.bind::<wayland_client::protocol::wl_seat::WlSeat, _, _>(qh, 1..=9, ()) {
        Ok(seat) => {
            unim_log!("WAYLAND", "wl_seat 바인딩 성공");
            app.seat = Some(seat);
        }
        Err(err) => {
            unim_log!("WAYLAND", "wl_seat 바인딩 실패: {}", err);
            std::process::exit(1);
        }
    }

    // zwp_input_method_manager_v2 (wlroots 계열) → 없으면 zwp_input_method_v1 (KWin)
    match globals.bind::<ZwpInputMethodManagerV2, _, _>(qh, 1..=1, ()) {
        Ok(mgr) => {
            unim_log!("WAYLAND", "zwp_input_method_manager_v2 바인딩 성공");
            app.im_manager = Some(mgr);
        }
        Err(err) => {
            unim_log!(
                "WAYLAND",
                "zwp_input_method_manager_v2 바인딩 실패: {} → input-method-v1 시도",
                err
            );
            match globals.bind::<ZwpInputMethodV1, _, _>(qh, 1..=1, ()) {
                Ok(im) => {
                    unim_log!("WAYLAND", "zwp_input_method_v1 바인딩 성공 (KWin)");
                    app.im_v1 = Some(im);
                }
                Err(err) => {
                    unim_log!(
                        "WAYLAND",
                        "zwp_input_method_v1 바인딩 실패: {} — 컴포지터가 입력기 프로토콜을 \
                         주지 않습니다 (KWin 은 가상 키보드 설정으로 띄운 프로세스에만 줍니다)",
                        err
                    );
                    std::process::exit(1);
                }
            }
        }
    }

    if app.im_manager.is_some() {
        // zwp_virtual_keyboard_manager_v1 (옵션 - 없어도 동작은 함)
        match globals.bind::<ZwpVirtualKeyboardManagerV1, _, _>(qh, 1..=1, ()) {
            Ok(mgr) => {
                unim_log!("WAYLAND", "zwp_virtual_keyboard_manager_v1 바인딩 성공");
                app.vk_manager = Some(mgr);
            }
            Err(err) => {
                unim_log!(
                    "WAYLAND",
                    "zwp_virtual_keyboard_manager_v1 바인딩 실패: {} (키 바이패스 불가)",
                    err
                );
            }
        }

        // 프로토콜 오브젝트 셋업 (input_method + grab + virtual_keyboard)
        if !app.setup(qh) {
            unim_log!("WAYLAND", "입력 방식 셋업 실패");
            std::process::exit(1);
        }
    }
    // v1 은 activate 이벤트마다 컨텍스트·키보드 grab 을 만든다 (v1.rs).
}

/// 지금은 더 할 것이 없다는 뜻의 오류인가(논블로킹 소켓).
fn would_block(err: &WaylandError) -> bool {
    matches!(err, WaylandError::Io(io_err) if io_err.kind() == std::io::ErrorKind::WouldBlock)
}

/// 도착한 Wayland 이벤트를 읽어 나눠 준다. 오류면 `false`.
fn read_events(conn: &Connection, event_queue: &mut EventQueue<AppState>, app: &mut AppState) -> bool {
    // Wayland 이벤트 읽기
    if let Some(guard) = conn.prepare_read()
        && let Err(err) = guard.read()
            && !would_block(&err) {
                unim_log!("WAYLAND", "읽기 오류: {}", err);
                return false;
            }

    // 대기 중인 이벤트 디스패치
    if let Err(err) = event_queue.dispatch_pending(app) {
        unim_log!("WAYLAND", "이벤트 디스패치 오류: {}", err);
        return false;
    }
    true
}
