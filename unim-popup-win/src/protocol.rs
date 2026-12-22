//! popup IPC wire 타입 — docs/dev/windows/popup-renderer-design.md §3 동결.
//! unim-tsf/src/popup_ipc.rs 와 unim-popup-win/src/protocol.rs 양쪽에 동일 정의.
//! 필드 추가는 반드시 #[serde(default)] (하위호환) + 설계서 갱신 + v 유지.
use serde::{Deserialize, Serialize};

pub const WIRE_VERSION: u32 = 1;
pub const PIPE_BASE_NAME: &str = r"\\.\pipe\unim-popup-win"; // + "." + session_id
pub const PIPE_SDDL: &str = "D:(A;;GRGW;;;WD)(A;;GRGW;;;AC)S:(ML;;NW;;;LW)";
pub const MAX_LINE_BYTES: usize = 1024 * 1024;
pub const FLASH_MS: u32 = 140;

pub mod cell_flags {
    pub const HAS_DATA: u32 = 0x01;
    pub const SELECTED: u32 = 0x02;
    pub const COL_HIGHLIGHT: u32 = 0x04;
    pub const ROW_HIGHLIGHT: u32 = 0x08;
    pub const BOOKMARKED: u32 = 0x10;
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

/// 역방향(렌더러→TSF) 이벤트 서브타입 상수 — 설계서 §11.D 동결. 양 크레이트 동일.
pub mod evt_kind {
    pub const CELL_CLICK: &str = "cell_click";
    pub const PAGE_CLICK: &str = "page_click";
    pub const TAB_CLICK: &str = "tab_click";
    pub const EXPAND_TOGGLE: &str = "expand_toggle";
    pub const OUTSIDE_CANCEL: &str = "outside_cancel";
    pub const PAGE_DIR_PREV: u32 = 0;
    pub const PAGE_DIR_NEXT: u32 = 1;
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
    /// 필드 추가 시 반드시 unim-tsf/src/popup_ipc.rs 사본과 동일하게 유지.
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
    /// 정방향 "render" | "hide" | "ping" | "shutdown" / 역방향 "evt"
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
    // ─── 역방향(렌더러→TSF) 필드 — 설계서 §11.D 동결. 전부 옵셔널이라 정방향 무영향
    //     (skip_serializing_if=Option::is_none → 정방향 골든 라인 바이트 불변). ───
    /// "`cell_click"|"page_click"|"tab_click"|"expand_toggle"|"outside_cancel`"
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub evt: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub row: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub col: Option<u32>,
    /// 0=Prev, 1=Next
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dir: Option<u32>,
    /// tab index
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub index: Option<u32>,
    /// 상황 알림 페이로드(`cmd="toast"`, 정방향). 필드 순서 동결 — 맨 끝에 추가.
    /// `skip_serializing_if` → 비 toast 메시지의 직렬화 바이트 불변.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub toast: Option<ToastPayload>,
}

/// 렌더러가 히트테스트로 산출한 역이벤트(렌더러→TSF). `WireMsg` 직렬화 직전 형태.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RevEvent {
    CellClick { row: u32, col: u32 },
    PageClick { dir: u32 },
    TabClick { index: u32 },
    ExpandToggle,
    OutsideCancel,
}

impl RevEvent {
    /// 역방향 envelope `WireMsg` 로 변환. pid=0(역방향은 식별을 `owner_hwnd+seq` 로),
    /// seq=마지막 수신 render 의 seq echo, `owner_hwnd`=대상 호스트 HWND.
    pub fn to_wire(&self, owner_hwnd: u64, seq: u64) -> WireMsg {
        let mut m = WireMsg {
            v: WIRE_VERSION,
            cmd: "evt".to_string(),
            pid: 0,
            seq,
            first: None,
            flash: None,
            owner_hwnd: Some(owner_hwnd),
            render: None,
            evt: None,
            row: None,
            col: None,
            dir: None,
            index: None,
            toast: None,
        };
        match *self {
            RevEvent::CellClick { row, col } => {
                m.evt = Some(evt_kind::CELL_CLICK.to_string());
                m.row = Some(row);
                m.col = Some(col);
            }
            RevEvent::PageClick { dir } => {
                m.evt = Some(evt_kind::PAGE_CLICK.to_string());
                m.dir = Some(dir);
            }
            RevEvent::TabClick { index } => {
                m.evt = Some(evt_kind::TAB_CLICK.to_string());
                m.index = Some(index);
            }
            RevEvent::ExpandToggle => {
                m.evt = Some(evt_kind::EXPAND_TOGGLE.to_string());
            }
            RevEvent::OutsideCancel => {
                m.evt = Some(evt_kind::OUTSIDE_CANCEL.to_string());
            }
        }
        m
    }
}

