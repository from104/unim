//! Windows 전송 — 허브(`unim-popup-win.exe`)의 명명 파이프 `\\.\pipe\unim-popup-win.<SessionId>` 에 클라이언트로 붙는다.
//! 상태 기계(`serve.rs`)에는 [`VoiceLink`] 로 붙고, 와이어는 `docs/dev/architecture/voice-windows-wire.md`(동결)를 따른다.
//!
//! - 연결 직후 `hello{role:"voice"}` → 현재 상태 → (있으면) 마지막 `hotkey_status` 를 다시 보낸다.
//! - 허브가 재시작해 파이프가 끊기면 0.5초부터 5초까지 늘려 가며 다시 붙는다. 끊긴 동안 `commit` 은 `Ok(false)`.
//! - `commit(text)` 는 `voice_commit{id,text}` 를 보내고 같은 `id` 의 `commit_ack` 를 기다린다.
//! - 읽기 스레드: `voice_cmd` → 상태 기계 명령(`interrupt`·`cancel` 은 **보내기 전에** 버림 플래그를 먼저 세운다 —
//!   `serve_dbus` 의 `Cancel` 과 같다), `reload_config` → 단축키를 지금 다시 등록.
//! - 파이프는 FILE_FLAG_OVERLAPPED 로 연다 — 같은 동기 핸들에서 읽기와 쓰기가 서로를 막지 않게(TSF `popup_ipc` 와 같은 까닭).
//!
//! 로그에는 글 내용을 남기지 않는다(글자 수만).

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{self, Sender};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

use windows::core::PCWSTR;
use windows::Win32::Foundation::{
    CloseHandle, GetLastError, ERROR_ALREADY_EXISTS, ERROR_IO_PENDING, ERROR_MORE_DATA,
    ERROR_PIPE_BUSY, GENERIC_READ, GENERIC_WRITE, HANDLE, WAIT_OBJECT_0,
};
use windows::Win32::Storage::FileSystem::{
    CreateFileW, ReadFile, WriteFile, FILE_FLAG_OVERLAPPED, FILE_SHARE_NONE, OPEN_EXISTING,
};
use windows::Win32::System::Pipes::WaitNamedPipeW;
use windows::Win32::System::RemoteDesktop::ProcessIdToSessionId;
use windows::Win32::System::Threading::{
    CreateEventW, CreateMutexW, ResetEvent, WaitForSingleObject,
};
use windows::Win32::System::IO::{CancelIoEx, GetOverlappedResult, OVERLAPPED};

use crate::hotkey::{self, Hotkeys};
use crate::pipe_logic::{map_action, AckSlot, LineBuf, Throttle};
use crate::serve::{self, Msg, ServeOptions, SystemHost, VoiceLink, VoiceState};
use crate::wire::voice_wire::{HotkeyFailure, VoiceFrame, VoiceMsg, ROLE_VOICE};

/// `commit_ack` 를 기다리는 시간. 허브는 TSF 응답을 1.5초까지 기다렸다 `timeout` ack 를 직접 보내므로,
/// 그 ack 가 오갈 틈(0.3초)을 더 둔다 — 안 그러면 막대에 "입력 안 됨"이 뜨는 사이 글이 들어가는 어긋남이 생긴다.
const ACK_WAIT: Duration = Duration::from_millis(1800);
/// 레벨 시그널 최소 간격(약 10 Hz).
const LEVEL_INTERVAL: Duration = Duration::from_millis(100);
/// 쓰기가 이만큼 안 끝나면 포기한다(허브가 멎음).
const WRITE_TIMEOUT_MS: u32 = 2000;

/// 연결 하나의 핸들 묶음. 수명은 연결 스레드가 쥔다 — 쓰는 쪽은 `Shared::out` 잠금 안에서만 쓴다.
#[derive(Clone, Copy)]
struct Pipe {
    handle: isize,
    write_event: isize,
}

struct Shared {
    pid: u32,
    seq: AtomicU64,
    next_id: AtomicU64,
    /// 연결돼 있으면 `Some`. 쓰기는 이 잠금을 쥔 채 한다(한 번에 한 줄).
    out: Mutex<Option<Pipe>>,
    state: Mutex<VoiceState>,
    hotkey: Mutex<Option<(Vec<String>, Vec<HotkeyFailure>)>>,
    ack: AckSlot,
    level: Throttle,
    tx: Sender<Msg>,
    cancel: Arc<AtomicBool>,
    hotkeys: OnceLock<Hotkeys>,
}

