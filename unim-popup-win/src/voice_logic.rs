//! 음성 막대·허브의 순수 로직 — Win32 를 만지지 않아 Linux `cargo test` 로 검증한다.
//!
//! Linux `unim-popup-service/src/popup/voice.rs`·`voice_logic.rs` 와 같은 값·규칙을 쓴다
//! (`POPUP_SPEC` §12.3.1). 한쪽을 바꾸면 다른 쪽도 바꾼다.

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use crate::protocol::voice_wire::{self, HotkeyFailure};

// ── UI 언어 ──────────────────────────────────────────────────────────

/// OS UI 언어가 한국어인가 — 처음 한 번만 조회해 캐시한다(막대 글이 프레임마다 묻는다).
/// Windows 가 아니면(Linux 테스트) 한국어로 본다. 글 선택 자체는 `*_in(ko)` 순수 함수가 맡는다.
pub fn ui_ko() -> bool {
    #[cfg(windows)]
    {
        static KO: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
        *KO.get_or_init(unim_windows_common::help::ui_language_is_korean)
    }
    #[cfg(not(windows))]
    {
        true
    }
}

/// 한국어/영어 글 고르기.
pub fn pick(ko: bool, ko_text: &'static str, en_text: &'static str) -> &'static str {
    if ko {
        ko_text
    } else {
        en_text
    }
}

// ── 막대 모양 ────────────────────────────────────────────────────────

/// 막대 모양 8가지(Linux `Look` 과 1:1) + 허브가 직접 띄우는 안내 하나.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Look {
    Loading,
    Listening,
    Speaking,
    Processing,
    Done,
    Refused,
    Unclear,
    /// 인식 모델 없음 — 누르면 설정 열기
    NoModel,
    /// 허브 안내(단축키 전부 실패·음성 프로그램 꺼짐 등). 글은 결과 문자열에 `제목\n부제`.
    Notice,
    /// 마이크 권한 꺼짐 안내 — `Notice` 와 같은 모양, 누르면 Windows 개인 정보 > 마이크 설정을 연다.
    MicPermission,
}

impl Look {
    /// 동그라미·소리 막대·테두리 색 0xRRGGBB (Catppuccin Mocha, Linux 와 같음).
    pub fn color(self) -> u32 {
        match self {
            Look::Loading => 0x006c_7086,
            Look::Listening => 0x0089_b4fa,
            Look::Speaking => 0x00f3_8ba8,
            Look::Processing => 0x00f9_e2af,
            Look::Done => 0x00a6_e3a1,
            Look::Refused | Look::Unclear | Look::NoModel | Look::Notice | Look::MicPermission => 0x00fa_b387,
        }
    }

    pub fn shows_meter(self) -> bool {
        matches!(self, Look::Listening | Look::Speaking | Look::Processing)
    }

    /// 제목·부제(결과 글 제외). Done 의 부제는 호출자가 입력 글로 채운다. 현재 UI 언어 기준.
    pub fn texts(self) -> (&'static str, &'static str) {
        self.texts_in(ui_ko())
    }

    /// `texts` 의 언어 지정판. 영문은 Linux 확장·팝업 서비스(en.po/en.yml)와 같은 문구다.
    pub fn texts_in(self, ko: bool) -> (&'static str, &'static str) {
        let p = |k, e| pick(ko, k, e);
        match self {
            Look::Loading => (p("준비 중", "Preparing"), p("음성 모델을 올리고 있어요", "Loading the speech model")),
            Look::Listening => (p("말씀하세요", "Speak now"), p("듣고 있어요", "Listening for speech")),
            Look::Speaking => (p("듣는 중", "Listening"), p("말을 멈추면 입력해요", "Pause to enter it")),
            Look::Processing => (p("인식 중", "Recognizing"), p("글로 바꾸고 있어요", "Turning speech into text")),
            Look::Done => (p("입력함 ✓", "Entered ✓"), ""),
            Look::Refused => (p("입력 못 함", "Not entered"), p("입력칸을 눌러 주세요", "Click a text field")),
            Look::Unclear => (p("못 알아들었어요", "Didn't catch that"), p("다시 말해 주세요", "Please say it again")),
            Look::NoModel => (
                p("음성 모델이 없어요", "No voice model yet"),
                p("눌러서 설정에서 받기", "Click to download in Settings"),
            ),
            Look::Notice | Look::MicPermission => ("", ""),
        }
    }
}

/// 지금 보일 모양. `None` 이면 큰 막대 없음. 결과가 있으면 상태보다 먼저 보인다.
pub fn look_for(state: &str, speaking: bool, result: Option<Look>) -> Option<Look> {
    if result.is_some() {
        return result;
    }
    match state {
        voice_wire::state::LOADING => Some(Look::Loading),
        voice_wire::state::PROCESSING => Some(Look::Processing),
        voice_wire::state::LISTENING if speaking => Some(Look::Speaking),
        voice_wire::state::LISTENING => Some(Look::Listening),
        _ => None,
    }
}

pub const RESULT_MAX_CHARS: usize = 28;
pub const RESULT_HOLD: Duration = Duration::from_millis(1800);
pub const NOMODEL_HOLD: Duration = Duration::from_millis(6000);
/// 막대 투명도 0.6 (0..=255).
pub const BAR_ALPHA: u8 = 153;
pub const BAR_WIDTH: i32 = 460;
pub const BUTTON_SIZE: i32 = 48;
pub const BUTTON_GAP: i32 = 8;
pub const BOTTOM_MARGIN: i32 = 72;
pub const DRAG_THRESHOLD: f64 = 8.0;
pub const MENU_IDLE_CLOSE_SECS: u64 = 8;
pub const SMALL_BAR_H: i32 = BUTTON_SIZE + 16;

/// 와이어 계약이 정한 `commit_ack.reason` 인가(빈 문자열 = 성공).
pub fn known_reason(r: &str) -> bool {
    use voice_wire::reason::{PASSWORD, STALE, EDIT_FAILED, NO_CONTEXT, NO_FOCUS, TIMEOUT};
    r.is_empty() || [PASSWORD, STALE, EDIT_FAILED, NO_CONTEXT, NO_FOCUS, TIMEOUT].contains(&r)
}

/// 와이어 계약이 정한 `voice_error.kind` 인가.
pub fn known_error_kind(k: &str) -> bool {
    use voice_wire::error_kind::{MIC_PERMISSION, MIC_BUSY, MIC_MISSING, MIC_OTHER};
    [MIC_PERMISSION, MIC_BUSY, MIC_MISSING, MIC_OTHER].contains(&k)
}

