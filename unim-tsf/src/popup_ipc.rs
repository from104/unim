//! 팝업 IPC 클라이언트 — out-of-process 렌더러(`unim-popup-win.exe`)로 명명 파이프 전송.
//!
//! in-proc HWND 팝업(구 `popup_window.rs`)을 폐기하고, 한자/특수문자/이모지 후보
//! 렌더링을 별도 프로세스로 분리한다 (Linux `unim-popup-service` 와 대칭, Mozc/Weasel 노선).
//! 본 모듈은 **클라이언트** 측 — 엔진 `SoT` `PopupViewModel` 을 와이어 타입으로
//! 평탄화해 fire-and-forget 으로 파이프에 쓴다.
//!
//! 근거 설계서: `docs/dev/windows/popup-renderer-design.md` §3·§4·§6 (동결 스펙).
//!
//! ## 절대 불변식 — 비차단
//! IME(OnKeyDown/OnSetFocus) 스레드에서는 `sync_channel(8)::try_send` 만 한다.
//! 파이프 `CreateFileW`/`WaitNamedPipeW`/`CreateProcessW` 는 **전부 worker 스레드**
//! 에서만 호출한다. 어떤 실패도 panic 금지 — `dbg_log` 후 무시한다.
//! **팝업이 안 떠도 타이핑·조합은 절대 영향받지 않는다.**

#![allow(dead_code)] // 일부 와이어 필드/상수는 렌더러 쪽 계약용 (사본 드리프트 방지).

use std::sync::mpsc::{sync_channel, SyncSender, TrySendError};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

use serde::{Deserialize, Serialize};

use crate::register::dbg_log;

// ════════════════════════════════════════════════════════════════════════════
// §3.3 IPC wire 타입 (동결 — unim-popup-win/src/protocol.rs 와 동일 사본)
//
// 필드 추가는 반드시 #[serde(default)] (하위호환) + 설계서 갱신 + WIRE_VERSION 유지.
// JSON 키 이름·의미를 임의 변경 금지 (설계서 §3.5).
// ════════════════════════════════════════════════════════════════════════════

pub const WIRE_VERSION: u32 = 1;
/// 파이프 베이스 이름. 실제 이름은 `<base>.<session_id>` 형태.
pub const PIPE_BASE_NAME: &str = r"\\.\pipe\unim-popup-win";
pub const PIPE_SDDL: &str = "D:(A;;GRGW;;;WD)(A;;GRGW;;;AC)S:(ML;;NW;;;LW)";
pub const MAX_LINE_BYTES: usize = 1024 * 1024;
pub const FLASH_MS: u32 = 140;

/// 셀 플래그 — `unim_popup_types::popup_render_flags` 와 비트 동일.
pub mod cell_flags {
    pub const HAS_DATA: u32 = 0x01;
    pub const SELECTED: u32 = 0x02;
    pub const COL_HIGHLIGHT: u32 = 0x04;
    pub const ROW_HIGHLIGHT: u32 = 0x08;
    pub const BOOKMARKED: u32 = 0x10;
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WireCell {
    pub t: String, // text
    pub m: String, // meaning (한자 외 "")
    pub f: u32,    // cell_flags 비트합
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RenderState {
    pub kind: u32,
    pub target: String,
    pub header_text: String,
    pub footer_text: String,
    pub show_footer: bool,
    pub rows: u32,
    pub cols: u32,
    pub sel_row: u32,
    pub sel_col: u32,
    pub current_page: u32,
    pub total_pages: u32,
    /// column-major: cells[col * rows + row], len == rows*cols
    pub cells: Vec<WireCell>,
    pub col_headers: Vec<(String, bool)>,
    pub row_headers: Vec<(String, bool)>,
    pub expand_visible: bool,
    pub expand_text: String,
    pub tab_labels: Vec<String>,
    pub active_tab_index: u32,
    /// TIP 가 채우는 캐럿(조합 range) 스크린 rect (left, top, right, bottom, 물리 픽셀).
    /// 렌더러가 이 rect 하단에 팝업을 앵커링해 Windows 돋보기 확대 뷰포트를 따라간다.
    /// `None`(`GetTextExt` 실패·미지원 앱)이면 렌더러가 모니터 중앙으로 폴백.
    /// `skip_serializing_if=Option::is_none` → None 일 때 정방향 골든 라인 바이트 불변.
    /// 필드 추가 시 반드시 unim-popup-win/src/protocol.rs 사본과 동일하게 유지.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub caret_rect: Option<(i32, i32, i32, i32)>,
}

/// 상황 알림(토스트) 페이로드 — `cmd="toast"` 전용 (`NOTIFY_SPEC` §3.4).
///
/// 모든 필드 `#[serde(default)]` — 이후 필드가 늘어도 구 사본이 파싱하고, 구 메시지에서도
/// 누락 필드가 기본값이 된다. `key_hash` 는 중복 억제 키의 FNV-1a 64 해시(원문 전송 금지).
/// 본문(`title`/`body`)은 로그에 남기지 않는다(kind 만).
/// 필드 추가·변경 시 반드시 양 크레이트(unim-tsf/src/popup_ipc.rs ↔ unim-popup-win/src/protocol.rs) 사본을 동일하게.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ToastPayload {
    /// `NotifyKind::as_str()` (`snake_case`).
    #[serde(default)]
    pub kind: String,
    /// 렌더러 측 `(kind, key_hash)` 3초 중복 억제용.
    #[serde(default)]
    pub key_hash: u64,
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub body: String,
    /// 표시 시간(ms). 0 이면 렌더러 기본값.
    #[serde(default)]
    pub duration_ms: u32,
    /// `auto|top_right|bottom_right|top_left|bottom_left` (auto = 우하단).
    #[serde(default)]
    pub corner: String,
    /// [`toast_flags`] 비트합.
    #[serde(default)]
    pub flags: u32,
}

/// `ToastPayload::flags` 비트 — 양 크레이트 동일. 미정의 비트는 무시한다.
pub mod toast_flags {
    /// 본문에 입력 텍스트(교정 전후·단어)가 실려 있다(`notify.show_text=true`). 정보용.
    pub const TEXT_SHOWN: u32 = 0x01;
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WireMsg {
    pub v: u32,
    /// 정방향(클→렌더러): "render" | "hide" | "ping" | "shutdown" | "toast" | "restart".
    /// 역방향(렌더러→클): "evt".
    pub cmd: String,
    pub pid: u32,
    pub seq: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub first: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub flash: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub owner_hwnd: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub render: Option<RenderState>,
    // ── §11.D 역방향(렌더러 → TSF) 필드 (cmd="evt"). 전부 옵셔널 + skip_serializing_if
    //    → 정방향 직렬화 골든 라인 바이트 불변. 필드 순서(직렬화 키 순서)는 동결:
    //    v,cmd,pid,seq,first,flash,owner_hwnd,render,evt,row,col,dir,index ──
    /// 역방향 서브타입: `cell_click|page_click|tab_click|expand_toggle|outside_cancel`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub evt: Option<String>,
    /// 격자 셀 행 (0-based). 한자 compact 는 col 항상 0.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub row: Option<u32>,
    /// 격자 셀 열 (0-based).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub col: Option<u32>,
    /// 페이지 방향: 0=Prev, 1=Next.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dir: Option<u32>,
    /// 이모지 카테고리 탭 인덱스 (0..8).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub index: Option<u32>,
    // ── 상황 알림(NOTIFY_SPEC §3.4) 정방향 필드 — 맨 끝에 추가(키 순서 동결 유지).
    //    구 렌더러는 미지 필드를 무시하고 미지 cmd("toast")는 로그 후 무시한다. ──
    /// `cmd="toast"` 페이로드.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub toast: Option<ToastPayload>,
}

/// 음성 입력(Windows) 와이어 확장 — `docs/dev/architecture/voice-windows-wire.md` 동결.
///
/// 기존 `WireMsg`(팝업·토스트)는 건드리지 않는다. 새 메시지는 별도 봉투 `VoiceFrame` 이고
/// 같은 파이프·같은 줄 JSON·같은 `v`(=1)를 쓴다. 수신 쪽은 먼저 `WireMsg` 로 읽어 `cmd` 를
/// 보고, `voice_wire::is_voice_cmd(cmd)` 이면 같은 줄을 `VoiceFrame` 으로 다시 읽는다.
/// 옛 수신자는 모르는 `cmd` 를 무시하므로(기존 규칙) 음성 미설치·구버전 조합에서도 안전하다.
/// 필드 추가는 반드시 `#[serde(default)]` + 설계서 갱신 + `WIRE_VERSION` 유지.
/// unim-tsf/src/popup_ipc.rs 와 unim-popup-win/src/protocol.rs 양쪽에 동일 사본(드리프트 시험).
pub mod voice_wire {
    use serde::{Deserialize, Serialize};

    /// 음성 상태 문자열 — Linux D-Bus `org.atit.unim.Voice` 의 `State`/`StateChanged` 와 동일.
    pub mod state {
        pub const LOADING: &str = "loading";
        pub const IDLE: &str = "idle";
        pub const LISTENING: &str = "listening";
        pub const PROCESSING: &str = "processing";
    }

    /// `voice_cmd.action` 값 — D-Bus 메서드 `Toggle`/`Start`/`Stop`/`Cancel` 과 같은 뜻.
    /// `interrupt` 는 키 입력 멈춤(`take_voice_interrupt`)으로 Linux 에서는 `Cancel` 로 보낸다.
    pub mod action {
        pub const TOGGLE: &str = "toggle";
        pub const START: &str = "start";
        pub const STOP: &str = "stop";
        pub const CANCEL: &str = "cancel";
        pub const INTERRUPT: &str = "interrupt";
    }

    /// `commit_ack.reason` 값. 성공이면 빈 문자열.
    pub mod reason {
        pub const PASSWORD: &str = "password";
        pub const STALE: &str = "stale";
        pub const EDIT_FAILED: &str = "edit_failed";
        pub const NO_CONTEXT: &str = "no_context";
        pub const NO_FOCUS: &str = "no_focus";
        pub const TIMEOUT: &str = "timeout";
    }

    /// `voice_error.kind` 값. 모르는 값은 수신 쪽이 `MIC_OTHER` 처럼 다룬다.
    pub mod error_kind {
        pub const MIC_PERMISSION: &str = "mic_permission";
        pub const MIC_BUSY: &str = "mic_busy";
        pub const MIC_MISSING: &str = "mic_missing";
        pub const MIC_OTHER: &str = "mic_other";
    }

    /// `hello.role` 값.
    pub const ROLE_VOICE: &str = "voice";

    /// 모든 음성 확장 `cmd` 이름(수신 분기용). `VoiceMsg` 의 태그와 같아야 한다(시험으로 고정).
    pub const VOICE_CMDS: [&str; 20] = [
        "focus",
        "blur",
        "commit_ack",
        "voice_stop",
        "voice_interrupt",
        "commit_text",
        "voice_active",
        "hello",
        "voice_state",
        "voice_level",
        "voice_result",
        "voice_unrecognized",
        "voice_model_missing",
        "voice_error",
        "voice_commit",
        "hotkey_status",
        "voice_cmd",
        "reload_config",
        "voice_gate",
        "hotkey_blocked",
    ];

    pub fn is_voice_cmd(cmd: &str) -> bool {
        VOICE_CMDS.contains(&cmd)
    }

    /// 등록하지 못한 단축키 1건. `code` 는 `GetLastError`(예: 1409 = 이미 등록됨), 파싱 실패는 0.
    #[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
    pub struct HotkeyFailure {
        #[serde(default)]
        pub combo: String,
        #[serde(default)]
        pub code: u32,
    }

