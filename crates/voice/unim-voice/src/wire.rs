//! 허브(`unim-popup-win.exe`)와 주고받는 와이어 — 계약은 `docs/dev/architecture/voice-windows-wire.md`(동결).
//!
//! 아래 `voice_wire` 모듈은 `unim-popup-win/src/protocol.rs` 의 사본이다. 한 글자도 고치지 않는다 —
//! 드리프트 시험 `voice_wire_matches_popup_win_protocol` 이 주석을 뺀 텍스트가 같은지 확인한다.

/// 와이어 버전(`protocol.rs` 와 같은 값 — 시험이 확인한다).
pub const WIRE_VERSION: u32 = 1;

/// 음성 입력(Windows) 와이어 확장 — `docs/dev/architecture/voice-windows-wire.md` 동결.
///
/// 기존 `WireMsg`(팝업·토스트)는 건드리지 않는다. 새 메시지는 별도 봉투 `VoiceFrame` 이고
/// 같은 파이프·같은 줄 JSON·같은 `v`(=1)를 쓴다. 수신 쪽은 먼저 `WireMsg` 로 읽어 `cmd` 를
/// 보고, `voice_wire::is_voice_cmd(cmd)` 이면 같은 줄을 `VoiceFrame` 으로 다시 읽는다.
/// 옛 수신자는 모르는 `cmd` 를 무시하므로(기존 규칙) 음성 미설치·구버전 조합에서도 안전하다.
/// 필드 추가는 반드시 `#[serde(default)]` + 설계서 갱신 + `WIRE_VERSION` 유지.
/// unim-tsf/src/popup_ipc.rs 와 unim-popup-win/src/protocol.rs 양쪽에 동일 사본(드리프트 시험).
#[allow(dead_code)] // Windows 허브 전송(serve_pipe.rs)이 쓰는 것만 Linux 시험 빌드에서도 읽힌다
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

#[cfg(test)]
mod tests {
    use super::voice_wire::*;

    /// 주석·빈 줄을 뺀 블록 텍스트 — `protocol.rs` 의 시험과 같은 방식.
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

    #[test]
    fn voice_wire_matches_popup_win_protocol() {
        let hub = include_str!("../../../windows/unim-popup-win/src/protocol.rs");
        let mine = include_str!("wire.rs");
        let h = "pub mod voice_wire {";
        assert_eq!(
            normalized_block(mine, h),
            normalized_block(hub, h),
            "voice_wire 가 unim-popup-win/src/protocol.rs 와 달라졌다 — 사본을 다시 맞춘다"
        );
        assert!(
            hub.contains("pub const WIRE_VERSION: u32 = 1;"),
            "WIRE_VERSION 이 바뀜"
        );
    }

    #[test]
    fn hello_and_commit_lines_roundtrip() {
        let line = VoiceFrame::new(
            7,
            1,
            VoiceMsg::Hello {
                role: ROLE_VOICE.into(),
                version: "0.5.0".into(),
            },
        )
        .to_line();
        let f: VoiceFrame = serde_json::from_str(&line).unwrap();
        assert_eq!(
            f.msg,
            VoiceMsg::Hello {
                role: "voice".into(),
                version: "0.5.0".into()
            }
        );
        assert!(is_voice_cmd("voice_commit") && !is_voice_cmd("render"));
        let ack = r#"{"v":1,"cmd":"commit_ack","id":3,"committed":true}"#;
        let f: VoiceFrame = serde_json::from_str(ack).unwrap();
        assert_eq!(
            f.msg,
            VoiceMsg::CommitAck {
                id: 3,
                committed: true,
                reason: String::new()
            }
        );
    }
}