/// 와이어 계약이 정한 `voice_cmd.action` 인가.
pub fn known_action(a: &str) -> bool {
    use voice_wire::action::{TOGGLE, START, STOP, CANCEL, INTERRUPT};
    [TOGGLE, START, STOP, CANCEL, INTERRUPT].contains(&a)
}

pub fn hold_for(look: Look) -> Duration {
    match look {
        Look::NoModel | Look::Notice | Look::MicPermission => NOMODEL_HOLD,
        _ => RESULT_HOLD,
    }
}

/// 마이크 권한 안내를 누르면 여는 Windows 설정 주소.
pub const MIC_PRIVACY_URI: &str = "ms-settings:privacy-microphone";

/// `voice_error.kind` → 큰 막대 모양과 두 줄 글(`제목\n부제`). 모르는 kind 는 `mic_other`.
pub fn mic_error_notice(kind: &str) -> (Look, &'static str) {
    mic_error_notice_in(kind, ui_ko())
}

/// `mic_error_notice` 의 언어 지정판.
pub fn mic_error_notice_in(kind: &str, ko: bool) -> (Look, &'static str) {
    use voice_wire::error_kind::{MIC_PERMISSION, MIC_BUSY, MIC_MISSING};
    match kind {
        MIC_PERMISSION => (
            Look::MicPermission,
            pick(
                ko,
                "마이크를 쓸 수 없어요\nWindows 설정 → 개인 정보 → 마이크에서 허용해 주세요",
                "Can't use the microphone\nAllow it in Windows Settings → Privacy → Microphone",
            ),
        ),
        MIC_BUSY => (
            Look::Notice,
            pick(
                ko,
                "마이크를 다른 앱이 쓰고 있어요\n잠시 뒤 다시 해 주세요",
                "Another app is using the microphone\nPlease try again shortly",
            ),
        ),
        MIC_MISSING => (
            Look::Notice,
            pick(ko, "마이크가 없어요\n마이크를 연결해 주세요", "No microphone found\nPlease connect a microphone"),
        ),
        _ => (
            Look::Notice,
            pick(ko, "마이크를 열지 못했어요\n로그를 확인해 주세요", "Couldn't open the microphone\nPlease check the log"),
        ),
    }
}

/// 막대에 보일 입력 글 — 최대 28자, 넘치면 말줄임표.
pub fn shorten(text: &str) -> String {
    if text.chars().count() > RESULT_MAX_CHARS {
        let head: String = text.chars().take(RESULT_MAX_CHARS).collect();
        format!("{head}…")
    } else {
        text.to_string()
    }
}

