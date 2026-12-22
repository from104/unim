//! 음성 허브 — 음성 프로세스(V)와 포커스된 TSF(T) 사이의 중계·게이트(와이어 계약 §3~§5).
//!
//! UI 스레드 전용(`OwnerState` 옆, `main.rs` 메시지 루프가 소유). 모든 송신은 비차단
//! `pipe_server::try_send_line` — 블로킹 I/O 는 writer 스레드 몫이다.
//!
//! 신원 규칙(R3):
//! 1. `role=voice` 는 `hello` 가 **허브가 띄운 자식 pid**(또는 수동 디버그 실행이면 `QueryFullProcessImageNameW`
//!    == `<InstallDir>\unim-voice.exe`)의 연결에서 올 때만 인정. 아니면 그 연결의 음성 전용 메시지는 전부 버리고 로그.
//! 2. focus·ack 의 주인은 메시지 안 `pid` 가 아니라 **연결**(= 커널 pid)로 기록한다.
//! 3. 커밋 게이트: `GetForegroundWindow() == 마지막 focus.hwnd` 이고, 그 창의 소유 pid 가 focus 연결의 pid 와 같을 것
//!    (UWP 프레임 호스트 `ApplicationFrameHost.exe` 만 예외). 비밀번호면 `password`.

use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::time::{Duration, Instant};

use windows::core::PWSTR;
use windows::Win32::Foundation::{CloseHandle, HWND};
use windows::Win32::System::Threading::{
    GetCurrentProcessId, OpenProcess, QueryFullProcessImageNameW, PROCESS_NAME_WIN32,
    PROCESS_QUERY_LIMITED_INFORMATION,
};
use windows::Win32::UI::WindowsAndMessaging::{
    FindWindowExW, GetClassNameW, GetForegroundWindow, GetWindowThreadProcessId, IsWindow,
};

use crate::logln;
use crate::pipe_server::{try_send_line, RevSender};
use crate::protocol::voice_wire::{self, VoiceFrame, VoiceMsg};
use crate::protocol::ToastPayload;
use crate::voice_bar;
use crate::voice_logic::{self as logic, GateInput, Look};
use crate::voice_proc::{self, HubEvent};

const ACK_TIMEOUT: Duration = Duration::from_millis(1500);
/// 허브 타이머 간격(ms) — ack 시간 초과·설정 파일 변경 확인.
pub const TICK_MS: u32 = 500;
/// 넣을 칸 판정 주기([`VoiceHub::tick_target`]).
pub const TARGET_TICK_MS: u32 = 100;
const CONFIG_CHECK_EVERY: u32 = 4; // 2초

// ── 막대·패널이 쓰는 송신 창구(UI 스레드 전역) ────────────────────────────

#[derive(Default)]
struct Link {
    tx: Option<RevSender>,
    voice_handle: isize,
    seq: u64,
}

thread_local! {
    static LINK: RefCell<Link> = RefCell::new(Link::default());
}

fn send_frame(handle: isize, msg: VoiceMsg) {
    LINK.with(|l| {
        let mut l = l.borrow_mut();
        l.seq += 1;
        let seq = l.seq;
        if let Some(tx) = l.tx.as_ref() {
            let line = VoiceFrame::new(unsafe { GetCurrentProcessId() }, seq, msg).to_line();
            try_send_line(tx, handle, line);
        }
    });
}

/// 막대 마이크 버튼 등이 음성에 명령을 보낸다. 연결이 없으면 false.
pub fn send_voice_cmd(action: &str) -> bool {
    if !logic::known_action(action) {
        return false;
    }
    let h = LINK.with(|l| l.borrow().voice_handle);
    if h == 0 {
        return false;
    }
    send_frame(
        h,
        VoiceMsg::VoiceCmd {
            action: action.to_string(),
        },
    );
    true
}

/// 톱니 패널이 설정 파일을 바꾼 직후 음성에 다시 읽으라고 알린다.
pub fn send_reload_config() {
    let h = LINK.with(|l| l.borrow().voice_handle);
    if h != 0 {
        send_frame(h, VoiceMsg::ReloadConfig);
    }
}

// ── 프로세스 확인 ──────────────────────────────────────────────────────