impl RenderState {
    /// column-major 접근의 단일 진실 — 설계서 §5.4 "cells[col * rows + row] 만 사용".
    /// 범위 밖이면 None. row-major 환산(i/cols, i%cols)을 코드 어디에서도 쓰지 말 것.
    #[inline]
    pub fn cell_at(&self, row: u32, col: u32) -> Option<&WireCell> {
        if row >= self.rows || col >= self.cols {
            return None;
        }
        let idx = (col * self.rows + row) as usize;
        self.cells.get(idx)
    }

    /// 레이아웃 모드 판정 (동결): `col_headers` 가 비면 한자 compact 리스트.
    #[inline]
    pub fn is_compact(&self) -> bool {
        self.col_headers.is_empty()
    }
}

// ─── §10.1 자동 검증 (직렬화 골든 라인 + column-major 교차 검증) ────────────
#[cfg(test)]
mod tests {
    use super::*;

    /// 설계서 §3.2 예시 JSON 의 골든 라인. 동일 문자열을 unim-tsf 측 테스트에도
    /// 박아 사본 드리프트를 테스트 타임에 검출한다.
    const GOLDEN_RENDER_LINE: &str = r#"{"v":1,"cmd":"render","pid":4242,"seq":7,"first":true,"flash":false,"owner_hwnd":123456,"render":{"kind":1,"target":"ㄱ","header_text":"「ㄱ」 → 특수문자","footer_text":"1/3","show_footer":true,"rows":9,"cols":3,"sel_row":0,"sel_col":0,"current_page":0,"total_pages":3,"cells":[{"t":"S0","m":"","f":3}],"col_headers":[["Q",false],["W",false]],"row_headers":[["1.",true],["2.",false]],"expand_visible":false,"expand_text":"","tab_labels":[],"active_tab_index":0}}"#;

    fn golden_msg() -> WireMsg {
        WireMsg {
            v: 1,
            cmd: "render".into(),
            pid: 4242,
            seq: 7,
            first: Some(true),
            flash: Some(false),
            owner_hwnd: Some(123_456),
            render: Some(RenderState {
                kind: 1,
                target: "ㄱ".into(),
                header_text: "「ㄱ」 → 특수문자".into(),
                footer_text: "1/3".into(),
                show_footer: true,
                rows: 9,
                cols: 3,
                sel_row: 0,
                sel_col: 0,
                current_page: 0,
                total_pages: 3,
                cells: vec![WireCell {
                    t: "S0".into(),
                    m: String::new(),
                    f: cell_flags::HAS_DATA | cell_flags::SELECTED,
                }],
                col_headers: vec![("Q".into(), false), ("W".into(), false)],
                row_headers: vec![("1.".into(), true), ("2.".into(), false)],
                expand_visible: false,
                expand_text: String::new(),
                tab_labels: vec![],
                active_tab_index: 0,
                caret_rect: None,
            }),
            evt: None,
            row: None,
            col: None,
            dir: None,
            index: None,
            toast: None,
        }
    }

    #[test]
    fn golden_serialize_is_byte_equal() {
        let line = serde_json::to_string(&golden_msg()).unwrap();
        assert_eq!(line, GOLDEN_RENDER_LINE, "wire serialization drifted");
        // 라인에 개행이 없어야 한다 (한 줄 = 한 메시지 불변식).
        assert!(!line.contains('\n'));
    }