    /// 음성 확장 메시지 본체(`cmd` 가 태그). 방향은 설계서 표 참조.
    #[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
    #[serde(tag = "cmd", rename_all = "snake_case")]
    pub enum VoiceMsg {
        /// TSF→허브: 포커스 획득. `hwnd`=최상위 창, `password`=비밀번호/PIN 칸 여부,
        /// `doc`=문서(칸) 식별값(`ITfDocumentMgr` 포인터, 0=모름 — 같은 창 안의 칸 이동 판별용).
        Focus {
            #[serde(default)]
            hwnd: u64,
            #[serde(default)]
            password: bool,
            #[serde(default)]
            doc: u64,
        },
        /// TSF→허브: 포커스가 문서 없음으로 감. 두 표시는 참일 때만 실린다(옛 허브·옛 DLL 과 같은 바이트).
        /// `ime_off`=이 스레드가 전경인 채로 UNIM 이 비활성화됐다(입력기 전환 — `Deactivate`) — 허브는
        /// 듣기를 멈추고 작은 막대를 숨긴다. `ime_on`=문서 없는 전경 창에서 UNIM 이 다시 활성화됐다
        /// (`ActivateEx`) — 숨겨 둔 막대를 되살린다(문서가 있으면 `focus` 가 같은 일을 한다).
        Blur {
            #[serde(default, skip_serializing_if = "std::ops::Not::not")]
            ime_off: bool,
            #[serde(default, skip_serializing_if = "std::ops::Not::not")]
            ime_on: bool,
        },
        /// TSF→허브 / 허브→음성: 삽입 결과.
        CommitAck {
            #[serde(default)]
            id: u64,
            #[serde(default)]
            committed: bool,
            #[serde(default)]
            reason: String,
        },
        /// TSF→허브: 듣는 중 Esc (`take_voice_stop`) → 음성 `Stop`.
        VoiceStop,
        /// TSF→허브: 듣는 중 본문·커서 키 (`take_voice_interrupt`) → 음성 `Cancel`.
        VoiceInterrupt,
        /// 허브→TSF: 포커스 주인에게 받아쓴 글을 넣으라고 함.
        CommitText {
            #[serde(default)]
            id: u64,
            #[serde(default)]
            text: String,
        },
        /// 허브→TSF: 듣는 중 여부(`listening`·`processing`) — 엔진 `set_voice_active` 용.
        VoiceActive {
            #[serde(default)]
            active: bool,
        },
        /// 음성→허브: 연결 직후 자기소개. `version` = unim-voice 앱 버전 문자열.
        Hello {
            #[serde(default)]
            role: String,
            #[serde(default)]
            version: String,
        },
        /// 음성→허브: `state::*` 문자열.
        VoiceState {
            #[serde(default)]
            state: String,
        },
        /// 음성→허브: 소리 크기(0~1, 약 0.1초마다)와 말 여부.
        VoiceLevel {
            #[serde(default)]
            level: f64,
            #[serde(default)]
            speaking: bool,
        },
        /// 음성→허브: 인식한 글과 실제 입력 여부(D-Bus `Result`).
        VoiceResult {
            #[serde(default)]
            text: String,
            #[serde(default)]
            committed: bool,
        },
        /// 음성→허브: 알아듣지 못함(D-Bus `Unrecognized`).
        VoiceUnrecognized,
        /// 음성→허브: 인식 모델 파일 없음(D-Bus `ModelMissing`).
        VoiceModelMissing,
        /// 음성→허브: 마이크를 열지 못함. `kind` = `error_kind::*`, `message` = 사람이 읽는 한 줄(로그용).
        VoiceError {
            #[serde(default)]
            kind: String,
            #[serde(default)]
            message: String,
        },
        /// 음성→허브: 구간 인식 끝, 포커스 칸에 넣어 달라고 요청.
        VoiceCommit {
            #[serde(default)]
            id: u64,
            #[serde(default)]
            text: String,
        },
        /// 음성→허브: 전역 단축키 등록 결과(실패가 있으면 토스트).
        HotkeyStatus {
            #[serde(default)]
            ok: Vec<String>,
            #[serde(default)]
            failed: Vec<HotkeyFailure>,
        },
        /// 허브→음성: 작은 막대 마이크 버튼·Esc·키 입력 멈춤. `action::*`.
        VoiceCmd {
            #[serde(default)]
            action: String,
        },
        /// 허브→음성: 설정 파일을 지금 다시 읽으라(톱니 패널·설정 앱이 바꾼 직후). 2초 mtime 확인의 보강.
        ReloadConfig,
        /// 허브→음성: 받아쓴 글을 넣을 입력 칸이 있는가(커밋 게이트와 같은 판정, 0.3초 늦춰 내림).
        /// 거짓이면 음성은 꺼진 상태에서 전역 단축키로 켜지 않고 `hotkey_blocked` 를 보낸다(끄기는 늘 통과).
        /// 연결 직후 한 번, 바뀔 때마다 보낸다. 옛 음성 프로세스는 모르는 cmd 라 무시한다(늘 켜짐).
        VoiceGate {
            #[serde(default)]
            ready: bool,
        },
        /// 음성→허브: 넣을 칸이 없어 단축키 켜기를 무시했다 — 허브가 짧은 안내를 띄운다.
        HotkeyBlocked,
    }

    /// 줄 JSON 1건 = 공통 머리 + `VoiceMsg`. `pid` 는 로그용 — 신원은 연결의 커널 pid 로만 판단한다.
    #[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
    pub struct VoiceFrame {
        pub v: u32,
        #[serde(default)]
        pub pid: u32,
        #[serde(default)]
        pub seq: u64,
        #[serde(flatten)]
        pub msg: VoiceMsg,
    }

    impl VoiceFrame {
        pub fn new(pid: u32, seq: u64, msg: VoiceMsg) -> Self {
            Self { v: super::WIRE_VERSION, pid, seq, msg }
        }

        /// 줄 끝 개행 없이 직렬화(전송 쪽이 `\n` 을 붙인다).
        pub fn to_line(&self) -> String {
            serde_json::to_string(self).unwrap_or_default()
        }
    }
}

/// 역방향 이벤트 서브타입·상수 (양 크레이트 동일 — §11.D 동결).
pub mod evt_kind {
    pub const CELL_CLICK: &str = "cell_click";
    pub const PAGE_CLICK: &str = "page_click";
    pub const TAB_CLICK: &str = "tab_click";
    pub const EXPAND_TOGGLE: &str = "expand_toggle";
    pub const OUTSIDE_CANCEL: &str = "outside_cancel";
    /// `page_click.dir` 값.
    pub const PAGE_DIR_PREV: u32 = 0;
    pub const PAGE_DIR_NEXT: u32 = 1;
}

// ════════════════════════════════════════════════════════════════════════════
// §11.G 역채널 — 렌더러 클릭 이벤트를 TSF 스레드로 마샬링하는 RevEvent + 큐.
//
// reader 서브스레드(ReadFile 블로킹)가 역방향 WireMsg 라인을 파싱해 RevEvent 로
// 변환 후 RevChannel(공유 큐 + message-only HWND)에 push + PostMessageW 한다.
// 적용은 TSF 스레드 wndproc 에서만 (엔진 락 + edit session 필요).
// ════════════════════════════════════════════════════════════════════════════

/// TSF 스레드로 마샬링되는 역방향 마우스 이벤트.
///
/// `owner_hwnd`+`seq` 로 어느 팝업 인스턴스 대상인지 식별한다 (stale 차단).
#[derive(Debug, Clone)]
pub enum RevEvent {
    /// 격자/리스트 셀 클릭 → 선택 확정.
    CellClick { row: u32, col: u32 },
    /// 페이지 ◀/▶ 클릭. dir: 0=Prev, 1=Next.
    PageClick { dir: u32 },
    /// 이모지 카테고리 탭 클릭.
    TabClick { index: u32 },
    /// 한자 확장/축소 토글 (⊞/⊟).
    ExpandToggle,
    /// 팝업 밖 클릭 → 취소.
    OutsideCancel,
    /// 음성(Windows): 허브가 포커스 앱에 받아쓴 글을 넣으라고 함(`commit_text`).
    /// 팝업 stale 판정을 타지 않고 `rev_drain_and_apply` 가 apply 앞에서 따로 처리한다.
    VoiceCommit { id: u64, text: VoiceText },
    /// 음성(Windows): 듣는 중 여부 변경(`voice_active`) — 엔진 `set_voice_active` 용.
    VoiceActive { active: bool },
}

/// 받아쓴 글 — `Debug` 로 평문이 로그에 새지 않게 길이만 찍는다.
#[derive(Clone)]
pub struct VoiceText(pub String);

impl std::fmt::Debug for VoiceText {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "<{} chars>", self.0.chars().count())
    }
}

/// 마샬링된 역이벤트 1건 (식별 메타데이터 포함).
#[derive(Debug, Clone)]
pub struct RevEnvelope {
    /// 렌더러가 echo 한 대상 호스트 HWND.
    pub owner_hwnd: u64,
    /// 렌더러가 echo 한 마지막 수신 render seq.
    pub seq: u64,
    pub event: RevEvent,
}

/// reader 서브스레드 → TSF 스레드 마샬링 채널.
///
/// reader 가 `queue` 에 push 후 `notify_hwnd`(message-only HWND)로 `WM_UNIM_REV`
/// `PostMessage`. wndproc 이 queue 를 drain 해 엔진에 적용한다.
pub struct RevChannel {
    pub queue: std::sync::Mutex<std::collections::VecDeque<RevEnvelope>>,
    /// TSF 스레드의 message-only HWND (`PostMessage` 대상). raw isize(0=미설정).
    notify_hwnd: std::sync::atomic::AtomicIsize,
}

/// `WM_UNIM_REV` — message-only HWND 로 보내는 "역이벤트 도착" wake 메시지.
/// `WM_APP(0x8000)` + 0x21 — 다른 커스텀 메시지와 충돌 회피.
pub const WM_UNIM_REV: u32 = 0x8000 + 0x21;

impl RevChannel {
    fn new() -> Self {
        Self {
            queue: std::sync::Mutex::new(std::collections::VecDeque::new()),
            notify_hwnd: std::sync::atomic::AtomicIsize::new(0),
        }
    }

    /// TSF 스레드가 만든 message-only HWND 를 등록(ActivateEx). 0 이면 해제(Deactivate).
    pub fn set_notify_hwnd(&self, hwnd: isize) {
        self.notify_hwnd.store(hwnd, Ordering::SeqCst);
    }

    /// reader 서브스레드에서 호출: 큐에 push 후 wndproc 깨우기.
    fn push(&self, env: RevEnvelope) {
        {
            let mut q = self.queue.lock().unwrap();
            // 폭주 방지: 64개 초과면 가장 오래된 것 drop.
            while q.len() >= 64 {
                q.pop_front();
            }
            q.push_back(env);
        }
        let hwnd = self.notify_hwnd.load(Ordering::SeqCst);
        if hwnd != 0 {
            unsafe {
                use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
                use windows::Win32::UI::WindowsAndMessaging::PostMessageW;
                let _ = PostMessageW(
                    Some(HWND(hwnd as *mut core::ffi::c_void)),
                    WM_UNIM_REV,
                    WPARAM(0),
                    LPARAM(0),
                );
            }
        }
    }

    /// wndproc 에서 호출: 큐의 모든 역이벤트를 꺼낸다 (FIFO).
    pub fn drain(&self) -> Vec<RevEnvelope> {
        let mut q = self.queue.lock().unwrap();
        q.drain(..).collect()
    }
}

// ════════════════════════════════════════════════════════════════════════════
// §4 PopupViewModel → RenderState 변환 (동결 — column-major 평탄화)
// ════════════════════════════════════════════════════════════════════════════

