//! UNIM Windows 팝업 렌더러 (out-of-process). 설계서 §5 구현.
//!
//! 싱글턴 상주 프로세스. 명명 파이프로 TSF DLL(클라이언트)의 render/hide 를 받아
//! 화면 정중앙에 한자/특수문자/이모지 후보 팝업을 GDI 로 그린다.
//!
//! 금지 (§8.2):
//! - 팝업 창 `WM_DESTROY` 에서 `PostQuitMessage` 금지 — `shutdown/WM_ENDSESSION` 단 한 곳만.
//! - `GetCursorPos` 기반 위치 폴백 금지 (§5.5).
//!
//! 크로스플랫폼 게이팅: 이 크레이트는 Windows 전용이지만 워크스페이스 멤버이므로
//! Linux `make build`(cargo build --workspace) / `cargo test --workspace` 에 포함된다.
//! unim-tsf 와 동일 패턴 — 모든 windows 의존 코드를 `#[cfg(windows)]` 로 게이트하고
//! non-Windows 에는 빈 `fn main()` 스텁만 둔다 (E0432 unresolved crate `windows` 방지).
#![cfg_attr(windows, windows_subsystem = "windows")]
// 와이어 타입·토스트 순수 로직은 Linux `cargo test` 로도 검증한다(아래 `any(windows, test)`).
// 비 Windows 에서는 `main` 이 스텁이라 그 코드들이 미사용으로 보이므로 경고를 막는다.
#![cfg_attr(not(windows), allow(dead_code))]

#[cfg(not(windows))]
fn main() {
    // Windows 전용 렌더러 — 다른 플랫폼에서는 아무 일도 하지 않는다.
    // 워크스페이스 빌드/테스트 통과용 스텁.
}

#[cfg(windows)]
mod d2d;
#[cfg(windows)]
mod logging;
#[cfg(windows)]
mod pipe_server;
// protocol·toast_logic 은 serde/std 만 쓰는 순수 모듈 — Windows 가 아니어도 테스트 빌드에는 포함해
// 골든·역호환·dedupe·배치 단위 테스트를 리눅스에서 돌린다.
#[cfg(any(windows, test))]
mod protocol;
#[cfg(windows)]
mod render;
#[cfg(windows)]
mod toast;
#[cfg(any(windows, test))]
mod toast_logic;
#[cfg(windows)]
mod window;
// 음성 입력(Windows): 순수 로직은 Linux 테스트에도 포함한다.
#[cfg(any(windows, test))]
mod voice_logic;
#[cfg(windows)]
mod voice_bar;
#[cfg(windows)]
mod voice_hub;
#[cfg(windows)]
mod voice_panel;
#[cfg(windows)]
mod voice_proc;
#[cfg(windows)]
mod osk_hotkey;
#[cfg(windows)]
mod pad_proc;
#[cfg(windows)]
mod restart;

#[cfg(windows)]
use std::collections::VecDeque;
#[cfg(windows)]
use std::sync::{Arc, Mutex};

#[cfg(windows)]
use windows::core::PCWSTR;
#[cfg(windows)]
use windows::Win32::Foundation::{GetLastError, HANDLE, HWND};
#[cfg(windows)]
use windows::Win32::Storage::FileSystem::{
    CreateFileW, WriteFile, FILE_GENERIC_WRITE, FILE_SHARE_READ, FILE_SHARE_WRITE, OPEN_EXISTING,
};
#[cfg(windows)]
use windows::Win32::System::Threading::{CreateMutexW, GetCurrentProcessId};
#[cfg(windows)]
use windows::Win32::UI::HiDpi::{
    SetProcessDpiAwarenessContext, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2,
};
#[cfg(windows)]
use windows::Win32::UI::WindowsAndMessaging::{SetTimer, MSG, GetMessageW, WM_TIMER, TranslateMessage, DispatchMessageW, PostQuitMessage};

#[cfg(windows)]
use pipe_server::{Incoming, IncomingQueue, WM_APP_CMD};
#[cfg(windows)]
use protocol::{RenderState, WireMsg};

#[cfg(windows)]
const SINGLETON_MUTEX: &str = r"Local\unim-popup-win-singleton";
#[cfg(windows)]
const VERSION: &str = env!("CARGO_PKG_VERSION");
/// 음성 허브 타이머(메인 창에 건다) — 창 프로시저는 모르는 타이머 ID 를 무시한다.
#[cfg(windows)]
const HUB_TIMER_ID: usize = 0x7701_0001;
/// 넣을 칸 판정 전용 짧은 타이머 — 0.3초 늦춰 내림이 0.5초 허브 틱에 밀려 늘어지지 않게.
const HUB_TARGET_TIMER_ID: usize = 0x7701_0002;