    #[test]
    fn golden_roundtrip() {
        let parsed: WireMsg = serde_json::from_str(GOLDEN_RENDER_LINE).unwrap();
        let reser = serde_json::to_string(&parsed).unwrap();
        assert_eq!(reser, GOLDEN_RENDER_LINE);
    }

    #[test]
    fn unknown_fields_ignored() {
        // 알 수 없는 필드는 무시되어야 한다 (하위호환 — §3.3 파싱 규약).
        let line = r#"{"v":1,"cmd":"hide","pid":1,"seq":2,"extra_field":99}"#;
        let parsed: WireMsg = serde_json::from_str(line).unwrap();
        assert_eq!(parsed.cmd, "hide");
        assert_eq!(parsed.pid, 1);
    }

    /// §10.1: 20개 아이템 rows=9/cols=3 케이스에서 column-major 교차 일치.
    /// `cell_at(0,1).t` == items[9] (`special_global_index` 와 동일 규칙).
    #[test]
    fn column_major_cross_check() {
        let rows: u32 = 9;
        let cols: u32 = 3;
        // 20개 아이템: S0..S19, 그 뒤 빈 셀로 27까지 채움 (column-major).
        let total = (rows * cols) as usize;
        let mut cells = Vec::with_capacity(total);
        // column-major 배치: cells[col*rows + row] = item(col*rows + row 의 보이는 순서)
        // popup_layout 의 special_global_index 와 동일하게, 평면 인덱스 == 아이템 번호.
        for idx in 0..total {
            if idx < 20 {
                cells.push(WireCell {
                    t: format!("S{idx}"),
                    m: String::new(),
                    f: cell_flags::HAS_DATA,
                });
            } else {
                cells.push(WireCell {
                    t: String::new(),
                    m: String::new(),
                    f: 0,
                });
            }
        }
        let rs = RenderState {
            kind: 1,
            target: "ㄱ".into(),
            header_text: String::new(),
            footer_text: String::new(),
            show_footer: false,
            rows,
            cols,
            sel_row: 0,
            sel_col: 0,
            current_page: 0,
            total_pages: 1,
            cells,
            col_headers: vec![("Q".into(), true); 9],
            row_headers: vec![("1.".into(), true); 9],
            expand_visible: false,
            expand_text: String::new(),
            tab_labels: vec![],
            active_tab_index: 0,
            caret_rect: None,
        };
        // col=1, row=0 → 평면 인덱스 1*9+0 = 9 → "S9".
        assert_eq!(rs.cell_at(0, 1).unwrap().t, "S9");
        // col=0, row=0 → 0 → "S0".
        assert_eq!(rs.cell_at(0, 0).unwrap().t, "S0");
        // col=2, row=1 → 2*9+1 = 19 → "S19" (마지막 데이터 셀).
        assert_eq!(rs.cell_at(1, 2).unwrap().t, "S19");
        // col=2, row=2 → 20 → 빈 셀.
        assert_eq!(rs.cell_at(2, 2).unwrap().t, "");
        assert_eq!(rs.cell_at(2, 2).unwrap().f, 0);
        // 범위 밖.
        assert!(rs.cell_at(9, 0).is_none());
        assert!(rs.cell_at(0, 3).is_none());
    }

    // ─── §11.D 역방향 골든 라인 5종 (byte-equal 교차 — unim-tsf 측 테스트와 동일 문자열) ───
    // 직렬화 키 순서 = WireMsg 필드 선언 순서:
    //   v,cmd,pid,seq,first,flash,owner_hwnd,render,evt,row,col,dir,index
    // 렌더러는 pid=0, seq=마지막 render seq echo, owner_hwnd=대상 호스트로 채운다.
    const REV_CELL_CLICK: &str = r#"{"v":1,"cmd":"evt","pid":0,"seq":7,"owner_hwnd":123456,"evt":"cell_click","row":2,"col":3}"#;
    const REV_PAGE_CLICK: &str = r#"{"v":1,"cmd":"evt","pid":0,"seq":7,"owner_hwnd":123456,"evt":"page_click","dir":1}"#;
    const REV_TAB_CLICK: &str = r#"{"v":1,"cmd":"evt","pid":0,"seq":7,"owner_hwnd":123456,"evt":"tab_click","index":4}"#;
    const REV_EXPAND_TOGGLE: &str = r#"{"v":1,"cmd":"evt","pid":0,"seq":7,"owner_hwnd":123456,"evt":"expand_toggle"}"#;
    const REV_OUTSIDE_CANCEL: &str = r#"{"v":1,"cmd":"evt","pid":0,"seq":7,"owner_hwnd":123456,"evt":"outside_cancel"}"#;

