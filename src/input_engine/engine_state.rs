//! `InputEngine` 필드 묶음 — 함께 읽고 쓰는 상태를 뜻별로 나눈다.

use super::types::AtfHotkey;

/// 커서 주변 단어(대상③) 판정 상태 — push 컨텍스트의 R5~R10 규칙이 쓴다.
#[derive(Default)]
pub(super) struct SurroundingWordState {
    /// 호스트가 넘긴 단조 ms(`set_now_ms`) — push 컨텍스트의 R5~R8 전용. 코어는 시계를 읽지 않는다.
    pub(super) now_ms: u64,
    /// 마지막 surrounding 보고(R5) — 포커스·Reset 때 비워 포커스 뒤 첫 보고를 기준점으로만 쓴다.
    pub(super) last_report: Option<super::surrounding_word::SwReport>,
    /// "키 없는 커서 이동" 후보 시각(R5).
    pub(super) move_at: Option<u64>,
    /// 마지막 select 신호 시각(R6 창 판정).
    pub(super) last_select_ms: Option<u64>,
    /// 마지막 surrounding 보고가 비어 있지 않은 문맥이었는가(push 전용) — nosur 판정 보류(S3) 조건.
    pub(super) had_report: bool,
    /// 판정을 미룬 한자키의 기한(R7·R8). 이월하지 않는다(R10).
    pub(super) pending_defer: Option<u64>,
    /// 보류가 시작된 시각(= 그 한자키의 `now_ms`) — 총 대기 상한 계산용(`poll_deferred_hanja`).
    pub(super) defer_start: u64,
    /// 마지막 포커스 `표시(FocusIn·FIELD_FOCUS)` 시각 — 포커스 직후 앱이 스스로 옮긴 커서(선택 복원 등)를
    /// 사용자 클릭으로 세지 않기 위한 기준(R5).
    pub(super) focus_at: Option<u64>,
    /// `resume_deferred_hanja` 안에서만 true — 두 번째 Defer 금지(R9).
    pub(super) no_defer: bool,
    /// 마지막 대상③ 판정 이유 코드(진단·적합성 시험용).
    pub(super) last_reason: &'static str,
    /// 이번 `press_key` 진입 시 내려진 `surrounding_word_exhausted` 값(한자 idle 분기용).
    pub(super) exhausted_key: bool,
}

/// 대상③ 후보 목록과 현재 위치.
#[derive(Default)]
pub(super) struct SurroundingWordTarget {
    /// 대상③ 후보 목록(순서대로 한자키 재타로 순환)과 현재 위치·앞/뒤 삭제 글자 수.
    pub(super) cands: Vec<super::surrounding_word::SwCand>,
    pub(super) idx: usize,
    pub(super) before: u32,
    pub(super) after: u32,
}

/// 음성 입력과 얽힌 키 설정·상태.
#[derive(Default)]
pub(super) struct VoiceKeys {
    /// 음성 입력 토글 단축키 (설정 기반 — 기본 `Ctrl+Shift+Insert`).
    ///
    /// **호스트가 `set_voice_hotkeys` 로 켜야만 채워진다**(`InputEngine::new` 는 빈 목록).
    /// 음성 입력은 Linux 데몬 전용이라, Windows TSF/IMM32·capi 같은 다른 호스트가 이
    /// 조합을 엔진에서 조용히 소비하지 않게 하려는 것이다(`hanja_word_replace_capable` 선례).
    pub(super) hotkeys: Vec<AtfHotkey>,
    /// 화면 키보드를 켜고 끄는 단축키. 마찬가지로 호스트가 `set_screen_keyboard_hotkeys` 로 켠다.
    pub(super) osk_hotkeys: Vec<AtfHotkey>,
    /// 호스트가 알린 "이번 키는 자동반복(홀드)" 플래그 — `set_voice_key_repeat` (기본 false).
    pub(super) key_repeat: bool,
    /// 음성 입력이 듣는 중인가 — 호스트가 `set_voice_active` 로 알린다(엔진은 D-Bus 를 모른다).
    /// 켜져 있고 조합·팝업이 없을 때만 맨 Esc 가 음성 중지 신호가 된다. 기본 false.
    pub(super) active: bool,
    /// `engine.voice.key_interrupt == stop` 캐시 — `new`·`set_voice_hotkeys` 가 갱신(기본 true).
    /// 키뿐 아니라 프런트의 `SurroundingHint`(우회 키·포인터)도 같은 값을 본다.
    pub(super) key_interrupt: bool,
}