#[cfg(windows)]
fn to_wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

#[cfg(windows)]
fn main() {
    let args: Vec<String> = std::env::args().collect();

    logging::init();
    logln!("=== unim-popup-win start v{VERSION} args={:?} ===", &args[1..]);

    // 진단/제어 인자 — 이들은 싱글턴/서버 기동 전에 처리.
    if args.iter().any(|a| a == "--ping") {
        let code = run_ping();
        logln!("--ping exit code={code}");
        std::process::exit(code);
    }
    if args.iter().any(|a| a == "--shutdown") {
        send_control("shutdown");
        logln!("--shutdown sent");
        std::process::exit(0);
    }
    // 언인스톨 전용(WiX DeactivateImm32 CA): IMM32 단일항목 듀얼모드
    // (Substitutes + CTF\Assemblies)를 MS 한국어 기본값으로 복원하고 즉시 종료.
    // RemoveFiles 이전 사용자 컨텍스트로 실행돼 한국어 입력 brick 을 막는다.
    if args.iter().any(|a| a == "--deactivate-imm32") {
        unim_windows_common::remove_substitute_and_assembly();
        logln!("--deactivate-imm32: reverted Substitutes/Assemblies to MS Korean");
        std::process::exit(0);
    }

    // [폐기됨] IMM32 .ime 갈래는 헛다리로 폐기. 카톡 한글 입력의 진짜 원인은
    // unim_tsf.dll 이 x64 단독이라 32비트 카톡의 msctf 가 TIP 를 못 찾던 것 →
    // i686 unim_tsf.dll 32비트 COM 등록으로 해결. 따라서 popup-win 런타임은 더 이상
    // IMM32/Preload/Substitutes/Assemblies 를 건드리지 않는다(매 로그인 MS 한국어
    // 어셈블리를 덮어쓰던 harmful 코드 제거). 기존 설치본 잔재 정리는 언인스톨 경로의
    // --deactivate-imm32 핸들러(remove_substitute_and_assembly)가 담당한다.

    // 「다시 시작」 — 도는 허브를 끝내고 이 프로세스가 이어받는다.
    let restarted = args.iter().any(|a| a == "--restart");
    if restarted && !restart::stop_running_hub() {
        std::process::exit(0);
    }

    // 싱글턴 — 세션별 네임스페이스. 중복 기동이면 즉시 exit 0.
    let Some(_mutex) = acquire_singleton() else {
        logln!("singleton: already running — exit 0");
        std::process::exit(0);
    };

    // Per-Monitor V2 DPI awareness.
    unsafe {
        match SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2) {
            Ok(()) => logln!("dpi: PER_MONITOR_AWARE_V2 set"),
            Err(e) => logln!("dpi: SetProcessDpiAwarenessContext failed ({e}) — continuing"),
        }
    }

    // 팝업 HWND 1회 생성 (UI 스레드 = 이 스레드).
    let hwnd = match window::create() {
        Ok(h) => h,
        Err(e) => {
            logln!("FATAL: window::create failed: {e}");
            std::process::exit(1);
        }
    };

    // 상황 알림(토스트) 창 1회 생성 — 실패해도 후보 팝업은 정상 동작한다(토스트만 비활성).
    if let Err(e) = toast::create() {
        logln!("toast: create failed ({e}) — notifications disabled");
    }

    // 음성 막대(큰·작은) 창 1회 생성 — 실패해도 팝업·토스트는 정상(음성 막대만 비활성).
    if let Err(e) = voice_bar::create() {
        logln!("voice_bar: create failed ({e}) — voice bar disabled");
    }

    // 역방향 송신 writer 스레드 1회 기동 + 송신 채널을 UI 스레드 상태에 등록(B4).
    // 클릭/외부클릭 역IPC 를 UI 스레드 블로킹 WriteFile → 비차단 try_send 로 전환해
    // 팝업 freeze 를 차단한다.
    let rev_tx = pipe_server::spawn_reverse_writer();
    let hub = voice_hub::VoiceHub::new(rev_tx.clone());
    window::set_rev_sender(rev_tx);

    // 파이프 서버 (accept 스레드 + 연결당 reader 스레드).
    let queue: IncomingQueue = Arc::new(Mutex::new(VecDeque::new()));
    pipe_server::spawn_server(hwnd, Arc::clone(&queue));

    // 음성 프로세스 감독(설치돼 있을 때만 띄운다) + 허브 타이머(ack 시간 초과·설정 변경 확인).
    voice_proc::start(Arc::clone(&queue), hwnd.0 as isize);
    pad_proc::start();
    osk_hotkey::start();
    unsafe {
        SetTimer(Some(hwnd), HUB_TIMER_ID, voice_hub::TICK_MS, None);
        SetTimer(Some(hwnd), HUB_TARGET_TIMER_ID, voice_hub::TARGET_TICK_MS, None);
    }

    if restarted {
        restart::announce();
    }

    // 메시지 루프.
    logln!("entering message loop");
    run_message_loop(hwnd, &queue, hub);
    voice_proc::shutdown();
    pad_proc::shutdown();
    logln!("=== unim-popup-win exit ===");
}