    #[test]
    fn reverse_golden_lines_byte_equal() {
        let cases: [(RevEvent, &str); 5] = [
            (RevEvent::CellClick { row: 2, col: 3 }, REV_CELL_CLICK),
            (
                RevEvent::PageClick { dir: evt_kind::PAGE_DIR_NEXT },
                REV_PAGE_CLICK,
            ),
            (RevEvent::TabClick { index: 4 }, REV_TAB_CLICK),
            (RevEvent::ExpandToggle, REV_EXPAND_TOGGLE),
            (RevEvent::OutsideCancel, REV_OUTSIDE_CANCEL),
        ];
        for (evt, golden) in cases {
            let line = serde_json::to_string(&evt.to_wire(123_456, 7)).unwrap();
            assert_eq!(&line, golden, "reverse wire serialization drifted: {evt:?}");
            assert!(!line.contains('\n'), "reverse line must be single-line");
        }
    }

    // ─── 상황 알림(토스트) 와이어 — NOTIFY_SPEC §3.4 (unim-tsf 사본과 byte-equal 교차) ───
    // 직렬화 키 순서 = WireMsg 필드 선언 순서(…,index,toast) · ToastPayload 선언 순서.
    const GOLDEN_TOAST_LINE: &str = r#"{"v":1,"cmd":"toast","pid":4242,"seq":9,"owner_hwnd":123456,"toast":{"kind":"atf_corrected_forward","key_hash":1234567890123,"title":"UNIM","body":"자동 교정했어요","duration_ms":2000,"corner":"bottom_right","flags":0}}"#;