/// 프로세스 실행 파일 전체 경로.
pub fn process_image_path(pid: u32) -> Option<String> {
    unsafe {
        let h = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid).ok()?;
        let mut buf = vec![0u16; 1024];
        let mut len = u32::try_from(buf.len()).unwrap_or(u32::MAX);
        let r =
            QueryFullProcessImageNameW(h, PROCESS_NAME_WIN32, PWSTR(buf.as_mut_ptr()), &raw mut len);
        let _ = CloseHandle(h);
        r.ok()?;
        Some(String::from_utf16_lossy(&buf[..len as usize]))
    }
}

fn same_path(a: &str, b: &str) -> bool {
    a.eq_ignore_ascii_case(b)
}

/// `hello` 를 보낸 연결이 진짜 음성 프로세스인가.
fn verify_voice_pid(client_pid: u32) -> bool {
    let child = voice_proc::child_pid();
    if child != 0 && client_pid == child {
        return true;
    }
    // 수동 디버그 실행 — 설치 폴더의 exe 와 같을 때만.
    let Some(expected) = voice_proc::exe_path() else {
        return false;
    };
    match process_image_path(client_pid) {
        Some(p) => same_path(&p, &expected.to_string_lossy()),
        None => false,
    }
}

/// 전경 창이 소유 프로세스(pid)로 보아 TSF 연결과 한 몸인가. UWP 프레임 호스트만 예외.
/// 로그용 실행 파일 이름(경로 끝). 못 얻으면 "?".
fn exe_name(pid: u32) -> String {
    if pid == 0 {
        return "-".into();
    }
    process_image_path(pid)
        .and_then(|p| p.rsplit('\\').next().map(str::to_string))
        .unwrap_or_else(|| "?".into())
}

/// 입력기 전환 신호(`blur{ime_off|ime_on}`, 막대를 되살리는 `focus`)를 보낸 프로세스가 지금 전경의 주인인지 —
/// [`foreground_owner_ok`] 보다 엄격하다: UWP 틀 창이면 그 아래 `CoreWindow` 를 그 프로세스가 가졌을 때만.
/// 배경 앱의 정상 focus 가 UWP 앱을 쓰는 동안 숨긴 막대를 되살리지 않게.
fn ime_signal_owner_ok(fg: HWND, conn_pid: u32) -> bool {
    use windows::core::{w, PCWSTR};
    if fg.0.is_null() {
        return false;
    }
    let mut pid = 0u32;
    unsafe { GetWindowThreadProcessId(fg, Some(&raw mut pid)) };
    if pid != 0 && pid == conn_pid {
        return true;
    }
    let mut after: Option<HWND> = None;
    unsafe {
        while let Ok(core) =
            FindWindowExW(Some(fg), after, w!("Windows.UI.Core.CoreWindow"), PCWSTR::null())
        {
            if core.0.is_null() {
                break;
            }
            let mut cpid = 0u32;
            GetWindowThreadProcessId(core, Some(&raw mut cpid));
            if cpid == conn_pid {
                return true;
            }
            after = Some(core);
        }
    }
    false
}

fn foreground_owner_ok(hwnd: HWND, conn_pid: u32) -> bool {
    let mut pid = 0u32;
    unsafe { GetWindowThreadProcessId(hwnd, Some(&raw mut pid)) };
    if pid == 0 {
        return false;
    }
    if pid == conn_pid {
        return true;
    }
    match process_image_path(pid) {
        Some(p) => p
            .rsplit('\\')
            .next()
            .is_some_and(|n| n.eq_ignore_ascii_case("ApplicationFrameHost.exe")),
        None => false,
    }
}

// ── 허브 ───────────────────────────────────────────────────────────────

struct Conn {
    id: u64,
    handle: isize,
}

struct Focus {
    conn: Conn,
    pid: u32,
    hwnd: u64,
    password: bool,
    /// TSF 문서 식별값(0=모름) — 같은 창 안의 칸 이동 판별용.
    doc: u64,
}

struct Pending {
    tsf_conn: u64,
    deadline: Instant,
}

/// 한 번만 알리는 안내의 기록.
#[derive(Default)]
struct NotifiedOnce {
    /// 음성 서비스 판(version)이 허브와 다르다는 경고.
    version: bool,
    /// 음성 서비스를 되살리기를 포기했다는 알림.
    gave_up: bool,
}