/// `press_key` 가 세우고 호스트가 드레인하는 음성 요청.
#[derive(Default)]
#[allow(clippy::struct_excessive_bools, reason = "서로 무관한 요청이다")]
pub(super) struct PendingVoice {
    /// `press_key` 에서 매칭된 음성 토글을 호스트가 드레인하기 전까지 보관 (`pending_atf_toggle` 선례).
    pub(super) toggle: bool,
    /// 화면 키보드 토글 요청 — 호스트가 `take_screen_keyboard_toggle()` 로 드레인.
    pub(super) osk: bool,
    /// `press_key` 에서 Esc 로 세운 음성 중지 요청 — 호스트가 `take_voice_stop()` 으로 드레인.
    pub(super) stop: bool,
    /// `press_key` 에서 "본문·커서를 바꾸는 키"로 세운 음성 중단 요청 — 호스트가
    /// `take_voice_interrupt()` 로 드레인. Esc 중지와 달리 키는 소비하지 않는다.
    pub(super) interrupt: bool,
}

/// 앱에 선택 영역이 있을 가능성에 대한 추정.
#[derive(Default)]
pub(super) struct SelectionGuess {
    /// 앱에 선택이 있을 수 있다는 거부 플래그(드래그·Shift+이동·Ctrl+A·FocusIn 등).
    pub(super) possible: bool,
    /// `selection_possible` 을 올린 원인(로그용).
    pub(super) flag_cause: super::surrounding_word::SelFlagCause,
    /// 다음 한자키 한 번에만 걸리는 "선택 불명" 표시(I3).
    pub(super) unknown_once: bool,
    /// 선택 가능 표시의 원인 비트 누적(push 전용, `SURROUNDING_HINT_PRIMARY_EMPTY` 판단용).
    pub(super) cause_bits: u8,
}

/// surrounding text 와 preedit 의 관계.
#[derive(Default)]
pub(super) struct SurroundingPreedit {
    /// surrounding text 가 preedit(조합 텍스트)을 포함하는 호스트(TSF)만 true.
    /// 접두 정합성 검증의 `prefix+pre` 절을 이 플래그로 게이트한다. `reset()` 에서 보존.
    pub(super) included: bool,
    /// 관측으로 학습한 "이 컨텍스트의 surrounding 은 preedit 을 포함한다"(LibreOffice VCL 등).
    /// `set_surrounding_text` 의 두 보고 대조로만 켜지고(`learn_obs`), 포커스 이동
    /// (`clear_learned_includes_preedit`)·엔진 재생성(`new`)에서 해제된다. `reset()` 에서는
    /// 보존한다(앱·포커스 컨텍스트 속성). 접두 검증의 `prefix+pre` 절만 이 값을 읽는다.
    pub(super) learned_included: bool,
    /// 호스트 선언(키 한 번 한정): 이 문서는 조합 앞의 확정 텍스트를 보여 주지 못한다
    /// (CUAS 조합-only 문서 — Telegram 등 Qt IMM32 앱). true 면 §2.2.3 접두 대조를 생략하고
    /// 최근 확정 음절 버퍼를 믿는다(surrounding 을 한 번도 못 받은 XIM 과 같은 신뢰 수준).
    /// 기본 false — 호스트가 키마다 켜고 끈다. Linux 경로는 켜지 않는다.
    pub(super) prefix_unverifiable: bool,
}