/// 싱글턴 뮤텍스 확보. 이미 존재하면 None.
#[cfg(windows)]
fn acquire_singleton() -> Option<HANDLE> {
    unsafe {
        let name = to_wide(SINGLETON_MUTEX);
        let handle = CreateMutexW(None, true, PCWSTR(name.as_ptr())).ok()?;
        let err = GetLastError();
        // ERROR_ALREADY_EXISTS = 183.
        if err.0 == 183 {
            return None;
        }
        Some(handle)
    }
}

// ─── 메시지 루프 + owner 규칙 (§3.4) ─────────────────────────────────────────

/// UI 스레드 전용 owner 상태. reader 스레드는 만지지 않는다.
#[cfg(windows)]
struct OwnerState {
    current_owner_pid: Option<u32>,
    current_owner_conn: Option<u64>,
    /// 재연결/재도색용 마지막 render 캐시는 window 모듈이 보유. 여기선 pid/conn 만.
    last_render_seq: u64,
}

#[cfg(windows)]
fn run_message_loop(hwnd: HWND, queue: &IncomingQueue, mut hub: voice_hub::VoiceHub) {
    let mut owner = OwnerState {
        current_owner_pid: None,
        current_owner_conn: None,
        last_render_seq: 0,
    };
    unsafe {
        let mut msg = MSG::default();
        loop {
            let r = GetMessageW(&raw mut msg, None, 0, 0);
            if r.0 <= 0 {
                // WM_QUIT (0) 또는 에러 (-1) — 루프 종료.
                break;
            }
            // WM_APP_CMD: reader 스레드가 큐를 채우고 깨운 신호.
            if msg.hwnd == hwnd && msg.message == WM_APP_CMD {
                drain_queue(queue, &mut owner, &mut hub);
                continue;
            }
            if msg.hwnd == hwnd && msg.message == WM_TIMER && msg.wParam.0 == HUB_TIMER_ID {
                hub.tick();
                continue;
            }
            if msg.hwnd == hwnd && msg.message == WM_TIMER && msg.wParam.0 == HUB_TARGET_TIMER_ID {
                hub.tick_target();
                continue;
            }
            // WM_ENDSESSION 은 sent message 라 GetMessageW 큐에 나타나지 않는다 —
            // 로그오프/셧다운 종료 경로(§5.2)는 window::wnd_proc 의 WM_ENDSESSION
            // 케이스에서 처리한다 (§8.2 PostQuitMessage 허용 지점 1).
            let _ = TranslateMessage(&raw const msg);
            DispatchMessageW(&raw const msg);
        }
    }
}

#[cfg(windows)]
fn drain_queue(queue: &IncomingQueue, owner: &mut OwnerState, hub: &mut voice_hub::VoiceHub) {
    loop {
        let item = {
            let Ok(mut q) = queue.lock() else { return };
            q.pop_front()
        };
        let Some(item) = item else { return };
        match item {
            Incoming::Msg { conn_id, conn_handle, msg } => handle_msg(conn_id, conn_handle, *msg, owner),
            Incoming::Voice { conn_id, conn_handle, client_pid, frame } => {
                hub.on_voice_msg(conn_id, conn_handle, client_pid, *frame);
            }
            Incoming::Hub(ev) => hub.on_hub_event(ev),
            Incoming::Disconnected { conn_id, pid } => {
                hub.on_disconnect(conn_id);
                // owner 연결 단절 → 즉시 숨김 (§3.4-3).
                if owner.current_owner_conn == Some(conn_id) {
                    logln!("owner disconnected conn_id={conn_id} pid={pid} — hiding popup");
                    window::hide();
                    owner.current_owner_pid = None;
                    owner.current_owner_conn = None;
                } else {
                    logln!("non-owner disconnected conn_id={conn_id} pid={pid}");
                }
            }
        }
    }
}