pub struct VoiceHub {
    voice: Option<Conn>,
    focus: Option<Focus>,
    state: String,
    stopping: bool,
    /// `voice_active{true}` 를 보낸 연결(꺼질 때 false 를 보내려고).
    active_to: Option<Conn>,
    pending: HashMap<u64, Pending>,
    /// 신원 거부 로그를 연결당 한 번만 남기려는 기록.
    rejected_logged: HashSet<u64>,
    /// 한 번만 알리는 안내를 이미 했는가.
    notified: NotifiedOnce,
    tick_count: u32,
    config_mtime: Option<std::time::SystemTime>,
    bar_visible_cfg: bool,
    /// `engine.voice.key_interrupt == stop` — 포커스 이동 멈춤도 이 설정을 따른다(Linux 와 같다).
    key_interrupt_stop: bool,
    /// 듣는 중 다른 칸·창으로 옮기면 멈춤.
    focus_guard: logic::FocusMoveGuard,
    /// 입력기를 바꿔 UNIM 이 빠졌다(`blur{ime_off}`) — 작은 막대를 숨기고 듣기를 멈춘다.
    ime_away: logic::ImeAwayGate,
    /// 받아쓴 글을 넣을 칸이 있는가(막대 마이크 표시·음성 단축키 켜기).
    target: logic::TargetIndicator,
}

impl VoiceHub {
    pub fn new(rev_tx: RevSender) -> Self {
        LINK.with(|l| l.borrow_mut().tx = Some(rev_tx));
        let mut hub = Self {
            voice: None,
            focus: None,
            state: voice_wire::state::IDLE.to_string(),
            stopping: false,
            active_to: None,
            pending: HashMap::new(),
            rejected_logged: HashSet::new(),
            notified: NotifiedOnce::default(),
            tick_count: 0,
            config_mtime: None,
            bar_visible_cfg: true,
            key_interrupt_stop: true,
            focus_guard: logic::FocusMoveGuard::default(),
            ime_away: logic::ImeAwayGate::default(),
            target: logic::TargetIndicator::default(),
        };
        hub.reload_bar_config();
        hub.refresh_small_bar();
        hub
    }

    fn desired_active(&self) -> bool {
        self.voice.is_some() && logic::voice_active(&self.state, self.stopping)
    }

    fn send_to(handle: isize, msg: VoiceMsg) {
        send_frame(handle, msg);
    }

    fn ack_voice(&self, id: u64, committed: bool, reason: &str) {
        if let Some(v) = &self.voice {
            Self::send_to(
                v.handle,
                VoiceMsg::CommitAck {
                    id,
                    committed,
                    reason: reason.to_string(),
                },
            );
        }
    }

    // ── 작은 막대 표시 판단 ──
    fn reload_bar_config(&mut self) {
        let Some(path) = unim::config::Config::default_config_path() else {
            return;
        };
        let mtime = std::fs::metadata(&path).and_then(|m| m.modified()).ok();
        if mtime == self.config_mtime && self.config_mtime.is_some() {
            return;
        }
        self.config_mtime = mtime;
        let cfg = unim::config::Config::load_from_default_path();
        self.bar_visible_cfg = cfg.engine.voice.bar_visible;
        self.key_interrupt_stop =
            cfg.engine.voice.key_interrupt == unim::config::VoiceKeyInterrupt::Stop;
    }

    /// 포커스 이동 멈춤을 볼 때인가 — [`logic::focus_move_should_stop`] (처리 중이면 늘, 듣는 중이면
    /// 멈춤 설정일 때). `stopping`(Esc 로 끈 직후)은 보지 않는다 — 끈 뒤 마지막 구간을 인식하는 동안
    /// 다른 칸으로 옮기면 그 구간을 버려야 앞 칸에서 한 말이 새 칸에 들어가지 않는다.
    fn focus_guard_armed(&mut self) -> bool {
        let armed =
            self.voice.is_some() && logic::focus_move_should_stop(&self.state, self.key_interrupt_stop);
        if !armed {
            self.focus_guard.clear();
        }
        armed
    }

    /// 입력기 전환 유예가 끝났으면 "UNIM 이 지금 입력기가 아니다"로 굳힌다 — 듣기를 버리고(멈춤 설정과
    /// 무관, `stopping` 이어도: Esc 로 남긴 마지막 구간도 넣을 곳이 없다) 포커스를 비우고 작은 막대를 숨긴다.
    fn check_ime_away(&mut self, now: Instant) {
        if !self.ime_away.on_tick(now) {
            return;
        }
        logln!("hub: input method switched away from UNIM — hide bar");
        if self.voice.is_some() && logic::ime_off_should_stop(&self.state) {
            self.interrupt_for_focus_change("input method switched away");
        }
        self.focus_guard.clear();
        self.focus = None;
        self.sync_active();
        // 작은 막대를 먼저 끄고 떠 있던 결과·안내 큰 막대를 접는다(큰→작은→숨김 깜박임 없이).
        self.refresh_small_bar();
        voice_bar::voice_vanished();
    }