/// surrounding 보고의 수신·낡음 상태.
#[derive(Default)]
pub(super) struct SurroundingState {
    /// 이 컨텍스트가 `set_surrounding_text` 를 한 번이라도 받았는지(빈 값 포함).
    ///
    /// true 인 컨텍스트에서는 surrounding 이 비어 있어도 접두 검증을 **실패**로 본다
    /// (Wayland 미수신 마커 `("",0,0)` — `HANJA_WORD_SPEC` Q9(b)). 앱·포커스 컨텍스트
    /// 속성이라 `reset()` 에서 보존하고, 엔진 재생성(`new`)에서만 false 로 시작한다.
    pub(super) seen: bool,
    /// 마지막 surrounding 보고 뒤 커서·문서를 바꿀 사건(확정·통과 키·포인터)이 있었는가.
    pub(super) stale: bool,
    /// pull 경로에서 대상③ 후보가 소진돼 이어지는 폴백 키가 이모지를 열어야 함.
    pub(super) word_exhausted: bool,
    /// 클라이언트 능력 비트(`SURROUNDING_CAP_*`) — 대상③·낡음 게이트의 전제. 0(기본)이면
    /// v1.5 와 바이트 동일. `reset()`·재생성(carry)에서 `보존한다(HANJA_WORD_SPEC` §2.4b).
    pub(super) caps: u32,
}

/// `press_key` 한 번(키 프레임) 동안만 뜻이 있는 표시.
#[derive(Default)]
pub(super) struct KeyFrame {
    /// 이번 키에서 팝업이 미지원 키로 닫히고 그 키가 `재처리됐는지(popup_dispatch` `NotHandled`).
    /// 매 `press_key` 시작에서 내린다. 호스트가 팝업 확정과 "닫고 재처리"를 가르는 데 쓴다
    /// (Windows 재변환 선택 풀기 순서 — `HANJA_WORD_SPEC` §2.4c).
    pub(super) popup_reprocessed: bool,
    /// 직전 `press_key` 가 ContentPurpose(Password/Pin) 때문에 한/영 전환을 거부했는가.
    ///
    /// `press_key` 진입 시 `false` 로 리셋되므로 드레인 없이 "마지막 호출" 의미를 갖는다.
    /// `InputResult`(`repr(C)` ABI)에 필드를 더하지 않는 out-of-band 채널
    /// (`pending_atf_toggle` 선례). 호스트가 `last_toggle_blocked()` 로 읽는다.
    pub(super) toggle_blocked: bool,
    /// 이번 키 프레임이 실제로 낱말 경계 키(Space·Enter·Tab·Esc)의 처리 분기까지 갔는가.
    /// `press_key` 래퍼가 프레임 시작에 내리고, `process_korean_key`·`process_english_key` 의 해당
    /// 분기가 올린다. UNIM 이 제어용으로 소비한 키(음성 중지 Esc·단축키·전환키·팝업 조작)는
    /// 그 분기에 닿지 않으므로 경계가 아니다.
    pub(super) boundary: bool,
}

/// 후보 선택 모드.
#[derive(Default)]
pub(super) struct CandidateMode {
    /// 한자 선택 모드 활성화 여부
    pub(super) hanja: bool,
    /// 특수문자 모드 활성화 여부
    pub(super) special_char: bool,
}

/// `AutoTypeFix` 토글 단축키 목록.
#[derive(Default)]
pub(super) struct AtfHotkeys {
    /// `AutoTypeFix` 전체(`enabled`) 토글 단축키 (설정 기반 — 기본 `Shift+F8`).
    pub(super) enabled: Vec<AtfHotkey>,
    /// `AutoTypeFix` 순방향(영→한) 교정 토글 단축키 (설정 기반, 옵트인 — 기본 빈 목록).
    pub(super) forward: Vec<AtfHotkey>,
    /// `AutoTypeFix` 역방향(한→영) 교정 토글 단축키 (설정 기반, 옵트인 — 기본 빈 목록).
    pub(super) reverse: Vec<AtfHotkey>,
    /// 숫자패드 입력을 켜고 끄는 단축키(기본 `Ctrl+Shift+F11`).
    pub(super) keypad: Vec<AtfHotkey>,
}