/// render 메시지의 행·열 상한.
#[cfg(windows)]
const MAX_RENDER_DIM: u32 = 256;

#[cfg(windows)]
fn handle_msg(conn_id: u64, conn_handle: isize, msg: WireMsg, owner: &mut OwnerState) {
    match msg.cmd.as_str() {
        "render" => {
            let Some(rs) = msg.render else {
                logln!("render cmd without render state pid={} seq={} — ignored", msg.pid, msg.seq);
                return;
            };
            // 행·열 상한: 실제 팝업은 한 쪽에 수십 칸이다. 큰 값은 측정 루프를 수십억 번 돌리고
            // `col * rows` 를 넘치게 하므로 그리기 전에 버린다.
            if rs.rows > MAX_RENDER_DIM || rs.cols > MAX_RENDER_DIM {
                logln!(
                    "render rows={} cols={} over limit — ignored",
                    rs.rows,
                    rs.cols
                );
                return;
            }
            owner.current_owner_pid = Some(msg.pid);
            owner.current_owner_conn = Some(conn_id);
            owner.last_render_seq = msg.seq;
            log_render_summary(conn_id, msg.pid, msg.seq, msg.first, msg.flash, &rs);
            let flash = msg.flash.unwrap_or(false);
            let owner_hwnd = msg.owner_hwnd.unwrap_or(0);
            // 역방향 송신(§11.E)에 쓸 owner 연결 핸들·seq·owner_hwnd 를 window 에 보관.
            window::show_render(rs, owner_hwnd, flash, conn_handle, msg.seq);
        }
        "hide" => {
            // owner pid 가 보낸 경우에만 숨김 (§3.4-2).
            if owner.current_owner_pid == Some(msg.pid) {
                logln!("hide from owner pid={} seq={} — hiding", msg.pid, msg.seq);
                window::hide();
                owner.current_owner_pid = None;
                owner.current_owner_conn = None;
            } else {
                logln!(
                    "stale hide from pid={} (owner={:?}) seq={} — ignored",
                    msg.pid, owner.current_owner_pid, msg.seq
                );
            }
        }
        "toast" => {
            // 상황 알림(NOTIFY_SPEC §3.4). owner 규칙(후보 팝업의 pid/conn)과 무관하다 —
            // 토스트는 어떤 클라이언트가 보내도 되고 팝업 상태를 건드리지 않는다.
            // 본문은 로그에 남기지 않는다(kind 만).
            match msg.toast {
                Some(t) => {
                    logln!(
                        "recv toast conn_id={conn_id} pid={} seq={} kind={} text_shown={}",
                        msg.pid,
                        msg.seq,
                        t.kind,
                        t.flags & protocol::toast_flags::TEXT_SHOWN != 0
                    );
                    toast::show(&t, msg.owner_hwnd.unwrap_or(0));
                }
                None => logln!(
                    "toast cmd without payload pid={} seq={} — ignored",
                    msg.pid, msg.seq
                ),
            }
        }
        "ping" => {
            // V1 클라이언트는 응답을 읽지 않으나, 진단 CLI 호환을 위해 로그만.
            logln!("ping from pid={} seq={}", msg.pid, msg.seq);
        }
        "shutdown" => {
            logln!("shutdown cmd from pid={} seq={} — PostQuitMessage", msg.pid, msg.seq);
            unsafe { PostQuitMessage(0) }; // §8.2 허용 지점 2.
        }
        "restart" => {
            logln!("restart cmd from pid={} seq={}", msg.pid, msg.seq);
            restart::spawn_successor();
        }
        other => {
            logln!("unknown cmd '{other}' from pid={} seq={} — ignored", msg.pid, msg.seq);
        }
    }
}