impl Shared {
    fn connected(&self) -> bool {
        self.out.lock().map(|g| g.is_some()).unwrap_or(false)
    }

    /// 한 줄 보낸다. 연결이 없거나 쓰기가 실패하면 `false`(알림은 삼킨다).
    fn send(&self, msg: VoiceMsg) -> bool {
        let seq = self.seq.fetch_add(1, Ordering::SeqCst) + 1;
        let mut line = VoiceFrame::new(self.pid, seq, msg).to_line();
        line.push('\n');
        let Ok(guard) = self.out.lock() else {
            return false;
        };
        let Some(pipe) = *guard else { return false };
        match write_all(pipe, line.as_bytes()) {
            Ok(()) => true,
            Err(e) => {
                eprintln!("unim-voice: 허브로 쓰지 못함: {e}");
                false
            }
        }
    }

    fn cur_state(&self) -> VoiceState {
        self.state.lock().map(|s| *s).unwrap_or(VoiceState::Idle)
    }

    fn on_hotkey_status(&self, ok: Vec<String>, failed: Vec<HotkeyFailure>) {
        if let Ok(mut g) = self.hotkey.lock() {
            *g = Some((ok.clone(), failed.clone()));
        }
        self.send(VoiceMsg::HotkeyStatus { ok, failed });
    }

    /// 허브 쪽에서 온 한 줄.
    fn on_line(&self, line: &[u8]) {
        // 팝업·토스트용 줄(render·toast 등)이나 모르는 cmd 는 `VoiceFrame` 으로 안 읽힌다 — 조용히 넘긴다.
        let Ok(frame) = serde_json::from_slice::<VoiceFrame>(line) else {
            return;
        };
        match frame.msg {
            VoiceMsg::CommitAck {
                id,
                committed,
                reason,
            } => {
                if !committed {
                    eprintln!(
                        "unim-voice: 허브가 커밋을 거절/실패로 답함 (id {id}, 이유 {reason:?})"
                    );
                }
                self.ack.set(id, committed);
            }
            VoiceMsg::VoiceCmd { action } => match map_action(&action) {
                Some((cmd, discard)) => {
                    if discard {
                        // 처리 중에는 상태 기계 루프가 막혀 있으니 메시지보다 먼저 세운다.
                        self.cancel.store(true, Ordering::SeqCst);
                    }
                    let _ = self.tx.send(Msg::Cmd(cmd));
                }
                None => eprintln!("unim-voice: 알 수 없는 voice_cmd {action:?} 무시"),
            },
            VoiceMsg::ReloadConfig => {
                if let Some(h) = self.hotkeys.get() {
                    h.reload();
                }
            }
            VoiceMsg::VoiceGate { ready } => hotkey::set_target_ready(ready),
            _ => {}
        }
    }
}

struct PipeLink(Arc<Shared>);

impl VoiceLink for PipeLink {
    fn state(&self, s: VoiceState) {
        if let Ok(mut cur) = self.0.state.lock() {
            *cur = s;
        }
        hotkey::set_voice_active(matches!(s, VoiceState::Listening | VoiceState::Processing));
        self.0.send(VoiceMsg::VoiceState {
            state: s.as_str().to_string(),
        });
    }

    fn level(&self, level: f64, speaking: bool) {
        if self.0.level.allow() {
            self.0.send(VoiceMsg::VoiceLevel { level, speaking });
        }
    }

    fn result(&self, text: &str, committed: bool) {
        self.0.send(VoiceMsg::VoiceResult {
            text: text.to_string(),
            committed,
        });
    }

    fn unrecognized(&self) {
        self.0.send(VoiceMsg::VoiceUnrecognized);
    }

    fn model_missing(&self) {
        self.0.send(VoiceMsg::VoiceModelMissing);
    }

    fn error(&self, kind: &str, message: &str) {
        self.0.send(VoiceMsg::VoiceError {
            kind: kind.to_string(),
            message: message.to_string(),
        });
    }