/// 엔진 `SoT` view model 을 와이어 `RenderState` 로 평탄화한다.
///
/// `cells` 는 **column-major** (`cells[col * rows + row]`). 좌표/치수는 일절
/// 전송하지 않는다 — 위치는 렌더러가 화면 중앙 배치로 전담.
///
/// 이 함수가 H3(전치)/H4(하이라이트)/H5(첫표시 격자)/H9(헤더·뜻)/H14(초기★) 일괄
/// 해소 지점이다 — `rows/cols/total_pages`·헤더·뜻·탭·초기★ 가 전부 엔진 `SoT` 산출.
pub fn to_render_state(vm: &unim::popup::PopupViewModel) -> RenderState {
    use cell_flags::{HAS_DATA, SELECTED, COL_HIGHLIGHT, ROW_HIGHLIGHT, BOOKMARKED};
    use unim::popup::PopupKind;

    let rows = vm.cells.len();
    let cols = vm.cells.first().map_or(0, Vec::len);
    let mut cells = Vec::with_capacity(rows * cols);
    // column-major: 바깥 루프 = 열, 안쪽 = 행.
    #[allow(clippy::needless_range_loop)] // 열 우선 순회라 두 인덱스를 함께 쓴다.
    for c in 0..cols {
        for r in 0..rows {
            match vm.cells[r][c].as_ref() {
                Some(cd) => {
                    let mut f = HAS_DATA;
                    if cd.is_selected {
                        f |= SELECTED;
                    }
                    if cd.highlight.col {
                        f |= COL_HIGHLIGHT;
                    }
                    if cd.highlight.row {
                        f |= ROW_HIGHLIGHT;
                    }
                    if cd.is_bookmarked {
                        f |= BOOKMARKED;
                    }
                    cells.push(WireCell {
                        t: cd.text.clone(),
                        m: cd.meaning.clone().unwrap_or_default(),
                        f,
                    });
                }
                None => cells.push(WireCell {
                    t: String::new(),
                    m: String::new(),
                    f: 0,
                }),
            }
        }
    }

    // PopupKind: enum repr 미지정이므로 match 로 명시 변환 (POPUP_SPEC §2.5).
    let kind: u32 = match vm.kind {
        PopupKind::Hanja => 0,
        PopupKind::SpecialChar => 1,
        PopupKind::Emoji => 2,
    };

    RenderState {
        kind,
        target: vm.target.clone(),
        header_text: vm.header_text.clone(),
        footer_text: vm.footer_text.clone(),
        show_footer: vm.show_footer,
        rows: u32::try_from(rows).unwrap_or(u32::MAX),
        cols: u32::try_from(cols).unwrap_or(u32::MAX),
        sel_row: u32::try_from(vm.sel_row).unwrap_or(u32::MAX),
        sel_col: u32::try_from(vm.sel_col).unwrap_or(u32::MAX),
        current_page: u32::try_from(vm.current_page).unwrap_or(u32::MAX),
        total_pages: u32::try_from(vm.total_pages).unwrap_or(u32::MAX),
        cells,
        col_headers: vm
            .col_headers
            .iter()
            .cloned()
            .zip(vm.col_header_active.iter().copied())
            .collect(),
        row_headers: vm
            .row_headers
            .iter()
            .cloned()
            .zip(vm.row_header_active.iter().copied())
            .collect(),
        expand_visible: vm.expand_visible,
        expand_text: vm.expand_text.clone(),
        tab_labels: vm.tab_labels.clone(),
        active_tab_index: u32::try_from(vm.active_tab_index).unwrap_or(u32::MAX),
        // 캐럿 rect 는 view model 에 없음 — 호출자(key_handler)가 GetTextExt 결과로 채운다.
        caret_rect: None,
    }
}

// ════════════════════════════════════════════════════════════════════════════
// §6.2 PopupClient — text_service/key_handler 가 보는 표면
// ════════════════════════════════════════════════════════════════════════════

/// worker 스레드로 보내는 명령. IME 스레드는 `try_send` 로만 enqueue.
enum Cmd {
    Render { msg: WireMsg },
    Hide { msg: WireMsg },
    /// 상황 알림(`NOTIFY_SPEC` §3.4). `queued_at` = IME 스레드가 큐에 넣은 시각 — 렌더러 미연결 시
    /// 보류 수명(`PENDING_TOAST_TTL`)의 기준이다.
    Toast {
        msg: WireMsg,
        queued_at: std::time::Instant,
    },
    /// 렌더러에 「다시 시작」을 맡긴다 — 스스로 프로세스를 띄울 수 없는 `AppContainer` 앱용.
    Restart { msg: WireMsg },
    /// 음성(Windows) 확장 프레임 — 음성 설치 시에만 만들어진다.
    Voice { frame: voice_wire::VoiceFrame },
}

/// 팝업 IPC 클라이언트. worker 스레드를 소유하며 비차단 큐로 통신한다.
pub struct PopupClient {
    tx: SyncSender<Cmd>,
    /// 팝업 표시 중 여부 (로컬 미러 — `test_key_down` 의 `popup_active` 게이트용).
    active: Arc<AtomicBool>,
    /// 클라이언트별 단조 증가 시퀀스.
    seq: u64,
    /// 역채널 마샬링 큐 (worker reader 서브스레드 → TSF 스레드 wndproc).
    /// `TextService` 가 message-only HWND 를 등록하고 wndproc 에서 drain 한다.
    rev: Arc<RevChannel>,
    /// 마지막 `send_render` 의 `owner_hwnd` (역이벤트 stale 판정용).
    last_owner_hwnd: u64,
    /// 마지막 `send_render` 의 seq (역이벤트 stale 판정용).
    last_render_seq: u64,
}

impl PopupClient {
    /// worker 스레드 기동. 파이프 연결은 lazy (첫 send 시).
    pub fn new() -> Self {
        let (tx, rx) = sync_channel::<Cmd>(8);
        let active = Arc::new(AtomicBool::new(false));
        let active_worker = Arc::clone(&active);
        let rev = Arc::new(RevChannel::new());
        let rev_worker = Arc::clone(&rev);
        let pid = std::process::id();

        std::thread::Builder::new()
            .name("unim-popup-ipc".to_string())
            .spawn(move || worker_loop(&rx, &active_worker, rev_worker))
            .ok(); // 스레드 기동 실패도 무시 — IME 영향 0.

        dbg_log(&format!("popup_ipc: PopupClient created pid={pid}"));
        Self {
            tx,
            active,
            seq: 0,
            rev,
            last_owner_hwnd: 0,
            last_render_seq: 0,
        }
    }

    /// 역채널 핸들 (`TextService` 가 message-only HWND 등록·큐 drain 에 사용).
    pub fn rev_channel(&self) -> Arc<RevChannel> {
        Arc::clone(&self.rev)
    }

    /// 마지막 `send_render` 의 (`owner_hwnd`, seq) — 역이벤트 stale 판정용.
    pub fn last_render_ident(&self) -> (u64, u64) {
        (self.last_owner_hwnd, self.last_render_seq)
    }

    /// 팝업 표시 중 여부 (로컬 미러).
    pub fn is_active(&self) -> bool {
        self.active.load(Ordering::SeqCst)
    }

    /// Show*/갱신 — view model 전송. `first`=Show* 액션 직후 여부, `flash`=★해제 신호.
    pub fn send_render(&mut self, rs: RenderState, first: bool, flash: bool) {
        self.seq += 1;
        let owner_hwnd = current_foreground_hwnd();
        // 역이벤트 stale 판정용으로 기록 (이 render 의 seq/owner 와 매칭하는 evt 만 적용).
        self.last_owner_hwnd = owner_hwnd;
        self.last_render_seq = self.seq;
        let kind = rs.kind;
        let rows = rs.rows;
        let cols = rs.cols;
        let cur = rs.current_page;
        let total = rs.total_pages;
        let sel = (rs.sel_row, rs.sel_col);
        let ncells = rs.cells.len();
        let msg = WireMsg {
            v: WIRE_VERSION,
            cmd: "render".to_string(),
            pid: std::process::id(),
            seq: self.seq,
            first: Some(first),
            flash: Some(flash),
            owner_hwnd: Some(owner_hwnd),
            render: Some(rs),
            // 역방향 필드 — 정방향 메시지는 항상 None (직렬화 생략).
            evt: None,
            row: None,
            col: None,
            dir: None,
            index: None,
            toast: None,
        };
        // 전이 전 상태도 함께 로깅.
        let was_active = self.active.swap(true, Ordering::SeqCst);
        dbg_log(&format!(
            "popup_ipc: send render seq={} first={} flash={} kind={} {}x{} page {}/{} sel=({},{}) cells={} owner_hwnd={:#x} active:{}→true",
            self.seq, first, flash, kind, rows, cols, cur, total, sel.0, sel.1, ncells, owner_hwnd, was_active
        ));
        match self.tx.try_send(Cmd::Render { msg }) {
            Ok(()) => {}
            Err(TrySendError::Full(_)) => {
                dbg_log(&format!(
                    "popup_ipc: queue full, dropped cmd=render seq={}",
                    self.seq
                ));
            }
            Err(TrySendError::Disconnected(_)) => {
                dbg_log(&format!(
                    "popup_ipc: worker disconnected, dropped cmd=render seq={}",
                    self.seq
                ));
            }
        }
    }

    /// 상황 알림(토스트) 전송 — fire-and-forget. **키 경로 비차단**: `try_send` 만 한다(가득 차면 폐기).
    ///
    /// 후보 팝업 상태(`active`·`last_render_*`)는 건드리지 않는다. 제목·본문은 로그에 남기지
    /// 않는다(kind 만 — 입력 텍스트가 실릴 수 있다).
    pub fn send_toast(&mut self, t: &crate::toast_bridge::ToastOut) {
        self.seq += 1;
        let msg = WireMsg {
            v: WIRE_VERSION,
            cmd: "toast".to_string(),
            pid: std::process::id(),
            seq: self.seq,
            first: None,
            flash: None,
            // 포커스 창 — 렌더러가 이 창의 모니터 작업 영역 모서리에 그린다(D6).
            owner_hwnd: Some(current_foreground_hwnd()),
            render: None,
            evt: None,
            row: None,
            col: None,
            dir: None,
            index: None,
            toast: Some(ToastPayload {
                kind: t.kind.to_string(),
                key_hash: t.key_hash,
                title: t.title.clone(),
                body: t.body.clone(),
                duration_ms: t.duration_ms,
                corner: t.corner.to_string(),
                flags: t.flags,
            }),
        };
        dbg_log(&format!(
            "popup_ipc: send toast seq={} kind={} flags={:#x}",
            self.seq, t.kind, t.flags
        ));
        let cmd = Cmd::Toast {
            msg,
            queued_at: std::time::Instant::now(),
        };
        match self.tx.try_send(cmd) {
            Ok(()) => {}
            Err(TrySendError::Full(_)) => {
                dbg_log(&format!(
                    "popup_ipc: queue full, dropped cmd=toast seq={} kind={}",
                    self.seq, t.kind
                ));
            }
            Err(TrySendError::Disconnected(_)) => {
                dbg_log(&format!(
                    "popup_ipc: worker disconnected, dropped cmd=toast seq={} kind={}",
                    self.seq, t.kind
                ));
            }
        }
    }

    /// 언어 표시 메뉴의 「다시 시작」 — 렌더러와 그 자식(음성·숫자패드 팝업)을 새로 띄운다.
    /// 실행 파일을 찾아 띄우는 일만 하며, 기다리고 끝내는 일은 새 프로세스가 한다. 실패하면 `false`.
    pub fn restart_renderer(&mut self) -> bool {
        if !spawn::is_app_container() {
            return spawn::spawn_restart();
        }
        // 스토어 앱은 렌더러를 띄울 수 없어 도는 렌더러에 맡긴다. 없으면 여기서 알려 준다.
        if !spawn::renderer_is_running() {
            return false;
        }
        self.seq += 1;
        let msg = WireMsg {
            v: WIRE_VERSION,
            cmd: "restart".to_string(),
            pid: std::process::id(),
            seq: self.seq,
            first: None,
            flash: None,
            owner_hwnd: None,
            render: None,
            evt: None,
            row: None,
            col: None,
            dir: None,
            index: None,
            toast: None,
        };
        self.tx.try_send(Cmd::Restart { msg }).is_ok()
    }

    /// HidePopup/포커스 전환/리로드 — Hide 전송 + active=false. 이미 비활성이면 no-op.
    pub fn hide(&mut self) {
        // 이미 비활성이면 no-op (불필요한 stale hide 송신 억제).
        if !self.active.swap(false, Ordering::SeqCst) {
            return;
        }
        self.seq += 1;
        let msg = WireMsg {
            v: WIRE_VERSION,
            cmd: "hide".to_string(),
            pid: std::process::id(),
            seq: self.seq,
            first: None,
            flash: None,
            owner_hwnd: None,
            render: None,
            evt: None,
            row: None,
            col: None,
            dir: None,
            index: None,
            toast: None,
        };
        dbg_log(&format!(
            "popup_ipc: send hide seq={} active:true→false",
            self.seq
        ));
        match self.tx.try_send(Cmd::Hide { msg }) {
            Ok(()) => {}
            Err(TrySendError::Full(_)) => {
                dbg_log(&format!(
                    "popup_ipc: queue full, dropped cmd=hide seq={}",
                    self.seq
                ));
            }
            Err(TrySendError::Disconnected(_)) => {
                dbg_log(&format!(
                    "popup_ipc: worker disconnected, dropped cmd=hide seq={}",
                    self.seq
                ));
            }
        }
    }
}

// ── 음성(Windows) 송신 — 음성 미설치면 전부 no-op(파이프 트래픽 0) ──────────────

impl PopupClient {
    /// 음성 확장 프레임 1건을 worker 로 보낸다. **키 경로 비차단**: `try_send` 만, 가득 차면 폐기.
    /// 음성이 설치돼 있지 않으면 아무것도 하지 않는다(종전과 비트 단위 동일 동작).
    fn send_voice(&mut self, msg: voice_wire::VoiceMsg, tag: &str) {
        if !voice_installed() {
            return;
        }
        self.seq += 1;
        let frame = voice_wire::VoiceFrame::new(std::process::id(), self.seq, msg);
        dbg_log(&format!("popup_ipc: send voice cmd={tag} seq={}", self.seq));
        match self.tx.try_send(Cmd::Voice { frame }) {
            Ok(()) => {}
            Err(TrySendError::Full(_)) => {
                dbg_log(&format!("popup_ipc: queue full, dropped voice cmd={tag}"));
            }
            Err(TrySendError::Disconnected(_)) => {
                dbg_log(&format!("popup_ipc: worker disconnected, dropped voice cmd={tag}"));
            }
        }
    }