#[cfg(windows)]
fn log_render_summary(
    conn_id: u64,
    pid: u32,
    seq: u64,
    first: Option<bool>,
    flash: Option<bool>,
    rs: &RenderState,
) {
    logln!(
        "recv render conn_id={conn_id} pid={pid} seq={seq} first={first:?} flash={flash:?} \
         kind={} rows={}x{} page={}/{} sel=({},{}) cells={} col_headers={} tabs={} \
         expand_visible={}",
        rs.kind,
        rs.rows,
        rs.cols,
        rs.current_page,
        rs.total_pages,
        rs.sel_row,
        rs.sel_col,
        rs.cells.len(),
        rs.col_headers.len(),
        rs.tab_labels.len(),
        rs.expand_visible,
    );
}

// ─── --ping / --shutdown 헬퍼 ────────────────────────────────────────────────

/// 기존 서버에 control 메시지(shutdown 등)를 보낸다 (fire-and-forget).
#[cfg(windows)]
fn send_control(cmd: &str) {
    match connect_hub() {
        Ok(pipe) => {
            write_control(pipe, cmd);
            // SAFETY: 바로 위에서 연 핸들이다.
            unsafe {
                let _ = windows::Win32::Foundation::CloseHandle(pipe);
            }
        }
        Err(e) => logln!("send_control '{cmd}' connect failed ({e})"),
    }
}

/// 도는 허브의 파이프를 연다. 허브는 연결을 하나 받은 뒤 다음 자리를 만들므로, 그 사이에 붙으면
/// 「모두 사용 중」이다. 그때는 잠깐 기다렸다 다시 붙는다.
#[cfg(windows)]
fn connect_hub() -> windows::core::Result<HANDLE> {
    use windows::Win32::Foundation::ERROR_PIPE_BUSY;
    let name = to_wide(&pipe_server::pipe_name());
    let until = std::time::Instant::now() + std::time::Duration::from_secs(2);
    loop {
        // SAFETY: name 은 널로 끝나고 호출 동안 살아 있다.
        let opened = unsafe {
            CreateFileW(
                PCWSTR(name.as_ptr()),
                FILE_GENERIC_WRITE.0,
                FILE_SHARE_READ | FILE_SHARE_WRITE,
                None,
                OPEN_EXISTING,
                windows::Win32::Storage::FileSystem::FILE_FLAGS_AND_ATTRIBUTES::default(),
                None,
            )
        };
        match opened {
            Err(e) if e.code() == ERROR_PIPE_BUSY.to_hresult() && std::time::Instant::now() < until => {
                std::thread::sleep(std::time::Duration::from_millis(20));
            }
            done => return done,
        }
    }
}

#[cfg(windows)]
fn write_control(pipe: HANDLE, cmd: &str) -> bool {
    let line = format!("{{\"v\":1,\"cmd\":\"{cmd}\",\"pid\":{},\"seq\":0}}\n", std::process::id());
    let mut written = 0;
    // SAFETY: 부른 쪽이 연 파이프다.
    let sent = unsafe { WriteFile(pipe, Some(line.as_bytes()), Some(&raw mut written), None) };
    logln!("send_control '{cmd}' wrote {written} bytes ({sent:?})");
    sent.is_ok()
}

/// --ping: 서버에 ping 을 쓰고 exit code 0(연결 성공)/2(연결 실패) 반환.
/// V1 은 응답을 읽지 않으므로 연결 성립 = 생존으로 간주.
#[cfg(windows)]
fn run_ping() -> i32 {
    let pid = unsafe { GetCurrentProcessId() };
    let line = format!("{{\"v\":1,\"cmd\":\"ping\",\"pid\":{pid},\"seq\":0}}\n");
    let name = pipe_server::pipe_name();
    unsafe {
        let name_w = to_wide(&name);
        let handle = CreateFileW(
            PCWSTR(name_w.as_ptr()),
            FILE_GENERIC_WRITE.0,
            FILE_SHARE_READ | FILE_SHARE_WRITE,
            None,
            OPEN_EXISTING,
            windows::Win32::Storage::FileSystem::FILE_FLAGS_AND_ATTRIBUTES::default(),
            None,
        );
        match handle {
            Ok(h) => {
                let mut written: u32 = 0;
                let _ = WriteFile(h, Some(line.as_bytes()), Some(&raw mut written), None);
                let _ = windows::Win32::Foundation::CloseHandle(h);
                logln!("--ping: connected, wrote {written} bytes");
                0
            }
            Err(e) => {
                logln!("--ping: no server ({e}) err={:?}", GetLastError());
                2
            }
        }
    }
}