    fn commit(&self, text: &str) -> Result<bool, String> {
        let sh = &self.0;
        if !sh.connected() {
            eprintln!(
                "unim-voice: 허브와 연결이 끊겨 있어 커밋하지 않음 ({}자)",
                text.chars().count()
            );
            return Ok(false);
        }
        let id = sh.next_id.fetch_add(1, Ordering::SeqCst) + 1;
        sh.ack.clear(); // 옛 ack 가 새 요청으로 오인되지 않게
        if !sh.send(VoiceMsg::VoiceCommit {
            id,
            text: text.to_string(),
        }) {
            return Err("허브로 voice_commit 을 보내지 못함".to_string());
        }
        match sh.ack.wait(id, ACK_WAIT) {
            Some(committed) => Ok(committed),
            None => {
                eprintln!("unim-voice: commit_ack 가 오지 않음 (id {id}) — 입력 안 된 것으로 본다");
                Ok(false)
            }
        }
    }
}

// ───────────────────────── 파이프 입출력(overlapped) ─────────────────────────

fn event(manual: bool) -> Result<HANDLE, String> {
    unsafe { CreateEventW(None, manual, false, PCWSTR::null()) }
        .map_err(|e| format!("이벤트 생성 실패: {e}"))
}

fn write_all(pipe: Pipe, data: &[u8]) -> Result<(), String> {
    let h = HANDLE(pipe.handle as *mut _);
    let ev = HANDLE(pipe.write_event as *mut _);
    let mut off = 0usize;
    while off < data.len() {
        let mut ov = OVERLAPPED {
            hEvent: ev,
            ..Default::default()
        };
        let _ = unsafe { ResetEvent(ev) };
        let started = unsafe { WriteFile(h, Some(&data[off..]), None, Some(&mut ov)) };
        if started.is_err() && unsafe { GetLastError() } != ERROR_IO_PENDING {
            return Err(format!("WriteFile 오류 {}", unsafe { GetLastError().0 }));
        }
        let mut n = 0u32;
        if unsafe { WaitForSingleObject(ev, WRITE_TIMEOUT_MS) } != WAIT_OBJECT_0 {
            unsafe {
                let _ = CancelIoEx(h, Some(&ov));
                let _ = GetOverlappedResult(h, &ov, &mut n, true); // 취소가 끝나 ov 를 놓을 때까지
            }
            return Err("쓰기 시간 초과".to_string());
        }
        unsafe { GetOverlappedResult(h, &ov, &mut n, false) }
            .map_err(|e| format!("쓰기 실패: {e}"))?;
        off += n as usize;
        if n == 0 {
            return Err("쓰기가 0 바이트".to_string());
        }
    }
    Ok(())
}

/// 한 번 읽는다(블로킹). 끊기면 `Err`.
fn read_some(h: HANDLE, ev: HANDLE, buf: &mut [u8]) -> Result<usize, String> {
    let mut ov = OVERLAPPED {
        hEvent: ev,
        ..Default::default()
    };
    let _ = unsafe { ResetEvent(ev) };
    let started = unsafe { ReadFile(h, Some(buf), None, Some(&mut ov)) };
    if started.is_err() {
        let err = unsafe { GetLastError() };
        if err != ERROR_IO_PENDING && err != ERROR_MORE_DATA {
            return Err(format!("ReadFile 오류 {}", err.0));
        }
    }
    let mut n = 0u32;
    match unsafe { GetOverlappedResult(h, &ov, &mut n, true) } {
        Ok(()) => Ok(n as usize),
        Err(_) if unsafe { GetLastError() } == ERROR_MORE_DATA => Ok(n as usize), // 메시지 모드의 남은 조각
        Err(e) => Err(format!("읽기 끝: {e}")),
    }
}

fn pipe_name() -> Vec<u16> {
    let mut sid = 0u32;
    if unsafe { ProcessIdToSessionId(std::process::id(), &mut sid) }.is_err() {
        eprintln!("unim-voice: ProcessIdToSessionId 실패 — 세션 0 으로 본다");
    }
    format!(r"\\.\pipe\unim-popup-win.{sid}")
        .encode_utf16()
        .chain(std::iter::once(0))
        .collect()
}