    /// UNIM 이 다시 활성화됐다(`focus`, 또는 문서 없는 창의 `blur{ime_on}`).
    fn ime_back(&mut self, why: &str) {
        let (expired, was_away) = self.ime_away.on_focus(Instant::now());
        if expired {
            // 유예는 지났는데 주기 점검 전에 돌아왔다 — 막대는 그대로 두고 앞 입력기에서 듣던 것만 버린다.
            if self.voice.is_some() && logic::ime_off_should_stop(&self.state) {
                self.interrupt_for_focus_change("input method switched away and back");
            }
            self.focus_guard.clear();
        }
        if was_away {
            logln!("hub: UNIM active again ({why}) — restore bar");
            self.refresh_small_bar();
        }
    }

    /// 다른 입력기를 쓰는 동안에는 큰 막대(결과·안내)를 띄우지 않는다.
    fn show_result(&self, look: Look, text: String) {
        if !self.ime_away.is_away() {
            voice_bar::show_result(look, text);
        }
    }

    /// 듣는 중 포커스가 다른 칸·창으로 옮겨 갔다 — 키 멈춤과 같은 `interrupt` 를 보낸다.
    fn interrupt_for_focus_change(&mut self, why: &str) {
        let Some(v) = &self.voice else { return };
        logln!("hub: {why} while voice {} -> interrupt", self.state);
        Self::send_to(
            v.handle,
            VoiceMsg::VoiceCmd {
                action: voice_wire::action::INTERRUPT.to_string(),
            },
        );
        self.stopping = true;
        self.sync_active();
    }

    fn refresh_small_bar(&self) {
        voice_bar::set_small_enabled(
            voice_proc::is_installed() && self.bar_visible_cfg && !self.ime_away.is_away(),
        );
    }

    // ── 입구 ──

    /// 연결 단절. 음성·포커스 주인이면 정리한다.
    pub fn on_disconnect(&mut self, conn_id: u64) {
        self.rejected_logged.remove(&conn_id);
        if self.voice.as_ref().is_some_and(|v| v.id == conn_id) {
            logln!("hub: voice connection closed conn_id={conn_id}");
            self.voice = None;
            LINK.with(|l| l.borrow_mut().voice_handle = 0);
            self.state = voice_wire::state::IDLE.to_string();
            self.stopping = false;
            self.focus_guard.clear();
            self.pending.clear();
            voice_bar::voice_vanished();
            self.sync_active();
        }
        if self.focus.as_ref().is_some_and(|f| f.conn.id == conn_id) {
            logln!("hub: focus cleared (conn_id={conn_id} closed)");
            // 앱이 blur 없이 닫혀도(충돌·강제 종료) 포커스 이탈로 본다.
            if self.focus_guard_armed() {
                if let Some(f) = &self.focus {
                    self.focus_guard.on_blur((u64::from(f.pid), f.hwnd, f.doc), Instant::now());
                }
            }
            self.focus = None;
        }
        if self.active_to.as_ref().is_some_and(|c| c.id == conn_id) {
            self.active_to = None;
        }
        let lost: Vec<u64> = self
            .pending
            .iter()
            .filter(|(_, p)| p.tsf_conn == conn_id)
            .map(|(id, _)| *id)
            .collect();
        for id in lost {
            self.pending.remove(&id);
            self.ack_voice(id, false, voice_wire::reason::NO_FOCUS);
        }
        self.update_target(Instant::now());
    }

    pub fn on_hub_event(&mut self, ev: HubEvent) {
        match ev {
            HubEvent::InstallChanged => self.refresh_small_bar(),
            HubEvent::VoiceGaveUp => {
                if !self.notified.gave_up {
                    self.notified.gave_up = true;
                    toast("voice_proc", logic::gave_up_text());
                }
            }
        }
    }

    /// 500ms 마다 — ack 시간 초과, 설정 파일 변경.
    /// 넣을 칸 판정만 다시 한다(0.1초마다).
    pub fn tick_target(&mut self) {
        self.update_target(Instant::now());
    }