    /// 포커스 획득 — `hwnd`=최상위 창, `password`=비밀번호/PIN 칸 여부.
    pub fn send_focus(&mut self, hwnd: u64, password: bool, doc: u64) {
        self.send_voice(voice_wire::VoiceMsg::Focus { hwnd, password, doc }, "focus");
    }

    /// 포커스가 문서 없음으로 감.
    pub fn send_blur(&mut self) {
        self.send_voice(voice_wire::VoiceMsg::Blur { ime_off: false, ime_on: false }, "blur");
    }

    /// 입력기 전환 — `ime_off`: 전경인 채로 UNIM 이 비활성화됨, 아니면 문서 없는 전경 창에서 다시 활성화됨.
    pub fn send_ime_switch(&mut self, ime_off: bool) {
        let msg = voice_wire::VoiceMsg::Blur { ime_off, ime_on: !ime_off };
        self.send_voice(msg, "blur");
    }

    /// `commit_text` 처리 결과. 성공이면 `reason` 은 빈 문자열.
    pub fn send_commit_ack(&mut self, id: u64, committed: bool, reason: &str) {
        self.send_voice(
            voice_wire::VoiceMsg::CommitAck { id, committed, reason: reason.to_string() },
            "commit_ack",
        );
    }

    /// 듣는 중 Esc(`take_voice_stop`).
    pub fn send_voice_stop(&mut self) {
        self.send_voice(voice_wire::VoiceMsg::VoiceStop, "voice_stop");
    }

    /// 듣는 중 본문·커서 키(`take_voice_interrupt`).
    pub fn send_voice_interrupt(&mut self) {
        self.send_voice(voice_wire::VoiceMsg::VoiceInterrupt, "voice_interrupt");
    }
}

/// 음성 입력이 설치돼 있는가 — `HKLM\SOFTWARE\atit.org\UNIM\Voice\InstallDir`(64비트 보기)를
/// **프로세스당 한 번** 읽어 캐시한다(32비트 DLL 은 `RRF_SUBKEY_WOW6464KEY`). 거짓이면 이 모듈의 음성
/// 송신·수신과 TSF 의 음성 후크는 전부 꺼져 종전 동작과 같다.
pub fn voice_installed() -> bool {
    static CACHE: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *CACHE.get_or_init(|| {
        let installed = read_voice_install_dir().is_some_and(|d| !d.is_empty());
        dbg_log(&format!("voice: installed={installed} (HKLM Voice\\InstallDir, 프로세스당 1회)"));
        installed
    })
}

fn read_voice_install_dir() -> Option<String> {
    use windows::core::{HSTRING, PCWSTR};
    use windows::Win32::System::Registry::{
        RegGetValueW, HKEY_LOCAL_MACHINE, RRF_RT_REG_SZ, RRF_SUBKEY_WOW6464KEY,
    };
    unsafe {
        let subkey: HSTRING = "SOFTWARE\\atit.org\\UNIM\\Voice".into();
        let value: HSTRING = "InstallDir".into();
        let mut buf = [0u16; 520];
        let mut size: u32 = u32::try_from(buf.len() * std::mem::size_of::<u16>()).unwrap_or(u32::MAX);
        let rc = RegGetValueW(
            HKEY_LOCAL_MACHINE,
            PCWSTR(subkey.as_ptr()),
            PCWSTR(value.as_ptr()),
            RRF_RT_REG_SZ | RRF_SUBKEY_WOW6464KEY,
            None,
            Some(buf.as_mut_ptr().cast::<core::ffi::c_void>()),
            Some(&raw mut size),
        );
        if rc.is_err() {
            return None;
        }
        let nchars = (size as usize / std::mem::size_of::<u16>()).saturating_sub(1);
        Some(String::from_utf16_lossy(&buf[..nchars.min(buf.len())]))
    }
}

impl Default for PopupClient {
    fn default() -> Self {
        Self::new()
    }
}

/// 호스트 포그라운드 창 HWND (모니터 선정용). 비차단·즉시. 실패 시 0.
fn current_foreground_hwnd() -> u64 {
    unsafe {
        use windows::Win32::UI::WindowsAndMessaging::GetForegroundWindow;
        GetForegroundWindow().0 as u64
    }
}

// ════════════════════════════════════════════════════════════════════════════
// §6.3 worker 스레드 — 연결·전송 상태기계 (모든 파이프/프로세스 API 는 여기서만)
// ════════════════════════════════════════════════════════════════════════════

mod worker {
    use super::{voice_wire, dbg_log, Arc, WireMsg, RevChannel, AtomicBool, Ordering, pipe_server_in_my_session, Serialize, MAX_LINE_BYTES, PIPE_BASE_NAME, WIRE_VERSION, evt_kind, RevEvent, RevEnvelope, voice_installed, VoiceText, Cmd};
    use std::sync::mpsc::{Receiver, RecvTimeoutError};
    use std::time::{Duration, Instant};

    use crate::toast_bridge::{PendingToast, PENDING_TOAST_TTL};

    /// 보류 토스트가 있을 때 연결을 다시 시도하는 주기.
    const PENDING_RETRY_INTERVAL: Duration = Duration::from_millis(200);
    /// 음성 포커스 보유 중 연결 상태를 점검하는 주기.
    const VOICE_RETRY_INTERVAL: Duration = Duration::from_millis(1000);

    use windows::core::PCWSTR;
    use windows::Win32::Foundation::{
        CloseHandle, GetLastError, ERROR_FILE_NOT_FOUND, ERROR_IO_PENDING, ERROR_PIPE_BUSY,
        GENERIC_READ, GENERIC_WRITE, HANDLE,
    };
    use windows::Win32::Storage::FileSystem::{
        CreateFileW, ReadFile, WriteFile, FILE_FLAG_OVERLAPPED, FILE_SHARE_NONE, OPEN_EXISTING,
    };
    use windows::Win32::System::Pipes::WaitNamedPipeW;
    use windows::Win32::System::RemoteDesktop::ProcessIdToSessionId;
    use windows::Win32::System::IO::{GetOverlappedResult, OVERLAPPED};
    use windows::Win32::System::Threading::{CreateEventW, WaitForSingleObject, INFINITE};

    // ════════════════════════════════════════════════════════════════════════
    // B4-2 OVERLAPPED I/O 헬퍼 — 같은 DUPLEX 핸들에서 read/write 직렬화 데드락 회피.
    //
    // 동기 핸들은 OS 가 한 핸들의 모든 I/O 를 직렬화한다. reader 서브스레드의 블로킹
    // ReadFile 진행 중이면 worker 의 WriteFile(render) 이 그 read 완료까지 막혀 팝업이
    // 다시 뜨지 않는다. FILE_FLAG_OVERLAPPED 로 열고 각 I/O 를 자체 이벤트가 달린
    // OVERLAPPED 로 수행하면 read 와 write 가 동시 진행되어 서로를 막지 않는다.
    //
    // panic=abort 이므로 어떤 실패도 Err 로 환원해 호출부가 dbg_log 후 graceful 처리.
    // ════════════════════════════════════════════════════════════════════════

    /// 자동 리셋 이벤트를 소유. Drop 시 이벤트 핸들을 닫는다. I/O 호출마다 1개 생성
    /// (저빈도 IPC라 오버헤드 무시 가능).
    struct OvlEvent {
        event: HANDLE,
    }

    impl OvlEvent {
        /// 자동 리셋·초기 비신호 이벤트 생성. 실패 시 None.
        fn new() -> Option<Self> {
            let event = unsafe { CreateEventW(None, false, false, PCWSTR::null()) };
            match event {
                Ok(h) if !h.is_invalid() => Some(Self { event: h }),
                _ => {
                    dbg_log(&format!(
                        "popup_ipc: CreateEventW failed GetLastError={}",
                        unsafe { GetLastError() }.0
                    ));
                    None
                }
            }
        }
    }

    impl Drop for OvlEvent {
        fn drop(&mut self) {
            unsafe {
                let _ = CloseHandle(self.event);
            }
        }
    }

    /// overlapped `WriteFile` 을 동기처럼 수행. 전송 바이트 수 반환. 실패 시 Err.
    fn overlapped_write(handle: HANDLE, bytes: &[u8]) -> Result<u32, ()> {
        let ovl_ev = OvlEvent::new().ok_or(())?;
        let mut ovl = OVERLAPPED {
            hEvent: ovl_ev.event,
            ..Default::default()
        };
        let mut written: u32 = 0;
        let r = unsafe { WriteFile(handle, Some(bytes), Some(&raw mut written), Some(&raw mut ovl)) };
        if r.is_err() {
            let e = unsafe { GetLastError() };
            if e != ERROR_IO_PENDING {
                return Err(());
            }
            unsafe {
                WaitForSingleObject(ovl_ev.event, INFINITE);
            }
            let mut transferred: u32 = 0;
            let gr = unsafe { GetOverlappedResult(handle, &raw const ovl, &raw mut transferred, false) };
            if gr.is_err() {
                return Err(());
            }
            written = transferred;
        }
        Ok(written)
    }

    /// overlapped `ReadFile` 을 동기처럼 수행. 읽은 바이트 수 반환. 0 바이트/실패는 Err.
    /// `stop`(수동 리셋 이벤트)이 신호되면 걸린 읽기를 취소하고 Err — close 가 `ReadFile`
    /// 직전에 와서 `CancelIoEx` 가 취소할 것이 없었더라도, 신호가 남아 있어 영영 막히지 않는다.
    fn overlapped_read(handle: HANDLE, stop: HANDLE, buf: &mut [u8]) -> Result<u32, ()> {
        let ovl_ev = OvlEvent::new().ok_or(())?;
        let mut ovl = OVERLAPPED {
            hEvent: ovl_ev.event,
            ..Default::default()
        };
        let mut read: u32 = 0;
        let r = unsafe { ReadFile(handle, Some(buf), Some(&raw mut read), Some(&raw mut ovl)) };
        if r.is_err() {
            let e = unsafe { GetLastError() };
            if e != ERROR_IO_PENDING {
                return Err(());
            }
            if stop.is_invalid() {
                unsafe {
                    WaitForSingleObject(ovl_ev.event, INFINITE);
                }
            } else {
                let w = unsafe {
                    windows::Win32::System::Threading::WaitForMultipleObjects(
                        &[ovl_ev.event, stop],
                        false,
                        INFINITE,
                    )
                };
                if w.0 != 0 {
                    // stop(또는 대기 실패): 이 읽기를 취소하고 끝날 때까지 기다린 뒤 나간다 —
                    // 버퍼·OVERLAPPED 가 스택에 있으므로 완료 전에 반환하면 안 된다.
                    unsafe {
                        let _ = windows::Win32::System::IO::CancelIoEx(handle, Some(&raw const ovl));
                        let mut n: u32 = 0;
                        let _ = GetOverlappedResult(handle, &raw const ovl, &raw mut n, true);
                    }
                    return Err(());
                }
            }
            let mut transferred: u32 = 0;
            let gr = unsafe { GetOverlappedResult(handle, &raw const ovl, &raw mut transferred, false) };
            if gr.is_err() {
                return Err(());
            }
            read = transferred;
        }
        if read == 0 {
            return Err(());
        }
        Ok(read)
    }

    /// 파이프 핸들 소유자. worker 와 reader 가 Arc 로 나눠 쥐고, 마지막이 놓을 때 닫는다.
    /// `.1` 은 reader 정지 신호(수동 리셋 이벤트, 만들지 못했으면 무효 핸들).
    struct OwnedPipe(HANDLE, HANDLE);

    impl OwnedPipe {
        fn new(pipe: HANDLE) -> Self {
            let stop = unsafe { CreateEventW(None, true, false, PCWSTR::null()) }.unwrap_or_default();
            Self(pipe, stop)
        }
    }

    // SAFETY: 커널 핸들 값일 뿐이며, 닫기는 Drop 한 곳에서만 한다.
    unsafe impl Send for OwnedPipe {}
    unsafe impl Sync for OwnedPipe {}

    impl Drop for OwnedPipe {
        fn drop(&mut self) {
            unsafe {
                let _ = CloseHandle(self.0);
                if !self.1.is_invalid() {
                    let _ = CloseHandle(self.1);
                }
            }
            dbg_log("popup_ipc: pipe handle closed (last owner)");
        }
    }