pub fn level_value(level: f64) -> f64 {
    if level.is_finite() {
        level.clamp(0.0, 1.0)
    } else {
        0.0
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BarMode {
    Hidden,
    Small,
    Big(Look),
}

pub fn mode_for(look: Option<Look>, small_visible: bool) -> BarMode {
    match look {
        Some(l) => BarMode::Big(l),
        None if small_visible => BarMode::Small,
        None => BarMode::Hidden,
    }
}

// ── 위치 ─────────────────────────────────────────────────────────────

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Rect {
    pub x: i32,
    pub y: i32,
    pub w: i32,
    pub h: i32,
}

impl Rect {
    pub fn new(x: i32, y: i32, w: i32, h: i32) -> Self {
        Self { x, y, w, h }
    }
    pub fn contains(&self, px: i32, py: i32) -> bool {
        px >= self.x && px < self.x + self.w && py >= self.y && py < self.y + self.h
    }
    fn dist2(&self, px: i32, py: i32) -> i64 {
        let dx = i64::from((self.x - px).max(0).max(px - (self.x + self.w - 1)));
        let dy = i64::from((self.y - py).max(0).max(py - (self.y + self.h - 1)));
        dx * dx + dy * dy
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MonitorInfo {
    pub name: Option<String>,
    pub rect: Rect,
}

/// 기억하는 자리 — 막대 중심의, 모니터 왼쪽 위 기준 좌표(물리 px).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SavedPos {
    pub x: i32,
    pub y: i32,
    pub monitor: Option<String>,
}

pub fn parse_saved_pos(text: &str) -> Option<SavedPos> {
    let v: serde_json::Value = serde_json::from_str(text).ok()?;
    let obj = v.as_object()?;
    let coord = |k: &str| -> Option<i32> {
        let f = obj.get(k)?.as_f64()?;
        (f.is_finite() && f.abs() < 1.0e6).then_some(unim_num::f64_to_i32(f.round()))
    };
    let monitor = obj
        .get("monitor")
        .and_then(|m| m.as_str())
        .filter(|s| !s.is_empty())
        .map(str::to_string);
    Some(SavedPos {
        x: coord("x")?,
        y: coord("y")?,
        monitor,
    })
}

pub fn serialize_saved_pos(p: &SavedPos) -> String {
    let mut v = serde_json::json!({ "x": p.x, "y": p.y });
    if let Some(m) = &p.monitor {
        v["monitor"] = serde_json::Value::String(m.clone());
    }
    v.to_string()
}

/// Windows 의 위치 상태 파일 — `%LOCALAPPDATA%\unim\voice-bar.json` (Linux 의 `$XDG_STATE_HOME/unim/voice-bar.json` 대응).
pub fn state_file_path(local_app_data: Option<&Path>) -> Option<PathBuf> {
    Some(local_app_data?.join("unim").join("voice-bar.json"))
}

pub fn load_pos(path: &Path) -> Option<SavedPos> {
    parse_saved_pos(&std::fs::read_to_string(path).ok()?)
}

pub fn save_pos(path: &Path, pos: &SavedPos) -> std::io::Result<()> {
    use std::io::Write;
    let dir = path
        .parent()
        .ok_or_else(|| std::io::Error::other("상위 폴더 없음"))?;
    std::fs::create_dir_all(dir)?;
    let tmp = dir.join(format!(".voice-bar.json.tmp.{}", std::process::id()));
    let result = (|| {
        let mut f = std::fs::File::create(&tmp)?;
        f.write_all(serialize_saved_pos(pos).as_bytes())?;
        f.sync_all()?;
        std::fs::rename(&tmp, path)
    })();
    if result.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    result
}

pub fn pick_monitor<'a>(mons: &'a [MonitorInfo], wanted: Option<&str>) -> Option<&'a MonitorInfo> {
    wanted
        .and_then(|w| mons.iter().find(|m| m.name.as_deref() == Some(w)))
        .or_else(|| mons.first())
}

pub fn monitor_index_at(mons: &[MonitorInfo], px: i32, py: i32) -> Option<usize> {
    mons.iter()
        .position(|m| m.rect.contains(px, py))
        .or_else(|| (0..mons.len()).min_by_key(|&i| mons[i].rect.dist2(px, py)))
}

pub fn clamp_origin(origin: (i32, i32), size: (i32, i32), area: &Rect) -> (i32, i32) {
    let max_x = (area.x + area.w - size.0).max(area.x);
    let max_y = (area.y + area.h - size.1).max(area.y);
    (origin.0.clamp(area.x, max_x), origin.1.clamp(area.y, max_y))
}

pub fn global_center(
    saved: Option<&SavedPos>,
    mons: &[MonitorInfo],
    bar_h: i32,
    bottom_margin: i32,
) -> Option<(i32, i32)> {
    let mon = pick_monitor(mons, saved.and_then(|s| s.monitor.as_deref()))?;
    let (rx, ry) = match saved {
        Some(s) => (s.x, s.y),
        None => (mon.rect.w / 2, mon.rect.h - bottom_margin - bar_h / 2),
    };
    Some((mon.rect.x + rx, mon.rect.y + ry))
}

pub fn place_origin(center: (i32, i32), size: (i32, i32), mons: &[MonitorInfo]) -> (i32, i32) {
    let origin = (center.0 - size.0 / 2, center.1 - size.1 / 2);
    match monitor_index_at(mons, center.0, center.1) {
        Some(i) => clamp_origin(origin, size, &mons[i].rect),
        None => origin,
    }
}

pub fn to_saved(center: (i32, i32), mons: &[MonitorInfo]) -> Option<SavedPos> {
    let m = &mons[monitor_index_at(mons, center.0, center.1)?];
    Some(SavedPos {
        x: center.0 - m.rect.x,
        y: center.1 - m.rect.y,
        monitor: m.name.clone(),
    })
}

fn overlaps(a: &Rect, b: &Rect) -> bool {
    a.x < b.x + b.w && b.x < a.x + a.w && a.y < b.y + b.h && b.y < a.y + a.h
}

/// 톱니 패널을 놓을 왼쪽 위 — 막대 위 → 아래 → 오른쪽 → 왼쪽 순으로 막대를 가리지 않는 곳.
pub fn menu_origin(bar: &Rect, menu: (i32, i32), mons: &[MonitorInfo], gap: i32) -> (i32, i32) {
    let cx = bar.x + bar.w / 2;
    let cy = bar.y + bar.h / 2;
    let candidates = [
        (cx - menu.0 / 2, bar.y - gap - menu.1),
        (cx - menu.0 / 2, bar.y + bar.h + gap),
        (bar.x + bar.w + gap, cy - menu.1 / 2),
        (bar.x - gap - menu.0, cy - menu.1 / 2),
    ];
    let Some(i) = monitor_index_at(mons, cx, cy) else {
        return candidates[0];
    };
    let area = mons[i].rect;
    let placed: Vec<(i32, i32)> = candidates
        .iter()
        .map(|&c| clamp_origin(c, menu, &area))
        .collect();
    placed
        .iter()
        .copied()
        .find(|&(x, y)| !overlaps(&Rect::new(x, y, menu.0, menu.1), bar))
        .unwrap_or(placed[0])
}

/// 눌렀다 뗄 때까지 클릭인지 끌기인지 판정(임계값은 논리 8px — 호출자가 DPI 를 곱해 넘긴다).
#[derive(Debug, Default)]
pub struct DragTracker {
    dragging: bool,
}

impl DragTracker {
    pub fn update(&mut self, dx: f64, dy: f64, threshold: f64) -> bool {
        if !self.dragging && dx.hypot(dy) >= threshold {
            self.dragging = true;
        }
        self.dragging
    }
    pub fn is_dragging(&self) -> bool {
        self.dragging
    }
}

// ── 허브 규칙 ─────────────────────────────────────────────────────────

/// `voice_active` 값 — Linux `voice_client::is_active()` 와 같은 규칙.
/// `listening`·`processing` 이 참, 허브가 정지를 넘긴 직후(`stopping`)는 거짓.
pub fn voice_active(state: &str, stopping: bool) -> bool {
    !stopping
        && matches!(
            state,
            voice_wire::state::LISTENING | voice_wire::state::PROCESSING
        )
}

/// 포커스가 다른 칸·창으로 옮겨 갈 때 음성을 멈춰야(마지막 구간을 버려야) 하는가 — Linux
/// `voice_client::focus_move_should_stop` 과 같은 규칙. `processing`(듣는 중 한 구간 인식이든, Esc·단축키로
/// 끈 뒤의 마무리든)은 늘 참이라 앞 칸에서 한 말이 새 칸에 들어가지 않는다(`key_interrupt = continue`
/// 여도). `listening` 은 멈춤 설정(`key_interrupt_stop`)일 때만 참.
pub fn focus_move_should_stop(state: &str, key_interrupt_stop: bool) -> bool {
    match state {
        voice_wire::state::PROCESSING => true,
        voice_wire::state::LISTENING => key_interrupt_stop,
        _ => false,
    }
}

/// 포커스 이탈 뒤 같은 창으로 포커스가 돌아오기를 기다리는 유예 — Linux
/// `engine_worker::VOICE_FOCUS_OUT_GRACE_MS`(300ms)와 같은 값. 창을 다시 활성화하면 같은 창에
/// blur→focus 한 쌍이 오는데, 그건 다른 칸으로의 이동이 아니라서 멈추지 않는다.
pub const FOCUS_OUT_GRACE: Duration = Duration::from_millis(300);

/// 듣는 중 포커스가 다른 칸·창으로 옮겨 가면 멈춤(interrupt) — Linux `FocusOutGrace` 와 같은 규칙.
/// 포커스 주인은 [`FocusOwner`] `(커널 pid, 최상위 창 hwnd, 문서 id)` 로 가린다 — 문서 id 는 TSF 가
/// `focus` 에 실어 보내는 `ITfDocumentMgr`·포커스 자식 창 식별값이라 같은 창 안의 다른 칸으로의 이동도
/// 잡힌다(Linux 의 `(context_id, window_id)` 대응). 연결 id 가 아니라 pid 인 까닭: TSF 가 파이프를 다시
/// 이으면 같은 칸이어도 연결 id 가 바뀐다. 판정은 허브 혼자 한다.
#[derive(Debug, Default)]
pub struct FocusMoveGuard {
    pending: Option<(FocusOwner, Instant)>,
}

/// `(커널 pid, 최상위 창 hwnd, 문서 id)`.
pub type FocusOwner = (u64, u64, u64);

impl FocusMoveGuard {
    /// 포커스 주인의 blur — 유예 후보로 올린다(앞선 후보는 대체).
    pub fn on_blur(&mut self, owner: FocusOwner, now: Instant) {
        self.pending = Some((owner, now + FOCUS_OUT_GRACE));
    }

    /// focus 도착. `prev` 는 blur 없이 남아 있던 이전 주인. 멈춰야 하면 `true`.
    /// 유예 후보가 있으면 그것과, 없으면 `prev` 와 비교한다 — 연결·창·문서 중 하나라도 다르면 멈춤.
    /// 유예가 이미 지난 후보는(주기 점검보다 focus 가 먼저 와도) 같은 주인이어도 멈춘다.
    pub fn on_focus(&mut self, prev: Option<FocusOwner>, new: FocusOwner, now: Instant) -> bool {
        match self.pending.take() {
            Some((owner, deadline)) => owner != new || now >= deadline,
            None => prev.is_some_and(|p| p != new),
        }
    }

    /// 주기 점검 — 유예가 끝난 후보가 있으면 비우고 `true`(멈춤).
    pub fn on_tick(&mut self, now: Instant) -> bool {
        if self.pending.is_some_and(|(_, deadline)| now >= deadline) {
            self.pending = None;
            true
        } else {
            false
        }
    }

    /// 듣지 않게 됐거나 멈춤 설정이 꺼졌을 때.
    pub fn clear(&mut self) {
        self.pending = None;
    }
}

/// 입력기 전환(`blur{ime_off}`) 판정 — 유예([`FOCUS_OUT_GRACE`]) 안에 `focus` 가 다시 오면 없던 일로 친다
/// (앱이 TSF 를 껐다 켜는 비활성화→활성화 한 쌍에 듣기가 끊기지 않게). 유예가 지나면 "UNIM 이 지금 입력기가
/// 아니다"로 굳히고, 다음 `focus`(어느 연결이든 — UNIM 이 그 스레드에서 다시 활성) 때 푼다.
#[derive(Debug, Default)]
pub struct ImeAwayGate {
    pending: Option<Instant>,
    away: bool,
}

impl ImeAwayGate {
    pub fn on_ime_off(&mut self, now: Instant) {
        // 여러 스레드가 잇달아 비활성화돼도 유예는 처음 것에서 잰다.
        if !self.away {
            self.pending.get_or_insert(now + FOCUS_OUT_GRACE);
        }
    }

    /// `focus`(또는 문서 없는 재활성화) 도착 — 후보를 지운다. 숨기지 않고 곧바로 되돌아온다.
    /// 반환: (유예가 이미 지난 후보였다 = 듣기는 버려야 함, 숨겨 둔 상태였다 = 작은 막대를 되살림).
    /// 유예가 지났어도 `away` 를 거치지 않아 막대가 깜박이거나 톱니 패널이 닫히지 않는다.
    pub fn on_focus(&mut self, now: Instant) -> (bool, bool) {
        let expired = self.pending.take().is_some_and(|deadline| now >= deadline);
        (expired, std::mem::replace(&mut self.away, false))
    }

    /// 주기 점검 — 유예가 끝나 막 "입력기 아님"으로 굳었으면 `true`.
    pub fn on_tick(&mut self, now: Instant) -> bool {
        if self.pending.is_some_and(|deadline| now >= deadline) {
            self.pending = None;
            self.away = true;
            true
        } else {
            false
        }
    }

    pub fn is_away(&self) -> bool {
        self.away
    }
}

/// 입력기를 바꿔 UNIM 이 빠졌을 때 음성을 멈춰야 하는지 — 멈춤 설정(`key_interrupt`)과 무관하다.
/// 받아쓴 글을 넣을 곳이 없으니 듣는 중·인식 중이면 모두 버린다.
pub fn ime_off_should_stop(state: &str) -> bool {
    state == voice_wire::state::LISTENING || state == voice_wire::state::PROCESSING
}

/// 받아쓴 글을 넣을 칸이 있는가 — 작은 막대 마이크 표시와 전역 단축키 켜기에 쓴다. 판정은 커밋 게이트와 같고,
/// 있음은 곧바로, 없음은 [`FOCUS_OUT_GRACE`] 동안 이어질 때만 알린다(칸·창을 옮길 때마다 오는 blur→focus 한 쌍에
/// 마이크가 붉게 깜박이지 않게).
#[derive(Debug)]
pub struct TargetIndicator {
    shown: bool,
    false_since: Option<Instant>,
}

impl Default for TargetIndicator {
    /// 처음에는 "있음"으로 둔다 — 허브가 막 떠서 아직 focus 를 못 받았을 때 막대가 붉게 시작하지 않게.
    /// 첫 점검에서 실제 값으로 맞춰진다.
    fn default() -> Self {
        Self { shown: true, false_since: None }
    }
}

impl TargetIndicator {
    /// 지금 판정(`raw`)을 넣는다. 알릴 값이 바뀌었으면 `Some(새 값)`.
    pub fn update(&mut self, raw: bool, now: Instant) -> Option<bool> {
        if raw {
            self.false_since = None;
            return (!std::mem::replace(&mut self.shown, true)).then_some(true);
        }
        let since = *self.false_since.get_or_insert(now);
        if self.shown && now.duration_since(since) >= FOCUS_OUT_GRACE {
            self.shown = false;
            return Some(false);
        }
        None
    }

    pub fn shown(&self) -> bool {
        self.shown
    }
}

/// 바탕화면 창 클래스인가 — explorer 바탕화면은 아이콘 이름 찾기용 TSF 문서를 내지만 글을 넣을 칸이 아니다.
pub fn is_desktop_class(class: &str) -> bool {
    matches!(class, "Progman" | "WorkerW")
}

/// 넣을 칸이 없는데 마이크 버튼·단축키를 눌렀을 때의 안내.
pub fn no_target_notice() -> &'static str {
    pick(
        ui_ko(),
        "입력할 칸이 없어요\n입력칸을 먼저 눌러 주세요",
        "No text field to type into\nClick a text field first",
    )
}