    pub fn tick(&mut self) {
        let now = Instant::now();
        let expired: Vec<u64> = self
            .pending
            .iter()
            .filter(|(_, p)| now >= p.deadline)
            .map(|(id, _)| *id)
            .collect();
        for id in expired {
            self.pending.remove(&id);
            logln!("hub: commit_ack timeout id={id}");
            self.ack_voice(id, false, voice_wire::reason::TIMEOUT);
        }
        if self.focus_guard_armed() && self.focus_guard.on_tick(now) {
            self.interrupt_for_focus_change("focus left (grace expired)");
        }
        self.check_ime_away(now);
        self.update_target(now);
        self.tick_count = self.tick_count.wrapping_add(1);
        if self.tick_count.is_multiple_of(CONFIG_CHECK_EVERY) && voice_proc::is_installed() {
            let before = self.bar_visible_cfg;
            self.reload_bar_config();
            if before != self.bar_visible_cfg {
                self.refresh_small_bar();
            }
        }
    }

    /// 음성 확장 메시지 1건.
    pub fn on_voice_msg(
        &mut self,
        conn_id: u64,
        conn_handle: isize,
        client_pid: u32,
        frame: VoiceFrame,
    ) {
        let is_voice_conn = self.voice.as_ref().is_some_and(|v| v.id == conn_id);
        match frame.msg {
            VoiceMsg::Hello { role, version } => {
                if role != voice_wire::ROLE_VOICE {
                    logln!("hub: hello with unknown role conn_id={conn_id} — ignored");
                    return;
                }
                if !verify_voice_pid(client_pid) {
                    self.reject(conn_id, client_pid, "hello");
                    return;
                }
                logln!("hub: voice connected conn_id={conn_id} pid={client_pid} version={version}");
                self.voice = Some(Conn {
                    id: conn_id,
                    handle: conn_handle,
                });
                LINK.with(|l| l.borrow_mut().voice_handle = conn_handle);
                self.state = voice_wire::state::IDLE.to_string();
                self.stopping = false;
                self.focus_guard.clear();
                self.send_gate();
                if version != env!("CARGO_PKG_VERSION") && !self.notified.version {
                    self.notified.version = true;
                    logln!(
                        "hub: voice version {version} != hub {}",
                        env!("CARGO_PKG_VERSION")
                    );
                    toast("voice_version", logic::version_mismatch_text());
                }
            }
            // ─ 음성 프로세스 전용 ─
            VoiceMsg::VoiceState { .. }
            | VoiceMsg::VoiceLevel { .. }
            | VoiceMsg::VoiceResult { .. }
            | VoiceMsg::VoiceUnrecognized
            | VoiceMsg::VoiceModelMissing
            | VoiceMsg::VoiceError { .. }
            | VoiceMsg::VoiceCommit { .. }
            | VoiceMsg::HotkeyStatus { .. }
            | VoiceMsg::HotkeyBlocked => {
                if !is_voice_conn {
                    self.reject(conn_id, client_pid, "voice-only message");
                    return;
                }
                self.on_from_voice(frame.msg);
            }
            // ─ 포커스 앱(TSF) 전용 ─
            VoiceMsg::Focus { hwnd, password, doc } => {
                if is_voice_conn {
                    return;
                }
                self.on_focus(conn_id, conn_handle, client_pid, hwnd, password, doc);
                self.update_target(Instant::now());
            }
            VoiceMsg::Blur { ime_off, ime_on } => {
                if is_voice_conn {
                    return;
                }
                self.on_blur(conn_id, conn_handle, client_pid, ime_off, ime_on);
            }
            VoiceMsg::CommitAck {
                id,
                committed,
                reason,
            } => {
                self.on_commit_ack(conn_id, id, committed, &reason);
            }
            VoiceMsg::VoiceStop => self.relay_from_focus(conn_id, voice_wire::action::STOP),
            VoiceMsg::VoiceInterrupt => {
                self.relay_from_focus(conn_id, voice_wire::action::INTERRUPT);
            }
            // 허브가 만들어 보내는 방향 — 받아도 무시.
            VoiceMsg::CommitText { .. }
            | VoiceMsg::VoiceActive { .. }
            | VoiceMsg::VoiceCmd { .. }
            | VoiceMsg::ReloadConfig
            | VoiceMsg::VoiceGate { .. } => {
                logln!("hub: unexpected hub->peer message from conn_id={conn_id} — ignored");
            }
        }
    }