    /// worker 의 영속 연결 상태.
    struct PipeConn {
        handle: Option<Arc<OwnedPipe>>,
        pipe_name_w: Vec<u16>,
        /// 마지막 render `WireMsg` 캐시 — 재연결 성공 시 active 면 재전송.
        last_render: Option<WireMsg>,
        /// 마지막 spawn 시도 시각 (5초 rate-limit).
        last_spawn: Option<Instant>,
        /// 역채널 마샬링 큐 (reader 서브스레드가 push).
        rev: Arc<RevChannel>,
        /// 현재 연결에 대한 reader 서브스레드 세대 토큰. close 시 증가해 옛 reader
        /// 가 push 못 하도록 무효화한다 (핸들 재사용 race 방지).
        reader_gen: Arc<std::sync::atomic::AtomicU64>,
        /// 마지막으로 보낸 음성 `focus` 프레임 — 재연결 때 다시 보내 허브가 포커스 주인을 알게 한다.
        /// `blur` 면 비운다. 음성 미설치면 항상 None.
        last_focus: Option<voice_wire::VoiceFrame>,
        /// reader 가 (세대 변경 없이) 종료했는지 — 허브가 죽은 연결. worker 틱이 보고 닫는다.
        dead: Arc<AtomicBool>,
    }

    impl PipeConn {
        fn new(rev: Arc<RevChannel>) -> Self {
            let name = pipe_name();
            dbg_log(&format!("popup_ipc: worker pipe target = {name}"));
            let pipe_name_w: Vec<u16> = name.encode_utf16().chain(std::iter::once(0)).collect();
            Self {
                handle: None,
                pipe_name_w,
                last_render: None,
                last_spawn: None,
                rev,
                reader_gen: Arc::new(std::sync::atomic::AtomicU64::new(0)),
                last_focus: None,
                dead: Arc::new(AtomicBool::new(false)),
            }
        }

        fn close(&mut self) {
            if let Some(h) = self.handle.take() {
                // reader 세대 무효화 → 옛 reader 의 push/계속 read 차단.
                self.reader_gen.fetch_add(1, Ordering::SeqCst);
                unsafe {
                    // reader 정지 신호 — ReadFile 전이든 후든 reader 가 이 신호를 보고 나간다.
                    if !h.1.is_invalid() {
                        let _ = windows::Win32::System::Threading::SetEvent(h.1);
                    }
                    // 걸려 있는 ReadFile 을 깨운다. 핸들은 reader 도 Arc 로 쥐고 있어 그쪽이
                    // 끝날 때 닫힌다 — 닫힌 번호가 재사용돼 엉뚱한 핸들을 읽는 일이 없다.
                    let _ = windows::Win32::System::IO::CancelIoEx(h.0, None);
                }
                drop(h);
                dbg_log("popup_ipc: pipe handle closed");
            }
        }

        /// 파이프 핸들을 보장한다. 없으면 연결 시도(+필요 시 spawn). 실패 시 false.
        fn ensure(&mut self) -> bool {
            if self.handle.is_some() {
                return true;
            }
            // 1차 연결.
            if self.try_connect() {
                self.on_connected();
                return true;
            }
            // 연결 불가 → spawn 폴백(rate-limit) 후 대기·재시도 1회.
            super::spawn::maybe_spawn_renderer(&mut self.last_spawn);
            unsafe {
                // 300ms 까지 서버 인스턴스 가용 대기.
                let _ = WaitNamedPipeW(PCWSTR(self.pipe_name_w.as_ptr()), 300);
            }
            if self.try_connect() {
                self.on_connected();
                return true;
            }
            dbg_log("popup_ipc: ensure_pipe failed (renderer unreachable) — dropping");
            false
        }

        fn try_connect(&mut self) -> bool {
            unsafe {
                // 파이프는 이미 PIPE_ACCESS_DUPLEX → READ|WRITE 로 열어 역채널 ReadFile
                // 을 같은 연결에서 수행한다 (§11.G).
                match CreateFileW(
                    PCWSTR(self.pipe_name_w.as_ptr()),
                    GENERIC_READ.0 | GENERIC_WRITE.0,
                    FILE_SHARE_NONE,
                    None,
                    OPEN_EXISTING,
                    // B4-2: FILE_FLAG_OVERLAPPED 필수 — 같은 DUPLEX 핸들에서 worker 의
                    // WriteFile 과 reader 의 ReadFile 이 직렬화되어 데드락하는 것을 막는다.
                    // 동기 핸들이면 reader 의 블로킹 ReadFile 진행 중 do_write 의 WriteFile
                    // 이 read 완료까지 막혀 render 가 나가지 못해 팝업 재오픈 불가.
                    // SQOS: 서버가 이 클라이언트를 Identification 수준까지만 가장할 수 있게 한다.
                    FILE_FLAG_OVERLAPPED
                        | windows::Win32::Storage::FileSystem::SECURITY_SQOS_PRESENT
                        | windows::Win32::Storage::FileSystem::SECURITY_IDENTIFICATION,
                    None,
                ) {
                    Ok(h) if !pipe_server_in_my_session(h) => {
                        // 파이프 이름은 전역 이름공간이라 다른 세션(다른 사용자)이 먼저 만들어
                        // 둘 수 있다. 그런 서버에 글·포커스 정보를 보내지 않는다.
                        dbg_log("popup_ipc: pipe server is in another session — refusing");
                        let _ = CloseHandle(h);
                        false
                    }
                    Ok(h) => {
                        let pipe = Arc::new(OwnedPipe::new(h));
                        self.handle = Some(Arc::clone(&pipe));
                        self.dead.store(false, Ordering::SeqCst);
                        dbg_log("popup_ipc: connect success (duplex read|write)");
                        // 이 연결 전용 reader 서브스레드 기동 (역채널 ReadFile 블로킹).
                        self.spawn_reader(pipe);
                        true
                    }
                    Err(_) => {
                        let err = GetLastError();
                        let reason = if err == ERROR_FILE_NOT_FOUND {
                            "ERROR_FILE_NOT_FOUND (no server)"
                        } else if err == ERROR_PIPE_BUSY {
                            "ERROR_PIPE_BUSY"
                        } else {
                            "other"
                        };
                        dbg_log(&format!(
                            "popup_ipc: connect failed GetLastError={} ({reason})",
                            err.0
                        ));
                        false
                    }
                }
            }
        }

        /// 현재 연결 핸들에서 역방향 라인을 읽는 reader 서브스레드를 기동한다.
        ///
        /// 같은 DUPLEX 핸들에 worker 가 `WriteFile`, reader 가 `ReadFile` (방향 분리라 안전).
        /// `close()` 가 핸들을 `CloseHandle` 하면 `ReadFile` 이 에러로 풀려 reader 가 종료.
        /// `reader_gen` 으로 옛 reader 의 stale push 를 차단한다.
        fn spawn_reader(&self, pipe: Arc<OwnedPipe>) {
            let rev = Arc::clone(&self.rev);
            let gen_arc = Arc::clone(&self.reader_gen);
            let dead = Arc::clone(&self.dead);
            let my_gen = gen_arc.load(Ordering::SeqCst);
            let spawn_res = std::thread::Builder::new()
                .name("unim-popup-rev".to_string())
                .spawn(move || {
                    reader_loop(&pipe, &rev, &gen_arc, my_gen, &dead);
                });
            if spawn_res.is_err() {
                dbg_log("popup_ipc: reader thread spawn failed (reverse channel disabled)");
            }
        }

        /// 허브를 기동하지 않고 음성 프레임 1건을 쓴다 — 연결이 없거나 끊겼으면 떠 있는 허브에 한 번만
        /// 다시 잇는다. 캐시(`last_focus`·`last_render`) 재전송은 하지 않는다(닫힌 팝업이 되살아나지 않게).
        fn write_voice_no_spawn(&mut self, frame: &voice_wire::VoiceFrame) {
            let Ok(mut line) = serde_json::to_string(frame) else { return };
            line.push('\n');
            for attempt in 0..2 {
                if self.handle.is_none() && !self.try_connect() {
                    // 입력기를 바꾸면 여러 스레드가 한꺼번에 잇는다 — 허브가 다음 인스턴스를 만드는 사이(PIPE_BUSY)
                    // 잠깐 기다려 한 번 더. 허브가 없으면 WaitNamedPipeW 는 곧바로 실패한다(기동은 하지 않는다).
                    let ready =
                        unsafe { WaitNamedPipeW(PCWSTR(self.pipe_name_w.as_ptr()), 200) }.as_bool();
                    if !ready || !self.try_connect() {
                        break;
                    }
                }
                if self.do_write(line.as_bytes()) {
                    return;
                }
                if attempt == 0 {
                    self.close();
                }
            }
            dbg_log("popup_ipc: voice frame (no-spawn) not delivered — hub unreachable");
        }

        /// 연결 직후 캐시 재전송 (렌더러 재시작/크래시 복원).
        fn on_connected(&mut self) {
            if let Some(frame) = self.last_focus.clone() {
                dbg_log("popup_ipc: reconnect → resend last voice focus");
                self.write_msg(&frame);
            }
            if let Some(msg) = self.last_render.clone() {
                dbg_log(&format!(
                    "popup_ipc: reconnect → resend cached render seq={}",
                    msg.seq
                ));
                self.write_msg(&msg);
            }
        }

        /// JSON + "\n" 쓰기. broken pipe 시 1회 재연결·재시도.
        ///
        /// 반환: `true` = 처리 끝(전송 성공 또는 영구 폐기 — 직렬화 실패·과대 라인),
        /// `false` = 렌더러에 연결·전송하지 못함(보류 후 재시도할 가치가 있다).
        fn write_msg<T: Serialize>(&mut self, msg: &T) -> bool {
            if !self.ensure() {
                return false;
            }
            let mut line = match serde_json::to_string(msg) {
                Ok(s) => s,
                Err(e) => {
                    dbg_log(&format!("popup_ipc: serialize failed: {e}"));
                    return true;
                }
            };
            line.push('\n');
            let bytes = line.as_bytes();
            if bytes.len() > MAX_LINE_BYTES {
                dbg_log(&format!(
                    "popup_ipc: line too large ({} > {}), dropping",
                    bytes.len(),
                    MAX_LINE_BYTES
                ));
                return true;
            }

            if self.do_write(bytes) {
                return true;
            }
            // 1회 재연결 재시도.
            self.close();
            if !self.ensure() {
                return false;
            }
            if !self.do_write(bytes) {
                dbg_log("popup_ipc: write retry failed, dropping");
                return false;
            }
            true
        }

        /// 토스트 1건 전송. 연결·전송에 실패하면(렌더러가 아직 기동 중) **1건만** 보류한다.
        /// 이미 수명(`PENDING_TOAST_TTL`)이 지난 토스트는 보류하지 않고 폐기한다.
        fn send_toast(
            &mut self,
            msg: WireMsg,
            queued_at: Instant,
            pending: &mut PendingToast<WireMsg>,
        ) {
            if self.write_msg(&msg) {
                // 연결이 살아 있으니 이전 보류분(있다면 더 오래된 것)은 최신 토스트가 대체한다.
                pending.clear();
                return;
            }
            let kind = msg.toast.as_ref().map_or("?", |t| t.kind.as_str()).to_string();
            if Instant::now().saturating_duration_since(queued_at) > PENDING_TOAST_TTL {
                dbg_log(&format!("popup_ipc: toast expired before connect — dropped kind={kind}"));
                return;
            }
            dbg_log(&format!(
                "popup_ipc: renderer not connected — toast held kind={kind} (ttl {}ms)",
                PENDING_TOAST_TTL.as_millis()
            ));
            pending.hold(msg, queued_at);
        }

        /// 보류 토스트를 전달해 본다. `try_connect=false` 면 이미 연결돼 있을 때만 시도한다
        /// (Render/Hide 처리 뒤 — 그 사이 연결됐을 수 있다). `true`(재시도 틱)면 연결을 새로 시도한다.
        /// 수명이 지났으면 조용히 폐기한다.
        fn flush_pending(&mut self, pending: &mut PendingToast<WireMsg>, try_connect: bool) {
            if !pending.is_pending() {
                return;
            }
            let now = Instant::now();
            if !pending.alive(now) {
                dbg_log("popup_ipc: pending toast expired — dropped");
                return;
            }
            if self.handle.is_none() && !try_connect {
                return;
            }
            if !self.ensure() {
                return;
            }
            if let Some(msg) = pending.take_fresh(Instant::now())
                && !self.write_msg(&msg) {
                    // 연결 직후 쓰기까지 실패한 드문 경우 — 토스트는 일회성 안내라 더 붙들지 않는다.
                    dbg_log("popup_ipc: pending toast write failed — dropped");
                }
        }