/// 커밋 게이트 판정 입력.
pub struct GateInput {
    pub focus: GateFocus,
    pub password: bool,
    pub text_chars: usize,
}

/// 받아쓴 글을 넣을 포커스 창의 상태.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GateFocus {
    /// TSF 포커스가 없거나 창이 없다.
    Missing,
    /// 포커스 창이 앞(전경)에 있지 않다.
    Background,
    /// 앞에 있지만 소유 pid 가 TSF 연결 pid 와 다르다(UWP 프레임 호스트 예외 제외).
    OtherOwner,
    /// 앞에 있고 소유자도 맞다.
    Ready,
}

pub const MAX_COMMIT_CHARS: usize = 4096;

/// `Ok(())` 이면 `commit_text` 를 보낸다. 아니면 `commit_ack` 의 reason.
pub fn commit_gate(g: &GateInput) -> Result<(), &'static str> {
    if g.focus == GateFocus::Missing {
        return Err(voice_wire::reason::NO_FOCUS);
    }
    if g.password {
        return Err(voice_wire::reason::PASSWORD);
    }
    if g.focus != GateFocus::Ready {
        return Err(voice_wire::reason::NO_FOCUS);
    }
    if g.text_chars > MAX_COMMIT_CHARS {
        return Err(voice_wire::reason::EDIT_FAILED);
    }
    Ok(())
}