fn try_connect(name: &[u16]) -> Result<HANDLE, u32> {
    let open = || unsafe {
        CreateFileW(
            PCWSTR(name.as_ptr()),
            GENERIC_READ.0 | GENERIC_WRITE.0,
            FILE_SHARE_NONE,
            None,
            OPEN_EXISTING,
            // SQOS: 서버가 이 클라이언트를 Identification 수준까지만 가장할 수 있게 한다.
            FILE_FLAG_OVERLAPPED
                | windows::Win32::Storage::FileSystem::SECURITY_SQOS_PRESENT
                | windows::Win32::Storage::FileSystem::SECURITY_IDENTIFICATION,
            None,
        )
    };
    // 파이프 이름은 세션을 가리지 않는 전역 이름공간이다. 다른 세션(다른 사용자)이 먼저
    // 열어 둔 서버면 받아쓴 글을 보내지 않도록 끊는다.
    let verify = |h: HANDLE| -> Result<HANDLE, u32> {
        let mut server = 0u32;
        let mut mine = 0u32;
        let same = unsafe {
            windows::Win32::System::Pipes::GetNamedPipeServerSessionId(h, &mut server).is_ok()
                && ProcessIdToSessionId(std::process::id(), &mut mine).is_ok()
                && server == mine
        };
        if same {
            Ok(h)
        } else {
            eprintln!("unim-voice: 파이프 서버가 다른 세션에 있다 — 연결 거부");
            let _ = unsafe { windows::Win32::Foundation::CloseHandle(h) };
            Err(5) // ERROR_ACCESS_DENIED
        }
    };
    match open() {
        Ok(h) => verify(h),
        Err(_) if unsafe { GetLastError() } == ERROR_PIPE_BUSY => {
            // 허브가 서버 인스턴스를 새로 만드는 중 — 잠깐 기다렸다 한 번 더.
            let _ = unsafe { WaitNamedPipeW(PCWSTR(name.as_ptr()), 500) };
            open()
                .map_err(|_| unsafe { GetLastError().0 })
                .and_then(verify)
        }
        Err(_) => Err(unsafe { GetLastError().0 }),
    }
}

/// 연결 스레드: 붙고 → 자기소개 → 읽다가 끊기면 정리하고 다시 붙는다. 프로세스가 끝날 때까지 돈다.
fn connection_loop(sh: Arc<Shared>) {
    let name = pipe_name();
    let mut backoff = Duration::from_millis(500);
    let mut quiet = false; // 같은 실패를 로그에 반복하지 않는다
    loop {
        match try_connect(&name) {
            Ok(h) => {
                quiet = false;
                backoff = Duration::from_millis(500);
                let (Ok(wev), Ok(rev)) = (event(true), event(true)) else {
                    unsafe {
                        let _ = CloseHandle(h);
                    }
                    std::thread::sleep(backoff);
                    continue;
                };
                eprintln!("unim-voice: 허브에 연결됨");
                if let Ok(mut g) = sh.out.lock() {
                    *g = Some(Pipe {
                        handle: h.0 as isize,
                        write_event: wev.0 as isize,
                    });
                }
                sh.send(VoiceMsg::Hello {
                    role: ROLE_VOICE.to_string(),
                    version: env!("CARGO_PKG_VERSION").to_string(),
                });
                sh.send(VoiceMsg::VoiceState {
                    state: sh.cur_state().as_str().to_string(),
                });
                let hk = sh.hotkey.lock().ok().and_then(|g| g.clone());
                if let Some((ok, failed)) = hk {
                    sh.send(VoiceMsg::HotkeyStatus { ok, failed });
                }
                read_loop(&sh, h, rev);
                // 쓰는 쪽이 더는 이 핸들을 못 잡게 먼저 치운 뒤 닫는다.
                if let Ok(mut g) = sh.out.lock() {
                    *g = None;
                }
                unsafe {
                    let _ = CloseHandle(h);
                    let _ = CloseHandle(wev);
                    let _ = CloseHandle(rev);
                }
                // 허브가 없으면 넣을 칸 판정도 없다 — 다음 허브가 다시 알릴 때까지 막지 않는다.
                hotkey::set_target_ready(true);
                eprintln!("unim-voice: 허브와 연결이 끊김 — 다시 붙는다");
            }
            Err(code) => {
                if !quiet {
                    eprintln!("unim-voice: 허브 파이프에 붙지 못함 (오류 {code}) — 계속 다시 시도");
                    quiet = true;
                }
                backoff = (backoff * 2).min(Duration::from_secs(5));
            }
        }
        std::thread::sleep(backoff);
    }
}