        /// 음성 프레임 1건 전송. `focus` 만 연결을 만든다(필요 시 허브 기동 폴백 포함). 입력기 전환
        /// 표시가 붙은 `blur`(`ime_off`·`ime_on`)는 문서에 한 번도 포커스가 간 적 없는 스레드에서도 와야
        /// 하므로 허브가 떠 있으면 연결한다(기동은 하지 않는다). 그 밖(`blur`·`commit_ack`·`voice_stop`·
        /// `voice_interrupt`)은 이미 연결돼 있을 때만 보낸다.
        /// 실패해도 보류·재시도하지 않는다(재연결 시 마지막 `focus` 만 다시 보낸다).
        fn send_voice(&mut self, frame: &voice_wire::VoiceFrame) {
            use voice_wire::VoiceMsg;
            match &frame.msg {
                VoiceMsg::Focus { .. } => {
                    self.last_focus = Some(frame.clone());
                    // ensure() 가 연결 직후 on_connected() 로 last_focus(=이 프레임)를 보내므로
                    // 여기서 또 쓰면 중복이다 — 새로 연결됐는지 보려고 연결 여부를 먼저 본다.
                    if self.handle.is_none() {
                        let _ = self.ensure();
                        return;
                    }
                    self.write_msg(&frame);
                }
                VoiceMsg::Blur { ime_off, ime_on } if *ime_off || *ime_on => {
                    self.last_focus = None;
                    self.write_voice_no_spawn(frame);
                }
                VoiceMsg::Blur { .. } => {
                    self.last_focus = None;
                    if self.handle.is_some() {
                        self.write_msg(&frame);
                    }
                }
                _ => {
                    if self.handle.is_some() {
                        self.write_msg(&frame);
                    }
                }
            }
        }

        /// 1초 틱 — 죽은 연결을 닫고, 연결이 없으면(스폰 없이) 다시 잇는다. 연결되면 마지막 focus 재전송.
        fn voice_tick(&mut self) {
            if self.last_focus.is_none() {
                return;
            }
            if self.dead.load(Ordering::SeqCst) {
                dbg_log("popup_ipc: voice reader ended (hub gone) → close");
                self.close();
            }
            if self.handle.is_none() && self.try_connect() {
                self.on_connected();
            }
        }

        /// 단일 overlapped `WriteFile`. 성공 true. 실패 시 close 하고 false.
        /// B4-2: overlapped 라 reader 의 `ReadFile` 진행 중에도 즉시 시작된다(직렬화 없음).
        fn do_write(&mut self, bytes: &[u8]) -> bool {
            let Some(h) = self.handle.as_ref().map(|p| p.0) else {
                return false;
            };
            if let Ok(written) = overlapped_write(h, bytes) {
                dbg_log(&format!("popup_ipc: wrote {written} bytes"));
                true
            } else {
                let err = unsafe { GetLastError() };
                dbg_log(&format!(
                    "popup_ipc: WriteFile failed GetLastError={}",
                    err.0
                ));
                self.close();
                false
            }
        }
    }

    /// `<base>.<session_id>` 파이프 이름.
    pub fn pipe_name() -> String {
        let mut sid: u32 = 0;
        let ok = unsafe { ProcessIdToSessionId(std::process::id(), &raw mut sid).is_ok() };
        if !ok {
            let err = unsafe { GetLastError() };
            dbg_log(&format!(
                "popup_ipc: ProcessIdToSessionId failed GetLastError={}, sid=0",
                err.0
            ));
        }
        format!("{PIPE_BASE_NAME}.{sid}")
    }

    /// 역채널 reader 서브스레드 본문 — DUPLEX 핸들에서 `\n` 종결 JSON 라인을 읽어
    /// `RevEnvelope` 로 마샬링한다 (렌더러 `reader_loop` 동형).
    ///
    /// `gen_arc`/`my_gen`: 핸들 close 시 worker 가 gen 을 증가시킨다. gen 이 바뀌면
    /// 이 reader 의 핸들은 더 이상 유효하지 않으므로 push 없이 종료한다.
    /// 어떤 실패도 panic 금지 — 로그 후 종료(타이핑 영향 0).
    fn reader_loop(
        pipe: &Arc<OwnedPipe>,
        rev: &Arc<RevChannel>,
        gen_arc: &Arc<std::sync::atomic::AtomicU64>,
        my_gen: u64,
        dead: &Arc<AtomicBool>,
    ) {
        reader_loop_inner(pipe.0, pipe.1, rev, gen_arc, my_gen);
        // 세대가 그대로인데 끝났다면 상대(허브)가 연결을 끊은 것 — worker 가 닫고 다시 잇게 알린다.
        if gen_arc.load(Ordering::SeqCst) == my_gen {
            dead.store(true, Ordering::SeqCst);
        }
    }

    fn reader_loop_inner(
        handle: HANDLE,
        stop: HANDLE,
        rev: &Arc<RevChannel>,
        gen_arc: &Arc<std::sync::atomic::AtomicU64>,
        my_gen: u64,
    ) {
        dbg_log(&format!("popup_rev: reader started gen={my_gen}"));
        let mut acc: Vec<u8> = Vec::with_capacity(256);
        let mut buf = [0u8; 1024];
        loop {
            // close 로 세대가 바뀌었으면 종료 (핸들 무효화됨).
            if gen_arc.load(Ordering::SeqCst) != my_gen {
                dbg_log("popup_rev: reader gen changed → stop");
                return;
            }
            // B4-2: overlapped read — worker 의 WriteFile(render) 을 막지 않는다.
            let Ok(read) = overlapped_read(handle, stop, &mut buf) else {
                let err = unsafe { GetLastError() };
                dbg_log(&format!(
                    "popup_rev: ReadFile end/err GetLastError={} → stop",
                    err.0
                ));
                return;
            };
            acc.extend_from_slice(&buf[..read as usize]);
            // 누적 버퍼 폭주 방지 (악성/깨진 스트림).
            if acc.len() > MAX_LINE_BYTES {
                dbg_log("popup_rev: reverse line too large, clearing buffer");
                acc.clear();
            }
            // 완성된 라인(\n 단위)들을 파싱.
            while let Some(pos) = acc.iter().position(|&b| b == b'\n') {
                let line: Vec<u8> = acc.drain(..=pos).collect();
                let line = &line[..line.len() - 1]; // '\n' 제거
                if line.is_empty() {
                    continue;
                }
                // gen 재확인 (긴 처리 중 close 났을 수 있음).
                if gen_arc.load(Ordering::SeqCst) != my_gen {
                    return;
                }
                match std::str::from_utf8(line) {
                    Ok(s) => parse_and_push(s.trim(), rev),
                    Err(_) => dbg_log("popup_rev: non-utf8 reverse line, skipped"),
                }
            }
        }
    }

    /// 역방향 JSON 라인을 파싱해 `RevEnvelope` 로 변환 후 채널에 push.
    fn parse_and_push(line: &str, rev: &Arc<RevChannel>) {
        let msg: WireMsg = match serde_json::from_str(line) {
            Ok(m) => m,
            Err(e) => {
                dbg_log(&format!("popup_rev: parse failed: {e}"));
                return;
            }
        };
        if msg.v != WIRE_VERSION {
            dbg_log(&format!("popup_rev: version mismatch v={} → ignore", msg.v));
            return;
        }
        if voice_wire::is_voice_cmd(&msg.cmd) {
            parse_voice_and_push(line, &msg.cmd, rev);
            return;
        }
        if msg.cmd != "evt" {
            dbg_log(&format!("popup_rev: non-evt cmd='{}' → ignore", msg.cmd));
            return;
        }
        let Some(ref evt) = msg.evt else {
            dbg_log("popup_rev: evt field missing → ignore");
            return;
        };
        let owner_hwnd = msg.owner_hwnd.unwrap_or(0);
        let event = match evt.as_str() {
            evt_kind::CELL_CLICK => RevEvent::CellClick {
                row: msg.row.unwrap_or(0),
                col: msg.col.unwrap_or(0),
            },
            evt_kind::PAGE_CLICK => RevEvent::PageClick {
                dir: msg.dir.unwrap_or(evt_kind::PAGE_DIR_NEXT),
            },
            evt_kind::TAB_CLICK => RevEvent::TabClick {
                index: msg.index.unwrap_or(0),
            },
            evt_kind::EXPAND_TOGGLE => RevEvent::ExpandToggle,
            evt_kind::OUTSIDE_CANCEL => RevEvent::OutsideCancel,
            other => {
                dbg_log(&format!("popup_rev: unknown evt='{other}' → ignore"));
                return;
            }
        };
        dbg_log(&format!(
            "popup_rev: recv evt='{}' owner_hwnd={:#x} seq={} → marshal",
            evt, owner_hwnd, msg.seq
        ));
        rev.push(RevEnvelope {
            owner_hwnd,
            seq: msg.seq,
            event,
        });
    }

    /// 허브→TSF 음성 프레임(`commit_text`·`voice_active`)을 `RevEvent` 로 마샬링한다.
    /// 음성 미설치면 무시한다. 받아쓴 글은 로그에 남기지 않는다(길이만).
    fn parse_voice_and_push(line: &str, cmd: &str, rev: &Arc<RevChannel>) {
        if !voice_installed() {
            dbg_log(&format!("popup_rev: voice cmd='{cmd}' but voice not installed → ignore"));
            return;
        }
        let frame: voice_wire::VoiceFrame = match serde_json::from_str(line) {
            Ok(f) => f,
            Err(e) => {
                dbg_log(&format!("popup_rev: voice parse failed cmd='{cmd}': {e}"));
                return;
            }
        };
        let event = match frame.msg {
            voice_wire::VoiceMsg::CommitText { id, text } => {
                RevEvent::VoiceCommit { id, text: VoiceText(text) }
            }
            voice_wire::VoiceMsg::VoiceActive { active } => RevEvent::VoiceActive { active },
            _ => {
                dbg_log(&format!("popup_rev: voice cmd='{cmd}' not for TSF → ignore"));
                return;
            }
        };
        dbg_log(&format!("popup_rev: recv voice cmd='{cmd}' → marshal"));
        rev.push(RevEnvelope { owner_hwnd: 0, seq: frame.seq, event });
    }

    /// worker 메인 루프. 채널이 닫히면 종료.
    pub fn run(rx: &Receiver<Cmd>, active: &Arc<AtomicBool>, rev: Arc<RevChannel>) {
        dbg_log("popup_ipc: worker started");
        let mut conn = PipeConn::new(rev);
        // 렌더러 기동 중 도착한 첫 토스트 1건 보류 슬롯(§3.4). 보류 중에만 짧은 주기로 깨어난다.
        let mut pending: PendingToast<WireMsg> = PendingToast::default();
        loop {
            let cmd = if pending.is_pending() {
                match rx.recv_timeout(PENDING_RETRY_INTERVAL) {
                    Ok(c) => Some(c),
                    Err(RecvTimeoutError::Timeout) => None,
                    Err(RecvTimeoutError::Disconnected) => break,
                }
            } else if conn.last_focus.is_some() {
                // 음성 설치 + 포커스 보유 중: 허브가 늦게 떴거나 죽은 연결을 1초 틱으로 잇는다.
                match rx.recv_timeout(VOICE_RETRY_INTERVAL) {
                    Ok(c) => Some(c),
                    Err(RecvTimeoutError::Timeout) => None,
                    Err(RecvTimeoutError::Disconnected) => break,
                }
            } else {
                match rx.recv() {
                    Ok(c) => Some(c),
                    Err(_) => break,
                }
            };
            match cmd {
                Some(Cmd::Render { msg }) => {
                    conn.last_render = Some(msg.clone());
                    conn.write_msg(&msg);
                    conn.flush_pending(&mut pending, false);
                }
                Some(Cmd::Hide { msg }) => {
                    // hide 후 캐시 비움 — 재연결 시 안 떠 있던 팝업을 부활시키지 않도록.
                    let _ = &active;
                    conn.last_render = None;
                    conn.write_msg(&msg);
                    conn.flush_pending(&mut pending, false);
                }
                Some(Cmd::Toast { msg, queued_at }) => {
                    conn.send_toast(msg, queued_at, &mut pending);
                }
                Some(Cmd::Restart { msg }) => {
                    conn.write_msg(&msg);
                }
                Some(Cmd::Voice { frame }) => conn.send_voice(&frame),
                // 재시도 틱 — 보류 토스트가 있고 수명이 남았으면 연결을 다시 시도한다.
                None => {
                    conn.flush_pending(&mut pending, true);
                    conn.voice_tick();
                }
            }
        }
        conn.close();
        dbg_log("popup_ipc: worker stopped (channel closed)");
    }
}