/// 단축키 등록 실패 토스트 본문. 실패가 없으면 None.
pub fn hotkey_toast_text(failed: &[HotkeyFailure]) -> Option<String> {
    hotkey_toast_text_in(failed, ui_ko())
}

/// `hotkey_toast_text` 의 언어 지정판.
pub fn hotkey_toast_text_in(failed: &[HotkeyFailure], ko: bool) -> Option<String> {
    if failed.is_empty() {
        return None;
    }
    let list: Vec<&str> = failed.iter().map(|f| f.combo.as_str()).collect();
    let list = list.join(", ");
    Some(if ko {
        format!("단축키 {list} 를 다른 프로그램이 쓰고 있어요 — 설정 → 음성 입력에서 바꾸세요")
    } else {
        format!("Hotkey {list} is used by another program — change it in Settings → Voice input")
    })
}

// ── 허브·막대가 직접 띄우는 안내 글 (UI 언어 따라) ──────────────────────

/// 토스트·알림 제목.
pub fn toast_title() -> &'static str {
    pick(ui_ko(), "음성 입력", "Voice input")
}

/// 음성 프로그램이 계속 꺼져 포기했을 때의 토스트 본문.
pub fn gave_up_text() -> &'static str {
    pick(
        ui_ko(),
        "음성 입력 프로그램이 계속 꺼져요 — 다시 설치하거나 로그(%TEMP%\\unim-voice.log)를 확인해 주세요",
        "The voice input program keeps stopping — reinstall it or check the log (%TEMP%\\unim-voice.log)",
    )
}

/// 음성 프로그램과 UNIM 버전이 다를 때의 토스트 본문.
pub fn version_mismatch_text() -> &'static str {
    pick(
        ui_ko(),
        "음성 입력과 UNIM 의 버전이 달라요 — 둘 다 같은 버전으로 다시 설치해 주세요",
        "Voice input and UNIM versions differ — reinstall both at the same version",
    )
}

/// 단축키가 하나도 등록되지 않았을 때 큰 막대 안내(`제목\n부제`).
pub fn hotkey_unusable_notice() -> &'static str {
    pick(
        ui_ko(),
        "단축키를 쓸 수 없어요\n설정 → 음성 입력에서 바꾸세요",
        "Can't use the hotkey\nChange it in Settings → Voice input",
    )
}

/// 막대의 켜기 명령을 보내지 못했을 때 큰 막대 안내(`제목\n부제`).
pub fn voice_unavailable_notice() -> &'static str {
    pick(
        ui_ko(),
        "음성 입력을 쓸 수 없어요\n잠시 뒤 다시 시도해 주세요",
        "Voice input is unavailable\nPlease try again shortly",
    )
}

// ── 다시 띄우기 정책 ────────────────────────────────────────────────────

/// 상주 음성 프로세스가 예상치 않게 끝났을 때의 간격 정책: 1s → 5s → 30s, 5번 연속 실패면 멈춤.
/// 오래(`HEALTHY_AFTER`) 산 뒤의 종료는 연속 실패로 세지 않고 횟수를 되돌린다.
#[derive(Debug, Default)]
pub struct RestartPolicy {
    consecutive: u32,
}

pub const HEALTHY_AFTER: Duration = Duration::from_secs(60);
pub const MAX_CONSECUTIVE_FAILURES: u32 = 5;

#[derive(Debug, PartialEq, Eq)]
pub enum RestartDecision {
    After(Duration),
    GiveUp,
}

impl RestartPolicy {
    pub fn on_unexpected_exit(&mut self, ran_for: Duration) -> RestartDecision {
        if ran_for >= HEALTHY_AFTER {
            self.consecutive = 0;
        }
        self.consecutive += 1;
        if self.consecutive >= MAX_CONSECUTIVE_FAILURES {
            return RestartDecision::GiveUp;
        }
        RestartDecision::After(match self.consecutive {
            1 => Duration::from_secs(1),
            2 => Duration::from_secs(5),
            _ => Duration::from_secs(30),
        })
    }
    /// 설치 프로그램이 닫은 종료·정상 종료 등 실패로 세지 않을 때.
    pub fn reset(&mut self) {
        self.consecutive = 0;
    }
}

// ── 마이크 목록 ────────────────────────────────────────────────────────

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MicEntry {
    pub id: String,
    pub name: String,
    pub is_default: bool,
}