    /// 앱이 포커스를 잃었거나 입력기를 바꿨다.
    fn on_blur(
        &mut self,
        conn_id: u64,
        conn_handle: isize,
        client_pid: u32,
        ime_off: bool,
        ime_on: bool,
    ) {
        let mine = self.focus.as_ref().is_some_and(|f| f.conn.id == conn_id);
        logln!(
            "hub: blur conn_id={conn_id} pid={client_pid} cleared={mine} ime_off={ime_off} ime_on={ime_on}"
        );
        // 입력기 전환 표시는 포커스 주인이 아니어도 받는다 — 문서 없는 창에서 바꿔도 막대는 따라야 한다.
        // TSF 는 전경 창이 그 스레드 것일 때만 세우고, 허브는 보낸 프로세스가 전경 창 주인인지 한 번 더 본다
        // (아무 프로세스나 파이프로 막대를 숨기지 못하게).
        // `ime_off` 는 포커스 주인이면 전경 확인을 건너뛴다 — 바꾸자마자 다른 창으로 옮겨 가도 잃지 않게.
        if ime_off || ime_on {
            let fg = unsafe { GetForegroundWindow() };
            if !(ime_signal_owner_ok(fg, client_pid) || (ime_off && mine)) {
                logln!("hub: ime switch flag from non-foreground pid={client_pid} — ignored");
            } else if ime_off {
                self.ime_away.on_ime_off(Instant::now());
            } else {
                self.ime_back("no document");
            }
        }
        if mine {
            if self.focus_guard_armed() {
                if let Some(f) = &self.focus {
                    self.focus_guard.on_blur((u64::from(f.pid), f.hwnd, f.doc), Instant::now());
                }
            }
            self.focus = None;
            if self.active_to.as_ref().is_some_and(|c| c.id == conn_id) {
                Self::send_to(conn_handle, VoiceMsg::VoiceActive { active: false });
                self.active_to = None;
            }
        }
        self.update_target(Instant::now());
    }

    /// 받아쓴 글을 넣은 앱의 답을 음성 프로세스에 전한다.
    fn on_commit_ack(&mut self, conn_id: u64, id: u64, committed: bool, reason: &str) {
        match self.pending.get(&id) {
            Some(p) if p.tsf_conn == conn_id => {
                self.pending.remove(&id);
                if !logic::known_reason(reason) {
                    logln!("hub: commit_ack with unknown reason id={id} — relayed as edit_failed");
                    self.ack_voice(id, committed, voice_wire::reason::EDIT_FAILED);
                    return;
                }
                self.ack_voice(id, committed, reason);
            }
            _ => logln!("hub: stray commit_ack id={id} conn_id={conn_id} — ignored"),
        }
    }

    fn reject(&mut self, conn_id: u64, client_pid: u32, what: &str) {
        if self.rejected_logged.insert(conn_id) {
            logln!("hub: REJECTED {what} from conn_id={conn_id} kernel_pid={client_pid} (not the spawned voice process)");
        }
    }

    fn relay_from_focus(&mut self, conn_id: u64, action: &str) {
        // 포커스 주인의 연결에서 온 것만 인정한다.
        if self.focus.as_ref().is_none_or(|f| f.conn.id != conn_id) {
            logln!("hub: {action} from non-focus conn_id={conn_id} — ignored");
            return;
        }
        let Some(v) = &self.voice else { return };
        Self::send_to(
            v.handle,
            VoiceMsg::VoiceCmd {
                action: action.to_string(),
            },
        );
        // 끈 직후 Esc 가 앱에서 먹히지 않게 곧바로 거짓으로 본다(다음 listening 까지).
        self.stopping = true;
        self.sync_active();
    }

    fn on_focus(
        &mut self,
        conn_id: u64,
        handle: isize,
        pid: u32,
        hwnd: u64,
        password: bool,
        doc: u64,
    ) {
        logln!(
            "hub: focus conn_id={conn_id} pid={pid} exe={} hwnd={hwnd:#x} password={password}",
            exe_name(pid)
        );
        // 전경 창 주인의 focus 만 "UNIM 이 다시 입력기"로 본다 — 배경 스레드의 늦은 focus·재연결 재전송이
        // 숨긴 막대를 되살리거나 전환 유예를 지우지 않게.
        if ime_signal_owner_ok(unsafe { GetForegroundWindow() }, pid) {
            self.ime_back("focus");
        }
        let prev_owner = self.focus.as_ref().map(|f| (u64::from(f.pid), f.hwnd, f.doc));
        let moved = self.focus_guard_armed()
            && self
                .focus_guard
                .on_focus(prev_owner, (u64::from(pid), hwnd, doc), Instant::now());
        if moved {
            self.interrupt_for_focus_change("focus moved to another field/window");
        }
        // 이전 주인이 다른 연결이고 true 를 받았다면 false 를 보낸다.
        if let Some(prev) = self.active_to.take() {
            if prev.id != conn_id {
                Self::send_to(prev.handle, VoiceMsg::VoiceActive { active: false });
            }
        }
        self.focus = Some(Focus {
            conn: Conn {
                id: conn_id,
                handle,
            },
            pid,
            hwnd,
            password,
            doc,
        });
        let d = self.desired_active();
        Self::send_to(handle, VoiceMsg::VoiceActive { active: d });
        if d {
            self.active_to = Some(Conn {
                id: conn_id,
                handle,
            });
        }
    }