// ════════════════════════════════════════════════════════════════════════════
// §6.4 on-demand spawn 폴백 (worker 스레드 전용)
// ════════════════════════════════════════════════════════════════════════════

mod spawn {
    use super::dbg_log;
    use std::time::{Duration, Instant};

    use windows::core::{HSTRING, PCWSTR, PWSTR};
    use windows::Win32::Foundation::{CloseHandle, GetLastError, ERROR_FILE_NOT_FOUND, HANDLE};
    use windows::Win32::Security::{GetTokenInformation, TokenIsAppContainer, TOKEN_QUERY};
    use windows::Win32::System::Pipes::WaitNamedPipeW;
    use windows::Win32::System::Registry::{
        RegGetValueW, HKEY_LOCAL_MACHINE, RRF_RT_REG_SZ,
    };
    use windows::Win32::System::Threading::{
        CreateProcessW, GetCurrentProcess, OpenProcessToken, CREATE_NO_WINDOW,
        DETACHED_PROCESS, PROCESS_INFORMATION, STARTUPINFOW,
    };

    const RENDERER_EXE: &str = "unim-popup-win.exe";
    const SPAWN_RATE_LIMIT: Duration = Duration::from_secs(5);

    /// 렌더러 spawn 시도(폴백). rate-limit·AppContainer 가드 적용.
    pub fn maybe_spawn_renderer(last_spawn: &mut Option<Instant>) {
        // (1) AppContainer 면 spawn 불가 환경 — 생략, Run 키 인스턴스에 의존.
        if is_app_container() {
            dbg_log("popup_ipc: AppContainer detected, spawn skipped (rely on Run-key instance)");
            return;
        }
        // (4) rate-limit: 마지막 시도 후 5초 이내 재시도 금지.
        if let Some(prev) = *last_spawn
            && prev.elapsed() < SPAWN_RATE_LIMIT {
                dbg_log("popup_ipc: spawn rate-limited (<5s since last attempt)");
                return;
            }
        *last_spawn = Some(Instant::now());

        // (2) exe 탐색: ① DLL 모듈 디렉터리 ② HKLM InstallDir.
        let Some(exe) = find_renderer_exe() else {
            dbg_log("popup_ipc: renderer exe not found (module dir / HKLM InstallDir)");
            return;
        };
        dbg_log(&format!("popup_ipc: spawning renderer: {exe}"));
        spawn_detached(&exe, "");
    }

    /// 도는 렌더러를 끝내고 이어받을 새 렌더러를 띄운다.
    pub fn spawn_restart() -> bool {
        find_renderer_exe().is_some_and(|exe| spawn_detached(&exe, " --restart"))
    }

    /// 렌더러의 파이프가 있는지. 기다리지 않는다(빈 자리가 없어도 「있음」이다).
    pub fn renderer_is_running() -> bool {
        let name = HSTRING::from(super::worker::pipe_name());
        // SAFETY: name 은 널로 끝나고 호출 동안 살아 있다.
        unsafe { WaitNamedPipeW(&name, 1).as_bool() || GetLastError() != ERROR_FILE_NOT_FOUND }
    }

    /// 현재 프로세스 토큰이 `AppContainer` 인지.
    pub fn is_app_container() -> bool {
        unsafe {
            let mut token = HANDLE::default();
            if OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &raw mut token).is_err() {
                dbg_log(&format!(
                    "popup_ipc: OpenProcessToken failed GetLastError={}",
                    GetLastError().0
                ));
                return false;
            }
            let mut is_ac: u32 = 0;
            let mut ret_len: u32 = 0;
            let ok = GetTokenInformation(
                token,
                TokenIsAppContainer,
                Some((&raw mut is_ac).cast::<core::ffi::c_void>()),
                unim_num::size_u32::<u32>(),
                &raw mut ret_len,
            )
            .is_ok();
            let _ = CloseHandle(token);
            if !ok {
                dbg_log(&format!(
                    "popup_ipc: GetTokenInformation(TokenIsAppContainer) failed GetLastError={}",
                    GetLastError().0
                ));
                return false;
            }
            is_ac != 0
        }
    }

    /// 렌더러 exe 경로 탐색: ① DLL 모듈 디렉터리 ② HKLM\SOFTWARE\atit.org\UNIM\InstallDir.
    fn find_renderer_exe() -> Option<String> {
        // ① DLL 모듈 경로 기준.
        if let Some(dir) = dll_module_dir() {
            let cand = std::path::Path::new(&dir).join(RENDERER_EXE);
            if cand.exists() {
                return Some(cand.to_string_lossy().into_owned());
            }
            dbg_log(&format!(
                "popup_ipc: renderer not in module dir ({})",
                cand.display()
            ));
        }
        // ② HKLM InstallDir.
        if let Some(dir) = hklm_install_dir() {
            let cand = std::path::Path::new(&dir).join(RENDERER_EXE);
            if cand.exists() {
                return Some(cand.to_string_lossy().into_owned());
            }
            dbg_log(&format!(
                "popup_ipc: renderer not in HKLM InstallDir ({})",
                cand.display()
            ));
        }
        None
    }

    /// DLL 모듈 파일이 위치한 디렉터리.
    fn dll_module_dir() -> Option<String> {
        unsafe {
            let hmodule = crate::dll_instance();
            let mut buf = [0u16; 260];
            let len = windows::Win32::System::LibraryLoader::GetModuleFileNameW(
                Some(hmodule),
                &mut buf,
            );
            if len == 0 {
                dbg_log(&format!(
                    "popup_ipc: GetModuleFileNameW failed GetLastError={}",
                    GetLastError().0
                ));
                return None;
            }
            let path = String::from_utf16_lossy(&buf[..len as usize]);
            std::path::Path::new(&path)
                .parent()
                .map(|p| p.to_string_lossy().into_owned())
        }
    }

    /// HKLM\SOFTWARE\atit.org\UNIM\InstallDir 문자열 값.
    fn hklm_install_dir() -> Option<String> {
        unsafe {
            let subkey: HSTRING = "SOFTWARE\\atit.org\\UNIM".into();
            let value: HSTRING = "InstallDir".into();
            let mut buf = [0u16; 520];
            let mut size: u32 = u32::try_from(buf.len() * std::mem::size_of::<u16>()).unwrap_or(u32::MAX);
            let rc = RegGetValueW(
                HKEY_LOCAL_MACHINE,
                PCWSTR(subkey.as_ptr()),
                PCWSTR(value.as_ptr()),
                RRF_RT_REG_SZ,
                None,
                Some(buf.as_mut_ptr().cast::<core::ffi::c_void>()),
                Some(&raw mut size),
            );
            if rc.is_err() {
                dbg_log(&format!("popup_ipc: HKLM InstallDir read failed rc={}", rc.0));
                return None;
            }
            // size 는 바이트 수 (NUL 포함). u16 길이로 환산하고 NUL 제거.
            let nchars = (size as usize / std::mem::size_of::<u16>()).saturating_sub(1);
            Some(String::from_utf16_lossy(&buf[..nchars]))
        }
    }

    /// `CREATE_NO_WINDOW` | `DETACHED_PROCESS`, 상속 핸들 없음으로 분리 기동.
    fn spawn_detached(exe: &str, args: &str) -> bool {
        unsafe {
            let mut cmdline: Vec<u16> = format!("\"{exe}\"{args}")
                .encode_utf16()
                .chain(std::iter::once(0))
                .collect();
            let si = STARTUPINFOW {
                cb: unim_num::size_u32::<STARTUPINFOW>(),
                ..Default::default()
            };
            let mut pi = PROCESS_INFORMATION::default();
            let r = CreateProcessW(
                PCWSTR::null(),
                Some(PWSTR(cmdline.as_mut_ptr())),
                None,
                None,
                false,
                CREATE_NO_WINDOW | DETACHED_PROCESS,
                None,
                PCWSTR::null(),
                &raw const si,
                &raw mut pi,
            );
            match r {
                Ok(()) => {
                    dbg_log("popup_ipc: CreateProcessW success (renderer spawned)");
                    // 핸들은 즉시 닫음 — 분리 프로세스, 추적 불필요.
                    let _ = CloseHandle(pi.hProcess);
                    let _ = CloseHandle(pi.hThread);
                }
                Err(_) => {
                    dbg_log(&format!(
                        "popup_ipc: CreateProcessW failed GetLastError={}",
                        GetLastError().0
                    ));
                }
            }
            r.is_ok()
        }
    }
}

/// worker 스레드 진입점 — 실제 파이프 IPC 상태기계.
fn worker_loop(
    rx: &std::sync::mpsc::Receiver<Cmd>,
    active: &Arc<AtomicBool>,
    rev: Arc<RevChannel>,
) {
    worker::run(rx, active, rev);
}

/// 연결한 파이프의 서버 프로세스가 이 프로세스와 같은 로그온 세션에 있는가.
/// `\\.\pipe\` 는 세션을 가리지 않는 전역 이름공간이라, 다른 사용자가 같은 이름으로
/// 먼저 서버를 열어 두는 사칭을 이 검사로 막는다.
#[cfg(windows)]
fn pipe_server_in_my_session(h: windows::Win32::Foundation::HANDLE) -> bool {
    use windows::Win32::System::Pipes::GetNamedPipeServerSessionId;
    use windows::Win32::System::RemoteDesktop::ProcessIdToSessionId;
    let mut server = 0u32;
    let mut mine = 0u32;
    unsafe {
        GetNamedPipeServerSessionId(h, &raw mut server).is_ok()
            && ProcessIdToSessionId(std::process::id(), &raw mut mine).is_ok()
            && server == mine
    }
}

// ════════════════════════════════════════════════════════════════════════════
// §10.1 to_render_state 단위 테스트
// ════════════════════════════════════════════════════════════════════════════

#[cfg(test)]
mod tests {
    use super::*;
    use super::cell_flags::*;
    use unim::popup::PopupState;

    /// 평탄화된 column-major cells 에서 (row, col) 셀 조회.
    fn cell_at(rs: &RenderState, row: u32, col: u32) -> &WireCell {
        &rs.cells[(col * rs.rows + row) as usize]
    }

    #[test]
    fn special_20_items_column_major() {
        // special 20개 → rows=9, cols=3 (rows 고정 정책).
        let state = PopupState::new_special(
            "ㄱ",
            (0..20).map(|i| format!("S{i}")).collect(),
            "QWERTYUIO",
        );
        let rs = to_render_state(&state.view_model(""));

        assert_eq!(rs.kind, 1, "special kind == 1");
        assert_eq!(rs.rows, 9);
        assert_eq!(rs.cols, 3);
        assert_eq!(rs.cells.len(), 27, "rows*cols = 9*3");

        // column-major: cells[9] = col1 row0 = items[9] = "S9".
        assert_eq!(rs.cells[9].t, "S9");
        assert_eq!(cell_at(&rs, 0, 1).t, "S9");
        // (0,0) 선택 셀.
        assert_eq!(cell_at(&rs, 0, 0).t, "S0");
        assert!(cell_at(&rs, 0, 0).f & HAS_DATA != 0);
        assert!(cell_at(&rs, 0, 0).f & SELECTED != 0);
        // col=2 row=2 이상은 빈 셀 (idx 2*9+2=20 >= 20 → 데이터 없음).
        assert_eq!(cell_at(&rs, 2, 2).f, 0, "empty cell flags == 0");
        assert_eq!(cell_at(&rs, 2, 2).t, "");
        // special meaning 없음.
        assert_eq!(cell_at(&rs, 0, 0).m, "");
    }

    #[test]
    fn hanja_compact_empty_col_headers_and_meaning() {
        // 한자 compact 2후보 → col_headers 빈 배열, meaning 전달.
        let candidates = vec![
            ("韓".to_string(), "나라 한".to_string()),
            ("漢".to_string(), "한나라 한".to_string()),
        ];
        let state = PopupState::new_hanja("한", &candidates);
        let rs = to_render_state(&state.view_model(""));

        assert_eq!(rs.kind, 0, "hanja kind == 0");
        // compact: cols=1, col_headers 빈 배열.
        assert_eq!(rs.cols, 1);
        assert!(rs.col_headers.is_empty(), "hanja compact col_headers == []");
        // 2 후보 → rows=2.
        assert_eq!(rs.rows, 2);
        assert_eq!(rs.cells.len(), 2);
        // 첫 셀: 한자 + meaning.
        assert_eq!(cell_at(&rs, 0, 0).t, "韓");
        assert_eq!(cell_at(&rs, 0, 0).m, "나라 한");
        assert!(cell_at(&rs, 0, 0).f & HAS_DATA != 0);
        assert!(cell_at(&rs, 0, 0).f & SELECTED != 0);
        assert_eq!(cell_at(&rs, 1, 0).t, "漢");
        assert_eq!(cell_at(&rs, 1, 0).m, "한나라 한");
    }