/// `unim-voice --list-mics` 출력: 줄마다 `id<TAB>name<TAB>default(0|1)`. 형식이 틀린 줄은 건너뛴다.
pub fn parse_mic_list(out: &str) -> Vec<MicEntry> {
    out.lines()
        .filter_map(|line| {
            let mut it = line.trim_end_matches('\r').split('\t');
            let id = it.next()?.trim();
            let name = it.next()?.trim();
            if id.is_empty() || name.is_empty() {
                return None;
            }
            let is_default = it.next().is_some_and(|d| d.trim() == "1");
            Some(MicEntry {
                id: id.to_string(),
                name: name.to_string(),
                is_default,
            })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    #[test]
    fn focus_move_should_stop_covers_final_processing() {
        use voice_wire::state;
        assert!(focus_move_should_stop(state::PROCESSING, true));
        assert!(focus_move_should_stop(state::PROCESSING, false), "끈 뒤 마무리·계속 듣기여도 처리 중 구간은 버림");
        assert!(focus_move_should_stop(state::LISTENING, true));
        assert!(!focus_move_should_stop(state::LISTENING, false));
        assert!(!focus_move_should_stop(state::IDLE, true));
        assert!(!focus_move_should_stop(state::LOADING, true));
    }

    #[test]
    fn ime_away_gate_hides_after_grace_and_focus_restores() {
        let t0 = Instant::now();
        let mut g = ImeAwayGate::default();
        // 비활성화→곧바로 재활성화(focus) 한 쌍은 없던 일.
        g.on_ime_off(t0);
        assert_eq!(g.on_focus(t0 + Duration::from_millis(50)), (false, false));
        assert!(!g.on_tick(t0 + FOCUS_OUT_GRACE));
        // 유예가 지난 뒤(점검 전) 돌아온 것은 듣기만 버리고 막대는 그대로.
        g.on_ime_off(t0);
        assert_eq!(g.on_focus(t0 + FOCUS_OUT_GRACE), (true, false));
        assert!(!g.is_away());
        assert!(!g.is_away());
        // 유예 전 점검은 아직 아님, 유예가 지나면 한 번만 굳는다.
        g.on_ime_off(t0);
        assert!(!g.on_tick(t0 + Duration::from_millis(100)));
        assert!(g.on_tick(t0 + FOCUS_OUT_GRACE));
        assert!(g.is_away());
        assert!(!g.on_tick(t0 + FOCUS_OUT_GRACE * 3));
        // 잇단 ime_off 는 유예를 미루지 않는다(처음 것에서 잰다).
        let mut h = ImeAwayGate::default();
        h.on_ime_off(t0);
        h.on_ime_off(t0 + Duration::from_millis(200));
        assert!(h.on_tick(t0 + FOCUS_OUT_GRACE));
        // 굳은 뒤 또 오는 ime_off 는 유예를 다시 열지 않는다.
        g.on_ime_off(t0 + FOCUS_OUT_GRACE * 4);
        assert!(!g.on_tick(t0 + FOCUS_OUT_GRACE * 6));
        // 다음 focus 가 푼다.
        assert_eq!(g.on_focus(t0 + FOCUS_OUT_GRACE * 7), (false, true));
        assert!(!g.is_away());
        assert_eq!(g.on_focus(t0 + FOCUS_OUT_GRACE * 8), (false, false));
    }

    #[test]
    fn ime_off_stops_listening_and_processing_regardless_of_setting() {
        assert!(ime_off_should_stop(voice_wire::state::LISTENING));
        assert!(ime_off_should_stop(voice_wire::state::PROCESSING));
        assert!(!ime_off_should_stop(voice_wire::state::IDLE));
        assert!(!ime_off_should_stop(voice_wire::state::LOADING));
    }

    #[test]
    fn desktop_classes_are_not_text_targets() {
        assert!(is_desktop_class("Progman"));
        assert!(is_desktop_class("WorkerW"));
        assert!(!is_desktop_class("Notepad"));
        assert!(!is_desktop_class(""));
    }

    #[test]
    fn target_indicator_shows_ready_at_once_and_blocked_after_grace() {
        let t0 = Instant::now();
        let mut t = TargetIndicator::default();
        assert!(t.shown());
        // 있음 → 있음: 알릴 것 없음.
        assert_eq!(t.update(true, t0), None);
        // 칸 이동(blur→focus) 사이의 짧은 없음은 알리지 않는다.
        assert_eq!(t.update(false, t0), None);
        assert_eq!(t.update(true, t0 + Duration::from_millis(40)), None);
        // 유예 동안 없음이 이어지면 한 번만 알린다.
        assert_eq!(t.update(false, t0 + Duration::from_millis(100)), None);
        assert_eq!(t.update(false, t0 + Duration::from_millis(200)), None);
        assert_eq!(t.update(false, t0 + Duration::from_millis(100) + FOCUS_OUT_GRACE), Some(false));
        assert_eq!(t.update(false, t0 + FOCUS_OUT_GRACE * 5), None);
        assert!(!t.shown());
        // 다시 생기면 곧바로.
        assert_eq!(t.update(true, t0 + FOCUS_OUT_GRACE * 6), Some(true));
        assert!(t.shown());
    }

    #[test]
    fn focus_move_guard_follows_linux_rules() {
        let t0 = Instant::now();
        let a = (1, 0x10, 0xd0c);
        let mut g = FocusMoveGuard::default();
        // 같은 창으로 돌아오면 멈추지 않는다.
        g.on_blur(a, t0);
        assert!(!g.on_focus(None, a, t0 + Duration::from_millis(50)));
        assert!(!g.on_tick(t0 + FOCUS_OUT_GRACE));
        // 같은 창이어도 유예가 지난 뒤 돌아온 것은 멈춘다(주기 점검보다 focus 가 먼저 온 경우).
        g.on_blur(a, t0);
        assert!(g.on_focus(None, a, t0 + FOCUS_OUT_GRACE));
        // 다른 연결·다른 창이면 곧바로 멈춘다.
        g.on_blur(a, t0);
        assert!(g.on_focus(None, (2, 0x10, 0xd0c), t0));
        g.on_blur(a, t0);
        assert!(g.on_focus(None, (1, 0x20, 0xd0c), t0));
        // 같은 창 안의 다른 칸(문서) — blur 를 거쳐도, 바로 바뀌어도 멈춘다.
        g.on_blur(a, t0);
        assert!(g.on_focus(None, (1, 0x10, 0xe0e), t0));
        assert!(g.on_focus(Some(a), (1, 0x10, 0xe0e), t0));
        // blur 없이 다른 주인으로 바로 바뀌어도 멈춘다(프로세스 사이 순서는 보장되지 않는다).
        assert!(g.on_focus(Some(a), (2, 0x30, 0xd0c), t0));
        assert!(!g.on_focus(Some(a), a, t0));
        assert!(!g.on_focus(None, a, t0));
        // 아무 데로도 돌아오지 않으면 유예 뒤 멈춘다.
        g.on_blur(a, t0);
        assert!(!g.on_tick(t0 + Duration::from_millis(100)));
        assert!(g.on_tick(t0 + FOCUS_OUT_GRACE));
        assert!(!g.on_tick(t0 + FOCUS_OUT_GRACE * 2));
        // clear 뒤에는 아무것도 하지 않는다.
        g.on_blur(a, t0);
        g.clear();
        assert!(!g.on_tick(t0 + FOCUS_OUT_GRACE));
    }

    use super::*;

    /// 시험은 OS UI 언어(CI 러너는 영어)에 기대지 않고 한국어 글을 고정해 본다.
    fn hotkey_toast_text_in_ko(failed: &[HotkeyFailure]) -> Option<String> {
        hotkey_toast_text_in(failed, true)
    }

    fn mon(name: &str, x: i32, y: i32, w: i32, h: i32) -> MonitorInfo {
        MonitorInfo {
            name: Some(name.into()),
            rect: Rect::new(x, y, w, h),
        }
    }

    #[test]
    fn look_follows_state_and_result() {
        assert_eq!(look_for("idle", false, None), None);
        assert_eq!(look_for("loading", false, None), Some(Look::Loading));
        assert_eq!(look_for("listening", false, None), Some(Look::Listening));
        assert_eq!(look_for("listening", true, None), Some(Look::Speaking));
        assert_eq!(look_for("processing", true, None), Some(Look::Processing));
        assert_eq!(look_for("idle", false, Some(Look::Done)), Some(Look::Done));
        assert_eq!(
            look_for("listening", true, Some(Look::NoModel)),
            Some(Look::NoModel)
        );
    }

    #[test]
    fn shorten_cuts_by_chars() {
        assert_eq!(shorten("가나다"), "가나다");
        let long: String = "가".repeat(40);
        let s = shorten(&long);
        assert_eq!(s.chars().count(), RESULT_MAX_CHARS + 1);
        assert!(s.ends_with('…'));
    }

    #[test]
    fn mode_hides_small_bar_when_not_visible() {
        assert_eq!(mode_for(None, true), BarMode::Small);
        assert_eq!(mode_for(None, false), BarMode::Hidden);
        assert_eq!(mode_for(Some(Look::Done), false), BarMode::Big(Look::Done));
    }

    #[test]
    fn colors_match_linux() {
        assert_eq!(Look::Listening.color(), 0x0089_b4fa);
        assert_eq!(Look::Speaking.color(), 0x00f3_8ba8);
        assert_eq!(Look::NoModel.color(), 0x00fa_b387);
        assert_eq!(
            Look::NoModel.texts_in(true),
            ("음성 모델이 없어요", "눌러서 설정에서 받기")
        );
    }

    #[test]
    fn active_rule_matches_wire_doc() {
        assert!(voice_active("listening", false));
        assert!(voice_active("processing", false));
        assert!(!voice_active("loading", false));
        assert!(!voice_active("idle", false));
        assert!(!voice_active("listening", true));
    }

    #[test]
    fn known_names() {
        assert!(known_reason("") && known_reason("stale") && known_reason("no_context"));
        assert!(!known_reason("bogus"));
        assert!(known_action("start") && known_action("cancel") && !known_action("bogus"));
    }

    #[test]
    fn gate_order() {
        let ok = GateInput {
            focus: GateFocus::Ready,
            password: false,
            text_chars: 3,
        };
        assert_eq!(commit_gate(&ok), Ok(()));
        let no_focus = GateInput {
            focus: GateFocus::Missing,
            ..ok_clone(&ok)
        };
        assert_eq!(commit_gate(&no_focus), Err("no_focus"));
        let pw = GateInput {
            password: true,
            ..ok_clone(&ok)
        };
        assert_eq!(commit_gate(&pw), Err("password"));
        let bg = GateInput {
            focus: GateFocus::Background,
            ..ok_clone(&ok)
        };
        assert_eq!(commit_gate(&bg), Err("no_focus"));
        let other_owner = GateInput {
            focus: GateFocus::OtherOwner,
            ..ok_clone(&ok)
        };
        assert_eq!(commit_gate(&other_owner), Err("no_focus"));
        // 포커스가 없으면 비밀번호 칸 여부보다 먼저 no_focus 다.
        let none_pw = GateInput {
            focus: GateFocus::Missing,
            password: true,
            ..ok_clone(&ok)
        };
        assert_eq!(commit_gate(&none_pw), Err("no_focus"));
        // 앞에 없는 비밀번호 칸은 password 가 먼저다(종전 순서).
        let bg_pw = GateInput {
            focus: GateFocus::Background,
            password: true,
            ..ok_clone(&ok)
        };
        assert_eq!(commit_gate(&bg_pw), Err("password"));
        let long = GateInput {
            text_chars: MAX_COMMIT_CHARS + 1,
            ..ok_clone(&ok)
        };
        assert_eq!(commit_gate(&long), Err("edit_failed"));
    }

    fn ok_clone(g: &GateInput) -> GateInput {
        GateInput {
            focus: g.focus,
            password: g.password,
            text_chars: g.text_chars,
        }
    }

    #[test]
    fn restart_backoff_then_give_up() {
        let mut p = RestartPolicy::default();
        let short = Duration::from_secs(2);
        assert_eq!(
            p.on_unexpected_exit(short),
            RestartDecision::After(Duration::from_secs(1))
        );
        assert_eq!(
            p.on_unexpected_exit(short),
            RestartDecision::After(Duration::from_secs(5))
        );
        assert_eq!(
            p.on_unexpected_exit(short),
            RestartDecision::After(Duration::from_secs(30))
        );
        assert_eq!(
            p.on_unexpected_exit(short),
            RestartDecision::After(Duration::from_secs(30))
        );
        assert_eq!(p.on_unexpected_exit(short), RestartDecision::GiveUp);
    }

    #[test]
    fn restart_healthy_run_resets() {
        let mut p = RestartPolicy::default();
        for _ in 0..4 {
            let _ = p.on_unexpected_exit(Duration::from_secs(1));
        }
        assert_eq!(
            p.on_unexpected_exit(HEALTHY_AFTER),
            RestartDecision::After(Duration::from_secs(1))
        );
    }

    #[test]
    fn hotkey_toast() {
        assert_eq!(hotkey_toast_text_in_ko(&[]), None);
        let t = hotkey_toast_text_in_ko(&[HotkeyFailure {
            combo: "Ctrl+Alt+Space".into(),
            code: 1409,
        }])
        .unwrap();
        assert!(t.contains("Ctrl+Alt+Space") && t.contains("설정 → 음성 입력"));
    }

    #[test]
    fn mic_list_parsing() {
        let v = parse_mic_list("{0.0.1}.abc\t마이크 (Realtek)\t1\r\nbad line\n{x}\tUSB\t0\n\t\t\n");
        assert_eq!(v.len(), 2);
        assert!(v[0].is_default && v[0].name == "마이크 (Realtek)");
        assert!(!v[1].is_default && v[1].id == "{x}");
    }

    #[test]
    fn saved_pos_roundtrip_and_corrupt() {
        let p = SavedPos {
            x: 960,
            y: 1000,
            monitor: Some("\\\\.\\DISPLAY1".into()),
        };
        assert_eq!(parse_saved_pos(&serialize_saved_pos(&p)), Some(p));
        assert_eq!(parse_saved_pos("not json"), None);
        assert_eq!(parse_saved_pos(r#"{"x":1}"#), None);
    }

    #[test]
    fn default_center_is_bottom_middle_and_clamped() {
        let mons = [mon("A", 0, 0, 1920, 1080)];
        let c = global_center(None, &mons, SMALL_BAR_H, BOTTOM_MARGIN).unwrap();
        assert_eq!(c, (960, 1080 - 72 - 32));
        // 화면 밖으로 끌어도 안쪽으로 고정
        let o = place_origin((5000, 5000), (200, 60), &mons);
        assert_eq!(o, (1720, 1020));
        let saved = to_saved((1000, 500), &mons).unwrap();
        assert_eq!((saved.x, saved.y), (1000, 500));
    }

    #[test]
    fn menu_avoids_covering_bar() {
        let mons = [mon("A", 0, 0, 1920, 1080)];
        let bar = Rect::new(900, 980, 120, 64);
        let (x, y) = menu_origin(&bar, (300, 400), &mons, 8);
        assert!(!overlaps(&Rect::new(x, y, 300, 400), &bar));
    }

    /// B2 — 끌기가 끝난 뒤 새로 누르면 판정이 처음부터 다시 시작해야 한다(끌기 상태가 새지 않음).
    /// 톱니 위에서 끌기를 놓았다면 그 한 번은 토글이 아니고, 다음 누름은 보통 클릭으로 토글된다.
    #[test]
    fn drag_tracker_latches_and_fresh_press_is_click() {
        let th = 8.0;
        let mut t = DragTracker::default();
        assert!(!t.update(3.0, 4.0, th), "임계값 미만은 클릭");
        assert!(!t.is_dragging());
        assert!(t.update(6.0, 8.0, th), "10px >= 8px 이면 끌기");
        // 끌기는 한 번 시작되면 되돌아와도 유지된다(놓은 자리가 톱니 위여도 클릭이 아니다).
        assert!(t.update(0.0, 0.0, th));
        assert!(t.is_dragging());
        // 다음 누름은 새 추적기 — 첫 클릭이 토글로 이어진다.
        let mut next = DragTracker::default();
        assert!(!next.is_dragging());
        assert!(!next.update(0.0, 0.0, th));
        assert!(!next.is_dragging());
        // 임계값 경계: 정확히 8px 은 끌기.
        assert!(DragTracker::default().update(8.0, 0.0, th));
    }

    #[test]
    fn english_texts_match_linux_wording() {
        assert_eq!(Look::Loading.texts_in(false), ("Preparing", "Loading the speech model"));
        assert_eq!(Look::Listening.texts_in(false), ("Speak now", "Listening for speech"));
        assert_eq!(Look::Speaking.texts_in(false), ("Listening", "Pause to enter it"));
        assert_eq!(Look::Processing.texts_in(false), ("Recognizing", "Turning speech into text"));
        assert_eq!(Look::Done.texts_in(false), ("Entered ✓", ""));
        assert_eq!(Look::Refused.texts_in(false), ("Not entered", "Click a text field"));
        assert_eq!(Look::Unclear.texts_in(false), ("Didn't catch that", "Please say it again"));
        assert_eq!(Look::NoModel.texts_in(false), ("No voice model yet", "Click to download in Settings"));
        assert_eq!(Look::Loading.texts_in(true).0, "준비 중");
    }

    #[test]
    fn english_notices_keep_two_line_shape() {
        use voice_wire::error_kind::*;
        for k in [MIC_PERMISSION, MIC_BUSY, MIC_MISSING, MIC_OTHER] {
            let (lk, en) = mic_error_notice_in(k, false);
            let (lk_ko, ko) = mic_error_notice_in(k, true);
            assert_eq!(lk, lk_ko, "{k}: 언어가 달라도 모양은 같다");
            assert_eq!(en.lines().count(), 2, "{k}");
            assert_ne!(en, ko, "{k}");
            assert!(en.is_ascii() || en.contains('→'), "{k}: 영문에 한글 없음");
        }
        let f = [HotkeyFailure { combo: "Ctrl+Alt+Space".into(), ..Default::default() }];
        let t = hotkey_toast_text_in(&f, false).unwrap();
        assert!(t.starts_with("Hotkey Ctrl+Alt+Space ") && t.contains("Settings → Voice input"));
    }

    #[test]
    fn mic_error_notice_mapping() {
        use voice_wire::error_kind::*;
        let (l, t) = mic_error_notice_in(MIC_PERMISSION, true);
        assert_eq!(l, Look::MicPermission);
        assert!(t.starts_with("마이크를 쓸 수 없어요\n"));
        assert_eq!(mic_error_notice_in(MIC_BUSY, true).0, Look::Notice);
        assert!(mic_error_notice_in(MIC_BUSY, true).1.contains("다른 앱"));
        assert!(mic_error_notice_in(MIC_MISSING, true).1.starts_with("마이크가 없어요\n"));
        // 모르는 kind 는 mic_other 와 같다.
        assert_eq!(mic_error_notice_in("zzz", true), mic_error_notice_in(MIC_OTHER, true));
        assert!(mic_error_notice_in(MIC_OTHER, true).1.starts_with("마이크를 열지 못했어요\n"));
        for k in [MIC_PERMISSION, MIC_BUSY, MIC_MISSING, MIC_OTHER, "x"] {
            assert_eq!(mic_error_notice_in(k, true).1.lines().count(), 2, "{k}");
            assert_eq!(hold_for(mic_error_notice_in(k, true).0), Duration::from_secs(6));
        }
        assert!(known_error_kind(MIC_OTHER) && !known_error_kind("zzz"));
        assert_eq!(MIC_PRIVACY_URI, "ms-settings:privacy-microphone");
    }

    #[test]
    fn drag_threshold() {
        let mut d = DragTracker::default();
        assert!(!d.update(3.0, 3.0, 8.0));
        assert!(d.update(8.0, 0.0, 8.0));
        assert!(d.update(0.0, 0.0, 8.0));
    }
}