    /// 음성 상태가 바뀌었을 때 포커스 연결의 `voice_active` 를 맞춘다.
    fn sync_active(&mut self) {
        let d = self.desired_active();
        let focus_conn = self.focus.as_ref().map(|f| (f.conn.id, f.conn.handle));
        if let Some(cur) = self.active_to.take() {
            if !d || focus_conn.map(|f| f.0) != Some(cur.id) {
                Self::send_to(cur.handle, VoiceMsg::VoiceActive { active: false });
            } else {
                self.active_to = Some(cur);
            }
        }
        if d && self.active_to.is_none() {
            if let Some((id, handle)) = focus_conn {
                Self::send_to(handle, VoiceMsg::VoiceActive { active: true });
                self.active_to = Some(Conn { id, handle });
            }
        }
    }

    fn on_from_voice(&mut self, msg: VoiceMsg) {
        match msg {
            VoiceMsg::VoiceState { state } => {
                if state != voice_wire::state::LISTENING && state != voice_wire::state::PROCESSING {
                    // 세션이 끝났거나 아직 안 열렸다 — 지난 세션의 이탈 후보가 다음 세션을 멈추지 않게.
                    self.focus_guard.clear();
                }
                if state == voice_wire::state::LISTENING || state == voice_wire::state::IDLE {
                    self.stopping = false;
                }
                // 다른 입력기를 쓰는 동안 단축키로 켜졌거나, 모델을 읽는 동안 입력기를 바꿨다 — 넣을 곳이 없으니
                // 큰 막대를 띄우지 않고 버린다(끝난 idle 은 늘 반영).
                let away = self.ime_away.is_away();
                if !away || state == voice_wire::state::IDLE {
                    voice_bar::set_state(&state);
                }
                self.state = state;
                self.sync_active();
                if away && self.voice.is_some() && logic::ime_off_should_stop(&self.state) {
                    self.interrupt_for_focus_change("voice active while input method is not UNIM");
                }
            }
            VoiceMsg::VoiceLevel { level, speaking } => voice_bar::set_level(level, speaking),
            VoiceMsg::VoiceResult { text, committed } => {
                logln!(
                    "hub: result chars={} committed={committed}",
                    text.chars().count()
                );
                if committed {
                    self.show_result(Look::Done, text);
                } else {
                    self.show_result(Look::Refused, String::new());
                }
            }
            VoiceMsg::VoiceUnrecognized => self.show_result(Look::Unclear, String::new()),
            VoiceMsg::VoiceModelMissing => self.show_result(Look::NoModel, String::new()),
            VoiceMsg::VoiceError { kind, message } => {
                let known = logic::known_error_kind(&kind);
                logln!("hub: voice_error kind={kind} (known={known}) message={message}");
                let (look, text) = logic::mic_error_notice(&kind);
                self.show_result(look, text.to_string());
            }
            VoiceMsg::VoiceCommit { id, text } => self.on_commit(id, text),
            VoiceMsg::HotkeyBlocked => {
                self.show_result(Look::Notice, logic::no_target_notice().to_string());
            }
            VoiceMsg::HotkeyStatus { ok, failed } => {
                logln!("hub: hotkey_status ok={} failed={}", ok.len(), failed.len());
                if let Some(t) = logic::hotkey_toast_text(&failed) {
                    toast("voice_hotkey", &t);
                    if ok.is_empty() {
                        // 단축키를 못 쓴다는 안내는 입력기와 무관하게 알린다.
                        voice_bar::show_result(
                            Look::Notice,
                            logic::hotkey_unusable_notice().to_string(),
                        );
                    }
                }
            }
            _ => {}
        }
    }