    fn toast_msg() -> WireMsg {
        WireMsg {
            v: WIRE_VERSION,
            cmd: "toast".into(),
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
                kind: "atf_corrected_forward".into(),
                key_hash: 1_234_567_890_123,
                title: "UNIM".into(),
                body: "자동 교정했어요".into(),
                duration_ms: 2000,
                corner: "bottom_right".into(),
                flags: 0,
            }),
        }
    }

    #[test]
    fn toast_golden_serialize_is_byte_equal() {
        let line = serde_json::to_string(&toast_msg()).unwrap();
        assert_eq!(line, GOLDEN_TOAST_LINE, "toast wire serialization drifted");
        assert!(!line.contains('\n'));
    }

    #[test]
    fn toast_golden_roundtrip() {
        let parsed: WireMsg = serde_json::from_str(GOLDEN_TOAST_LINE).unwrap();
        assert_eq!(parsed.cmd, "toast");
        assert_eq!(parsed.toast, toast_msg().toast);
        assert_eq!(serde_json::to_string(&parsed).unwrap(), GOLDEN_TOAST_LINE);
    }

    /// `WIRE_VERSION` 을 올리면 구버전 쪽이 메시지를 통째로 버린다(`pipe_server` 불일치 규칙).
    #[test]
    fn wire_version_stays_one() {
        assert_eq!(WIRE_VERSION, 1);
        assert!(GOLDEN_TOAST_LINE.starts_with(r#"{"v":1,"#));
    }

    /// 구 렌더러 역호환: toast 필드가 없는 **옛 `WireMsg` 정의**가 toast 라인을 파싱하고
    /// (미지 필드 무시) `cmd="toast"` 를 그대로 보존한다 → 렌더러 `handle_msg` 의 미지 cmd
    /// 분기(로그 후 무시)로 간다. 옛 정의로 재직렬화하면 toast 키는 사라진다.
    #[test]
    fn legacy_renderer_tolerates_toast_line() {
        #[derive(Debug, Serialize, Deserialize)]
        struct LegacyWireMsg {
            v: u32,
            cmd: String,
            pid: u32,
            seq: u64,
            #[serde(default, skip_serializing_if = "Option::is_none")]
            first: Option<bool>,
            #[serde(default, skip_serializing_if = "Option::is_none")]
            flash: Option<bool>,
            #[serde(default, skip_serializing_if = "Option::is_none")]
            owner_hwnd: Option<u64>,
            #[serde(default, skip_serializing_if = "Option::is_none")]
            render: Option<RenderState>,
            #[serde(default, skip_serializing_if = "Option::is_none")]
            evt: Option<String>,
            #[serde(default, skip_serializing_if = "Option::is_none")]
            row: Option<u32>,
            #[serde(default, skip_serializing_if = "Option::is_none")]
            col: Option<u32>,
            #[serde(default, skip_serializing_if = "Option::is_none")]
            dir: Option<u32>,
            #[serde(default, skip_serializing_if = "Option::is_none")]
            index: Option<u32>,
        }
        let legacy: LegacyWireMsg = serde_json::from_str(GOLDEN_TOAST_LINE).unwrap();
        assert_eq!(legacy.cmd, "toast");
        assert_eq!(legacy.v, WIRE_VERSION);
        assert!(legacy.render.is_none());
        assert!(!serde_json::to_string(&legacy).unwrap().contains(r#""toast":{"#));
    }

    /// 신 렌더러 정방향 호환: 옛 라인(render/hide/ping/evt)은 `toast=None` 으로 파싱되고
    /// 재직렬화해도 `"toast"` 키가 나타나지 않는다(바이트 불변).
    #[test]
    fn new_renderer_parses_old_lines_without_toast() {
        for line in [
            GOLDEN_RENDER_LINE,
            REV_CELL_CLICK,
            REV_OUTSIDE_CANCEL,
            r#"{"v":1,"cmd":"hide","pid":1,"seq":2}"#,
            r#"{"v":1,"cmd":"ping","pid":1,"seq":0}"#,
        ] {
            let parsed: WireMsg = serde_json::from_str(line).unwrap();
            assert!(parsed.toast.is_none(), "{line}");
            assert_eq!(serde_json::to_string(&parsed).unwrap(), line);
        }
    }

    /// 누락 필드는 기본값(향후 필드 추가·구 송신자 대비), 미지 필드는 무시.
    #[test]
    fn toast_payload_missing_and_unknown_fields() {
        let p: ToastPayload =
            serde_json::from_str(r#"{"kind":"password_enter","future_field":[1,2]}"#).unwrap();
        assert_eq!(p.kind, "password_enter");
        assert_eq!(p.key_hash, 0);
        assert_eq!(p.duration_ms, 0);
        assert_eq!(p.corner, "");
        assert_eq!(p.flags, 0);
        assert!(p.title.is_empty() && p.body.is_empty());
    }

    // ─── 사본 드리프트 가드 — unim-tsf/src/popup_ipc.rs 와 텍스트 비교 ───
    // TSF 사본은 Windows 전용 모듈이라 Linux 에서 직접 컴파일·테스트할 수 없다. 와이어 정의가
    // 갈라지면 골든 테스트는 각자 통과해도 실제 통신이 깨지므로, 소스 텍스트로 교차 검증한다.

    const TSF_POPUP_IPC_SRC: &str = include_str!("../../unim-tsf/src/popup_ipc.rs");
    const THIS_SRC: &str = include_str!("protocol.rs");

    /// `header` 로 시작해 최상위 닫는 `}` 까지의 블록을 주석·공백 제거 후 한 줄로 정규화.
    fn normalized_block(src: &str, header: &str) -> String {
        let start = src
            .find(header)
            .unwrap_or_else(|| panic!("block not found: {header}"));
        let rest = &src[start..];
        let end = rest.find("\n}\n").expect("block end") + 3;
        rest[..end]
            .lines()
            .map(str::trim)
            .filter(|l| !l.starts_with("//") && !l.is_empty())
            .collect::<Vec<_>>()
            .join(" ")
    }

    /// `pub struct WireMsg` 의 필드 이름을 선언 순서대로.
    fn wire_msg_field_names(src: &str) -> Vec<String> {
        normalized_block(src, "pub struct WireMsg {")
            .split(" pub ")
            .skip(1)
            .map(|f| f.split(':').next().unwrap().trim().to_string())
            .collect()
    }

    #[test]
    fn toast_wire_types_match_tsf_copy() {
        for header in ["pub struct ToastPayload {", "pub mod toast_flags {"] {
            assert_eq!(
                normalized_block(THIS_SRC, header),
                normalized_block(TSF_POPUP_IPC_SRC, header),
                "{header} drifted between unim-popup-win/protocol.rs and unim-tsf/popup_ipc.rs"
            );
        }
        assert_eq!(
            wire_msg_field_names(THIS_SRC),
            wire_msg_field_names(TSF_POPUP_IPC_SRC),
            "WireMsg field set/order drifted"
        );
        assert_eq!(wire_msg_field_names(THIS_SRC).last().map(String::as_str), Some("toast"));
        // WIRE_VERSION 동일.
        assert!(TSF_POPUP_IPC_SRC.contains("pub const WIRE_VERSION: u32 = 1;"));
    }

    /// 역방향 필드 추가가 정방향 골든 라인을 깨지 않음을 한 번 더 못박는다
    /// (`skip_serializing_if=Option::is_none` → None 필드 직렬화 생략).
    #[test]
    fn forward_golden_unaffected_by_reverse_fields() {
        let line = serde_json::to_string(&golden_msg()).unwrap();
        assert_eq!(line, GOLDEN_RENDER_LINE);
        assert!(!line.contains("\"evt\""));
        assert!(!line.contains("\"row\""));
    }

    // ─── 음성 확장(voice_wire) — 골든 줄·왕복·드리프트 ─────────────────────────
    use super::voice_wire::{self, HotkeyFailure, VoiceFrame, VoiceMsg};

    fn voice_cases() -> Vec<(VoiceMsg, &'static str)> {
        vec![
            (
                VoiceMsg::Focus { hwnd: 123_456, password: false, doc: 77 },
                r#"{"v":1,"pid":4242,"seq":3,"cmd":"focus","hwnd":123456,"password":false,"doc":77}"#,
            ),
            (
                VoiceMsg::Blur { ime_off: false, ime_on: false },
                r#"{"v":1,"pid":4242,"seq":3,"cmd":"blur"}"#,
            ),
            (
                VoiceMsg::CommitAck { id: 17, committed: false, reason: "password".into() },
                r#"{"v":1,"pid":4242,"seq":3,"cmd":"commit_ack","id":17,"committed":false,"reason":"password"}"#,
            ),
            (VoiceMsg::VoiceStop, r#"{"v":1,"pid":4242,"seq":3,"cmd":"voice_stop"}"#),
            (VoiceMsg::VoiceInterrupt, r#"{"v":1,"pid":4242,"seq":3,"cmd":"voice_interrupt"}"#),
            (
                VoiceMsg::CommitText { id: 17, text: "안녕하세요".into() },
                r#"{"v":1,"pid":4242,"seq":3,"cmd":"commit_text","id":17,"text":"안녕하세요"}"#,
            ),
            (
                VoiceMsg::VoiceActive { active: true },
                r#"{"v":1,"pid":4242,"seq":3,"cmd":"voice_active","active":true}"#,
            ),
            (
                VoiceMsg::Hello { role: voice_wire::ROLE_VOICE.into(), version: "0.5.0".into() },
                r#"{"v":1,"pid":4242,"seq":3,"cmd":"hello","role":"voice","version":"0.5.0"}"#,
            ),
            (
                VoiceMsg::VoiceState { state: voice_wire::state::LISTENING.into() },
                r#"{"v":1,"pid":4242,"seq":3,"cmd":"voice_state","state":"listening"}"#,
            ),
            (
                VoiceMsg::VoiceLevel { level: 0.5, speaking: true },
                r#"{"v":1,"pid":4242,"seq":3,"cmd":"voice_level","level":0.5,"speaking":true}"#,
            ),
            (
                VoiceMsg::VoiceResult { text: "안녕".into(), committed: true },
                r#"{"v":1,"pid":4242,"seq":3,"cmd":"voice_result","text":"안녕","committed":true}"#,
            ),
            (
                VoiceMsg::VoiceUnrecognized,
                r#"{"v":1,"pid":4242,"seq":3,"cmd":"voice_unrecognized"}"#,
            ),
            (
                VoiceMsg::VoiceModelMissing,
                r#"{"v":1,"pid":4242,"seq":3,"cmd":"voice_model_missing"}"#,
            ),
            (
                VoiceMsg::VoiceError { kind: "mic_permission".into(), message: "거부".into() },
                r#"{"v":1,"pid":4242,"seq":3,"cmd":"voice_error","kind":"mic_permission","message":"거부"}"#,
            ),
            (
                VoiceMsg::VoiceCommit { id: 17, text: "안녕하세요".into() },
                r#"{"v":1,"pid":4242,"seq":3,"cmd":"voice_commit","id":17,"text":"안녕하세요"}"#,
            ),
            (
                VoiceMsg::HotkeyStatus {
                    ok: vec!["Shift+F8".into()],
                    failed: vec![HotkeyFailure { combo: "F9".into(), code: 1409 }],
                },
                r#"{"v":1,"pid":4242,"seq":3,"cmd":"hotkey_status","ok":["Shift+F8"],"failed":[{"combo":"F9","code":1409}]}"#,
            ),
            (
                VoiceMsg::VoiceCmd { action: voice_wire::action::TOGGLE.into() },
                r#"{"v":1,"pid":4242,"seq":3,"cmd":"voice_cmd","action":"toggle"}"#,
            ),
            (VoiceMsg::ReloadConfig, r#"{"v":1,"pid":4242,"seq":3,"cmd":"reload_config"}"#),
            (
                VoiceMsg::VoiceGate { ready: false },
                r#"{"v":1,"pid":4242,"seq":3,"cmd":"voice_gate","ready":false}"#,
            ),
            (VoiceMsg::HotkeyBlocked, r#"{"v":1,"pid":4242,"seq":3,"cmd":"hotkey_blocked"}"#),
        ]
    }

    #[test]
    fn voice_golden_lines_byte_equal_and_roundtrip() {
        for (msg, golden) in voice_cases() {
            let frame = VoiceFrame::new(4242, 3, msg.clone());
            let line = frame.to_line();
            assert_eq!(line, golden, "voice wire serialization drifted: {msg:?}");
            assert!(!line.contains('\n'));
            let parsed: VoiceFrame = serde_json::from_str(golden).unwrap();
            assert_eq!(parsed, frame, "{golden}");
            // 옛 봉투(WireMsg)로도 읽혀 cmd 분기가 가능해야 한다.
            let envelope: WireMsg = serde_json::from_str(golden).unwrap();
            assert!(voice_wire::is_voice_cmd(&envelope.cmd), "{}", envelope.cmd);
        }
    }

    /// `blur.ime_off` — 거짓은 옛 줄과 같은 바이트, 참은 필드가 붙는다. 옛 허브는 모르는 필드를 무시한다.
    #[test]
    fn voice_blur_ime_switch_golden_and_old_reader() {
        for (ime_off, golden) in [
            (true, r#"{"v":1,"pid":4242,"seq":3,"cmd":"blur","ime_off":true}"#),
            (false, r#"{"v":1,"pid":4242,"seq":3,"cmd":"blur","ime_on":true}"#),
        ] {
            // 0.5.0 허브·음성 프로세스의 단위 변형 `Blur` 도 이 줄을 그냥 blur 로 읽는다.
            #[derive(Debug, Deserialize, PartialEq)]
            #[serde(tag = "cmd", rename_all = "snake_case")]
            enum Old {
                Blur,
            }

            let frame = VoiceFrame::new(4242, 3, VoiceMsg::Blur { ime_off, ime_on: !ime_off });
            assert_eq!(frame.to_line(), golden);
            assert_eq!(serde_json::from_str::<VoiceFrame>(golden).unwrap(), frame);
            assert_eq!(serde_json::from_str::<Old>(golden).unwrap(), Old::Blur);
        }
    }

    #[test]
    fn voice_cmds_list_matches_enum_tags() {
        let cases = voice_cases();
        assert_eq!(cases.len(), voice_wire::VOICE_CMDS.len());
        for (msg, _) in &cases {
            let line = VoiceFrame::new(0, 0, msg.clone()).to_line();
            let envelope: WireMsg = serde_json::from_str(&line).unwrap();
            assert!(voice_wire::is_voice_cmd(&envelope.cmd), "{}", envelope.cmd);
        }
        for cmd in ["render", "hide", "ping", "shutdown", "toast", "evt", "nope"] {
            assert!(!voice_wire::is_voice_cmd(cmd), "{cmd}");
        }
    }

    #[test]
    fn voice_missing_fields_default_and_unknown_ignored() {
        let f: VoiceFrame =
            serde_json::from_str(r#"{"v":1,"cmd":"commit_ack","id":5,"future":[1]}"#).unwrap();
        assert_eq!(
            f.msg,
            VoiceMsg::CommitAck { id: 5, committed: false, reason: String::new() }
        );
        assert_eq!((f.pid, f.seq), (0, 0));
        let f: VoiceFrame = serde_json::from_str(r#"{"v":1,"cmd":"hotkey_status"}"#).unwrap();
        assert_eq!(f.msg, VoiceMsg::HotkeyStatus { ok: vec![], failed: vec![] });
        let f: VoiceFrame =
            serde_json::from_str(r#"{"v":1,"cmd":"blur","pid":1,"seq":2,"extra":1}"#).unwrap();
        assert_eq!(f.msg, VoiceMsg::Blur { ime_off: false, ime_on: false });
    }

    #[test]
    fn voice_unknown_cmd_is_not_a_voice_frame_but_parses_as_wiremsg() {
        let line = r#"{"v":1,"cmd":"future_thing","pid":1,"seq":2}"#;
        assert!(serde_json::from_str::<VoiceFrame>(line).is_err());
        let m: WireMsg = serde_json::from_str(line).unwrap();
        assert!(!voice_wire::is_voice_cmd(&m.cmd));
    }

    #[test]
    fn voice_state_strings_match_dbus_interface() {
        assert_eq!(voice_wire::state::LOADING, "loading");
        assert_eq!(voice_wire::state::IDLE, "idle");
        assert_eq!(voice_wire::state::LISTENING, "listening");
        assert_eq!(voice_wire::state::PROCESSING, "processing");
        let src = include_str!("../../unim-voice/src/serve.rs");
        for s in ["\"loading\"", "\"idle\"", "\"listening\"", "\"processing\""] {
            assert!(src.contains(s), "serve.rs 상태 문자열 {s} 가 바뀜 — voice_wire::state 갱신");
        }
    }

    #[test]
    fn voice_wire_module_matches_tsf_copy() {
        let a = normalized_block(THIS_SRC, "pub mod voice_wire {");
        let b = normalized_block(TSF_POPUP_IPC_SRC, "pub mod voice_wire {");
        assert_eq!(a, b, "voice_wire drifted between unim-popup-win/protocol.rs and unim-tsf/popup_ipc.rs");
        assert!(a.contains("pub enum VoiceMsg"));
    }

    #[test]
    fn voice_does_not_change_existing_wiremsg_or_goldens() {
        assert_eq!(wire_msg_field_names(THIS_SRC).last().map(String::as_str), Some("toast"));
        assert_eq!(serde_json::to_string(&golden_msg()).unwrap(), GOLDEN_RENDER_LINE);
        assert_eq!(WIRE_VERSION, 1);
    }
}