fn read_loop(sh: &Shared, h: HANDLE, rev: HANDLE) {
    let mut buf = [0u8; 4096];
    let mut lines = LineBuf::default();
    loop {
        let n = match read_some(h, rev, &mut buf) {
            Ok(0) => return,
            Ok(n) => n,
            Err(_) => return,
        };
        match lines.push(&buf[..n]) {
            Ok(ls) => ls.iter().for_each(|l| sh.on_line(l)),
            Err(()) => {
                eprintln!("unim-voice: 허브가 너무 긴 줄을 보냄 — 연결을 끊는다");
                return;
            }
        }
    }
}

/// 같은 로그인 세션에 음성 서비스가 하나만 돌게 하는 뮤텍스(`Local\unim-voice-singleton`). 드롭하면(= 프로세스 끝) 놓인다.
pub struct Singleton(HANDLE);

impl Drop for Singleton {
    fn drop(&mut self) {
        unsafe {
            let _ = CloseHandle(self.0);
        }
    }
}

/// 이미 다른 인스턴스가 있으면 `Err`.
pub fn single_instance() -> Result<Singleton, String> {
    let name: Vec<u16> = "Local\\unim-voice-singleton"
        .encode_utf16()
        .chain(std::iter::once(0))
        .collect();
    let h = unsafe { CreateMutexW(None, false, PCWSTR(name.as_ptr())) }
        .map_err(|e| format!("뮤텍스를 만들지 못함: {e}"))?;
    if unsafe { GetLastError() } == ERROR_ALREADY_EXISTS {
        unsafe {
            let _ = CloseHandle(h);
        }
        return Err("unim-voice 가 이미 실행 중이다 (Local\\unim-voice-singleton)".to_string());
    }
    Ok(Singleton(h))
}

pub fn run(opts: ServeOptions) -> Result<(), String> {
    let (tx, rx) = mpsc::channel::<Msg>();
    let cancel = Arc::new(AtomicBool::new(false));
    let sh = Arc::new(Shared {
        pid: std::process::id(),
        seq: AtomicU64::new(0),
        next_id: AtomicU64::new(0),
        out: Mutex::new(None),
        state: Mutex::new(VoiceState::Loading),
        hotkey: Mutex::new(None),
        ack: AckSlot::default(),
        level: Throttle::new(LEVEL_INTERVAL),
        tx: tx.clone(),
        cancel: cancel.clone(),
        hotkeys: OnceLock::new(),
    });
    let c = sh.clone();
    std::thread::Builder::new()
        .name("unim-voice-pipe".into())
        .spawn(move || connection_loop(c))
        .map_err(|e| format!("파이프 스레드를 만들지 못함: {e}"))?;
    let s2 = sh.clone();
    let s3 = sh.clone();
    let hk = hotkey::spawn(
        tx.clone(),
        Box::new(move |ok, failed| s2.on_hotkey_status(ok, failed)),
        Box::new(move || {
            // 단축키 스레드에서 파이프에 바로 쓰지 않는다(허브가 멈추면 쓰기가 최대 2초 막힌다).
            let s = s3.clone();
            let _ = std::thread::Builder::new()
                .name("unim-voice-hk-blocked".into())
                .spawn(move || s.send(VoiceMsg::HotkeyBlocked));
        }),
    )?;
    let _ = sh.hotkeys.set(hk);
    match &opts.model {
        Some(m) => eprintln!(
            "unim-voice: 허브 파이프 모드, 모델 {} 로드 중…",
            m.display()
        ),
        None => eprintln!("unim-voice: 허브 파이프 모드, 모델 파일이 없어 켤 때 다시 찾는다"),
    }
    serve::run(
        Box::new(PipeLink(sh)),
        Box::new(SystemHost),
        &rx,
        tx,
        cancel,
        opts,
    )
}