    #[test]
    fn emoji_has_nine_tabs() {
        use unim::popup::EmojiCatMeta;
        // 이모지 9 카테고리 → tab_labels 9개.
        let categories: Vec<EmojiCatMeta> = (0..9)
            .map(|i| EmojiCatMeta {
                id: format!("cat{i}"),
                label_ko: format!("탭{i}"),
                label_en: format!("Tab{i}"),
                total: 10,
            })
            .collect();
        let items: Vec<String> = (0..20).map(|i| format!("E{i}")).collect();
        let state = PopupState::new_emoji(0, items, 20, "QWERTYUIO", categories, Vec::new());
        let rs = to_render_state(&state.view_model("ASDFGHJKL"));

        assert_eq!(rs.kind, 2, "emoji kind == 2");
        assert_eq!(rs.tab_labels.len(), 9, "emoji tab_labels == 9");
        assert_eq!(rs.active_tab_index, 0);
    }

    #[test]
    fn golden_json_line_stable() {
        // 골든 JSON 라인 — 사본 드리프트 검출 (양 크레이트 동일 문자열 박기).
        // 작은 결정적 케이스를 직렬화해 키 순서·필드명을 고정한다.
        let candidates = vec![("韓".to_string(), "나라 한".to_string())];
        let state = PopupState::new_hanja("한", &candidates);
        let rs = to_render_state(&state.view_model(""));
        let msg = WireMsg {
            v: WIRE_VERSION,
            cmd: "render".to_string(),
            pid: 1234,
            seq: 1,
            first: Some(true),
            flash: Some(false),
            owner_hwnd: Some(0),
            render: Some(rs),
            evt: None,
            row: None,
            col: None,
            dir: None,
            index: None,
            toast: None,
        };
        let line = serde_json::to_string(&msg).unwrap();
        // 한 줄(개행 없음) 보장.
        assert!(!line.contains('\n'), "wire line must not contain newline");
        // 핵심 필드 키가 직렬화에 존재.
        for key in [
            "\"v\":1",
            "\"cmd\":\"render\"",
            "\"first\":true",
            "\"flash\":false",
            "\"kind\":0",
            "\"target\":\"한\"",
            "\"韓\"",
            "\"나라 한\"",
        ] {
            assert!(line.contains(key), "golden line missing {key}: {line}");
        }
    }

    /// 사본 드리프트 검출 — unim-popup-win/src/protocol.rs 의
    /// `GOLDEN_RENDER_LINE` 과 **바이트 동일** 문자열을 양 크레이트에 박아,
    /// 한쪽 와이어 타입(필드명·순서·옵셔널 직렬화)이 바뀌면 roundtrip 이
    /// 깨지도록 한다(설계서 §10.1). 이 문자열을 수정할 때는 반드시 양쪽을
    /// 동시에 갱신할 것.
    const GOLDEN_RENDER_LINE: &str = r#"{"v":1,"cmd":"render","pid":4242,"seq":7,"first":true,"flash":false,"owner_hwnd":123456,"render":{"kind":1,"target":"ㄱ","header_text":"「ㄱ」 → 특수문자","footer_text":"1/3","show_footer":true,"rows":9,"cols":3,"sel_row":0,"sel_col":0,"current_page":0,"total_pages":3,"cells":[{"t":"S0","m":"","f":3}],"col_headers":[["Q",false],["W",false]],"row_headers":[["1.",true],["2.",false]],"expand_visible":false,"expand_text":"","tab_labels":[],"active_tab_index":0}}"#;

    #[test]
    fn golden_render_line_byte_equal_with_renderer() {
        // 렌더러(A) 사본과 동일 라인을 우리 와이어 타입으로 파싱→재직렬화하면
        // 바이트 동일이어야 한다(필드명·순서·skip_serializing_if 동기 보장).
        let parsed: WireMsg = serde_json::from_str(GOLDEN_RENDER_LINE)
            .expect("renderer golden line must parse with TSF wire types");
        let reser = serde_json::to_string(&parsed).unwrap();
        assert_eq!(
            reser, GOLDEN_RENDER_LINE,
            "wire serialization drifted from unim-popup-win/src/protocol.rs"
        );
    }

    // ── §11.D 역방향(렌더러 → TSF) 골든 라인 5종 ─────────────────────────────
    //
    // 양 크레이트(unim-tsf / unim-popup-win)에 **동일 문자열**을 박아 사본 드리프트를
    // 검출한다. 직렬화 키 순서 = WireMsg 필드 선언 순서:
    //   v,cmd,pid,seq,first,flash,owner_hwnd,render,evt,row,col,dir,index
    // 렌더러는 pid 를 0 으로 채워 보낸다(역방향은 pid 의미 없음 — 식별은 owner_hwnd+seq).
    const GOLDEN_REV_CELL_CLICK: &str =
        r#"{"v":1,"cmd":"evt","pid":0,"seq":7,"owner_hwnd":123456,"evt":"cell_click","row":2,"col":3}"#;
    const GOLDEN_REV_PAGE_CLICK: &str =
        r#"{"v":1,"cmd":"evt","pid":0,"seq":7,"owner_hwnd":123456,"evt":"page_click","dir":1}"#;
    const GOLDEN_REV_TAB_CLICK: &str =
        r#"{"v":1,"cmd":"evt","pid":0,"seq":7,"owner_hwnd":123456,"evt":"tab_click","index":4}"#;
    const GOLDEN_REV_EXPAND_TOGGLE: &str =
        r#"{"v":1,"cmd":"evt","pid":0,"seq":7,"owner_hwnd":123456,"evt":"expand_toggle"}"#;
    const GOLDEN_REV_OUTSIDE_CANCEL: &str =
        r#"{"v":1,"cmd":"evt","pid":0,"seq":7,"owner_hwnd":123456,"evt":"outside_cancel"}"#;

    /// 역방향 evt `WireMsg` 빌더 (테스트·검증 전용 — 렌더러 송신 형태 재현).
    fn rev_msg(evt: &str) -> WireMsg {
        WireMsg {
            v: WIRE_VERSION,
            cmd: "evt".to_string(),
            pid: 0,
            seq: 7,
            first: None,
            flash: None,
            owner_hwnd: Some(123_456),
            render: None,
            evt: Some(evt.to_string()),
            row: None,
            col: None,
            dir: None,
            index: None,
            toast: None,
        }
    }

    #[test]
    fn golden_rev_lines_byte_equal_with_renderer() {
        // 각 역골든 라인: 우리 타입으로 직접 구성 → to_string 이 바이트 동일.
        let mut cell = rev_msg(evt_kind::CELL_CLICK);
        cell.row = Some(2);
        cell.col = Some(3);
        assert_eq!(
            serde_json::to_string(&cell).unwrap(),
            GOLDEN_REV_CELL_CLICK,
            "cell_click reverse line drifted"
        );

        let mut page = rev_msg(evt_kind::PAGE_CLICK);
        page.dir = Some(evt_kind::PAGE_DIR_NEXT);
        assert_eq!(
            serde_json::to_string(&page).unwrap(),
            GOLDEN_REV_PAGE_CLICK,
            "page_click reverse line drifted"
        );

        let mut tab = rev_msg(evt_kind::TAB_CLICK);
        tab.index = Some(4);
        assert_eq!(
            serde_json::to_string(&tab).unwrap(),
            GOLDEN_REV_TAB_CLICK,
            "tab_click reverse line drifted"
        );

        let expand = rev_msg(evt_kind::EXPAND_TOGGLE);
        assert_eq!(
            serde_json::to_string(&expand).unwrap(),
            GOLDEN_REV_EXPAND_TOGGLE,
            "expand_toggle reverse line drifted"
        );

        let cancel = rev_msg(evt_kind::OUTSIDE_CANCEL);
        assert_eq!(
            serde_json::to_string(&cancel).unwrap(),
            GOLDEN_REV_OUTSIDE_CANCEL,
            "outside_cancel reverse line drifted"
        );
    }

    #[test]
    fn golden_rev_lines_roundtrip() {
        // 렌더러(A) 사본 라인을 파싱→재직렬화하면 바이트 동일이어야 한다.
        for line in [
            GOLDEN_REV_CELL_CLICK,
            GOLDEN_REV_PAGE_CLICK,
            GOLDEN_REV_TAB_CLICK,
            GOLDEN_REV_EXPAND_TOGGLE,
            GOLDEN_REV_OUTSIDE_CANCEL,
        ] {
            let parsed: WireMsg = serde_json::from_str(line)
                .unwrap_or_else(|e| panic!("reverse golden line must parse: {line} ({e})"));
            let reser = serde_json::to_string(&parsed).unwrap();
            assert_eq!(reser, line, "reverse wire serialization drifted: {line}");
        }
    }

    // ─── 상황 알림(토스트) 와이어 — unim-popup-win/src/protocol.rs 사본과 byte-equal 교차 ───
    // 같은 문자열을 렌더러 쪽 테스트(리눅스에서도 실행)에도 박아 사본 드리프트를 검출한다.
    const GOLDEN_TOAST_LINE: &str = r#"{"v":1,"cmd":"toast","pid":4242,"seq":9,"owner_hwnd":123456,"toast":{"kind":"atf_corrected_forward","key_hash":1234567890123,"title":"UNIM","body":"자동 교정했어요","duration_ms":2000,"corner":"bottom_right","flags":0}}"#;

    fn toast_msg() -> WireMsg {
        WireMsg {
            v: WIRE_VERSION,
            cmd: "toast".to_string(),
            pid: 4242,
            seq: 9,
            first: None,
            flash: None,
            owner_hwnd: Some(123_456),
            render: None,
            evt: None,
            row: None,
            col: None,
            dir: None,
            index: None,
            toast: Some(ToastPayload {
                kind: "atf_corrected_forward".to_string(),
                key_hash: 1_234_567_890_123,
                title: "UNIM".to_string(),
                body: "자동 교정했어요".to_string(),
                duration_ms: 2000,
                corner: "bottom_right".to_string(),
                flags: 0,
            }),
        }
    }

    #[test]
    fn golden_toast_line_byte_equal_with_renderer() {
        let line = serde_json::to_string(&toast_msg()).unwrap();
        assert_eq!(line, GOLDEN_TOAST_LINE, "toast wire serialization drifted");
        assert!(!line.contains('\n'));
        let parsed: WireMsg = serde_json::from_str(GOLDEN_TOAST_LINE).unwrap();
        assert_eq!(serde_json::to_string(&parsed).unwrap(), GOLDEN_TOAST_LINE);
    }

    #[test]
    fn toast_keeps_wire_version_and_old_lines_unchanged() {
        // WIRE_VERSION 을 올리면 구 렌더러가 메시지를 통째로 버린다 — 1 고정.
        assert_eq!(WIRE_VERSION, 1);
        // 정방향 render 골든 라인은 toast 필드(None)로 바이트가 바뀌지 않는다.
        let parsed: WireMsg = serde_json::from_str(GOLDEN_RENDER_LINE).unwrap();
        assert!(parsed.toast.is_none());
        assert_eq!(serde_json::to_string(&parsed).unwrap(), GOLDEN_RENDER_LINE);
    }

    #[test]
    fn toast_payload_tolerates_missing_and_unknown_fields() {
        let p: ToastPayload =
            serde_json::from_str(r#"{"kind":"password_enter","future":1}"#).unwrap();
        assert_eq!(p.kind, "password_enter");
        assert_eq!((p.key_hash, p.duration_ms, p.flags), (0, 0, 0));
    }

    #[test]
    fn forward_golden_unaffected_by_reverse_fields() {
        // 정방향 골든 라인은 역방향 필드(전부 None)라 바이트 불변이어야 한다 (머지 게이트).
        let parsed: WireMsg = serde_json::from_str(GOLDEN_RENDER_LINE).unwrap();
        assert!(parsed.evt.is_none());
        assert!(parsed.row.is_none());
        assert!(parsed.col.is_none());
        assert!(parsed.dir.is_none());
        assert!(parsed.index.is_none());
        let reser = serde_json::to_string(&parsed).unwrap();
        assert_eq!(
            reser, GOLDEN_RENDER_LINE,
            "reverse fields must not appear in forward serialization"
        );
    }
}