    /// 커밋 게이트 입력 — 받아쓴 글 커밋과 "넣을 칸 있음" 표시가 같은 판정을 쓴다.
    fn gate_input(&self, chars: usize) -> GateInput {
        let (has_focus, password, hwnd_raw, fpid) = match &self.focus {
            Some(f) => (true, f.password, f.hwnd, f.pid),
            None => (false, false, 0, 0),
        };
        let hwnd = HWND(hwnd_raw as *mut _);
        let (is_fg, owner_ok) =
            if has_focus && hwnd_raw != 0 && unsafe { IsWindow(Some(hwnd)) }.as_bool() {
                let fg = unsafe { GetForegroundWindow() };
                // 바탕화면(explorer 의 아이콘 목록)도 TSF 문서를 내지만 받아쓴 글을 넣을 칸이 아니다.
                let is_fg = fg == hwnd && !logic::is_desktop_class(&window_class(fg));
                (is_fg, is_fg && foreground_owner_ok(hwnd, fpid))
            } else {
                (false, false)
            };
        let focus = if !has_focus || hwnd_raw == 0 {
            logic::GateFocus::Missing
        } else if !is_fg {
            logic::GateFocus::Background
        } else if owner_ok {
            logic::GateFocus::Ready
        } else {
            logic::GateFocus::OtherOwner
        };
        GateInput {
            focus,
            password,
            text_chars: chars,
        }
    }

    /// "넣을 칸 있음"을 다시 판정해 바뀌었으면 막대와 음성 프로세스(단축키)에 알린다.
    /// 음성 미설치면 판정하지 않는다(막대도 없다).
    fn update_target(&mut self, now: Instant) {
        if !voice_proc::is_installed() {
            return;
        }
        let raw = logic::commit_gate(&self.gate_input(0)).is_ok();
        if let Some(ready) = self.target.update(raw, now) {
            logln!("hub: voice target ready={ready}");
            voice_bar::set_blocked(!ready);
            self.send_gate();
        }
    }

    fn send_gate(&self) {
        if let Some(v) = &self.voice {
            Self::send_to(v.handle, VoiceMsg::VoiceGate { ready: self.target.shown() });
        }
    }

    fn on_commit(&mut self, id: u64, text: String) {
        let chars = text.chars().count();
        let (has_focus, hwnd_raw, fpid, fhandle, fconn) = match &self.focus {
            Some(f) => (true, f.hwnd, f.pid, f.conn.handle, f.conn.id),
            None => (false, 0, 0, 0, 0),
        };
        let gate = self.gate_input(chars);
        let gate_focus = gate.focus;
        if let Err(reason) = logic::commit_gate(&gate) {
            logln!("hub: commit rejected id={id} reason={reason} chars={chars}");
            // 진단: 어느 조건에서 걸렸는지(포커스 앱·전경 창이 서로 어떤 프로세스인지).
            let fg = unsafe { GetForegroundWindow() };
            let mut fg_pid = 0u32;
            unsafe { GetWindowThreadProcessId(fg, Some(&raw mut fg_pid)) };
            logln!(
                "hub:   gate has_focus={has_focus} focus_pid={fpid}({}) focus_hwnd={hwnd_raw:#x} fg={:#x} fg_pid={fg_pid}({}) focus={gate_focus:?}",
                exe_name(fpid),
                fg.0 as usize,
                exe_name(fg_pid)
            );
            self.ack_voice(id, false, reason);
        } else {
            self.pending.insert(
                id,
                Pending {
                    tsf_conn: fconn,
                    deadline: Instant::now() + ACK_TIMEOUT,
                },
            );
            Self::send_to(fhandle, VoiceMsg::CommitText { id, text });
        }
    }
}

fn toast(kind: &str, body: &str) {
    let key_hash = body.bytes().fold(0xcbf2_9ce4_8422_2325u64, |h, b| {
        (h ^ u64::from(b)).wrapping_mul(0x100_0000_01b3)
    });
    let p = ToastPayload {
        kind: kind.to_string(),
        key_hash,
        title: logic::toast_title().to_string(),
        body: body.to_string(),
        duration_ms: 6000,
        corner: String::new(),
        flags: 0,
    };
    crate::toast::show(&p, 0);
}

/// 창 클래스 이름(못 읽으면 빈 문자열).
fn window_class(hwnd: HWND) -> String {
    let mut buf = [0u16; 64];
    let n = unsafe { GetClassNameW(hwnd, &mut buf) };
    String::from_utf16_lossy(&buf[..usize::try_from(n.max(0)).unwrap_or(0)])
}
