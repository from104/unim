//! DBus 서비스 구현 (서버 측)
//!
//! `org.atit.unim.InputMethod` 및 `org.atit.unim.InputContext` 서비스를 구현합니다.
//!
//! # 아키텍처 노트
//!
//! `InputEngine`은 `Send + Sync`를 구현하지 않으므로 (HangulComposer trait object),
//! 엔진은 별도의 전용 스레드에서 실행하고 채널을 통해 통신합니다.

use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::Arc;

use tokio::sync::{mpsc, oneshot, RwLock};
use zbus::{interface, Connection, SignalContext};

use crate::context_registry::{self, ContextKind, ContextRegistry};
use crate::interfaces::InputMode;
use crate::notify_task::NotifyOut;
use unim::config::{Config, InputCategory, KoreanConfig};
use unim::input_engine::{AtfToggleKind, InputEngine, PopupAction};
use unim::unim_log;
use unim::voice_text::voice_leading_space;

// PopupAction은 unim::input_engine에서 정의됨 (re-export)

/// `SelectHanja` 의 워커 내부 결과 — 확정 채널을 구분한다(HANJA_WORD_SPEC §4.1).
///
/// DBus 반환 시그니처(`(u)->s`)는 불변이며, 어느 경우든 서식 적용 문자열을 돌려준다.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SelectHanjaOutcome {
    /// 한자 모드 아님 / 범위 밖 인덱스.
    None,
    /// 일반 커밋(`CommitText`) — 단음절·단어 모드·선택 영역 대상.
    Commit(String),
    /// 교체(`AutoTypefixApply`) — 대상①(확정 접두 > 0). `delete_chars` 만큼 앞을 지우고
    /// `text` 를 커밋한다.
    Replace { delete_chars: u32, text: String },
    /// 커서 주변 교체(`ReplaceSurroundingText`) — 대상③(§4.1b). 커서 기준 앞 a자·뒤 b자를
    /// 지우고 `commit_text` 를 커밋한다. 프런트는 `expect_text` 와 문서를 대조한다.
    ReplaceSurrounding(ReplaceSurrounding),
}

/// `ReplaceSurroundingText` 시그널 페이로드 — 대상③ 확정(HANJA_WORD_SPEC §4.6).
///
/// 단위는 유니코드 코드포인트(문자). `expect_text` 는 지울 한글 원문(항상 비어 있지 않음).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReplaceSurrounding {
    pub delete_before: u32,
    pub delete_after: u32,
    pub commit_text: String,
    pub expect_text: String,
}

/// 외부 입력원 커밋 준비(`EngineRequest::PrepareExternalCommit`) 결과.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ExternalCommitPrep {
    /// 대상 컨텍스트가 워커에 없다(이미 파괴됨 등) — 커밋하지 않는다.
    NoContext,
    /// 대상 컨텍스트가 지금 포커스를 갖고 있지 않다(FocusOut 이후) — 커밋하지 않는다.
    /// `last_active` 캐시는 FocusOut 에서 비워지지 않아서, 이 판정이 없으면 UNIM 을 쓰지 않는
    /// 창으로 옮긴 뒤 받아쓴 글이 직전 창(대화방 등)에 조용히 들어갈 수 있다.
    NotFocused,
    /// 비밀번호·PIN 필드 — 커밋하지 않는다. 조합도 건드리지 않는다.
    Blocked,
    /// 커밋 가능. `context_id` 는 실제 대상(요청과 다르면 지금 포커스 중인 컨텍스트로 대체됨),
    /// `flushed` 는 먼저 확정한 조합 중 글자(없으면 None), `before` 는 받아쓴 글이 들어갈 자리 바로 앞 글자
    /// (flushed 가 있으면 그 마지막 글자, 아니면 앱이 알려 준 커서 앞 글자 — 모르면 None).
    Ready { context_id: u32, flushed: Option<String>, before: Option<char> },
}

/// 인스턴스 경로(`/org/atit/unim/InputContext_5`)에서 context_id(5)를 뽑는다.
pub(crate) fn context_id_from_path(path: &str) -> Option<u32> {
    path.rsplit('_').next().and_then(|s| s.parse::<u32>().ok())
}

/// 엔진에 보내는 요청
#[derive(Debug)]
pub enum EngineRequest {
    /// 키 이벤트 처리
    ProcessKey {
        context_id: u32,
        keyval: u32,
        keycode: u32,
        state: u32,
        response: oneshot::Sender<EngineResponse>,
    },
    /// 컨텍스트 생성
    CreateContext {
        id: u32,
        window_id: String,
        response: oneshot::Sender<()>,
    },
    /// 컨텍스트 파괴 — 응답: 팝업(한자·특수문자·이모지)이 열려 있었으면 true
    /// (호출부가 `HidePopup` 을 낸다. 앱이 팝업을 연 채 죽으면 팝업 창이 화면에 남지 않게)
    DestroyContext {
        id: u32,
        response: oneshot::Sender<bool>,
    },
    /// 포커스 인 (모드 조회용)
    FocusIn {
        context_id: u32,
        window_id: String,
        response: oneshot::Sender<bool>,
    },
    /// 포커스 아웃 (preedit 플러시)
    FocusOut {
        context_id: u32,
        response: oneshot::Sender<Option<String>>,
    },
    /// 리셋 (팝업 취소 + 조합 커밋)
    Reset {
        context_id: u32,
        response: oneshot::Sender<Option<String>>,
    },
    /// 외부 입력원(음성 등) 커밋 준비 — 비밀번호 게이트 판정과 조합 flush 를 **한 요청**으로
    /// 처리한다. 둘을 나누면 그 사이에 `SetContentType(Password)` 가 끼어들 수 있다.
    /// 차단이면 flush 도 하지 않는다. flush 는 `Reset` 과 같은 경로(팝업 취소 + 조합 커밋).
    PrepareExternalCommit {
        context_id: u32,
        response: oneshot::Sender<ExternalCommitPrep>,
    },
    /// 전역 모드 설정 (모든 컨텍스트에 적용)
    SetGlobalMode { is_korean: bool },
    /// 한자 후보 조회 — 응답 `(후보, closed_popup)`. `closed_popup` 은 이 호출로 열려 있던
    /// 한자 팝업이 닫혔음(대상③ 후보 소진, I4) — 서비스가 `HidePopup` 을 발행한다.
    GetHanjaCandidates {
        context_id: u32,
        response: oneshot::Sender<(HanjaCandidateResponse, bool)>,
    },
    /// 한자 선택
    SelectHanja {
        context_id: u32,
        index: usize,
        response: oneshot::Sender<SelectHanjaOutcome>,
    },
    /// 한자 모드 취소 (남은 preedit을 반환)
    CancelHanja {
        context_id: u32,
        response: oneshot::Sender<Option<String>>,
    },
    /// 한자 즐겨찾기 상태 조회 (현재 후보 목록에 대응)
    GetHanjaBookmarkStates {
        context_id: u32,
        response: oneshot::Sender<Vec<bool>>,
    },
    /// 한자 즐겨찾기 토글
    ///
    /// 응답: `(new_index, bookmarked, popup_action, render_state)`. popup_action 은
    /// 보통 `HanjaCandidatesReordered` 이며 RPC 측에서 legacy 시그널로 발행한다.
    /// `render_state` 는 토글 후 view_model 스냅샷 — popup_render 시그널로도 발행.
    ToggleHanjaBookmark {
        context_id: u32,
        index: usize,
        response: oneshot::Sender<Option<ToggleHanjaBookmarkResult>>,
    },
    /// 특수문자 후보 조회
    GetSpecialCharCandidates {
        context_id: u32,
        response: oneshot::Sender<SpecialCharResponse>,
    },
    /// 특수문자 선택
    SelectSpecialChar {
        context_id: u32,
        index: usize,
        response: oneshot::Sender<Option<String>>,
    },
    /// 특수문자 모드 취소 (남은 preedit을 반환)
    CancelSpecialChar {
        context_id: u32,
        response: oneshot::Sender<Option<String>>,
    },
    /// 커서 위치 보고 (프런트엔드 → 데몬)
    ReportCursorRect {
        context_id: u32,
        x: i32,
        y: i32,
        width: i32,
        height: i32,
    },
    /// 입력 필드 목적 설정 (비밀번호/PIN 등) — 응답 없음(IBus 호환 경로 등).
    SetContentType { context_id: u32, purpose: u32 },
    /// 입력 필드 목적 설정 + 응답: 비밀번호/PIN 진입으로 열린 팝업을 재커밋 없이
    /// 닫았으면 true — `set_content_type` 이 받아 `HidePopup` 을 발행한다
    /// (HANJA_WORD_SPEC §2.8, 워커에는 시그널 발행 수단이 없다).
    SetContentTypeWithReply {
        context_id: u32,
        purpose: u32,
        response: oneshot::Sender<bool>,
    },
    /// 클라이언트 능력 선언(`SetClientCapabilities`) — 응답 없음. 비트는
    /// `unim::input_engine::SURROUNDING_CAP_*`. 엔진 재생성을 건너 유지된다(carry).
    SetClientCapabilities { context_id: u32, caps: u32 },
    /// IBus 호환 컨텍스트가 커서 앞 글 지우기(`DeleteSurroundingText`)를 받을 수 있는가 —
    /// 클라이언트 `SetCapabilities` 의 `IBUS_CAP_SURROUNDING_TEXT` 비트. 응답 없음. 상용구는
    /// 이 비트가 있는 IBus 컨텍스트에서만 켠다(지우기가 무시되면 약어가 남고 내용이 붙는다).
    SetIbusSurroundingCap { context_id: u32, capable: bool },
    /// 컨텍스트의 프런트 종류 이름(`GNOME`·`GTK3`…) — 응답 없음. `REPLACE_VERIFY` 로그 전용
    /// 관측 정보라 `CreateContext` 직후 한 번만 보낸다(IBus 호환 컨텍스트는 보내지 않아 `unknown`).
    NoteFrontend { context_id: u32, name: String },
    /// 프런트가 엔진 밖에서 관측한 사건(`SurroundingHint`) — 응답 없음.
    SurroundingHint {
        context_id: u32,
        kind: u32,
        keyval: u32,
        state: u32,
    },
    /// Surrounding text 설정
    SetSurroundingText {
        context_id: u32,
        text: String,
        cursor_pos: u32,
        anchor_pos: u32,
    },
    /// 판정 보류 중(`DeferOutcome`)인 컨텍스트의 Surrounding text 설정 — 반영 직후 보류한 한자키를
    /// 다시 판정하고 결과를 돌려준다(R9). 서비스는 보류가 있다고 아는 컨텍스트에서만 쓴다.
    SetSurroundingTextDeferred {
        context_id: u32,
        text: String,
        cursor_pos: u32,
        anchor_pos: u32,
        response: oneshot::Sender<DeferOutcome>,
    },
    /// 판정 보류 기한 도달(서비스 타이머 → 워커) — 보류가 아직 있고 기한이 됐으면 다시 판정한다(R9).
    DeferDue {
        context_id: u32,
        response: oneshot::Sender<DeferOutcome>,
    },
    /// 글로벌 TypeFix 변환 요청 (마지막 포커스된 컨텍스트 대상)
    GlobalTypeFix {
        direction: u32,
        response: oneshot::Sender<Option<(i32, u32, String)>>,
    },
    /// Smart Backspace 요청
    SmartBackspace {
        context_id: u32,
        response: oneshot::Sender<Option<(u32, String)>>,
    },
    /// 역방향 사용자 사전: 단어 추가
    UserDictAdd {
        word: String,
        note: String,
        response: oneshot::Sender<bool>,
    },
    /// 역방향 사용자 사전: 단어 제거 (대소문자 무시)
    UserDictRemove {
        word: String,
        response: oneshot::Sender<bool>,
    },
    /// 역방향 사용자 사전: 전체 목록 조회
    UserDictList {
        response: oneshot::Sender<Vec<(String, String, u64)>>,
    },
    /// 역방향 사용자 사전: 인덱스 위치 엔트리 갱신
    UserDictUpdate {
        index: u32,
        word: String,
        note: String,
        response: oneshot::Sender<bool>,
    },
    /// 단축키 진입점: 마지막 포커스 컨텍스트의 선택 영역을 읽어 사용자 사전에 등록.
    /// 선택 텍스트가 한글이면 `kor_to_eng`로 영문 변환 후 등록,
    /// 이미 알파벳이면 그대로 등록.
    /// 반환값: 실제 등록된 영문 단어 (빈 문자열이면 실패/선택 없음).
    RegisterUserDictFromSelection { response: oneshot::Sender<String> },
    /// 이모지 팝업 카테고리 변경 (마우스 클릭 → 직접 카테고리 전환).
    ///
    /// 워커는 마지막 포커스 컨텍스트의 popup_state 가 emoji 인 경우에만 처리한다.
    /// 응답으로 갱신된 카테고리 메타·페이지 풀(EmojiShowPayload)과 함께 통합
    /// view-model(PopupRenderPayload) 도 돌려주어 service.rs 가 `ShowEmojiPopupV2`
    /// 와 `PopupRender` 두 시그널을 재발행한다. PopupRender 가 함께 발행돼야
    /// extension/GUI 가 평면 cells 갱신을 적용한다.
    /// 응답이 `None` 이면 emoji popup 이 활성화되지 않았거나 idx 가 범위 밖이라 무시됨.
    SetEmojiCategory {
        idx: u32,
        response: oneshot::Sender<Option<(EmojiShowPayload, Option<PopupRenderPayload>)>>,
    },
    /// 팝업 페이지 이동 (마우스 ◀/▶ 버튼 등 외부 RPC).
    ///
    /// `direction`: -1 또는 0 = 이전 페이지, 그 외(+1 등) = 다음 페이지. wrap-around.
    /// 응답: 페이지가 바뀌면 `Some(PopupRenderPayload)` (전체 view_model 스냅샷,
    /// service.rs 가 popup_navigate + popup_render 두 시그널로 변환). 단일
    /// 페이지·popup 비활성·context 부재 시 `None`.
    PopupChangePage {
        context_id: u32,
        direction: i32,
        response: oneshot::Sender<Option<PopupRenderPayload>>,
    },

    /// 한자 popup 확장 모드 토글 (마우스 ⊞/⊟ 아이콘 클릭).
    ///
    /// popup-owner context 로 라우팅 (GNOME extension·gui-gtk 처럼 popup 이 다른
    /// context 에 살 때 호출 context 기준이 아닌 popup_state 가 살아있는 context 를
    /// 찾아 toggle_hanja_expanded() 를 적용). 응답: 전체 `PopupRenderPayload` —
    /// service.rs 가 popup_navigate + popup_render 시그널로 변환.
    /// 활성 한자 popup 이 없으면 `None`.
    TogglePopupExpand {
        context_id: u32,
        response: oneshot::Sender<Option<PopupRenderPayload>>,
    },

    /// emoji popup 취소 — engine 의 popup_state 를 None 으로 리셋.
    ///
    /// 마우스 클릭으로 emoji 가 commit 되었을 때 호출. 키보드 엔터 경로 (popup_dispatch
    /// 가 SelectAtIndex 처리 시 cancel_emoji_popup() 호출) 와 동일하게 engine state 를
    /// 정리한다. popup-owner context 로 라우팅 (popup 이 살아있는 context 를 찾아 cleanup).
    /// 응답: 정리된 context_id (popup 활성 context 가 없으면 None).
    CancelEmojiPopup {
        context_id: u32,
        /// 이모지를 문서에 커밋했는가 — true 면 워커가 대상③ 신선도를 낡음으로 표시한다.
        committed: bool,
        response: oneshot::Sender<Option<u32>>,
    },

    /// chord idle flush — 윈도우 만료 시 자동 flush (preedit 유지 모드).
    ///
    /// `process_key_event` 에서 chord 진행 중 tokio::spawn + tokio::time::sleep 으로
    /// 지연 발사. epoch 불일치(reset/layout-change/clear 등으로 이미 폐기) 시 무시.
    ///
    /// 응답: `Option<(commit_opt, preedit)>` —
    /// - `None` → stale (epoch 불일치) 또는 buffer empty → 시그널 발사 안 함.
    /// - `Some((commit_opt, preedit))` → 정상 flush 결과.
    ///   - `commit_opt` 는 composer 가 종결한 음절/비자모만 (없으면 None).
    ///   - `preedit` 은 composer 가 들고 있는 진행 중 음절 (풀어쓰기/모아쓰기 결과).
    ///
    /// service.rs 가 commit 있으면 `CommitText`, 정상 flush면 `UpdatePreeditText`
    /// 시그널 발행. stale 응답은 시그널 발사 skip — race condition (선행 timer 가
    /// 이미 처리 후 후속 timer 발화 시) 으로 인한 빈 preedit clear 방지.
    ChordIdleFlush {
        context_id: u32,
        epoch: u64,
        response: oneshot::Sender<Option<(Option<String>, String)>>,
    },
}

// Popup DBus payload 타입은 `unim-popup-types` crate 가 단일 SoT 로 소유한다.
// daemon · popup-service · 추후 GNOME ext 가 동일하게 import.
pub use unim_popup_types::{
    popup_render_flags, EmojiShowPayload, HanjaCandidateResponse, PopupNavigatePayload,
    PopupRenderPayload, SpecialCharResponse,
};

/// `ToggleHanjaBookmark` 응답 — `(new_index, bookmarked, popup_action, render_state)`.
/// type alias 로 추출해 EngineRequest 의 very_complex_type 경고를 회피.
pub type ToggleHanjaBookmarkResult =
    (usize, bool, Option<PopupAction>, Option<PopupRenderPayload>);

/// `build_emoji_show_payload` 반환 — `(target_cat_id, items, top_row, recent, categories, home_row)`.
/// type alias 로 추출해 very_complex_type 경고를 회피.
pub type EmojiShowPayloadTuple = (
    String,
    Vec<String>,
    String,
    Vec<String>,
    Vec<(String, String, String, u32)>,
    String,
);

/// 한자키 판정 보류(R7~R10)의 재판정 결과 — 워커 → 서비스.
#[derive(Debug)]
pub enum DeferOutcome {
    /// 보류가 없다(키·포커스·Reset 으로 취소됐거나 이미 판정됨).
    Idle,
    /// 계속 대기한다. `deadline_ms` 는 워커 단조 ms(`engine_worker::mono_ms`)이며 서비스는 그 시각에 다시 깨운다.
    Wait { deadline_ms: u64 },
    /// 판정이 끝났다 — `ProcessKey` 응답이 싣는 것과 같은 팝업 페이로드(한자 또는 이모지 폴백).
    Resolved(Box<DeferredPopup>),
}

/// 판정 보류 재판정이 끝났을 때 발행할 팝업 페이로드.
#[derive(Debug)]
pub struct DeferredPopup {
    pub popup_action: Option<PopupAction>,
    pub render_state: Option<PopupRenderPayload>,
}

/// 엔진 응답
#[derive(Debug)]
pub struct EngineResponse {
    /// 키가 소비되었는지
    pub consumed: bool,
    /// preedit 텍스트 (변경된 경우)
    pub preedit: Option<String>,
    /// 커밋 텍스트 (있는 경우)
    pub commit: Option<String>,
    /// 모드 변경됨 (Some(true) = 한국어, Some(false) = 영어, None = 변경 없음)
    pub mode_changed: Option<bool>,
    /// 팝업 동작 (한자/특수문자 팝업 제어)
    pub popup_action: Option<PopupAction>,
    /// AutoTypeFix 교정 결과 (삭제할 문자 수, commit 텍스트, preedit 텍스트)
    pub auto_typefix: Option<(u32, String, String)>,
    /// 상용구 교체 프레임이고 컨텍스트가 순수 Wayland 일 때, 지울 글의 UTF-8 **바이트 수**.
    /// Wayland input-method 의 `delete_surrounding_text` 는 바이트 단위인데 프런트는 글자 수와
    /// commit 문자열로 바이트 수를 추정한다(한글↔ASCII 한 종류만 가정). 상용구는 ASCII·한글이
    /// 섞인 글을 지우고 임의의 글(이모지 등)을 넣으므로 추정이 틀린다. `Some` 이면 서비스가
    /// `AutoTypefixApply` 대신 `AutoTypefixApplyBytes` 를 발행한다. 다른 프런트는 쓰지 않는다.
    pub auto_typefix_bytes: Option<u32>,
    /// 이 프레임의 `auto_typefix` 가 상용구 교체(확장·되돌리기)인가. IBus 호환 경로는 상용구
    /// 교체만 `DeleteSurroundingText` 로 적용하고 그 밖의 교체 페이로드는 지금처럼 버린다.
    pub snippet_replace: bool,
    /// PopupRender 페이로드 — popup 활성 상태일 때 매 키 처리 후 산출되어 frontend
    /// 가 시각 갱신에 사용. popup 비활성이면 None.
    pub render_state: Option<PopupRenderPayload>,
    /// chord idle flush 타이머 정보 — chord 진행 중일 때 Some((epoch, window_ms)).
    ///
    /// service.rs 가 tokio::spawn 으로 window_ms 후 ChordIdleFlush 를 engine_tx 에 전송.
    /// epoch 는 취소 판별용 (reset/layout-change 등이 epoch 를 증가시켜 타이머 무효화).
    /// None 이면 chord 진행 중 아님 — 타이머 불필요.
    pub chord_pending: Option<(u64, u16)>,
    /// AutoTypeFix 토글 단축키가 매칭된 경우 `Some((대상 플래그, 새 값))`.
    ///
    /// `engine_worker` 가 `press_key` 후 `take_atf_toggle()` 로 드레인하고 config 를
    /// 반전·persist 한 뒤 새 값을 실어 보낸다. service.rs 가 이를 받아 GUI/확장 동기화용
    /// `config_changed(key, value)` 시그널을 방출한다(`auto_typefix_apply` 선례).
    /// None 이면 이 키 이벤트에서 토글이 발생하지 않았음.
    pub atf_toggled: Option<(AtfToggleKind, bool)>,
    /// ATF 토글 발생 시 반전·persist 직후의 **전체 config JSON** 직렬화.
    ///
    /// `config_changed(key,value)` 만으로는 GNOME 확장에 피드백이 닿지 않는다 — 확장은
    /// `ConfigChangedJson`(전체 config 페이로드)만 구독하고 수신 시 캐시를 통째로 교체한다.
    /// 그래서 SetConfigYaml 선례처럼 전체 config JSON 을 동반 방출해야 확장 메뉴 체크가
    /// 즉시 갱신된다. InputContextHandler 는 공유 config 에 접근하지 못하므로, 그 config 를
    /// 소유하고 토글을 실측한 `engine_worker` 가 직렬화해 실어 보낸다(stale 위험 0).
    /// `atf_toggled` 가 Some 일 때만 Some.
    pub atf_config_json: Option<String>,
    /// 대상③ 확정(`HanjaSource::SurroundingWord`) — 서비스가 `ReplaceSurroundingText` 를
    /// 자기 InputContext path 로, HidePopup 뒤에 발행한다(`AutoTypefixApply` 와 같은 위치).
    pub replace_surrounding: Option<ReplaceSurrounding>,
    /// 한자키 판정 보류(R7·R8, push 전용) — 키는 소비·팝업 없음으로 응답하고, 서비스가 이 기한(워커
    /// 단조 ms)에 타이머를 걸어 `DeferDue` 를 보낸다. `None` 이면 보류 없음.
    pub deferred_hanja: Option<u64>,
}

/// InputMethod 서비스 (팩토리 역할)
pub struct InputMethodService {
    /// 컨텍스트 카운터
    context_counter: AtomicU32,
    /// 설정
    config: Arc<RwLock<Config>>,
    /// 전역 입력 모드
    global_mode: Arc<RwLock<InputMode>>,
    /// 엔진 스레드로 요청을 보내는 채널
    engine_tx: mpsc::Sender<EngineRequest>,
    /// DBus Connection (동적 객체 등록용)
    connection: Connection,
    /// 전역 캐시: 가장 최근 보고된 커서 위치 (x, y, width, height)
    ///
    /// `InputContextHandler::report_cursor_rect`가 호출될 때마다 컨텍스트별 캐시와
    /// 함께 갱신된다. InputMethod-level `trigger_action`("emoji_popup") 처럼
    /// 어느 컨텍스트인지 알 수 없는 외부 단축키 우회 호출에서 fallback 위치로 사용한다.
    /// 한 번도 보고가 없으면 `(0, 0, 0, 0)` — GUI 측이 자체 fallback 위치를 결정.
    last_cursor_rect: Arc<std::sync::Mutex<(i32, i32, i32, i32)>>,
    /// 전역 캐시: 마지막으로 포커스를 받은 **실제 입력 컨텍스트**의 DBus path.
    ///
    /// GNOME extension의 자체 InputContext(`client_name = "gnome-extension"`)는
    /// 사용자 앱이 아닌 extension 자신의 컨텍스트이므로 본 캐시에서 **제외**된다.
    /// GTK3/4·Qt5/6·XIM·Wayland 등 사용자 앱 측 컨텍스트만 후보가 된다.
    ///
    /// 글로벌 `TriggerAction("emoji_popup")` 및 `CommitEmoji` 호출 시 데몬은 이
    /// path를 향해 시그널을 redirect한다. GTK4_IM 모듈이 캐시한 ACTIVE_CONTEXT_PATH와
    /// 일치시켜, 단축키 캡처 주체(GNOME extension)와 입력 주체(GTK4_IM)가 분리된
    /// 환경에서도 emoji가 사용자 앱에 정확히 들어가게 한다.
    last_active_input_context_path: Arc<std::sync::Mutex<Option<String>>>,
    /// 현재 등록된 프런트엔드 맵: 이름 → 등록자(호출자 unique name) 집합
    /// (ephemeral; 데몬 재시작 시 초기화). 등록자를 기록해 두어야 확장이 해제 없이 죽어도
    /// `NameOwnerChanged` 로 정리할 수 있다(NOTIFY_SPEC §3.2 E2).
    active_frontends: Arc<RwLock<FrontendMap>>,
    /// 컨텍스트 소유자(생성 호출자 unique name) → 컨텍스트 매핑. 연결이 `Destroy` 없이 죽으면
    /// `NameOwnerChanged` 로 회수한다(`context_registry` 모듈). IBus 호환 레이어와 공유한다.
    contexts: ContextRegistry,
    /// 알림 채널 송신 측 (`TriggerAction("notify_test")` 용). `with_notify` 로 주입.
    notify_tx: Option<mpsc::Sender<NotifyOut>>,
    /// 시험 전용 가상 시계(`with_test_clock`) — 한자키 판정 보류 타이머가 실시간 대신 쓴다. 실서비스는 `None`.
    test_clock: Option<Arc<crate::engine_worker::TestClock>>,
}

/// 프런트엔드 이름 → 등록자(호출자 unique name) 집합.
///
/// 불변식: 등록자 집합이 빈 이름은 맵에 남지 않는다(아래 헬퍼가 유지).
pub(crate) type FrontendMap = HashMap<String, HashSet<String>>;

/// 등록을 기록한다. 반환값: **이름 집합이 바뀌었으면**(새 이름) true — 같은 이름에 등록자만
/// 늘어난 경우·같은 호출자 재등록은 false(멱등, `ActiveFrontendsChanged` 미발산).
pub(crate) fn register_frontend_inner(map: &mut FrontendMap, name: &str, sender: &str) -> bool {
    let is_new_name = !map.contains_key(name);
    map.entry(name.to_string())
        .or_default()
        .insert(sender.to_string());
    is_new_name
}

/// **호출자 자신의** 등록만 지운다(타인 등록 해제 불가). 반환값: 이름이 목록에서 빠졌으면 true.
pub(crate) fn unregister_frontend_inner(map: &mut FrontendMap, name: &str, sender: &str) -> bool {
    let Some(owners) = map.get_mut(name) else {
        return false;
    };
    owners.remove(sender);
    if owners.is_empty() {
        map.remove(name);
        true
    } else {
        false
    }
}

/// 연결이 끊긴 등록자(`owner`)를 **모든 이름**에서 제거한다. 반환값: 이름 집합이 바뀌었으면 true.
pub(crate) fn drop_owner(map: &mut FrontendMap, owner: &str) -> bool {
    let before = map.len();
    map.retain(|_, owners| {
        owners.remove(owner);
        !owners.is_empty()
    });
    map.len() != before
}

/// 정렬된 이름 목록 (`GetActiveFrontends`·`ActiveFrontendsChanged` 페이로드).
pub(crate) fn frontend_names(map: &FrontendMap) -> Vec<String> {
    let mut v: Vec<String> = map.keys().cloned().collect();
    v.sort();
    v
}

/// `NameOwnerChanged` 가 "unique name 연결 종료" 인가 — `name` 이 `:` 접두이고 `new_owner` 가 비었다.
pub(crate) fn is_connection_closed(name: &str, new_owner: Option<&str>) -> bool {
    name.starts_with(':') && new_owner.unwrap_or("").is_empty()
}

/// 프런트엔드 등록자 감시: `NameOwnerChanged` 로 연결이 끊긴 등록자를 모든 이름에서 지운다.
///
/// 확장이 `UnregisterFrontend` 없이 죽어도(셸 재시작 등) `gnome-shell-notify` 가 남아 fdo
/// 폴백이 막히는 일이 없게 한다(NOTIFY_SPEC §3.2). 이름 집합이 바뀌면 `ActiveFrontendsChanged` 를
/// 발행한다. 한계: 셸은 살아 있고 확장만 고장 난 경우는 정리되지 않는다(문서화된 한계).
fn spawn_frontend_watcher(
    connection: Connection,
    frontends: Arc<RwLock<FrontendMap>>,
    contexts: ContextRegistry,
    engine_tx: mpsc::Sender<EngineRequest>,
    last_active: Arc<std::sync::Mutex<Option<String>>>,
) {
    use futures_util::StreamExt;

    tokio::spawn(async move {
        let proxy = match zbus::fdo::DBusProxy::new(&connection).await {
            Ok(p) => p,
            Err(e) => {
                unim_log!("DBUS", "[DBus] 프런트엔드 감시 시작 실패(DBusProxy): {}", e);
                return;
            }
        };
        let mut stream = match proxy.receive_name_owner_changed().await {
            Ok(s) => s,
            Err(e) => {
                unim_log!("DBUS", "[DBus] 프런트엔드 감시 시작 실패(NameOwnerChanged 구독): {}", e);
                return;
            }
        };
        while let Some(sig) = stream.next().await {
            let Ok(args) = sig.args() else { continue };
            let new_owner = args.new_owner().as_ref().map(|o| o.as_str());
            if !is_connection_closed(args.name().as_str(), new_owner) {
                continue;
            }
            let gone = args.name().to_string();
            // 이 연결이 만든 입력 컨텍스트 회수 — 프런트엔드 등록과 무관하게 항상 수행한다.
            context_registry::reclaim_owner(
                &connection,
                &engine_tx,
                &contexts,
                Some(&last_active),
                &gone,
            )
            .await;
            let names = {
                let mut map = frontends.write().await;
                if !drop_owner(&mut map, &gone) {
                    continue;
                }
                frontend_names(&map)
            };
            unim_log!(
                "DBUS",
                "[DBus] 프런트엔드 등록자 {} 연결 종료 — 정리 후 활성 목록={:?}",
                gone,
                names
            );
            match SignalContext::new(&connection, crate::INPUT_METHOD_PATH) {
                Ok(ctx) => {
                    if let Err(e) = InputMethodService::active_frontends_changed(&ctx, names).await {
                        unim_log!("DBUS", "[DBus] ActiveFrontendsChanged 발행 실패: {}", e);
                    }
                }
                Err(e) => unim_log!("DBUS", "[DBus] SignalContext 생성 실패: {}", e),
            }
        }
    });
}

/// 음성 막대에 알리는 "받아쓴 글을 넣을 칸 있음" — 처음엔 참(막대가 붉게 시작하지 않게).
static INPUT_TARGET_SHOWN: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(true);

/// 칸·창을 옮길 때마다 오는 FocusOut→FocusIn 사이의 짧은 "없음"은 알리지 않는다.
const INPUT_TARGET_GRACE: std::time::Duration = std::time::Duration::from_millis(300);

/// 엔진 워커의 넣을 칸 판정을 받아 `InputTargetChanged` 로 낸다. 있음은 곧바로, 없음은
/// [`INPUT_TARGET_GRACE`] 동안 이어질 때만.
fn spawn_input_target_watcher(connection: zbus::Connection) {
    use std::sync::atomic::Ordering;
    tokio::spawn(async move {
        let mut rx = crate::engine_worker::input_target_watch();
        loop {
            let raw = *rx.borrow_and_update();
            let shown = INPUT_TARGET_SHOWN.load(Ordering::SeqCst);
            let publish = if raw {
                !shown
            } else if shown {
                // 유예 동안 다시 생기면 알리지 않는다.
                let back = tokio::time::timeout(INPUT_TARGET_GRACE, async {
                    while rx.changed().await.is_ok() {
                        if *rx.borrow_and_update() {
                            return true;
                        }
                    }
                    false
                })
                .await
                .unwrap_or(false);
                !back
            } else {
                false
            };
            if publish {
                let ready = !shown;
                INPUT_TARGET_SHOWN.store(ready, Ordering::SeqCst);
                unim_log!("DBUS", "[DBus] InputTargetChanged ready={}", ready);
                if let Ok(ctx) = SignalContext::new(&connection, crate::INPUT_METHOD_PATH) {
                    let _ = InputMethodService::input_target_changed(&ctx, ready).await;
                }
            }
            // 유예 중 다시 생겼으면 그 값은 이미 읽었다 — 다음 변화를 기다린다.
            if rx.changed().await.is_err() {
                break;
            }
        }
    });
}

impl InputMethodService {
    /// 새 서비스 생성
    ///
    /// `engine_tx`는 엔진 스레드와 통신하기 위한 채널의 송신 측입니다.
    /// `connection`은 동적으로 InputContext 객체를 등록하기 위해 필요합니다.
    pub fn new(
        config: Config,
        engine_tx: mpsc::Sender<EngineRequest>,
        connection: Connection,
    ) -> Self {
        let global_mode = InputMode::from(config.engine.default_category);
        Self {
            context_counter: AtomicU32::new(0),
            config: Arc::new(RwLock::new(config)),
            global_mode: Arc::new(RwLock::new(global_mode)),
            engine_tx,
            connection,
            last_cursor_rect: Arc::new(std::sync::Mutex::new((0, 0, 0, 0))),
            last_active_input_context_path: Arc::new(std::sync::Mutex::new(None)),
            active_frontends: Arc::new(RwLock::new(FrontendMap::new())),
            contexts: ContextRegistry::new(),
            notify_tx: None,
            test_clock: None,
        }
    }

    /// 시험 전용: 한자키 판정 보류 타이머가 `clock`(워커와 같은 인스턴스)을 보게 한다.
    /// 실시간 sleep 없이 기한·안정 창을 결정적으로 시험하기 위한 것이며 데몬은 쓰지 않는다.
    pub fn with_test_clock(mut self, clock: Arc<crate::engine_worker::TestClock>) -> Self {
        self.test_clock = Some(clock);
        self
    }

    /// 알림 채널을 연결하고 백그라운드 태스크 2개를 띄운다 (데몬 기동 시 한 번).
    ///
    /// - 알림 전담 태스크: `Notify` 시그널·fdo 호출·`replaces_id`·백오프 소유(NOTIFY_SPEC §3.2)
    /// - 등록자 감시: `NameOwnerChanged` 로 죽은 프런트엔드 등록 정리
    ///
    /// tokio 런타임 안에서 호출해야 한다. `notify_tx` 는 엔진 워커와 같은 채널의 송신 측이다.
    pub fn with_notify(
        mut self,
        notify_tx: mpsc::Sender<NotifyOut>,
        notify_rx: mpsc::Receiver<NotifyOut>,
    ) -> Self {
        crate::notify_task::spawn_notify_task(
            self.connection.clone(),
            Arc::clone(&self.active_frontends),
            notify_rx,
        );
        spawn_frontend_watcher(
            self.connection.clone(),
            Arc::clone(&self.active_frontends),
            self.contexts.clone(),
            self.engine_tx.clone(),
            Arc::clone(&self.last_active_input_context_path),
        );
        // 음성 입력 상태 감시 — 듣는 중일 때만 엔진이 Esc 를 중지 키로 쓴다.
        crate::voice_client::spawn_state_watcher(self.connection.clone());
        spawn_input_target_watcher(self.connection.clone());
        self.notify_tx = Some(notify_tx);
        self
    }

    /// 전역 cursor_rect 캐시 핸들 (InputContextHandler에 공유 주입)
    pub fn last_cursor_rect(&self) -> Arc<std::sync::Mutex<(i32, i32, i32, i32)>> {
        Arc::clone(&self.last_cursor_rect)
    }

    /// 전역 last_active_input_context_path 캐시 핸들
    pub fn last_active_input_context_path(&self) -> Arc<std::sync::Mutex<Option<String>>> {
        Arc::clone(&self.last_active_input_context_path)
    }

    /// 설정 참조 반환
    pub fn config(&self) -> Arc<RwLock<Config>> {
        Arc::clone(&self.config)
    }

    /// 전역 모드 참조 반환
    pub fn global_mode(&self) -> Arc<RwLock<InputMode>> {
        Arc::clone(&self.global_mode)
    }

    /// 컨텍스트 소유자 레지스트리 핸들 (IBus 호환 레이어와 공유)
    pub fn context_registry(&self) -> ContextRegistry {
        self.contexts.clone()
    }

    /// 엔진 채널 복제
    pub fn engine_channel(&self) -> mpsc::Sender<EngineRequest> {
        self.engine_tx.clone()
    }
}

#[interface(name = "org.atit.unim.InputMethod")]
impl InputMethodService {
    /// 새 입력 컨텍스트 생성 (window_id: 창 식별자, 빈 문자열이면 client_name 사용)
    async fn create_input_context(
        &self,
        client_name: &str,
        window_id: &str,
        #[zbus(header)] hdr: zbus::message::Header<'_>,
    ) -> zbus::fdo::Result<String> {
        let id = self.context_counter.fetch_add(1, Ordering::SeqCst) + 1;
        let path = format!("{}{}", crate::INPUT_CONTEXT_PATH_PREFIX, id);

        // window_id가 비어있으면 client_name을 사용
        let effective_window_id = if window_id.is_empty() {
            client_name.to_string()
        } else {
            window_id.to_string()
        };

        // 엔진 스레드에 컨텍스트 생성 요청
        let (response_tx, response_rx) = oneshot::channel();
        self.engine_tx
            .send(EngineRequest::CreateContext {
                id,
                window_id: effective_window_id,
                response: response_tx,
            })
            .await
            .map_err(|e| zbus::fdo::Error::Failed(format!("Engine not available: {}", e)))?;

        response_rx
            .await
            .map_err(|_| zbus::fdo::Error::Failed("Engine response failed".to_string()))?;

        // 교체 검증 로그용 프런트 이름(관측 전용, 응답 없음).
        self.engine_tx
            .send(EngineRequest::NoteFrontend {
                context_id: id,
                name: detect_frontend_type(client_name).to_string(),
            })
            .await
            .ok();

        // InputContext 핸들러를 DBus에 등록
        let mut handler = InputContextHandler::new(
            id,
            client_name.to_string(),
            self.engine_tx.clone(),
            self.connection.clone(),
            Arc::clone(&self.last_cursor_rect),
            Arc::clone(&self.last_active_input_context_path),
            self.contexts.clone(),
        );
        handler.test_clock = self.test_clock.clone();
        handler.owner = hdr.sender().map(|s| s.to_string());
        let obj_path = zbus::zvariant::ObjectPath::try_from(path.as_str())
            .map_err(|e| zbus::fdo::Error::Failed(format!("Invalid path: {}", e)))?;
        if let Err(e) = self.connection.object_server().at(obj_path, handler).await {
            // 워커에는 이미 엔진 컨텍스트가 생겼다 — 되돌려 고아 상태를 남기지 않는다.
            let (tx, rx) = oneshot::channel();
            if self
                .engine_tx
                .send(EngineRequest::DestroyContext { id, response: tx })
                .await
                .is_ok()
            {
                let _ = rx.await;
            }
            return Err(zbus::fdo::Error::Failed(format!(
                "Failed to register InputContext: {}",
                e
            )));
        }

        // 호출자 연결이 Destroy 없이 죽어도 회수되도록 소유자를 기록한다(p2p 는 sender 없음 → 제외).
        context_registry::track_context(
            &self.connection,
            &self.engine_tx,
            &self.contexts,
            Some(&self.last_active_input_context_path),
            hdr.sender().map(|s| s.as_str()),
            ContextKind::Unim,
            id,
        )
        .await;

        unim_log!(
            "DBUS",
            "[DBus] InputContext 생성 및 등록: {} (client: {}, window: {})",
            path,
            client_name,
            window_id
        );
        Ok(path)
    }

    /// 전역 입력 모드 설정
    async fn set_global_mode(
        &self,
        #[zbus(signal_context)] signal_ctx: SignalContext<'_>,
        is_korean: bool,
    ) -> zbus::fdo::Result<()> {
        let new_mode = if is_korean {
            InputMode::Korean
        } else {
            InputMode::English
        };

        {
            let mut mode = self.global_mode.write().await;
            *mode = new_mode;
        }

        // 설정에도 반영
        {
            let mut config = self.config.write().await;
            config.engine.default_category = InputCategory::from(new_mode);
        }

        // 시그널 전송
        Self::global_mode_changed(&signal_ctx, is_korean).await?;

        // 엔진 워커에 모드 변경 전달 (모든 컨텍스트에 적용)
        self.engine_tx
            .send(EngineRequest::SetGlobalMode { is_korean })
            .await
            .ok();

        unim_log!("DBUS", "[DBus] 전역 모드 변경: {:?}", new_mode);
        Ok(())
    }

    /// 전역 입력 모드 조회
    async fn get_global_mode(&self) -> zbus::fdo::Result<bool> {
        let mode = self.global_mode.read().await;
        Ok(*mode == InputMode::Korean)
    }

    /// 프런트엔드 등록 (멱등; 이미 등록된 이름 재호출은 no-op, signal 미발산)
    ///
    /// 호출자(unique name)를 등록자로 기록한다 — 연결이 끊기면 `NameOwnerChanged` 로 정리된다.
    async fn register_frontend(
        &self,
        #[zbus(signal_context)] signal_ctx: SignalContext<'_>,
        #[zbus(header)] hdr: zbus::message::Header<'_>,
        name: String,
    ) -> zbus::fdo::Result<()> {
        let sender = hdr.sender().map(|s| s.to_string()).unwrap_or_default();
        let inserted = {
            let mut map = self.active_frontends.write().await;
            register_frontend_inner(&mut map, &name, &sender)
        };
        if inserted {
            let names = frontend_names(&*self.active_frontends.read().await);
            unim_log!("DBUS", "[DBus] RegisterFrontend: '{}' 등록됨, 활성 목록={:?}", name, names);
            Self::active_frontends_changed(&signal_ctx, names).await?;
        } else {
            unim_log!("DBUS", "[DBus] RegisterFrontend: '{}' 이미 등록됨 (no-op)", name);
        }
        Ok(())
    }

    /// 프런트엔드 등록 해제 (없으면 no-op, signal 미발산)
    ///
    /// **호출자 자신의** 등록만 지운다. 다른 등록자가 남으면 이름은 목록에 유지된다.
    async fn unregister_frontend(
        &self,
        #[zbus(signal_context)] signal_ctx: SignalContext<'_>,
        #[zbus(header)] hdr: zbus::message::Header<'_>,
        name: String,
    ) -> zbus::fdo::Result<()> {
        let sender = hdr.sender().map(|s| s.to_string()).unwrap_or_default();
        let removed = {
            let mut map = self.active_frontends.write().await;
            unregister_frontend_inner(&mut map, &name, &sender)
        };
        if removed {
            let names = frontend_names(&*self.active_frontends.read().await);
            unim_log!("DBUS", "[DBus] UnregisterFrontend: '{}' 해제됨, 활성 목록={:?}", name, names);
            Self::active_frontends_changed(&signal_ctx, names).await?;
        } else {
            unim_log!("DBUS", "[DBus] UnregisterFrontend: '{}' 이름 유지 또는 미등록 (no-op)", name);
        }
        Ok(())
    }

    /// 받아쓴 글(음성)을 넣을 칸이 지금 있는가 — 음성 막대 마이크 표시용. 바뀌면 `InputTargetChanged`.
    async fn input_target_ready(&self) -> bool {
        INPUT_TARGET_SHOWN.load(std::sync::atomic::Ordering::SeqCst)
    }

    /// 넣을 칸 유무가 바뀜(없음은 0.3초 늦춰 알린다). 음성 막대가 마이크를 사선·붉은색으로 그린다.
    #[zbus(signal)]
    async fn input_target_changed(signal_ctx: &SignalContext<'_>, ready: bool) -> zbus::Result<()>;

    /// 현재 등록된 프런트엔드 목록 조회 (정렬된 Vec<String>)
    async fn get_active_frontends(&self) -> Vec<String> {
        frontend_names(&*self.active_frontends.read().await)
    }

    /// 활성 프런트엔드 목록 변경 시그널
    #[zbus(signal)]
    async fn active_frontends_changed(
        signal_ctx: &SignalContext<'_>,
        names: Vec<String>,
    ) -> zbus::Result<()>;

    /// 상황 알림 표시 요청 (NOTIFY_SPEC §3.2, SPEC §5.2).
    ///
    /// 실제 발행은 알림 전담 태스크(`notify_task`)가 `gnome-shell-notify` 등록자가 있을 때만
    /// 한다. 여기 선언은 인트로스펙션용이다. `title`/`body` 는 로그에 남기지 않는다.
    #[zbus(signal)]
    async fn notify(
        signal_ctx: &SignalContext<'_>,
        kind: &str,
        title: &str,
        body: &str,
        duration_ms: u32,
        flags: u32,
    ) -> zbus::Result<()>;

    /// 전역 모드 변경 시그널
    #[zbus(signal)]
    async fn global_mode_changed(
        signal_ctx: &SignalContext<'_>,
        is_korean: bool,
    ) -> zbus::Result<()>;

    /// 설정 변경 시그널 (레거시 단일 키)
    #[zbus(signal)]
    async fn config_changed(
        signal_ctx: &SignalContext<'_>,
        key: &str,
        value: &str,
    ) -> zbus::Result<()>;

    /// 설정 전체 변경 시그널 (YAML 통짜 수신 → JSON 브로드캐스트)
    ///
    /// payload는 전체 Config의 JSON 직렬화. GNOME extension / GTK GUI /
    /// Qt GUI 등 모든 클라이언트가 이 한 번의 시그널로 전 설정을 갱신한다.
    #[zbus(signal)]
    async fn config_changed_json(signal_ctx: &SignalContext<'_>, json: &str) -> zbus::Result<()>;

    /// 글로벌 TypeFix 변환 (마지막 포커스된 컨텍스트 대상)
    /// direction: 0=자동, 1=영→한, 2=한→영
    /// 반환값: (커서로부터의 오프셋, 삭제할 문자 수, 대체 텍스트) 또는 (0, 0, "")
    /// - offset_from_cursor: 음수=커서 앞, 0=현재/뒤에서 삭제 시작
    async fn type_fix(&self, direction: u32) -> zbus::fdo::Result<(i32, u32, String)> {
        let (response_tx, response_rx) = oneshot::channel();

        self.engine_tx
            .send(EngineRequest::GlobalTypeFix {
                direction,
                response: response_tx,
            })
            .await
            .map_err(|_| zbus::fdo::Error::Failed("Engine not available".to_string()))?;

        let result = response_rx
            .await
            .map_err(|_| zbus::fdo::Error::Failed("Engine response failed".to_string()))?;

        if let Some((offset_from_cursor, delete_chars, replacement)) = result {
            unim_log!(
                "DBUS",
                "[DBus] GlobalTypeFix: offset={}, delete={}, replacement={}자",
                offset_from_cursor,
                delete_chars,
                replacement.chars().count()
            );
            Ok((offset_from_cursor, delete_chars, replacement))
        } else {
            Ok((0_i32, 0_u32, String::new()))
        }
    }

    /// 역방향 사용자 사전: 단어 추가
    /// word는 영문 알파벳만 허용. note는 설명(빈 문자열이면 미부여).
    /// 성공 시 true, 중복/빈값/비영문이면 false.
    async fn add_reverse_user_dict_word(&self, word: &str, note: &str) -> zbus::fdo::Result<bool> {
        let (tx, rx) = oneshot::channel();
        self.engine_tx
            .send(EngineRequest::UserDictAdd {
                word: word.to_string(),
                note: note.to_string(),
                response: tx,
            })
            .await
            .map_err(|_| zbus::fdo::Error::Failed("Engine not available".to_string()))?;
        let ok = rx
            .await
            .map_err(|_| zbus::fdo::Error::Failed("Engine response failed".to_string()))?;
        unim_log!(
            "DBUS",
            "[DBus] AddReverseUserDictWord: word={}자, ok={}",
            word.chars().count(),
            ok
        );
        Ok(ok)
    }

    /// 역방향 사용자 사전: 단어 제거 (대소문자 무시). 성공 시 true.
    async fn remove_reverse_user_dict_word(&self, word: &str) -> zbus::fdo::Result<bool> {
        let (tx, rx) = oneshot::channel();
        self.engine_tx
            .send(EngineRequest::UserDictRemove {
                word: word.to_string(),
                response: tx,
            })
            .await
            .map_err(|_| zbus::fdo::Error::Failed("Engine not available".to_string()))?;
        let ok = rx
            .await
            .map_err(|_| zbus::fdo::Error::Failed("Engine response failed".to_string()))?;
        unim_log!(
            "DBUS",
            "[DBus] RemoveReverseUserDictWord: word={}자, ok={}",
            word.chars().count(),
            ok
        );
        Ok(ok)
    }

    /// 역방향 사용자 사전: 전체 목록 조회 (word, note, added_at).
    async fn list_reverse_user_dict_words(&self) -> zbus::fdo::Result<Vec<(String, String, u64)>> {
        let (tx, rx) = oneshot::channel();
        self.engine_tx
            .send(EngineRequest::UserDictList { response: tx })
            .await
            .map_err(|_| zbus::fdo::Error::Failed("Engine not available".to_string()))?;
        let list = rx
            .await
            .map_err(|_| zbus::fdo::Error::Failed("Engine response failed".to_string()))?;
        Ok(list)
    }

    /// 역방향 사용자 사전: idx 위치 엔트리를 새 word/note로 갱신.
    async fn update_reverse_user_dict_word(
        &self,
        index: u32,
        word: &str,
        note: &str,
    ) -> zbus::fdo::Result<bool> {
        let (tx, rx) = oneshot::channel();
        self.engine_tx
            .send(EngineRequest::UserDictUpdate {
                index,
                word: word.to_string(),
                note: note.to_string(),
                response: tx,
            })
            .await
            .map_err(|_| zbus::fdo::Error::Failed("Engine not available".to_string()))?;
        let ok = rx
            .await
            .map_err(|_| zbus::fdo::Error::Failed("Engine response failed".to_string()))?;
        Ok(ok)
    }

    /// 단축키 진입점: 마지막 포커스 컨텍스트의 선택 영역을 읽어 사용자 사전에 등록.
    /// 반환값: 등록된 영문 단어 (선택 없음/이미 등록됨/비유효면 빈 문자열).
    async fn register_user_dict_from_selection(&self) -> zbus::fdo::Result<String> {
        let (tx, rx) = oneshot::channel();
        self.engine_tx
            .send(EngineRequest::RegisterUserDictFromSelection { response: tx })
            .await
            .map_err(|_| zbus::fdo::Error::Failed("Engine not available".to_string()))?;
        let word = rx
            .await
            .map_err(|_| zbus::fdo::Error::Failed("Engine response failed".to_string()))?;
        unim_log!(
            "DBUS",
            "[DBus] RegisterUserDictFromSelection: word={}자",
            word.chars().count()
        );
        Ok(word)
    }

    /// 이모지 최근 사용(MRU) 조회 (PR #1 신규 RPC).
    ///
    /// **internal-only**: 외부 frontend 는 popup-service `org.atit.unim.Popup`
    /// interface 의 `GetEmojiRecent` 를 호출. 본 method 는 popup-service forward 전용.
    ///
    /// `~/.config/unim/emoji-recent.yaml` 에서 사용자별 MRU (최대 81개) 를 읽어
    /// 반환한다. 일반적으로는 `ShowEmojiPopupV2` 시그널의 `recent` payload 가
    /// frontend 에 푸시되므로 이 RPC 를 호출할 필요가 없지만, GUI 가 명시적
    /// refresh 가 필요할 때 사용한다.
    async fn get_emoji_recent(&self) -> zbus::fdo::Result<Vec<String>> {
        Ok(unim::emoji::load_recent())
    }

    /// 설정값 조회
    async fn get_config(&self, key: &str) -> zbus::fdo::Result<String> {
        let config = self.config.read().await;
        let value = match key {
            "korean_layout" => config.engine.korean.layout.clone(),
            "english_layout" => config.engine.english.layout.clone(),
            "default_category" => match config.engine.default_category {
                InputCategory::Korean => "Korean".to_string(),
                InputCategory::English => "English".to_string(),
            },
            "mode_sharing" => match config.engine.mode_sharing {
                unim::config::ModeSharingMode::Global => "Global".to_string(),
                unim::config::ModeSharingMode::PerApp => "PerApp".to_string(),
            },
            "toggle_keys" => config.engine.toggle_keys.join(","),
            "hanja_keys" => config.engine.hanja_keys.join(","),
            "korean_active_rule_sets" => match &config.engine.korean.active_rule_sets {
                // None → "default" sentinel (프로필 기본값 사용)
                None => "default".to_string(),
                // Some(vec![]) → "" (사용자 명시 All OFF)
                // Some(list)   → "a,b,c"
                Some(list) => list.join(","),
            },
            // Phase 8: korean_custom_layout 필드 폐지. korean_layout이 이제 프로필 이름
            // 문자열을 직접 담는다. 호환성 — 구 클라이언트가 이 키로 조회 시 동일값 반환.
            "korean_custom_layout" => config.engine.korean.layout.clone(),
            "auto_typefix" => config.engine.auto_typefix.enabled.to_string(),
            "auto_typefix_forward" => config.engine.auto_typefix.forward.to_string(),
            "auto_typefix_reverse" => config.engine.auto_typefix.reverse.to_string(),
            "auto_typefix_kor_threshold" => {
                config.engine.auto_typefix.kor_syllable_threshold.to_string()
            }
            "auto_typefix_eng_min_length" => {
                config.engine.auto_typefix.eng_word_min_length.to_string()
            }
            "auto_typefix_forward_time_window_ms" => {
                config.engine.auto_typefix.forward_time_window_ms.to_string()
            }
            "auto_typefix_reverse_time_window_ms" => {
                config.engine.auto_typefix.reverse_time_window_ms.to_string()
            }
            "auto_typefix_skip_on_english_word" => {
                config.engine.auto_typefix.skip_on_english_word.to_string()
            }
            "auto_typefix_skip_on_complete_syllable" => {
                config.engine.auto_typefix.skip_on_complete_syllable.to_string()
            }
            "auto_typefix_rollback_detection" => {
                config.engine.auto_typefix.rollback_detection.to_string()
            }
            "auto_typefix_tentative_expiry_hours" => {
                config.engine.auto_typefix.tentative_expiry_hours.to_string()
            }
            "auto_typefix_observation_timeout_secs" => {
                config.engine.auto_typefix.observation_timeout_secs.to_string()
            }
            "auto_typefix_user_dict_enabled" => {
                config.engine.auto_typefix.user_dict_enabled.to_string()
            }
            // ATF 토글 단축키 3종 (옵트인, 쉼표 구분 KeyCode 이름 — toggle_keys 규약).
            "auto_typefix_toggle_enabled_keys" => {
                config.engine.auto_typefix.toggle_enabled_keys.join(",")
            }
            "auto_typefix_toggle_forward_keys" => {
                config.engine.auto_typefix.toggle_forward_keys.join(",")
            }
            "auto_typefix_toggle_reverse_keys" => {
                config.engine.auto_typefix.toggle_reverse_keys.join(",")
            }
            // 음성 입력 토글 단축키 (쉼표 구분, ATF 토글키와 같은 표기).
            "voice_toggle_keys" => config.engine.voice.toggle_keys.join(","),
            // 음성 막대·톱니 창이 읽고 쓰는 값 (확장 `voice_bar.js`·popup-service).
            "voice_backend" => config.engine.voice.backend.as_str().to_string(),
            "voice_model" => config.engine.voice.model.as_str().to_string(),
            "voice_engine" => config.engine.voice.engine.as_str().to_string(),
            "voice_bar_visible" => config.engine.voice.bar_visible.to_string(),
            "voice_beep" => config.engine.voice.beep.to_string(),
            "voice_microphone" => config.engine.voice.microphone.clone(),
            "voice_key_interrupt" => config.engine.voice.key_interrupt.as_str().to_string(),
            // 설정이 아니라 런타임 상태: 음성 입력이 듣는 중이면 "true". 프런트가 "조합 없을 때
            // Esc 바이패스"를 데몬 전달로 바꿀지 컨텍스트 생성 때 한 번 읽는 용도(이후는
            // 음성 서비스 `StateChanged` 를 직접 구독).
            "voice_active" => crate::voice_client::is_active().to_string(),
            "auto_english" => config.engine.auto_english.enabled.to_string(),
            "auto_english_keys" => config.engine.auto_english.trigger_keys.join(","),
            "toggle_announce_beep" => config.engine.toggle_announce_beep.to_string(),
            "ignore_key_repeat" => config.engine.ignore_key_repeat.to_string(),
            // 상용구 5키 — 쉼표 구분 목록은 ATF 토글키와 같은 표기.
            "snippet_enabled" => config.engine.snippet.enabled.to_string(),
            "snippet_trigger" => config.engine.snippet.trigger.clone(),
            "snippet_exclude_apps" => config.engine.snippet.exclude_apps.join(","),
            "snippet_register_keys" => config.engine.snippet.register_keys.join(","),
            "snippet_undo_keys" => config.engine.snippet.undo_keys.join(","),
            // 상황 알림(토스트) 6키 — NOTIFY_SPEC §5.
            "notify_enabled" => config.engine.notify.enabled.to_string(),
            "notify_duration_ms" => config.engine.notify.duration_ms.to_string(),
            "notify_language" => config.engine.notify.language.as_str().to_string(),
            "notify_show_text" => config.engine.notify.show_text.to_string(),
            "notify_corner" => config.engine.notify.corner.as_str().to_string(),
            "notify_events" => config.engine.notify.events.join(","),
            "app_rules" => serde_json::to_string(&config.engine.app_rules).unwrap_or_default(),
            // 모아치기 설정 (supports_moachigi 자판 전용)
            "korean_bidirectional_combine" => match config.engine.korean.bidirectional_combine {
                None => "default".to_string(),
                Some(v) => v.to_string(),
            },
            "korean_chord_window_ms" => match config.engine.korean.chord_window_ms {
                None => "default".to_string(),
                Some(v) => v.to_string(),
            },
            // 끌어오기 늘여쓰기 되돌리기 (supports_vowel_pull 자판 전용, 기본 true)
            "korean_vowel_pull_stretch_cancel" => {
                config.engine.korean.vowel_pull.stretch_cancel.to_string()
            }
            // 홀로 연타 쌍초성 + Space → 낱자음 둘: layout(자판 명세를 따름, 기본)·on·off
            "korean_unpack_lone_double" => config.engine.korean.unpack_lone_double.as_str().to_string(),
            _ => {
                return Err(zbus::fdo::Error::InvalidArgs(format!(
                    "Unknown key: {}",
                    key
                )))
            }
        };
        Ok(value)
    }

    /// 설정값 변경 및 시그널 브로드캐스트
    async fn set_config(
        &self,
        #[zbus(signal_context)] signal_ctx: SignalContext<'_>,
        key: &str,
        value: &str,
    ) -> zbus::fdo::Result<()> {
        {
            let mut config = self.config.write().await;
            match key {
                "korean_layout" => {
                    // Phase 8: 프로필 이름 문자열을 직접 수용. 레거시 enum 이름·별칭은
                    // normalize_korean_layout_name()이 정식 이름으로 승격.
                    let trimmed = value.trim();
                    if trimmed.is_empty() {
                        return Err(zbus::fdo::Error::InvalidArgs(
                            "korean_layout cannot be empty".to_string(),
                        ));
                    }
                    // GTK/CLI와 동일한 캐시 동작 — 이전 자판의 active_rule_sets 보존,
                    // 새 자판의 캐시된 값(있으면) 복원. switch_layout이 자판 정규화도 수행.
                    config.engine.korean.switch_layout(trimmed, None);
                }
                "english_layout" => {
                    // Phase 9: 프로필 이름 문자열 직접 수용. 레거시 enum 이름·소문자 별칭
                    // 모두 normalize_english_layout_name이 정식 이름으로 승격.
                    let trimmed = value.trim();
                    if trimmed.is_empty() {
                        return Err(zbus::fdo::Error::InvalidArgs(
                            "english_layout cannot be empty".to_string(),
                        ));
                    }
                    config.engine.english.layout =
                        unim::config::normalize_english_layout_name(trimmed);
                }
                "default_category" => {
                    config.engine.default_category = match value {
                        "Korean" => InputCategory::Korean,
                        "English" => InputCategory::English,
                        _ => {
                            return Err(zbus::fdo::Error::InvalidArgs(format!(
                                "Invalid value: {}",
                                value
                            )))
                        }
                    };
                }
                "mode_sharing" => {
                    config.engine.mode_sharing = match value {
                        "Global" => unim::config::ModeSharingMode::Global,
                        "PerApp" => unim::config::ModeSharingMode::PerApp,
                        _ => {
                            return Err(zbus::fdo::Error::InvalidArgs(format!(
                                "Invalid value: {}",
                                value
                            )))
                        }
                    };
                }
                "toggle_keys" => {
                    let keys: Vec<String> = value
                        .split(',')
                        .map(|s| s.trim().to_string())
                        .filter(|s| !s.is_empty())
                        .collect();
                    if keys.is_empty() {
                        return Err(zbus::fdo::Error::InvalidArgs(
                            "At least one key required".to_string(),
                        ));
                    }
                    if all_keys_invalid(&keys, |k| InputEngine::parse_switch_key(k).is_some()) {
                        return Err(zbus::fdo::Error::InvalidArgs(
                            "At least one valid key required".to_string(),
                        ));
                    }
                    warn_invalid_keys("toggle_keys", &keys, |k| {
                        InputEngine::parse_switch_key(k).is_some()
                    });
                    config.engine.toggle_keys = keys;
                }
                "hanja_keys" => {
                    let keys: Vec<String> = value
                        .split(',')
                        .map(|s| s.trim().to_string())
                        .filter(|s| !s.is_empty())
                        .collect();
                    if keys.is_empty() {
                        return Err(zbus::fdo::Error::InvalidArgs(
                            "At least one key required".to_string(),
                        ));
                    }
                    if all_keys_invalid(&keys, |k| InputEngine::parse_switch_key(k).is_some()) {
                        return Err(zbus::fdo::Error::InvalidArgs(
                            "At least one valid key required".to_string(),
                        ));
                    }
                    warn_invalid_keys("hanja_keys", &keys, |k| {
                        InputEngine::parse_switch_key(k).is_some()
                    });
                    config.engine.hanja_keys = keys;
                }
                "korean_active_rule_sets" => {
                    // value 의미 (CLI ConfigKey::KoreanActiveRuleSets와 동치):
                    //   "default" → None (프로필 기본값 사용)
                    //   ""        → Some(vec![]) (사용자 명시 All OFF)
                    //   "a,b,c"   → Some(vec!["a","b","c"])
                    let trimmed = value.trim();
                    if trimmed.eq_ignore_ascii_case("default") {
                        config.engine.korean.active_rule_sets = None;
                    } else {
                        let names: Vec<String> = trimmed
                            .split(',')
                            .map(|s| s.trim().to_string())
                            .filter(|s| !s.is_empty())
                            .collect();
                        config.engine.korean.active_rule_sets = Some(names);
                    }
                    // 현재 자판의 캐시 동기화 — 다음 자판 전환 시 본 상태가 보존된다.
                    config.engine.korean.cache_active_rule_sets();
                }
                "korean_custom_layout" => {
                    // Phase 8 호환: custom_layout 필드는 폐지되고 korean_layout이 문자열
                    // 이므로 이 키도 korean_layout을 직접 업데이트한다. 빈 문자열은
                    // 기본(ko_2bulstd)으로 복귀.
                    let trimmed = value.trim();
                    let target = if trimmed.is_empty() {
                        unim::config::KOREAN_LAYOUT_DUBEOLSIK.to_string()
                    } else {
                        trimmed.to_string()
                    };
                    // korean_layout과 동일한 캐시 동작.
                    config.engine.korean.switch_layout(&target, None);
                }
                "auto_typefix" => {
                    config.engine.auto_typefix.enabled = value
                        .parse()
                        .map_err(|_| zbus::fdo::Error::InvalidArgs("Invalid bool".to_string()))?;
                }
                "auto_typefix_forward" => {
                    config.engine.auto_typefix.forward = value
                        .parse()
                        .map_err(|_| zbus::fdo::Error::InvalidArgs("Invalid bool".to_string()))?;
                }
                "auto_typefix_reverse" => {
                    config.engine.auto_typefix.reverse = value
                        .parse()
                        .map_err(|_| zbus::fdo::Error::InvalidArgs("Invalid bool".to_string()))?;
                }
                "auto_typefix_kor_threshold" => {
                    let v: u8 = value.parse().map_err(|_| {
                        zbus::fdo::Error::InvalidArgs(format!("Invalid number: {}", value))
                    })?;
                    config.engine.auto_typefix.kor_syllable_threshold = v;
                    config.engine.auto_typefix.clamp_ranges();
                }
                "auto_typefix_eng_min_length" => {
                    let v: u8 = value.parse().map_err(|_| {
                        zbus::fdo::Error::InvalidArgs(format!("Invalid number: {}", value))
                    })?;
                    config.engine.auto_typefix.eng_word_min_length = v;
                    config.engine.auto_typefix.clamp_ranges();
                }
                "auto_typefix_forward_time_window_ms" => {
                    let v: u32 = value.parse().map_err(|_| {
                        zbus::fdo::Error::InvalidArgs(format!("Invalid number: {}", value))
                    })?;
                    config.engine.auto_typefix.forward_time_window_ms = v;
                    config.engine.auto_typefix.clamp_ranges();
                }
                "auto_typefix_reverse_time_window_ms" => {
                    let v: u32 = value.parse().map_err(|_| {
                        zbus::fdo::Error::InvalidArgs(format!("Invalid number: {}", value))
                    })?;
                    config.engine.auto_typefix.reverse_time_window_ms = v;
                    config.engine.auto_typefix.clamp_ranges();
                }
                "auto_typefix_skip_on_english_word" => {
                    config.engine.auto_typefix.skip_on_english_word = value
                        .parse()
                        .map_err(|_| zbus::fdo::Error::InvalidArgs("Invalid bool".to_string()))?;
                }
                "auto_typefix_skip_on_complete_syllable" => {
                    config.engine.auto_typefix.skip_on_complete_syllable = value
                        .parse()
                        .map_err(|_| zbus::fdo::Error::InvalidArgs("Invalid bool".to_string()))?;
                }
                "auto_typefix_rollback_detection" => {
                    config.engine.auto_typefix.rollback_detection = value
                        .parse()
                        .map_err(|_| zbus::fdo::Error::InvalidArgs("Invalid bool".to_string()))?;
                }
                "auto_typefix_tentative_expiry_hours" => {
                    let v: u16 = value.parse().map_err(|_| {
                        zbus::fdo::Error::InvalidArgs(format!("Invalid number: {}", value))
                    })?;
                    config.engine.auto_typefix.tentative_expiry_hours = v;
                    config.engine.auto_typefix.clamp_ranges();
                }
                "auto_typefix_observation_timeout_secs" => {
                    let v: u8 = value.parse().map_err(|_| {
                        zbus::fdo::Error::InvalidArgs(format!("Invalid number: {}", value))
                    })?;
                    config.engine.auto_typefix.observation_timeout_secs = v;
                    config.engine.auto_typefix.clamp_ranges();
                }
                "auto_typefix_user_dict_enabled" => {
                    config.engine.auto_typefix.user_dict_enabled = value
                        .parse()
                        .map_err(|_| zbus::fdo::Error::InvalidArgs("Invalid bool".to_string()))?;
                }
                // ATF 토글 단축키 3종: 빈 값이 유효하다(옵트인 해제 = 아무 키도 소비 안 함).
                // toggle_keys 와 달리 "최소 1개" 검증을 두지 않아 사용자가 키를 비울 수 있다.
                "auto_typefix_toggle_enabled_keys" => {
                    let keys: Vec<String> = value
                        .split(',')
                        .map(|s| s.trim().to_string())
                        .filter(|s| !s.is_empty())
                        .collect();
                    warn_invalid_keys("auto_typefix_toggle_enabled_keys", &keys, |k| {
                        InputEngine::parse_atf_hotkey(k).is_some()
                    });
                    config.engine.auto_typefix.toggle_enabled_keys = keys;
                }
                // 음성 입력 토글 단축키: 빈 값 유효(단축키 끄기). 표기·검증은 ATF 토글키와 동일.
                "voice_toggle_keys" => {
                    let keys: Vec<String> = value
                        .split(',')
                        .map(|s| s.trim().to_string())
                        .filter(|s| !s.is_empty())
                        .collect();
                    warn_invalid_keys("voice_toggle_keys", &keys, |k| {
                        InputEngine::parse_atf_hotkey(k).is_some()
                    });
                    config.engine.voice.toggle_keys = keys;
                }
                "voice_backend" => {
                    config.engine.voice.backend = unim::config::VoiceBackend::parse(value)
                        .ok_or_else(|| {
                            zbus::fdo::Error::InvalidArgs("Invalid voice backend".to_string())
                        })?;
                }
                // 엔진·모델은 서로 맞춘다(설정 앱·CLI 와 같은 규칙): 엔진을 바꾸면 다른 엔진의 고정
                // 모델은 자동으로, 다른 엔진의 모델을 고르면 엔진을 그 모델의 엔진으로.
                "voice_engine" => {
                    let engine = unim::config::VoiceEngine::parse_selectable(value).ok_or_else(|| {
                        zbus::fdo::Error::InvalidArgs("Invalid voice engine".to_string())
                    })?;
                    config.engine.voice.engine = engine;
                    config.engine.voice.model =
                        unim::voice_models::model_for_engine(engine, &config.engine.voice.model);
                }
                "voice_model" => {
                    let model = unim::config::VoiceModel::parse(value).ok_or_else(|| {
                        zbus::fdo::Error::InvalidArgs("Invalid voice model".to_string())
                    })?;
                    config.engine.voice.engine =
                        unim::voice_models::engine_for_model(config.engine.voice.engine, &model);
                    config.engine.voice.model = model;
                }
                "voice_key_interrupt" => {
                    config.engine.voice.key_interrupt = unim::config::VoiceKeyInterrupt::parse(value)
                        .ok_or_else(|| {
                            zbus::fdo::Error::InvalidArgs("Invalid voice key interrupt".to_string())
                        })?;
                }
                "voice_bar_visible" => {
                    config.engine.voice.bar_visible = value
                        .parse()
                        .map_err(|_| zbus::fdo::Error::InvalidArgs("Invalid bool".to_string()))?;
                }
                "voice_beep" => {
                    config.engine.voice.beep = value
                        .parse()
                        .map_err(|_| zbus::fdo::Error::InvalidArgs("Invalid bool".to_string()))?;
                }
                // 마이크 장치 이름. 빈 값 = 시스템 기본. 제어 문자는 거른다(녹음 프로그램 인자로 넘어감).
                "voice_microphone" => {
                    let v = value.trim();
                    if v.chars().any(|c| c.is_control()) || v.len() > 256 {
                        return Err(zbus::fdo::Error::InvalidArgs(
                            "Invalid microphone name".to_string(),
                        ));
                    }
                    config.engine.voice.microphone = v.to_string();
                }
                "auto_typefix_toggle_forward_keys" => {
                    let keys: Vec<String> = value
                        .split(',')
                        .map(|s| s.trim().to_string())
                        .filter(|s| !s.is_empty())
                        .collect();
                    warn_invalid_keys("auto_typefix_toggle_forward_keys", &keys, |k| {
                        InputEngine::parse_atf_hotkey(k).is_some()
                    });
                    config.engine.auto_typefix.toggle_forward_keys = keys;
                }
                "auto_typefix_toggle_reverse_keys" => {
                    let keys: Vec<String> = value
                        .split(',')
                        .map(|s| s.trim().to_string())
                        .filter(|s| !s.is_empty())
                        .collect();
                    warn_invalid_keys("auto_typefix_toggle_reverse_keys", &keys, |k| {
                        InputEngine::parse_atf_hotkey(k).is_some()
                    });
                    config.engine.auto_typefix.toggle_reverse_keys = keys;
                }
                "auto_english" => {
                    config.engine.auto_english.enabled = value
                        .parse()
                        .map_err(|_| zbus::fdo::Error::InvalidArgs("Invalid bool".to_string()))?;
                }
                "auto_english_keys" => {
                    let keys: Vec<String> = value
                        .split(',')
                        .map(|s| s.trim().to_string())
                        .filter(|s| !s.is_empty())
                        .collect();
                    if keys.is_empty() {
                        return Err(zbus::fdo::Error::InvalidArgs(
                            "At least one key required".to_string(),
                        ));
                    }
                    if all_keys_invalid(&keys, InputEngine::is_valid_auto_english_key) {
                        return Err(zbus::fdo::Error::InvalidArgs(
                            "At least one valid key required".to_string(),
                        ));
                    }
                    warn_invalid_keys("auto_english_keys", &keys, |k| {
                        InputEngine::is_valid_auto_english_key(k)
                    });
                    config.engine.auto_english.trigger_keys = keys;
                }
                // 상용구: 트리거는 `snippet::validate_trigger`, 단축키 목록은 ATF 토글키와 같은
                // `parse_atf_hotkey` 문법. 빈 단축키 목록은 정상 옵트아웃이지만, 항목 하나라도
                // 엔진이 버리는 표기면 반려한다(조용히 기능이 꺼지는 것을 막는다).
                "snippet_enabled" => {
                    config.engine.snippet.enabled = value
                        .parse()
                        .map_err(|_| zbus::fdo::Error::InvalidArgs("Invalid bool".to_string()))?;
                }
                "snippet_trigger" => {
                    unim::snippet::validate_trigger(value).map_err(|_| {
                        zbus::fdo::Error::InvalidArgs("Invalid snippet trigger".to_string())
                    })?;
                    config.engine.snippet.trigger = value.to_string();
                }
                "snippet_exclude_apps" => {
                    config.engine.snippet.exclude_apps = value
                        .split(',')
                        .map(|s| s.trim().to_string())
                        .filter(|s| !s.is_empty())
                        .collect();
                }
                "snippet_register_keys" | "snippet_undo_keys" => {
                    let keys: Vec<String> = value
                        .split(',')
                        .map(|s| s.trim().to_string())
                        .filter(|s| !s.is_empty())
                        .collect();
                    if keys
                        .iter()
                        .any(|k| InputEngine::parse_atf_hotkey(k).is_none())
                    {
                        warn_invalid_keys(key, &keys, |k| {
                            InputEngine::parse_atf_hotkey(k).is_some()
                        });
                        return Err(zbus::fdo::Error::InvalidArgs(format!(
                            "Invalid key notation ({})",
                            key
                        )));
                    }
                    if key == "snippet_register_keys" {
                        config.engine.snippet.register_keys = keys;
                    } else {
                        config.engine.snippet.undo_keys = keys;
                    }
                }
                "toggle_announce_beep" => {
                    config.engine.toggle_announce_beep = value
                        .parse()
                        .map_err(|_| zbus::fdo::Error::InvalidArgs("Invalid bool".to_string()))?;
                }
                "ignore_key_repeat" => {
                    config.engine.ignore_key_repeat = value
                        .parse()
                        .map_err(|_| zbus::fdo::Error::InvalidArgs("Invalid bool".to_string()))?;
                }
                "notify_enabled" => {
                    config.engine.notify.enabled = value
                        .parse()
                        .map_err(|_| zbus::fdo::Error::InvalidArgs("Invalid bool".to_string()))?;
                }
                "notify_duration_ms" => {
                    let v: u32 = value.parse().map_err(|_| {
                        zbus::fdo::Error::InvalidArgs(format!("Invalid number: {}", value))
                    })?;
                    config.engine.notify.duration_ms = v;
                    config.engine.notify.clamp_ranges();
                }
                "notify_language" => {
                    config.engine.notify.language = unim::config::NotifyLanguage::parse(value)
                        .ok_or_else(|| {
                            zbus::fdo::Error::InvalidArgs(format!(
                                "Invalid notify_language: {} (auto|ko|en)",
                                value
                            ))
                        })?;
                }
                "notify_show_text" => {
                    config.engine.notify.show_text = value
                        .parse()
                        .map_err(|_| zbus::fdo::Error::InvalidArgs("Invalid bool".to_string()))?;
                }
                "notify_corner" => {
                    config.engine.notify.corner = unim::config::NotifyCorner::parse(value)
                        .ok_or_else(|| {
                            zbus::fdo::Error::InvalidArgs(format!(
                                "Invalid notify_corner: {}",
                                value
                            ))
                        })?;
                }
                // 이벤트 목록: 빈 값이 유효하다(모두 끔). 미지 원소는 게이트가 무시하므로 저장한다.
                "notify_events" => {
                    config.engine.notify.events = value
                        .split(',')
                        .map(|s| s.trim().to_string())
                        .filter(|s| !s.is_empty())
                        .collect();
                }
                "app_rules" => {
                    let rules: Vec<unim::config::AppRule> =
                        serde_json::from_str(value).map_err(|e| {
                            zbus::fdo::Error::InvalidArgs(format!("Invalid JSON: {}", e))
                        })?;
                    config.engine.app_rules = rules;
                }
                // 모아치기 설정
                "korean_bidirectional_combine" => {
                    if value.is_empty() || value == "default" {
                        config.engine.korean.bidirectional_combine = None;
                    } else {
                        let v: bool = value.parse().map_err(|_| {
                            zbus::fdo::Error::InvalidArgs("Invalid bool".to_string())
                        })?;
                        config.engine.korean.bidirectional_combine = Some(v);
                    }
                }
                "korean_vowel_pull_stretch_cancel" => {
                    let v: bool = value
                        .parse()
                        .map_err(|_| zbus::fdo::Error::InvalidArgs("Invalid bool".to_string()))?;
                    config.engine.korean.vowel_pull.stretch_cancel = v;
                }
                "korean_unpack_lone_double" => {
                    config.engine.korean.unpack_lone_double =
                        unim::config::UnpackLoneDouble::parse(value).ok_or_else(|| {
                            zbus::fdo::Error::InvalidArgs(
                                "Invalid value (layout, on, off)".to_string(),
                            )
                        })?;
                }
                "korean_chord_window_ms" => {
                    if value.is_empty() || value == "default" {
                        config.engine.korean.chord_window_ms = None;
                    } else {
                        let v: u16 = value.parse().map_err(|_| {
                            zbus::fdo::Error::InvalidArgs(format!("Invalid number: {}", value))
                        })?;
                        KoreanConfig::validate_chord_window_ms(Some(v)).map_err(|e| {
                            zbus::fdo::Error::InvalidArgs(e)
                        })?;
                        config.engine.korean.chord_window_ms = Some(v);
                    }
                }
                _ => {
                    return Err(zbus::fdo::Error::InvalidArgs(format!(
                        "Unknown key: {}",
                        key
                    )))
                }
            }
            // 파일에도 저장
            //
            // 저장 성공 시 mtime 스냅샷을 방금 쓴 파일 시간으로 동기화한다
            // (`save_to_path` 는 `last_modified` 를 갱신하지 않는다).
            //
            // ⚠️ **지금은 동작 변화가 없는 예방적 조치다.** 이 크레이트의
            // `Arc<RwLock<Config>>` 는 `reload_if_changed()` 를 한 번도 타지 않으므로
            // (프로덕션 호출자는 `engine_worker.rs` 와 `unim-capi/src/lib.rs` 뿐)
            // 자기 메아리 리로드가 애초에 일어나지 않고, `last_modified` 는
            // `#[serde(skip)]` 이라 직렬화 결과에도 영향이 없다. 훗날 이 Config 에
            // mtime 폴링을 붙였을 때 낡은 스냅샷이 자기 저장을 외부 변경으로
            // 오인하는 함정을 미리 막아 둔다.
            // (엔진 워커는 자기 소유 Config 를 따로 들고 파일 mtime 으로만
            //  SetConfig 를 알아채므로, 그쪽 리로드는 이 동기화의 영향을 받지
            //  않는다 — 조합 단절 방지는 engine_worker 의 지연 재구성이 담당.)
            if let Err(e) = config.save_to_default_path() {
                unim_log!("DBUS", "[DBus] Config save failed: {}", e);
            } else {
                config.sync_last_modified();
            }
        }

        // 시그널 브로드캐스트
        // voice_microphone 은 저장된 값이 trim 된 값이므로 신호도 같은 값으로 보낸다.
        let value = if key == "voice_microphone" { value.trim() } else { value };
        Self::config_changed(&signal_ctx, key, value).await?;
        unim_log!("DBUS", "[DBus] Config changed: {} = {}", key, value);
        Ok(())
    }

    /// 전체 설정을 YAML 문자열로 조회 (`~/.config/unim/config.yaml`와 동일 포맷)
    ///
    /// 클라이언트가 단일 메서드 호출로 전체 설정을 읽을 수 있다.
    async fn get_config_yaml(&self) -> zbus::fdo::Result<String> {
        let config = self.config.read().await;
        let yaml = serde_yaml::to_string(&*config)
            .map_err(|e| zbus::fdo::Error::Failed(format!("Config YAML 직렬화 실패: {}", e)))?;
        Ok(yaml)
    }

    /// 전체 설정을 JSON 문자열로 조회
    ///
    /// `ConfigChangedJson` signal payload와 동일한 직렬화. GNOME extension 등
    /// JS 클라이언트가 YAML 파서 없이 시작 시점의 전체 Config를 읽기 위한 메서드.
    async fn get_config_json(&self) -> zbus::fdo::Result<String> {
        let config = self.config.read().await;
        let json = serde_json::to_string(&*config)
            .map_err(|e| zbus::fdo::Error::Failed(format!("Config JSON 직렬화 실패: {}", e)))?;
        Ok(json)
    }

    /// 전체 설정을 YAML 문자열로 수신하여 저장·반영·브로드캐스트
    ///
    /// 동작 순서:
    /// 1. YAML 파싱 — 실패 시 `InvalidArgs`
    /// 2. `AutoTypeFixConfig::clamp_ranges()` 방어 호출
    /// 3. `save_to_default_path()` — 실패 시 `Failed`
    /// 4. 공유 Config(Arc<RwLock>) 갱신 (lock 범위 최소화)
    /// 5. lock 해제 후 `ConfigChangedJson` signal 방출 (payload = JSON)
    async fn set_config_yaml(
        &self,
        #[zbus(signal_context)] signal_ctx: SignalContext<'_>,
        yaml: String,
    ) -> zbus::fdo::Result<()> {
        // 0. 크기 상한 — 실제 설정 파일은 수십 KB 다. 큰 문서로 데몬 메모리·CPU 를 묶지 않게 한다.
        if yaml.len() > MAX_CONFIG_YAML_BYTES {
            return Err(zbus::fdo::Error::InvalidArgs(format!(
                "YAML 이 너무 크다({} 바이트, 상한 {})",
                yaml.len(),
                MAX_CONFIG_YAML_BYTES
            )));
        }
        // 1. 파싱
        let mut new_config: Config = serde_yaml::from_str(&yaml)
            .map_err(|e| zbus::fdo::Error::InvalidArgs(format!("YAML 파싱 실패: {}", e)))?;

        // 2. 범위 방어
        new_config.engine.auto_typefix.clamp_ranges();
        new_config.engine.notify.clamp_ranges();

        // 2.5. 키 목록 진단 — 설정앱(GTK 레거시·Slint 공통)의 실제 쓰기 경로는 legacy
        // SetConfig 가 아니라 이 메서드다. 전 항목 무효인 필수 키 목록은 SetConfig 와
        // 동일 정책으로 반려하고(엔진 파서가 전부 걸러 빈 목록 저장과 동일해짐),
        // 부분 무효는 경고 로그만 남기고 저장한다(warn-not-block).
        {
            use unim::input_engine::InputEngine;
            let eng = &new_config.engine;
            type KeyCheckEntry<'a> = (&'a str, &'a [String], fn(&str) -> bool);
            let required: [KeyCheckEntry; 3] = [
                ("toggle_keys", &eng.toggle_keys, |k| {
                    InputEngine::parse_switch_key(k).is_some()
                }),
                ("hanja_keys", &eng.hanja_keys, |k| {
                    InputEngine::parse_switch_key(k).is_some()
                }),
                (
                    "auto_english_keys",
                    &eng.auto_english.trigger_keys,
                    InputEngine::is_valid_auto_english_key,
                ),
            ];
            for (field, keys, is_valid) in required {
                if all_keys_invalid(keys, is_valid) {
                    return Err(zbus::fdo::Error::InvalidArgs(format!(
                        "At least one valid key required ({})",
                        field
                    )));
                }
                warn_invalid_keys(field, keys, is_valid);
            }
            // ATF 토글 3종은 빈 목록이 정상 옵트아웃 — 경고만.
            let atf = &eng.auto_typefix;
            let is_atf = |k: &str| InputEngine::parse_atf_hotkey(k).is_some();
            warn_invalid_keys("auto_typefix_toggle_enabled_keys", &atf.toggle_enabled_keys, is_atf);
            warn_invalid_keys("auto_typefix_toggle_forward_keys", &atf.toggle_forward_keys, is_atf);
            warn_invalid_keys("auto_typefix_toggle_reverse_keys", &atf.toggle_reverse_keys, is_atf);
            // 음성 입력 토글 단축키도 빈 목록이 정상 옵트아웃 — 경고만.
            warn_invalid_keys("voice_toggle_keys", &eng.voice.toggle_keys, is_atf);
            // 상용구: 엔진이 버리는 표기·규칙 밖 트리거는 기본값/무시로 읽히므로 경고만 한다
            // (손으로 고친 값 하나가 다른 설정 저장까지 막지 않게). 단일 키 SetConfig 는 반려한다.
            warn_invalid_keys("snippet_register_keys", &eng.snippet.register_keys, is_atf);
            warn_invalid_keys("snippet_undo_keys", &eng.snippet.undo_keys, is_atf);
            if unim::snippet::validate_trigger(&eng.snippet.trigger).is_err() {
                unim_log!(
                    "DBUS",
                    "[DBus] SetConfigYaml snippet_trigger: 규칙 밖 표기 — 엔진이 기본값(..)으로 읽음"
                );
            }
        }

        // 3. 파일 저장
        if let Err(e) = new_config.save_to_default_path() {
            unim_log!("DBUS", "[DBus] SetConfigYaml save 실패: {}", e);
            return Err(zbus::fdo::Error::Failed(format!(
                "Config 파일 저장 실패: {}",
                e
            )));
        }

        // 4. 공유 Config 갱신 — lock 스코프 최소화
        let json = {
            let mut cfg = self.config.write().await;
            *cfg = new_config;
            // 방금 쓴 파일의 mtime 을 스냅샷에 반영 — 예방적 조치이며 현재는
            // 동작 변화가 없다(근거는 set_config 쪽 주석).
            cfg.sync_last_modified();
            // JSON 직렬화도 lock 안에서 (Config 복제 비용 회피)
            serde_json::to_string(&*cfg)
                .map_err(|e| zbus::fdo::Error::Failed(format!("Config JSON 직렬화 실패: {}", e)))?
        };
        // lock drop 완료

        // 5. signal 방출 — payload는 JSON (GNOME extension JS 호환성)
        Self::config_changed_json(&signal_ctx, &json).await?;

        unim_log!(
            "DBUS",
            "[DBus] SetConfigYaml: {} bytes, ConfigChangedJson emitted ({} bytes)",
            yaml.len(),
            json.len()
        );
        Ok(())
    }

    // =========================================
    // 외부 트리거 액션 — 글로벌(InputContext 비보유) 진입점
    // =========================================

    /// 외부 단축키 도구(KDE System Settings, Hyprland config, Sway, AHK 등)가 호출하는
    /// **InputContext 비보유** 트리거. CLI wrapper(`unim-cli trigger <action>`)도 동일 경로 사용.
    ///
    /// `InputContextHandler::trigger_action`은 GNOME extension처럼 자체 InputContext를 가진
    /// 클라이언트를 위한 것이고, 본 메서드는 **어느 컨텍스트인지 알 수 없는** 환경에서
    /// 동일한 동작을 가능하게 한다. cursor 좌표는 마지막으로 보고된 전역 캐시 사용.
    ///
    /// 지원 액션:
    /// - `"emoji_popup"`: Standalone 모드에서 `ShowEmojiPopupV2` 시그널 발행. Embedded 모드는 no-op.
    ///
    /// 알 수 없는 액션은 경고 로그만 남기고 `Ok(())` — 향후 액션 추가 시 호환성 보장.
    ///
    /// **시그널 발행 경로**: 기존 GUI 구독(`path_namespace=/org/atit/unim`,
    /// `interface=org.atit.unim.InputContext`)을 그대로 활용하기 위해 `ShowEmojiPopupV2`를
    /// `org.atit.unim.InputContext` 인터페이스로 InputMethod path에서 수동 발행한다.
    /// (별도 InputMethod-level signal을 추가하면 zbus `#[proxy]` 매크로 충돌 발생.)
    async fn trigger_action(&self, action: &str) -> zbus::fdo::Result<()> {
        unim_log!("DBUS", "[DBus] TriggerAction(global): action='{}'", action);
        match action {
            "emoji_popup" => {
                let english_layout = {
                    let cfg = self.config.read().await;
                    cfg.engine.english.layout.clone()
                };
                let (x, y, w, h) = *self.last_cursor_rect.lock().unwrap();
                // 마지막 실제 입력 컨텍스트 path가 있으면 그 path에서 시그널 발행
                // (없으면 InputMethod path fallback — 1번 작업의 기존 동작 유지)
                let target_path_str = self
                    .last_active_input_context_path
                    .lock()
                    .unwrap()
                    .clone()
                    .unwrap_or_else(|| crate::INPUT_METHOD_PATH.to_string());
                let path = zbus::zvariant::ObjectPath::try_from(target_path_str.as_str())
                    .map_err(|e| zbus::fdo::Error::Failed(format!("Invalid path: {}", e)))?;
                let (target_cat_id, items, top_row, recent, categories, home_row) =
                    build_emoji_show_payload(&english_layout);
                let result = self
                    .connection
                    .emit_signal(
                        None::<&str>,
                        &path,
                        "org.atit.unim.InputContext",
                        "ShowEmojiPopupV2",
                        &(
                            target_cat_id.as_str(),
                            items.clone(),
                            top_row.as_str(),
                            recent.clone(),
                            categories.clone(),
                            x,
                            y,
                            w,
                            h,
                            home_row.as_str(),
                        ),
                    )
                    .await;
                if let Err(e) = result {
                    unim_log!("DBUS", "[DBus] ShowEmojiPopupV2(global) 발행 실패: {}", e);
                } else {
                    unim_log!(
                        "DBUS",
                        "[DBus] ShowEmojiPopupV2(global) 시그널 발행: path={}, cat='{}', items={}, recent={}, cats={}, pos=({},{},{},{}), home={}자",
                        target_path_str,
                        target_cat_id,
                        items.len(),
                        recent.len(),
                        categories.len(),
                        x,
                        y,
                        w,
                        h,
                        home_row.chars().count()
                    );
                }
            }
            "notify_test" => {
                // 알림 검증용(L2·L3): 게이트(중복 억제·events)는 거치지 않고 enabled 만 본다.
                let cfg = self.config.read().await.engine.notify.clone();
                if !cfg.enabled {
                    unim_log!("DBUS", "[DBus] TriggerAction(global): notify_test — notify.enabled=false 라 무시");
                } else if let Some(tx) = &self.notify_tx {
                    let lang = unim::notify::Lang::resolve(
                        cfg.language,
                        crate::notify_task::detect_auto_lang(),
                    );
                    if tx.try_send(NotifyOut::test(&cfg, lang)).is_err() {
                        unim_log!("DBUS", "[DBus] TriggerAction(global): notify_test 채널 가득 참 — 폐기");
                    }
                } else {
                    unim_log!("DBUS", "[DBus] TriggerAction(global): notify_test — 알림 채널 미연결");
                }
            }
            other => {
                unim_log!(
                    "DBUS",
                    "[DBus] TriggerAction(global): 알 수 없는 action='{}' — 무시 (호환성 유지)",
                    other
                );
            }
        }
        Ok(())
    }

    /// 이모지 팝업 카테고리 변경 — **internal-only** (popup-service forward 전용).
    /// 외부 frontend 는 popup-service `org.atit.unim.Popup::SetEmojiCategory` 호출.
    ///
    /// 동작:
    /// 1. 워커에 `SetEmojiCategory { idx }` 보내 마지막 포커스 컨텍스트의 popup_state
    ///    (PopupKind::Emoji) 의 cat_index/items 를 갱신.
    /// 2. 워커가 갱신된 payload (target_cat_id, items, top_row, recent, categories)
    ///    를 응답으로 돌려주면 `ShowEmojiPopupV2` 시그널을 `last_active_input_context_path`
    ///    경로로 재발행하여 모든 V2 구독자(GTK4 GUI, GNOME extension, XIM, Wayland)가
    ///    동일하게 카테고리 전환에 반응하도록 한다.
    ///
    /// emoji popup 이 활성화되지 않았거나 idx 가 범위 밖이면 워커가 `None` 을 반환하여
    /// 시그널 발행을 생략한다 (호환성: RPC 자체는 실패하지 않는다).
    async fn set_emoji_category(&self, idx: u32) -> zbus::fdo::Result<()> {
        let (tx, rx) = oneshot::channel();
        if self
            .engine_tx
            .send(EngineRequest::SetEmojiCategory { idx, response: tx })
            .await
            .is_err()
        {
            unim_log!(
                "DBUS",
                "[DBus] SetEmojiCategory(idx={}): 엔진 워커 송신 실패",
                idx
            );
            return Ok(());
        }
        let (payload, render) = match rx.await {
            Ok(Some(t)) => t,
            Ok(None) => {
                unim_log!(
                    "DBUS",
                    "[DBus] SetEmojiCategory(idx={}): emoji popup 비활성 또는 idx 범위 밖 — 시그널 재발행 skip",
                    idx
                );
                return Ok(());
            }
            Err(_) => {
                unim_log!(
                    "DBUS",
                    "[DBus] SetEmojiCategory(idx={}): 응답 채널 수신 실패",
                    idx
                );
                return Ok(());
            }
        };

        let (x, y, w, h) = *self.last_cursor_rect.lock().unwrap();
        let target_path_str = self
            .last_active_input_context_path
            .lock()
            .unwrap()
            .clone()
            .unwrap_or_else(|| crate::INPUT_METHOD_PATH.to_string());
        let path = match zbus::zvariant::ObjectPath::try_from(target_path_str.as_str()) {
            Ok(p) => p,
            Err(e) => {
                unim_log!(
                    "DBUS",
                    "[DBus] SetEmojiCategory: 잘못된 path '{}': {} — skip",
                    target_path_str,
                    e
                );
                return Ok(());
            }
        };
        let result = self
            .connection
            .emit_signal(
                None::<&str>,
                &path,
                "org.atit.unim.InputContext",
                "ShowEmojiPopupV2",
                &(
                    payload.target_cat_id.as_str(),
                    payload.items.clone(),
                    payload.top_row.as_str(),
                    payload.recent.clone(),
                    payload.categories.clone(),
                    x,
                    y,
                    w,
                    h,
                    payload.home_row.as_str(),
                ),
            )
            .await;
        if let Err(e) = result {
            unim_log!(
                "DBUS",
                "[DBus] SetEmojiCategory ShowEmojiPopupV2 발행 실패: {}",
                e
            );
        } else {
            unim_log!(
                "DBUS",
                "[DBus] SetEmojiCategory(idx={}) ShowEmojiPopupV2 재발행: path={}, cat='{}', items={}, recent={}, cats={}",
                idx,
                target_path_str,
                payload.target_cat_id,
                payload.items.len(),
                payload.recent.len(),
                payload.categories.len()
            );
        }

        // PopupRender 도 동반 발행 — 평면 cells 기반으로 동작하는 frontend
        // (GNOME extension PopupView 등) 가 grid 를 즉시 갱신할 수 있도록.
        // 누락 시 카테고리 탭을 클릭해도 셀이 안 바뀌는 버그가 발생.
        if let Some(rs) = render {
            let render_result = self
                .connection
                .emit_signal(
                    None::<&str>,
                    &path,
                    "org.atit.unim.InputContext",
                    "PopupRender",
                    &(
                        rs.kind,
                        (
                            rs.target.clone(),
                            rs.header_text.clone(),
                            rs.footer_text.clone(),
                            rs.expand_text.clone(),
                        ),
                        (
                            rs.rows,
                            rs.cols,
                            rs.sel_row,
                            rs.sel_col,
                            rs.current_page,
                            rs.total_pages,
                        ),
                        (rs.show_footer, rs.expand_visible),
                        rs.cells.clone(),
                        rs.col_headers.clone(),
                        rs.row_headers.clone(),
                        rs.tab_labels.clone(),
                        rs.active_tab_index,
                    ),
                )
                .await;
            if let Err(e) = render_result {
                unim_log!(
                    "DBUS",
                    "[DBus] SetEmojiCategory PopupRender 발행 실패: {}",
                    e
                );
            } else {
                unim_log!(
                    "DBUS",
                    "[DBus] SetEmojiCategory(idx={}) PopupRender 재발행: cells={}, page={}/{}",
                    idx,
                    rs.cells.len(),
                    rs.current_page + 1,
                    rs.total_pages
                );
            }
        }

        Ok(())
    }

    /// 글로벌 이모지 커밋 — **internal-only** (popup-service forward 전용).
    /// 외부 frontend 는 popup-service `org.atit.unim.Popup::CommitEmoji` 호출.
    ///
    /// GNOME extension은 자체 InputContext를 가지나, GTK4_IM_MODULE=unim 환경에서는
    /// extension의 context로 commit하면 GTK4_IM 모듈을 우회하여 사용자 앱에 도달하지 못한다.
    /// 본 메서드는 마지막으로 포커스를 받은 **실제 입력 컨텍스트 path**(`last_active_input_context_path`)로
    /// `CommitText` / `HidePopup` 시그널을 redirect하여 GTK4_IM·Qt·XIM 모듈이 받아 사용자 앱에
    /// 그대로 commit되게 한다. emoji MRU 즐겨찾기 갱신도 함께 수행.
    ///
    /// `last_active_input_context_path`가 비어있거나 path가 더이상 유효하지 않으면 경고 로그만
    /// 남기고 `Ok(())` 반환 — 호환성을 위해 실패하지 않는다.
    async fn commit_emoji(&self, emoji: &str) -> zbus::fdo::Result<()> {
        if emoji.is_empty() {
            return Ok(());
        }
        // MRU 최근 사용 갱신 (~/.config/unim/emoji-recent.yaml).
        unim::emoji::touch_recent(emoji);

        let target_path_str = match self.last_active_input_context_path.lock().unwrap().clone() {
            Some(p) => p,
            None => {
                unim_log!(
                    "DBUS",
                    "[DBus] CommitEmoji(global): last_active 없음 — MRU 만 갱신, popup state cleanup skip"
                );
                return Ok(());
            }
        };

        // last_active path → context_id 추출 (e.g., "/org/atit/unim/InputContext_5" → 5).
        // 추출 실패해도 cleanup 은 popup-owner 라우팅으로 fallback.
        let caller_id = context_id_from_path(&target_path_str).unwrap_or(0);

        // engine popup_state 정리 — 키보드 엔터(SelectAtIndex) 와 동일하게
        // cancel_emoji_popup() 호출. popup-owner 라우팅으로 popup 살아있는 context 처리.
        let (cleanup_tx, cleanup_rx) = oneshot::channel();
        let cleanup_send = self.engine_tx.send(EngineRequest::CancelEmojiPopup {
            context_id: caller_id,
            committed: true,
            response: cleanup_tx,
        }).await;
        if cleanup_send.is_ok() {
            match cleanup_rx.await {
                Ok(Some(cleaned_id)) => unim_log!(
                    "DBUS",
                    "[DBus] CommitEmoji(global) popup_state cleanup OK (context_id={})",
                    cleaned_id
                ),
                Ok(None) => unim_log!(
                    "DBUS",
                    "[DBus] CommitEmoji(global) popup_state cleanup: 활성 popup 없음 (no-op)"
                ),
                Err(_) => unim_log!(
                    "DBUS",
                    "[DBus] CommitEmoji(global) popup_state cleanup 응답 실패"
                ),
            }
        } else {
            unim_log!(
                "DBUS",
                "[DBus] CommitEmoji(global) popup_state cleanup 송신 실패"
            );
        }

        let path = match zbus::zvariant::ObjectPath::try_from(target_path_str.as_str()) {
            Ok(p) => p,
            Err(e) => {
                unim_log!(
                    "DBUS",
                    "[DBus] CommitEmoji(global): 잘못된 path '{}': {} — skip",
                    target_path_str,
                    e
                );
                return Ok(());
            }
        };

        // CommitText 발행 (emoji가 비어있지 않을 때만)
        if !emoji.is_empty() {
            let r = self
                .connection
                .emit_signal(
                    None::<&str>,
                    &path,
                    "org.atit.unim.InputContext",
                    "CommitText",
                    &(emoji.to_string(),),
                )
                .await;
            if let Err(e) = r {
                unim_log!(
                    "DBUS",
                    "[DBus] CommitEmoji(global) CommitText 발행 실패: {} (path={})",
                    e,
                    target_path_str
                );
            }
        }

        // HidePopup 발행 — popup UI cleanup
        let r = self
            .connection
            .emit_signal(
                None::<&str>,
                &path,
                "org.atit.unim.InputContext",
                "HidePopup",
                &(),
            )
            .await;
        match r {
            Ok(_) => unim_log!(
                "DBUS",
                "[DBus] CommitEmoji(global) HidePopup 시그널 발행 OK (path={})",
                target_path_str
            ),
            Err(e) => unim_log!(
                "DBUS",
                "[DBus] CommitEmoji(global) HidePopup 발행 실패: {} (path={})",
                e,
                target_path_str
            ),
        }

        unim_log!(
            "DBUS",
            "[DBus] CommitEmoji(global): emoji={}자, path={}",
            emoji.chars().count(),
            target_path_str
        );
        Ok(())
    }

    /// 외부 입력원(음성 등)의 텍스트를 마지막 활성 입력 컨텍스트에 커밋한다.
    ///
    /// 반환: 실제로 커밋했으면 true. false 사유(빈 텍스트·활성 컨텍스트 없음·포커스 빠짐·
    /// 비밀번호/PIN 필드·잘못된 path)는 로그로 남긴다. 받아쓴 본문은 민감정보라 로그에 글자 수만 남긴다.
    ///
    /// 조합 중인 글자가 있으면 그 글자를 앞에 붙여 **한 번에** 확정한다:
    /// `HidePopup` → `CommitText(조합분 + text)` → `UpdatePreeditText("")`.
    /// 조합이 없으면 `HidePopup` → `UpdatePreeditText("")` → `CommitText(text)`.
    /// (둘로 나누면 XIM 에서 순서가 뒤집힌다 — 본문 주석 참조.)
    /// 비밀번호 게이트와 flush 는 엔진 워커가 한 요청(`PrepareExternalCommit`)으로 처리한다.
    async fn commit_external_text(&self, text: &str, source: &str) -> zbus::fdo::Result<bool> {
        if text.is_empty() {
            unim_log!("DBUS", "[DBus] CommitExternalText: 빈 텍스트 — skip (source={})", source);
            return Ok(false);
        }
        let Some(target_path_str) = self.last_active_input_context_path.lock().unwrap().clone()
        else {
            unim_log!(
                "DBUS",
                "[DBus] CommitExternalText: 활성 컨텍스트 없음 — skip (source={}, {}자)",
                source,
                text.chars().count()
            );
            return Ok(false);
        };
        let (Some(context_id), Ok(_)) = (
            context_id_from_path(&target_path_str),
            zbus::zvariant::ObjectPath::try_from(target_path_str.as_str()),
        ) else {
            unim_log!(
                "DBUS",
                "[DBus] CommitExternalText: 잘못된 path '{}' — skip (source={})",
                target_path_str,
                source
            );
            return Ok(false);
        };

        let (tx, rx) = oneshot::channel();
        if self
            .engine_tx
            .send(EngineRequest::PrepareExternalCommit { context_id, response: tx })
            .await
            .is_err()
        {
            unim_log!("DBUS", "[DBus] CommitExternalText: 엔진 송신 실패 — skip");
            return Ok(false);
        }
        let (target_id, flushed, text) = match rx.await {
            Ok(ExternalCommitPrep::Ready { context_id: t, flushed, before }) => {
                let text = voice_leading_space(source, text, before);
                (t, flushed.unwrap_or_default(), text)
            }
            Ok(ExternalCommitPrep::Blocked) => {
                unim_log!(
                    "DBUS",
                    "[DBus] CommitExternalText: 비밀번호/PIN 필드 — 거부 (context_id={}, source={})",
                    context_id,
                    source
                );
                return Ok(false);
            }
            Ok(ExternalCommitPrep::NotFocused) => {
                unim_log!(
                    "DBUS",
                    "[DBus] CommitExternalText: 포커스 빠진 컨텍스트 — 거부 (context_id={}, source={})",
                    context_id,
                    source
                );
                return Ok(false);
            }
            Ok(ExternalCommitPrep::NoContext) | Err(_) => {
                unim_log!(
                    "DBUS",
                    "[DBus] CommitExternalText: 엔진에 컨텍스트 없음 — skip (context_id={}, source={})",
                    context_id,
                    source
                );
                return Ok(false);
            }
        };
        // 워커가 지금 포커스 중인 다른 컨텍스트로 대체했으면 그 경로로 보낸다.
        let target_path_str = if target_id == context_id {
            target_path_str
        } else {
            let p = format!("{}{}", crate::INPUT_CONTEXT_PATH_PREFIX, target_id);
            unim_log!(
                "DBUS",
                "[DBus] CommitExternalText: last_active(context_id={}) 는 포커스 없음 → 포커스 중인 context_id={} 로 대체",
                context_id,
                target_id
            );
            p
        };
        let Ok(path) = zbus::zvariant::ObjectPath::try_from(target_path_str.as_str()) else {
            return Ok(false);
        };

        const IFACE: &str = "org.atit.unim.InputContext";
        let conn = &self.connection;
        let emit_failed = |what: &str, e: zbus::Error| {
            unim_log!(
                "DBUS",
                "[DBus] CommitExternalText {} 발행 실패: {} (path={})",
                what,
                e,
                target_path_str
            );
        };
        if let Err(e) = conn.emit_signal(None::<&str>, &path, IFACE, "HidePopup", &()).await {
            emit_failed("HidePopup", e);
        }
        // 조합 글자와 외부 글자를 **한 번의** CommitText 로 보낸다. 둘로 나눠 보내면 XIM 에서
        // 순서가 뒤집힌다 — libX11 은 아직 읽지 않은 XIM_COMMIT 을 목록 앞에 끼워 쌓는다(LIFO,
        // imDefLkup.c `_XimRegCommitInfo`). XIM 이 둘째 신호를 잠깐 기다려 합치던 방식은 바쁜
        // 기계에서 기다림을 넘겨 " 음성한" 이 됐다(CI 2026-12-06 2회). 프런트엔드는 받은 글이
        // 보이는 조합 글자로 시작하면 조합창을 비운다(GTK3·GTK4·XIM). GNOME 확장·Qt 는 확정이
        // 오면 조합을 늘 비운다.
        let combined_flush = !flushed.is_empty();
        if !combined_flush {
            if let Err(e) = conn
                .emit_signal(None::<&str>, &path, IFACE, "UpdatePreeditText", &(String::new(), 0u32, false))
                .await
            {
                emit_failed("UpdatePreeditText", e);
            }
        }
        let commit = if combined_flush { format!("{flushed}{text}") } else { text.clone() };
        if let Err(e) = conn
            .emit_signal(None::<&str>, &path, IFACE, "CommitText", &(commit,))
            .await
        {
            emit_failed("CommitText", e);
            return Ok(false);
        }
        if combined_flush {
            if let Err(e) = conn
                .emit_signal(None::<&str>, &path, IFACE, "UpdatePreeditText", &(String::new(), 0u32, false))
                .await
            {
                emit_failed("UpdatePreeditText", e);
            }
        }

        unim_log!(
            "DBUS",
            "[DBus] CommitExternalText: source={}, {}자, flush={}자, context_id={}",
            source,
            text.chars().count(),
            flushed.chars().count(),
            target_id
        );
        Ok(true)
    }
}

/// 판정 보류(R7~R10) 타이머와 InputContext 메서드 디스패치의 **팝업 시그널 발행 순서**를 묶는 장치.
///
/// 문제: 기한 재판정(`arm_defer` 태스크)은 디스패치 밖에서 `DeferDue → 워커 응답 → ShowXxx 발행` 을
/// 한다. 워커가 한자 모드를 연 뒤 시그널을 내기 전에 Esc `ProcessKeyEvent` 가 워커에서 먼저 팝업을
/// 닫고 디스패치가 `HidePopup` 을 먼저 내면, 닫힌 엔진 위에 팝업 창만 남는다.
///
/// 해법: 컨텍스트별 async 잠금 하나로 "워커 요청~시그널 발행" 구간을 직렬화한다. 타이머는 매 시도를
/// 잠금 안에서 하고(대기 중에는 풀어 둔다), 팝업을 닫거나 여는 메서드는 보류 타이머가 살아 있을 때만
/// 같은 잠금을 잡는다. `armed` 는 타이머를 만드는 쪽(`ProcessKeyEvent`)이 같은 직렬 디스패치 안에서만
/// 올리므로, `armed == 0` 인 컨텍스트에는 경쟁 상대 자체가 없다 — 핫패스(GTK/Qt S 컨텍스트,
/// 보류 없는 push)는 원자 읽기 한 번만 더 든다.
///
/// 잠금 대신 엔진 팝업 세대값으로 발행 직전 유효성만 확인하는 방식은 "확인 ~ 발행" 사이에 Esc 의
/// `HidePopup` 이 끼어들 수 있어(검사-후-실행) 그 자체로는 순서를 보장하지 못한다.
struct DeferGate {
    /// 살아 있는 보류 타이머 태스크 수 — 0 이 아니면 `SetSurroundingText` 를 응답을 받는 변형으로
    /// 보내 재판정하고, 발행 순서 잠금도 잡는다.
    armed: std::sync::atomic::AtomicU32,
    order: tokio::sync::Mutex<()>,
}

impl DeferGate {
    fn new() -> Self {
        Self {
            armed: std::sync::atomic::AtomicU32::new(0),
            order: tokio::sync::Mutex::new(()),
        }
    }

    /// 보류 타이머가 하나라도 살아 있는가.
    fn is_armed(&self) -> bool {
        self.armed.load(std::sync::atomic::Ordering::SeqCst) > 0
    }

    /// 타이머 태스크 하나를 등록한다(`ProcessKeyEvent` 디스패치 안에서만 호출).
    fn arm(&self) {
        self.armed.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
    }

    /// 타이머 태스크 하나가 끝났다.
    fn disarm(&self) {
        self.armed.fetch_sub(1, std::sync::atomic::Ordering::SeqCst);
    }

    /// 팝업을 열거나 닫는 메서드용 — 타이머가 없으면 잠금 없이 즉시 `None`, 있으면 발행 순서 잠금.
    /// 반환 가드를 시그널 발행이 끝날 때까지 쥐고 있어야 한다.
    async fn ordered(&self) -> Option<tokio::sync::MutexGuard<'_, ()>> {
        if self.is_armed() {
            Some(self.order.lock().await)
        } else {
            None
        }
    }

    /// 타이머 쪽 — 무조건 잠금(재판정 한 번의 요청~발행 구간).
    async fn exclusive(&self) -> tokio::sync::MutexGuard<'_, ()> {
        self.order.lock().await
    }
}

/// InputContext 인터페이스 구현을 위한 핸들러
///
/// 이 핸들러는 엔진을 직접 소유하지 않고, 채널을 통해 엔진 스레드와 통신합니다.
pub struct InputContextHandler {
    /// 컨텍스트 ID
    id: u32,
    /// 프론트엔드 클라이언트 이름 (프론트엔드 종류 식별용)
    client_name: String,
    /// 엔진 스레드로 요청을 보내는 채널
    engine_tx: mpsc::Sender<EngineRequest>,
    /// DBus 연결 (시그널 발송용)
    connection: Connection,
    /// 캐싱된 커서 위치 (x, y, width, height) — 본 컨텍스트 전용
    cursor_rect: Arc<std::sync::Mutex<(i32, i32, i32, i32)>>,
    /// 판정 보류(R7~R10) 타이머 태스크 수 — 0 이 아니면 `SetSurroundingText` 를 응답을 받는 변형으로
    /// 보내 재판정한다(그 밖의 컨텍스트는 종전대로 응답 없이 보낸다). 태스크가 끝날 때 줄인다.
    defer: Arc<DeferGate>,
    /// 본 컨텍스트의 DBus 객체 path (예: `/org/atit/unim/InputContext_15`).
    /// `focus_in`/`destroy` 시 글로벌 `last_active_input_context_path` 캐시를
    /// 갱신/무효화할 때 사용한다.
    path: String,
    /// 전역 cursor_rect 캐시 (`InputMethodService::last_cursor_rect`와 동일 Arc).
    /// `report_cursor_rect`가 호출되면 본 컨텍스트뿐 아니라 전역 캐시도 갱신해
    /// InputMethod-level `trigger_action`이 fallback 좌표로 사용할 수 있게 한다.
    last_cursor_rect: Arc<std::sync::Mutex<(i32, i32, i32, i32)>>,
    /// 전역 last_active_input_context_path 캐시 (`InputMethodService`와 동일 Arc).
    /// `focus_in` 시 frontend가 GNOME(extension 자체 컨텍스트)이 아니면 본 path를 저장.
    /// `destroy` 시 본 path가 캐시 값과 같으면 None으로 비워준다.
    last_active_input_context_path: Arc<std::sync::Mutex<Option<String>>>,
    /// 컨텍스트 소유자 레지스트리 (`InputMethodService` 와 동일 핸들). `destroy` 가 제거한다.
    contexts: ContextRegistry,
    /// 시험 전용 가상 시계 (`InputMethodService::with_test_clock`). 실서비스는 `None`.
    test_clock: Option<Arc<crate::engine_worker::TestClock>>,
    /// 컨텍스트를 만든 연결의 unique name. 메서드 호출자 확인(`check_caller`)에 쓴다.
    /// p2p(시험) 연결은 sender 가 없어 `None` — 확인을 건너뛴다.
    owner: Option<String>,
}

/// 팝업 중계 서비스의 버스 이름. 팝업 메서드를 팝업 소유 컨텍스트로 대신 호출하므로
/// 컨텍스트 소유자가 아니어도 허용한다.
/// `SetConfigYaml` 입력 크기 상한.
const MAX_CONFIG_YAML_BYTES: usize = 1024 * 1024;

const POPUP_SERVICE_BUS_NAME: &str = "org.atit.unim.PopupService";

/// 팝업 서비스가 남의 컨텍스트에 대신 부를 수 있는 메서드(팝업 조작 전용).
const POPUP_RELAY_METHODS: &[&str] = &[
    "GetHanjaCandidates",
    "SelectHanja",
    "CancelHanja",
    "GetHanjaBookmarkStates",
    "ToggleHanjaBookmark",
    "PopupChangePage",
    "TogglePopupExpand",
    "GetSpecialCharCandidates",
    "SelectSpecialChar",
    "CancelSpecialChar",
];

/// `pid` 가 믿을 수 있는 팝업 서비스인가: 이 데몬 자신, 또는 실행 파일이 `unim-popup-service`
/// 이고 root 소유(패키지 설치)이거나 데몬과 짝인 설치 위치에 있을 때.
/// 아무 곳에 둔 같은 이름의 프로그램이 이름만 선점한 경우는 믿지 않는다. 진짜 팝업
/// 서비스의 대리 호출은 `POPUP_RELAY_METHODS` 로 범위를 좁히고, 팝업 서비스 자신도
/// 호출자를 확인한다(`unim-popup-service` `PopupServer`).
#[cfg(target_os = "linux")]
fn trusted_popup_service_pid(pid: u32) -> bool {
    use std::os::unix::fs::MetadataExt;
    if pid == std::process::id() {
        return true;
    }
    let Ok(exe) = std::fs::read_link(format!("/proc/{pid}/exe")) else {
        return false;
    };
    // 업그레이드로 바뀐 파일은 " (deleted)" 가 붙는다.
    let exe = std::path::PathBuf::from(
        exe.to_string_lossy().trim_end_matches(" (deleted)").to_string(),
    );
    if exe.file_name().and_then(|n| n.to_str()) != Some("unim-popup-service") {
        return false;
    }
    // 데몬과 짝인 설치 위치: 같은 폴더(개발 빌드 target/…), 또는 make install 배치
    // ($PREFIX/libexec/unim-daemon ↔ $PREFIX/bin/unim-popup-service, ~/.local 설치 포함).
    let paired = std::env::current_exe()
        .ok()
        .and_then(|me| me.parent().map(|d| d.to_path_buf()))
        .is_some_and(|dir| {
            exe == dir.join("unim-popup-service")
                || dir
                    .parent()
                    .is_some_and(|p| exe == p.join("bin").join("unim-popup-service"))
        });
    let root_owned = std::fs::metadata(&exe).map(|m| m.uid() == 0).unwrap_or(false);
    paired || root_owned
}

#[cfg(not(target_os = "linux"))]
fn trusted_popup_service_pid(pid: u32) -> bool {
    pid == std::process::id()
}

#[cfg(all(test, target_os = "linux"))]
mod popup_trust_tests {
    use super::trusted_popup_service_pid;

    /// 다른 시험의 자식 프로세스로만 쓰인다 — 잠시 살아 있기만 한다.
    #[test]
    #[ignore]
    fn sleeper() {
        std::thread::sleep(std::time::Duration::from_secs(5));
    }

    /// 이 시험 바이너리를 `dir/unim-popup-service` 로 복사해 `sleeper` 만 돌리고 신뢰 여부를 본다.
    fn trusted_when_run_from(dir: &std::path::Path) -> bool {
        let exe = dir.join("unim-popup-service");
        std::fs::copy(std::env::current_exe().expect("current_exe"), &exe).expect("copy");
        // 복사하는 동안 다른 시험 스레드가 fork 하면 그 자식이 쓰기 핸들을 물려받아 exec 가 ETXTBSY 로
        // 실패한다(병렬 시험 경쟁). 그 자식이 exec 해 핸들을 닫을 때까지 잠깐 다시 해 본다.
        let mut tries = 0;
        let mut child = loop {
            match std::process::Command::new(&exe)
                .args(["--ignored", "--exact", "service::popup_trust_tests::sleeper"])
                .stdout(std::process::Stdio::null())
                .spawn()
            {
                Ok(c) => break c,
                // ETXTBSY(26). ErrorKind::ExecutableFileBusy 는 Rust 1.83 부터라(MSRV 1.78) 번호로 본다.
                Err(e) if e.raw_os_error() == Some(26) && tries < 50 => {
                    tries += 1;
                    std::thread::sleep(std::time::Duration::from_millis(20));
                }
                Err(e) => panic!("spawn: {e:?}"),
            }
        };
        std::thread::sleep(std::time::Duration::from_millis(300));
        assert!(child.try_wait().expect("try_wait").is_none(), "자식이 일찍 끝남");
        let trusted = trusted_popup_service_pid(child.id());
        let _ = child.kill();
        let _ = child.wait();
        let _ = std::fs::remove_file(&exe);
        trusted
    }

    #[test]
    fn self_is_trusted() {
        assert!(trusted_popup_service_pid(std::process::id()));
    }

    #[test]
    fn same_name_elsewhere_is_not_trusted() {
        // root 로 돌면(CI 컨테이너) 복사본도 root 소유라 패키지 설치본처럼 믿는다 — 판별 불가.
        if std::os::unix::fs::MetadataExt::uid(&std::fs::metadata("/proc/self").expect("proc")) == 0 {
            return;
        }
        let tmp = tempfile::tempdir().expect("tempdir");
        assert!(!trusted_when_run_from(tmp.path()));
    }

    #[test]
    fn installed_layout_is_trusted() {
        // $PREFIX/libexec/<데몬> ↔ $PREFIX/bin/unim-popup-service — 테스트 바이너리 위치를
        // 데몬 자리로 보고 그 짝 위치에서 띄운다.
        let me = std::env::current_exe().expect("current_exe");
        let bin = me.parent().and_then(|d| d.parent()).expect("parent").join("bin");
        let made = !bin.exists();
        std::fs::create_dir_all(&bin).expect("mkdir bin");
        let trusted = trusted_when_run_from(&bin);
        if made {
            let _ = std::fs::remove_dir(&bin);
        }
        assert!(trusted);
    }
}

/// `SetConfig` 로 들어온 키 목록 중 엔진이 버릴 표기를 데몬 로그에 남긴다.
///
/// 반환값을 바꾸지 않는다(D-Bus API 호환 유지) — 차단이 아니라 진단이 목적이며,
/// 정책은 CLI·설정앱과 동일한 "저장은 하되 경고" 다. 엔진 쪽 파싱 로그
/// (`InputEngine::parse_switch_keys` 등)는 살아있는 컨텍스트가 리로드될 때만 찍히므로
/// (컨텍스트 0개면 로그가 전혀 안 남는다) 이 지점이 유일한 즉시 진단 창구가 되는
/// 경우가 있다. GNOME 확장·레거시 GTK 설정앱의 유일한 쓰기 창구이기도 하다.
///
/// 판정 술어(`is_valid`)는 반드시 **엔진이 그 필드를 실제로 파싱하는 함수**를 넘긴다 —
/// 전환키/한자키는 `InputEngine::parse_switch_key`, ATF 3종은
/// `InputEngine::parse_atf_hotkey`, 자동 영문은 `InputEngine::is_valid_auto_english_key`.
fn warn_invalid_keys(field: &str, keys: &[String], is_valid: impl Fn(&str) -> bool) {
    for name in keys {
        if !is_valid(name) {
            unim_log!(
                "DBUS",
                "[DBus] SetConfig {}: '{}' 은 엔진이 버리는 표기 — 무시됨",
                field,
                name
            );
        }
    }
}

/// 목록의 **모든** 항목이 파서에서 거부되는지 — 필수 키 목록이 통째로 비는 저장을 차단.
///
/// CLI `all_keys_invalid` 와 동일 정책: 부분 무효는 `warn_invalid_keys` 경고 후 저장,
/// 전 항목 무효는 엔진 파서가 전부 걸러 빈 목록 저장과 결과가 같아지므로(예:
/// toggle_keys 전무효 → 한/영 전환 불능) 명시적 빈 목록과 동일하게 `InvalidArgs` 반려.
/// ATF 토글 3종은 빈 목록이 정상 옵트아웃이므로 적용하지 않는다.
fn all_keys_invalid(keys: &[String], is_valid: impl Fn(&str) -> bool) -> bool {
    !keys.is_empty() && keys.iter().all(|k| !is_valid(k))
}

/// client_name으로부터 프론트엔드 종류를 식별
fn detect_frontend_type(client_name: &str) -> &'static str {
    match client_name {
        "gtk3-unim" => "GTK3",
        "gtk4-unim" => "GTK4",
        "qt5-unim" => "Qt5",
        "qt6-unim" => "Qt6",
        "unim-xim" => "XIM",
        "unim-wayland" => "Wayland",
        "gnome-extension" => "GNOME",
        _ => "Unknown",
    }
}

/// `ShowEmojiPopupV2` 발행 시 들어가는 6-튜플 payload 를 만든다.
///
/// `trigger_action("emoji_popup")` 처럼 엔진 파이프라인을 거치지 않는 외부 우회
/// 경로에서 사용. 시작 카테고리는 항상 `Recent`(MRU) 이며 `items` 도 동일한 MRU
/// 리스트를 그대로 담는다 (popup_state cat_index=0 의 동작과 일치).
///
/// 반환: `(target_cat_id, items, top_row, recent, categories, home_row)`.
fn build_emoji_show_payload(english_layout: &str) -> EmojiShowPayloadTuple {
    let recent = unim::emoji::load_recent();
    let mut categories: Vec<(String, String, String, u32)> = Vec::with_capacity(9);
    categories.push((
        "Recent".to_string(),
        "최근 사용".to_string(),
        "Recent".to_string(),
        recent.len() as u32,
    ));
    categories.extend(unim::emoji::list_categories());
    let top_row = unim::config::english_layout_top_row_labels(english_layout).to_string();
    let home_row = unim::config::english_layout_home_row_labels(english_layout).to_string();
    (
        "Recent".to_string(),
        recent.clone(),
        top_row,
        recent,
        categories,
        home_row,
    )
}

impl InputContextHandler {
    /// 새 핸들러 생성
    ///
    /// `last_cursor_rect`는 `InputMethodService`의 전역 cursor 캐시 — 글로벌
    /// `trigger_action`이 cursor 좌표 없이 호출될 때 사용한다.
    /// `last_active_input_context_path`는 동일하게 글로벌 last-active path 캐시 —
    /// 글로벌 `CommitEmoji`/`TriggerAction`이 시그널을 redirect할 때 사용한다.
    pub fn new(
        id: u32,
        client_name: String,
        engine_tx: mpsc::Sender<EngineRequest>,
        connection: Connection,
        last_cursor_rect: Arc<std::sync::Mutex<(i32, i32, i32, i32)>>,
        last_active_input_context_path: Arc<std::sync::Mutex<Option<String>>>,
        contexts: ContextRegistry,
    ) -> Self {
        Self {
            id,
            client_name,
            engine_tx,
            connection,
            cursor_rect: Arc::new(std::sync::Mutex::new((0, 0, 0, 0))),
            defer: Arc::new(DeferGate::new()),
            path: ContextKind::Unim.object_path(id),
            last_cursor_rect,
            last_active_input_context_path,
            contexts,
            test_clock: None,
            owner: None,
        }
    }

    /// 메서드 호출자가 이 컨텍스트의 소유자(또는 팝업 중계 서비스)인지 확인한다.
    ///
    /// 세션 버스의 다른 프로세스가 남의 컨텍스트에 키·surrounding 을 꾸며 넣거나
    /// `GetHanjaCandidates`·`FocusOut` 응답으로 다른 앱의 선택 글을 읽어 가는 것을 막는다.
    /// 소유자 비교는 문자열 비교뿐이라 키 입력 경로에 비용이 없다. 불일치일 때만
    /// 팝업 서비스 이름의 소유자를 버스에 묻는다.
    async fn check_caller(&self, hdr: &zbus::message::Header<'_>) -> zbus::fdo::Result<()> {
        let (Some(owner), Some(sender)) = (self.owner.as_deref(), hdr.sender()) else {
            return Ok(());
        };
        if sender.as_str() == owner {
            return Ok(());
        }
        // 팝업 서비스는 팝업 조작 메서드만, 그리고 진짜 UNIM 팝업 서비스일 때만 대신 부를 수 있다.
        // 이름은 아무 프로세스나 선점할 수 있으므로 이름 소유자의 실행 파일까지 확인한다.
        let member = hdr.member().map(|m| m.as_str()).unwrap_or("");
        if POPUP_RELAY_METHODS.contains(&member) && self.is_unim_popup_service(sender).await {
            return Ok(());
        }
        unim_log!(
            "DBUS",
            "[DBus] 컨텍스트 {} 호출 거부: 소유자 아님 (sender={}, method={})",
            self.id,
            sender,
            member
        );
        Err(zbus::fdo::Error::AccessDenied(
            "not the owner of this input context".to_string(),
        ))
    }

    /// `sender` 가 `org.atit.unim.PopupService` 를 가진 UNIM 팝업 서비스인가.
    async fn is_unim_popup_service(&self, sender: &zbus::names::UniqueName<'_>) -> bool {
        let Ok(dbus) = zbus::fdo::DBusProxy::new(&self.connection).await else {
            return false;
        };
        let Ok(name) = zbus::names::BusName::try_from(POPUP_SERVICE_BUS_NAME) else {
            return false;
        };
        match dbus.get_name_owner(name).await {
            Ok(owner) if owner.as_str() == sender.as_str() => {}
            _ => return false,
        }
        let Ok(pid) = dbus
            .get_connection_unix_process_id(zbus::names::BusName::from(sender.to_owned()))
            .await
        else {
            return false;
        };
        trusted_popup_service_pid(pid)
    }
    /// `CommitText` 와 `HidePopup` 시그널을 popup-owner path 로 redirect 발행.
    ///
    /// GNOME extension 자체 InputContext 에서 RPC (SelectHanja/CancelHanja/
    /// SelectSpecialChar/CancelSpecialChar) 가 들어와도, 실제 입력 대상은 다른
    /// frontend (GTK4_IM 등) 의 path 다. last_active path 가 popup-owner 와
    /// 일치한다는 가정하에 그 path 로 시그널을 발행해 사용자 앱에 commit 도달하게 한다.
    /// last_active 가 비어있으면 self.path 로 fallback (호출자 = popup-owner 인 단순
    /// 케이스 — 기존 동작 유지).
    ///
    /// `text` 가 비어있으면 `CommitText` 는 발행하지 않고 `HidePopup` 만 발행한다.
    async fn redirect_commit_and_hide(&self, text: &str) {
        let target_path_str = self
            .last_active_input_context_path
            .lock()
            .unwrap()
            .clone()
            .unwrap_or_else(|| self.path.clone());
        let path = match zbus::zvariant::ObjectPath::try_from(target_path_str.as_str()) {
            Ok(p) => p,
            Err(e) => {
                unim_log!(
                    "DBUS",
                    "[DBus] redirect_commit_and_hide: 잘못된 path '{}': {} — skip",
                    target_path_str,
                    e
                );
                return;
            }
        };
        if !text.is_empty() {
            let r = self
                .connection
                .emit_signal(
                    None::<&str>,
                    &path,
                    "org.atit.unim.InputContext",
                    "CommitText",
                    &(text.to_string(),),
                )
                .await;
            if let Err(e) = r {
                unim_log!(
                    "DBUS",
                    "[DBus] redirect_commit_and_hide CommitText 발행 실패: {} (path={})",
                    e,
                    target_path_str
                );
            }
        }
        let r = self
            .connection
            .emit_signal(
                None::<&str>,
                &path,
                "org.atit.unim.InputContext",
                "HidePopup",
                &(),
            )
            .await;
        if let Err(e) = r {
            unim_log!(
                "DBUS",
                "[DBus] redirect_commit_and_hide HidePopup 발행 실패: {} (path={})",
                e,
                target_path_str
            );
        }
    }

    /// `AutoTypefixApply` 와 `HidePopup` 시그널을 popup-owner path 로 redirect 발행.
    ///
    /// 한자 단어 교체(대상① 확정 접두 > 0)의 마우스 확정 경로 — `redirect_commit_and_hide`
    /// 와 같은 path 선택 규칙으로, `CommitText` 대신 `AutoTypefixApply(delete_chars, text, "")`
    /// 를 보내 프런트가 앞의 확정 접두를 지우고 한자를 커밋하게 한다(HANJA_WORD_SPEC §4.1).
    /// preedit_text 가 "" 라 조합 음절도 함께 비워진다.
    async fn redirect_replace_and_hide(&self, delete_chars: u32, text: &str) {
        let target_path_str = self
            .last_active_input_context_path
            .lock()
            .unwrap()
            .clone()
            .unwrap_or_else(|| self.path.clone());
        let path = match zbus::zvariant::ObjectPath::try_from(target_path_str.as_str()) {
            Ok(p) => p,
            Err(e) => {
                unim_log!(
                    "DBUS",
                    "[DBus] redirect_replace_and_hide: 잘못된 path '{}': {} — skip",
                    target_path_str,
                    e
                );
                return;
            }
        };
        let r = self
            .connection
            .emit_signal(
                None::<&str>,
                &path,
                "org.atit.unim.InputContext",
                "AutoTypefixApply",
                &(delete_chars, text.to_string(), String::new()),
            )
            .await;
        if let Err(e) = r {
            unim_log!(
                "DBUS",
                "[DBus] redirect_replace_and_hide AutoTypefixApply 발행 실패: {} (path={})",
                e,
                target_path_str
            );
        }
        let r = self
            .connection
            .emit_signal(
                None::<&str>,
                &path,
                "org.atit.unim.InputContext",
                "HidePopup",
                &(),
            )
            .await;
        if let Err(e) = r {
            unim_log!(
                "DBUS",
                "[DBus] redirect_replace_and_hide HidePopup 발행 실패: {} (path={})",
                e,
                target_path_str
            );
        }
    }

    /// `ReplaceSurroundingText` 와 `HidePopup` 시그널을 popup-owner path 로 redirect 발행.
    ///
    /// 대상③(커서 주변 단어)의 마우스 확정 경로 — `redirect_replace_and_hide` 와 같은 path
    /// 선택 규칙이되 시그널이 `ReplaceSurroundingText(a, b, text, expect)` 다. 프런트가
    /// 문서를 `expect` 와 대조한 뒤 교체하므로 순서는 교체 → 팝업 닫기(HANJA_WORD_SPEC §4.6).
    async fn redirect_replace_surrounding_and_hide(&self, rs: &ReplaceSurrounding) {
        let target_path_str = self
            .last_active_input_context_path
            .lock()
            .unwrap()
            .clone()
            .unwrap_or_else(|| self.path.clone());
        let path = match zbus::zvariant::ObjectPath::try_from(target_path_str.as_str()) {
            Ok(p) => p,
            Err(e) => {
                unim_log!(
                    "DBUS",
                    "[DBus] redirect_replace_surrounding_and_hide: 잘못된 path '{}': {} — skip",
                    target_path_str,
                    e
                );
                return;
            }
        };
        let r = self
            .connection
            .emit_signal(
                None::<&str>,
                &path,
                "org.atit.unim.InputContext",
                "ReplaceSurroundingText",
                &(
                    rs.delete_before,
                    rs.delete_after,
                    rs.commit_text.as_str(),
                    rs.expect_text.as_str(),
                ),
            )
            .await;
        if let Err(e) = r {
            unim_log!(
                "DBUS",
                "[DBus] redirect_replace_surrounding_and_hide ReplaceSurroundingText 발행 실패: {} (path={})",
                e,
                target_path_str
            );
        }
        let r = self
            .connection
            .emit_signal(
                None::<&str>,
                &path,
                "org.atit.unim.InputContext",
                "HidePopup",
                &(),
            )
            .await;
        if let Err(e) = r {
            unim_log!(
                "DBUS",
                "[DBus] redirect_replace_surrounding_and_hide HidePopup 발행 실패: {} (path={})",
                e,
                target_path_str
            );
        }
    }

    /// 팝업 시그널 발행 — `ProcessKey` 응답과 판정 보류(R9) 재판정 결과가 함께 쓴다.
    ///
    /// `popup_action` 을 알맞은 시그널로, 이어서 `render_state` 를 `PopupRender` 로 내보낸다.
    /// 팝업 위치는 **발행 시점**의 `cursor_rect` 를 읽는다(보류 중 커서가 움직였을 수 있다).
    async fn emit_popup_response(
        signal_ctx: &SignalContext<'_>,
        cursor_rect: &std::sync::Mutex<(i32, i32, i32, i32)>,
        popup_action: &Option<PopupAction>,
        render_state: &Option<PopupRenderPayload>,
    ) {
        // Push 방식: 인디케이터가 팝업 표시
        if let Some(popup) = popup_action {
            match popup {
                PopupAction::ShowHanja {
                    target,
                    candidates,
                    top_row,
                } => {
                    let (x, y, w, h) = *cursor_rect.lock().unwrap();
                    Self::show_hanja_popup(
                        signal_ctx,
                        target,
                        candidates.clone(),
                        top_row,
                        x,
                        y,
                        w,
                        h,
                    )
                    .await
                    .ok();
                    unim_log!(
                        "DBUS",
                        "[DBus] ShowHanjaPopup 시그널 발행: target={}자, count={}, top_row={}자",
                        target.chars().count(),
                        candidates.len(),
                        top_row.chars().count()
                    );
                }
                PopupAction::ShowSpecial {
                    target,
                    characters,
                    top_row,
                } => {
                    let (x, y, w, h) = *cursor_rect.lock().unwrap();
                    Self::show_special_popup(
                        signal_ctx,
                        target,
                        characters.clone(),
                        top_row,
                        x,
                        y,
                        w,
                        h,
                    )
                    .await
                    .ok();
                    unim_log!(
                        "DBUS",
                        "[DBus] ShowSpecialPopup 시그널 발행: target={}자, count={}",
                        target.chars().count(),
                        characters.len()
                    );
                }
                PopupAction::ShowEmoji {
                    target_cat_id,
                    items,
                    top_row,
                    recent,
                    categories,
                    home_row,
                } => {
                    let (x, y, w, h) = *cursor_rect.lock().unwrap();
                    // PR #5: v1 4-인자 시그널 제거. ShowEmojiPopupV2 single-emit.
                    Self::show_emoji_popup_v2(
                        signal_ctx,
                        target_cat_id,
                        items.clone(),
                        top_row,
                        recent.clone(),
                        categories.clone(),
                        x,
                        y,
                        w,
                        h,
                        home_row,
                    )
                    .await
                    .ok();
                    unim_log!(
                        "DBUS",
                        "[DBus] ShowEmojiPopupV2 시그널 발행: target='{}', items={}, recent={}, cats={}, pos=({},{},{},{}), home={}자",
                        target_cat_id,
                        items.len(),
                        recent.len(),
                        categories.len(),
                        x,
                        y,
                        w,
                        h,
                        home_row.chars().count()
                    );
                }
                PopupAction::HidePopup => {
                    Self::hide_popup(signal_ctx).await.ok();
                    unim_log!("DBUS", "[DBus] HidePopup 시그널 발행");
                }
                PopupAction::PopupNavigate {
                    page,
                    total_pages,
                    selected,
                    rows,
                    cols,
                    sel_row,
                    sel_col,
                } => {
                    Self::popup_navigate(
                        signal_ctx,
                        *page as i32,
                        *total_pages as i32,
                        *selected as i32,
                        *rows as i32,
                        *cols as i32,
                        *sel_row as i32,
                        *sel_col as i32,
                    )
                    .await
                    .ok();
                    unim_log!(
                        "DBUS",
                        "[DBus] PopupNavigate: page={}/{}, selected={}, rows={}, cols={}, sel=({},{})",
                        page,
                        total_pages,
                        selected,
                        rows,
                        cols,
                        sel_row,
                        sel_col
                    );
                }
                PopupAction::HanjaBookmarkChanged { index, bookmarked } => {
                    Self::hanja_bookmark_changed(signal_ctx, *index as u32, *bookmarked)
                        .await
                        .ok();
                    unim_log!(
                        "DBUS",
                        "[DBus] HanjaBookmarkChanged: index={}, bookmarked={}",
                        index,
                        bookmarked
                    );
                }
                PopupAction::HanjaCandidatesReordered {
                    target,
                    candidates,
                    bookmarks,
                    new_cursor,
                    page,
                    sel_row,
                    sel_col,
                    bookmarked,
                    was_bookmarked,
                } => {
                    // 후보·즐겨찾기·커서를 한 시그널로 전달해 frontend가 일괄 갱신.
                    let hanjas: Vec<String> = candidates.iter().map(|(h, _)| h.clone()).collect();
                    let meanings: Vec<String> = candidates.iter().map(|(_, m)| m.clone()).collect();
                    Self::hanja_candidates_reordered(
                        signal_ctx,
                        target,
                        hanjas,
                        meanings,
                        bookmarks.clone(),
                        *new_cursor as u32,
                        *page as i32,
                        *sel_row as i32,
                        *sel_col as i32,
                        *bookmarked,
                        *was_bookmarked,
                    )
                    .await
                    .ok();
                    unim_log!(
                        "DBUS",
                        "[DBus] HanjaCandidatesReordered: target={}자, count={}, new_cursor={}, page={}, sel=({},{}), bookmarked={} (was={})",
                        target.chars().count(),
                        candidates.len(),
                        new_cursor,
                        page,
                        sel_row,
                        sel_col,
                        bookmarked,
                        was_bookmarked
                    );
                }
                PopupAction::PageJump { page_index } => {
                    // 마우스 ◀/▶ 등 외부 RPC 응답 — process_key 경로에서는 발생 안 함이지만
                    // 안전하게 PopupNavigate 시그널로 변환. (현 진입점은 popup_change_page RPC.)
                    unim_log!(
                        "DBUS",
                        "[DBus] PageJump: page_index={} (process_key 경로 — no-op)",
                        page_index
                    );
                }
            }
        }

        // PopupRender 시그널 발행 (Phase B 통합 SoT — frontend 가 이걸로 헤더·푸터·셀·탭
        // 전부 즉시 렌더). popup 활성 시에만 산출.
        if let Some(rs) = render_state {
            Self::emit_popup_render(signal_ctx, rs).await;
        }
    }

    /// 한자키 판정 보류(R7·R8)의 타이머를 건다 — `deadline_ms` 는 워커 단조 ms.
    ///
    /// 기한에 `DeferDue` 를 워커에 보낸다(`ChordIdleFlush` 와 같은 방식). 워커가 "계속 대기"(보고로
    /// 기한이 늦춰짐)라 답하면 새 기한까지 다시 잔다. 보류가 사라졌으면(키·포커스·Reset·파괴로 취소, 또는
    /// F2 가 이미 판정) 조용히 끝난다. 판정이 끝났으면 기존 팝업 발행 경로로 시그널을 낸다.
    ///
    /// 타이머를 택한 근거: 워커는 `blocking_recv` 루프라 자체 타이머가 없고, `replace_verify.sweep` 식
    /// 청산은 "다음 요청이 올 때"만 돌아 키를 누르지 않고 기다리는 이 상황에서는 기한을 몇 초씩 놓친다.
    /// 타이머는 ms 정확하고 상태(컨텍스트별 보류)는 워커 한 곳에만 남는다.
    fn arm_defer(&self, deadline_ms: u64) {
        self.defer.arm();
        let engine_tx = self.engine_tx.clone();
        let connection = self.connection.clone();
        let path = self.path.clone();
        let cursor_rect = Arc::clone(&self.cursor_rect);
        let gate = Arc::clone(&self.defer);
        let context_id = self.id;
        let clock = self.test_clock.clone();
        tokio::spawn(async move {
            let mut deadline = deadline_ms;
            loop {
                crate::engine_worker::sleep_until_ms(clock.as_ref(), deadline).await;
                // 재판정 한 번(요청~시그널 발행)을 발행 순서 잠금 안에서 한다 — `DeferGate` 주석 참조.
                let order = gate.exclusive().await;
                let (tx, rx) = oneshot::channel();
                if engine_tx
                    .send(EngineRequest::DeferDue {
                        context_id,
                        response: tx,
                    })
                    .await
                    .is_err()
                {
                    break;
                }
                let outcome = rx.await;
                match outcome {
                    Ok(DeferOutcome::Wait { deadline_ms }) => {
                        drop(order);
                        deadline = deadline_ms;
                    }
                    Ok(DeferOutcome::Resolved(popup)) => {
                        if let Ok(ctx) = zbus::SignalContext::new(&connection, path.as_str()) {
                            Self::emit_deferred_popup(
                                &ctx,
                                &cursor_rect,
                                &popup.popup_action,
                                &popup.render_state,
                                context_id,
                                "deadline",
                            )
                            .await;
                        }
                        drop(order);
                        break;
                    }
                    Ok(DeferOutcome::Idle) | Err(_) => break,
                }
            }
            gate.disarm();
        });
    }

    /// 판정 보류의 재판정 결과를 내보낸다 — 기존 팝업 발행 경로(`emit_popup_response`)를 그대로 쓴다.
    async fn emit_deferred_popup(
        signal_ctx: &SignalContext<'_>,
        cursor_rect: &std::sync::Mutex<(i32, i32, i32, i32)>,
        popup_action: &Option<PopupAction>,
        render_state: &Option<PopupRenderPayload>,
        context_id: u32,
        trigger: &str,
    ) {
        unim_log!(
            "DBUS",
            "[DBus] 한자키 판정 보류 재판정({}): context_id={}, popup={}",
            trigger,
            context_id,
            match popup_action {
                Some(PopupAction::ShowHanja { .. }) => "hanja",
                Some(PopupAction::ShowEmoji { .. }) => "emoji",
                Some(_) => "other",
                None => "none",
            }
        );
        Self::emit_popup_response(signal_ctx, cursor_rect, popup_action, render_state).await;
    }

    /// PopupRender 시그널 발행 헬퍼 — engine view_model 페이로드를 unpack 하여 emit.
    /// frontend (GNOME / gui-gtk) 가 본 시그널로 헤더·푸터·셀·탭·확장 아이콘 모두 즉시 렌더.
    async fn emit_popup_render(signal_ctx: &SignalContext<'_>, rs: &PopupRenderPayload) {
        Self::popup_render(
            signal_ctx,
            rs.kind,
            (
                rs.target.clone(),
                rs.header_text.clone(),
                rs.footer_text.clone(),
                rs.expand_text.clone(),
            ),
            (
                rs.rows,
                rs.cols,
                rs.sel_row,
                rs.sel_col,
                rs.current_page,
                rs.total_pages,
            ),
            (rs.show_footer, rs.expand_visible),
            rs.cells.clone(),
            rs.col_headers.clone(),
            rs.row_headers.clone(),
            rs.tab_labels.clone(),
            rs.active_tab_index,
        )
        .await
        .ok();
        unim_log!(
            "DBUS",
            "[DBus] PopupRender: kind={}, target={}자, cells={}, page={}/{}",
            rs.kind,
            rs.target.chars().count(),
            rs.cells.len(),
            rs.current_page + 1,
            rs.total_pages
        );
    }
}

// zbus `#[interface]` 매크로가 자동 생성하는 trampoline 메서드는 시그널 컨텍스트 등을
// 위해 인자가 7개를 초과하기 쉽다. 매크로 외부에서 조정 불가하므로 impl 블록 전체에
// `too_many_arguments` 를 silence (실제 사용자 facing API 는 DBus 시그니처로 제한됨).
//
// [직렬 디스패치] zbus_macros 4.4.0 iface.rs:377 은 `spawn` 속성을 반전해 읽는다
// (`!spawn.unwrap_or(false)`). 즉 `spawn = true` 일 때 메서드별 태스크 생성이 꺼진다.
// 같은 연결에서 SetSurroundingText(응답 없이 보냄) → GetHanjaCandidates/ProcessKeyEvent 가
// 도착한 순서대로 엔진 채널에 들어가게 하려는 것이다(태스크가 갈라지면 순서가 뒤집혀
// 낡은 선택으로 한자 변환이 일어난다). zbus 5 로 올리면 `spawn = false` 로 바꿀 것 —
// 테스트(unim-dbus/tests/surrounding_order.rs)가 spawn_tasks_for_methods()==false 를 단언한다.
#[allow(clippy::too_many_arguments)]
#[interface(name = "org.atit.unim.InputContext", spawn = true)]
impl InputContextHandler {
    /// 키 이벤트 처리
    /// 반환값: (consumed, preedit, commit)
    async fn process_key_event(
        &self,
        #[zbus(header)] caller_hdr: zbus::message::Header<'_>,
        #[zbus(signal_context)] signal_ctx: SignalContext<'_>,
        keyval: u32,
        keycode: u32,
        state: u32,
    ) -> zbus::fdo::Result<(bool, String, String)> {
        self.check_caller(&caller_hdr).await?;
        // 보류 타이머가 살아 있으면 기한 재판정의 팝업 발행과 순서를 맞춘다(`DeferGate`). 없으면 무비용.
        let _order = self.defer.ordered().await;
        let (response_tx, response_rx) = oneshot::channel();

        self.engine_tx
            .send(EngineRequest::ProcessKey {
                context_id: self.id,
                keyval,
                keycode,
                state,
                response: response_tx,
            })
            .await
            .map_err(|_| zbus::fdo::Error::Failed("Engine not available".to_string()))?;

        let response = response_rx
            .await
            .map_err(|_| zbus::fdo::Error::Failed("Engine response failed".to_string()))?;

        let preedit = response.preedit.unwrap_or_default();
        let commit = response.commit.unwrap_or_default();

        // 모드 변경 시그널 발송
        if let Some(is_korean) = response.mode_changed {
            unim_log!("DBUS", "[DBus] 모드 변경 감지: is_korean={}", is_korean);
            let im_signal_ctx =
                zbus::SignalContext::new(&self.connection, crate::INPUT_METHOD_PATH).map_err(
                    |e| zbus::fdo::Error::Failed(format!("Signal context error: {}", e)),
                )?;
            InputMethodService::global_mode_changed(&im_signal_ctx, is_korean)
                .await
                .ok();
        }

        // 팝업 시그널 자동 발행 + PopupRender (Phase B 통합 SoT). 판정 보류의 재판정 결과도 같은 경로를 쓴다.
        Self::emit_popup_response(
            &signal_ctx,
            &self.cursor_rect,
            &response.popup_action,
            &response.render_state,
        )
        .await;

        // AutoTypeFix: 교정 결과가 있으면 비동기 시그널로 발행
        if let Some((delete_chars, commit_text, preedit_text)) = &response.auto_typefix {
            // 한자 단어 교체도 이 채널을 탄다 — 입력 평문 대신 글자 수만 남긴다(§2.8).
            unim_log!(
                "DBUS",
                "[DBus] AutoTypeFix 시그널: delete={}, commit={}자, preedit={}자",
                delete_chars,
                commit_text.chars().count(),
                preedit_text.chars().count()
            );
            if let Some(delete_bytes) = response.auto_typefix_bytes {
                // 순수 Wayland 상용구 교체: 바이트 수를 정확히 실은 전용 시그널(이중 발행 없음).
                Self::auto_typefix_apply_bytes(
                    &signal_ctx,
                    delete_bytes,
                    commit_text,
                    preedit_text,
                )
                .await
                .ok();
            } else {
                Self::auto_typefix_apply(&signal_ctx, *delete_chars, commit_text, preedit_text)
                    .await
                    .ok();
            }
        }

        // 대상③ 키보드 확정: 자기 InputContext path 로 ReplaceSurroundingText 발행
        // (HidePopup 뒤 — AutoTypefixApply 와 같은 위치). 평문 대신 수치만 남긴다(§2.8).
        if let Some(rs) = &response.replace_surrounding {
            unim_log!(
                "DBUS",
                "[DBus] ReplaceSurroundingText 시그널: a={}, b={}, commit={}자",
                rs.delete_before,
                rs.delete_after,
                rs.commit_text.chars().count()
            );
            Self::replace_surrounding_text(
                &signal_ctx,
                rs.delete_before,
                rs.delete_after,
                &rs.commit_text,
                &rs.expect_text,
            )
            .await
            .ok();
        }

        // AutoTypeFix 토글 단축키: engine_worker 가 config 를 반전·persist 한 뒤 새 값을
        // 실어 보냈으면, GUI/GNOME 확장이 토글 상태를 즉시 반영하도록 config_changed 를
        // 방출한다. 이 시그널은 팩토리(InputMethodService) 인터페이스 소속이라 per-context
        // signal_ctx 로는 못 보낸다 — global_mode_changed 선례대로 INPUT_METHOD_PATH 에
        // 바인딩한 SignalContext 로 방출해 set_config 경로와 같은 오브젝트 경로로 도달시킨다.
        // 키명은 config_get/set 규약과 일치(auto_typefix[_forward|_reverse])시켜 리스너가
        // 별도 매핑 없이 인식한다.
        if let Some((kind, new_value)) = response.atf_toggled {
            let key = match kind {
                AtfToggleKind::Enabled => "auto_typefix",
                AtfToggleKind::Forward => "auto_typefix_forward",
                AtfToggleKind::Reverse => "auto_typefix_reverse",
            };
            let value = new_value.to_string();
            unim_log!(
                "DBUS",
                "[DBus] AutoTypeFix 토글 단축키: {} = {}",
                key,
                value
            );
            let im_signal_ctx =
                zbus::SignalContext::new(&self.connection, crate::INPUT_METHOD_PATH).map_err(
                    |e| zbus::fdo::Error::Failed(format!("Signal context error: {}", e)),
                )?;
            InputMethodService::config_changed(&im_signal_ctx, key, &value)
                .await
                .ok();
            // config_changed 는 (key,value) 구독자(인디케이터 등)용. GNOME 확장은
            // ConfigChangedJson(전체 config) 만 구독하므로 동반 방출해야 메뉴 체크가
            // 즉시 갱신된다(SetConfigYaml 선례). 페이로드는 engine_worker 가 토글·persist
            // 직후 직렬화해 실어 보낸 전체 config JSON.
            if let Some(ref json) = response.atf_config_json {
                InputMethodService::config_changed_json(&im_signal_ctx, json)
                    .await
                    .ok();
            }
        }

        // chord idle flush 타이머: chord 진행 중이면 window_ms 후 자동 flush.
        // tokio::spawn 으로 비동기 타이머를 시작하고, 만료 시 ChordIdleFlush 를 engine_tx 로 전송.
        // engine_worker 는 epoch 검증 후 flush/commit 처리 → response 로 commit 텍스트 반환.
        // service.rs 가 CommitText 시그널 발행.
        if let Some((epoch, window_ms)) = response.chord_pending {
            let engine_tx_clone = self.engine_tx.clone();
            let connection_clone = self.connection.clone();
            let path_clone = self.path.clone();
            let context_id = self.id;
            let sleep_ms = u64::from(window_ms);
            tokio::spawn(async move {
                tokio::time::sleep(tokio::time::Duration::from_millis(sleep_ms)).await;
                let (resp_tx, resp_rx) = oneshot::channel();
                let sent = engine_tx_clone
                    .send(EngineRequest::ChordIdleFlush {
                        context_id,
                        epoch,
                        response: resp_tx,
                    })
                    .await;
                if sent.is_err() {
                    return;
                }
                let Ok(Some((commit_opt, preedit))) = resp_rx.await else {
                    // None = stale/empty (race or 이미 처리됨) → 시그널 발사 skip.
                    return;
                };
                // CommitText (자모/비자모 종결분) + UpdatePreeditText (진행 중 음절) 발행
                if let Ok(ctx) =
                    zbus::SignalContext::new(&connection_clone, path_clone.as_str())
                {
                    if let Some(commit_text) = commit_opt {
                        unim_log!(
                            "DBUS",
                            "[DBus] ChordIdleFlush CommitText: context_id={}, epoch={}, text={}자",
                            context_id,
                            epoch,
                            commit_text.chars().count()
                        );
                        InputContextHandler::commit_text(&ctx, &commit_text).await.ok();
                    }
                    let visible = !preedit.is_empty();
                    let cursor_pos = preedit.chars().count() as u32;
                    unim_log!(
                        "DBUS",
                        "[DBus] ChordIdleFlush UpdatePreedit: context_id={}, epoch={}, preedit={}자, visible={}",
                        context_id,
                        epoch,
                        preedit.chars().count(),
                        visible
                    );
                    InputContextHandler::update_preedit_text(&ctx, &preedit, cursor_pos, visible)
                        .await
                        .ok();
                }
            });
        }

        // 한자키 판정 보류(R7·R8): 이미 소비·팝업 없음으로 답했다. 기한에 재판정하는 타이머를 건다
        // (F2 가 먼저 오면 `set_surrounding_text` 가 재판정한다).
        if let Some(deadline_ms) = response.deferred_hanja {
            unim_log!(
                "DBUS",
                "[DBus] 한자키 판정 보류: context_id={}, wait_ms={}",
                self.id,
                deadline_ms.saturating_sub(crate::engine_worker::mono_ms_with(self.test_clock.as_ref()))
            );
            self.arm_defer(deadline_ms);
        }

        unim_log!(
            "DBUS",
            "[DBus] ProcessKeyEvent: keyval={}, consumed={}, preedit={}자, commit={}자",
            unim::logging::key_for_log(keyval),
            response.consumed,
            preedit.chars().count(),
            commit.chars().count()
        );

        Ok((response.consumed, preedit, commit))
    }

    /// 포커스 획득 - 현재 컨텍스트의 모드를 시그널로 발송 (window_id: 창 식별자)
    async fn focus_in(
        &self,
        #[zbus(header)] caller_hdr: zbus::message::Header<'_>,
        window_id: &str,
    ) -> zbus::fdo::Result<()> {
        self.check_caller(&caller_hdr).await?;
        // 현재 컨텍스트의 모드 조회
        let (response_tx, response_rx) = oneshot::channel();

        self.engine_tx
            .send(EngineRequest::FocusIn {
                context_id: self.id,
                window_id: window_id.to_string(),
                response: response_tx,
            })
            .await
            .ok();

        let frontend = detect_frontend_type(&self.client_name);

        // 모든 frontend의 InputContext를 last_active 후보로 등록한다.
        // GNOME extension의 자체 context도 포함하는 이유:
        //   - cursorai/Chrome/Electron 등 GTK_IM_MODULE을 받지 않는 앱은 Wayland
        //     text-input v3 경로로 GNOME Shell InputMethod가 IM을 처리하며 데몬엔
        //     `frontend=GNOME`으로만 보고된다.
        //   - 이 경우 CommitText는 GNOME Shell이 현재 포커스 클라이언트로 자동
        //     forward하므로 사용자가 보고 있는 창에 정확히 입력된다.
        //   - GTK4_IM_MODULE=unim 사용 가능한 앱은 frontend=GTK4로 자체 context를
        //     만들고, 그쪽이 더 최근 활동이면 last_active를 덮어쓴다.
        *self.last_active_input_context_path.lock().unwrap() = Some(self.path.clone());

        if let Ok(is_korean) = response_rx.await {
            // InputMethod 경로에서 GlobalModeChanged 시그널 발송 (UI 동기화)
            unim_log!(
                "DBUS",
                "[DBus] FocusIn: context_id={}, frontend={}, window_id={}, mode={}",
                self.id,
                frontend,
                window_id,
                if is_korean { "Korean" } else { "English" }
            );
            let signal_ctx = zbus::SignalContext::new(&self.connection, crate::INPUT_METHOD_PATH)
                .map_err(|e| {
                zbus::fdo::Error::Failed(format!("Signal context error: {}", e))
            })?;
            InputMethodService::global_mode_changed(&signal_ctx, is_korean)
                .await
                .ok();
        } else {
            unim_log!(
                "DBUS",
                "[DBus] FocusIn: context_id={}, frontend={}",
                self.id,
                frontend
            );
        }

        Ok(())
    }

    /// 포커스 상실
    /// 반환값: 커밋된 텍스트 (조합 중이던 문자열)
    async fn focus_out(
        &self,
        #[zbus(header)] caller_hdr: zbus::message::Header<'_>,
        #[zbus(signal_context)] signal_ctx: SignalContext<'_>,
    ) -> zbus::fdo::Result<String> {
        self.check_caller(&caller_hdr).await?;
        let _order = self.defer.ordered().await;
        let (response_tx, response_rx) = oneshot::channel();

        self.engine_tx
            .send(EngineRequest::FocusOut {
                context_id: self.id,
                response: response_tx,
            })
            .await
            .ok();

        let commit = response_rx.await.ok().flatten().unwrap_or_default();

        // 커밋 텍스트는 RPC 반환값으로만 전달한다.
        // 과거 레거시 경로에서 CommitText 시그널도 함께 발행했으나, IM 모듈이
        // 시그널과 RPC 반환값을 모두 처리하여 이중 커밋(예: "늘" 두 번)이 발생.
        // 포커스 아웃 커밋은 해당 컨텍스트에만 전달해야 하므로 브로드캐스트 시그널이
        // 의미상으로도 부적절하다.
        Self::hide_popup(&signal_ctx).await.ok();

        unim_log!(
            "DBUS",
            "[DBus] FocusOut: context_id={}, commit={}자",
            self.id,
            commit.chars().count()
        );
        Ok(commit)
    }

    /// 입력 상태 초기화 (팝업 취소 + 조합 커밋)
    async fn reset(
        &self,
        #[zbus(header)] caller_hdr: zbus::message::Header<'_>,
        #[zbus(signal_context)] signal_ctx: SignalContext<'_>,
    ) -> zbus::fdo::Result<()> {
        self.check_caller(&caller_hdr).await?;
        let _order = self.defer.ordered().await;
        let (response_tx, response_rx) = oneshot::channel();

        self.engine_tx
            .send(EngineRequest::Reset {
                context_id: self.id,
                response: response_tx,
            })
            .await
            .ok();

        let commit = response_rx.await.ok().flatten().unwrap_or_default();

        // 팝업이 열려있었을 수 있으므로 HidePopup 시그널 발행
        Self::hide_popup(&signal_ctx).await.ok();

        if !commit.is_empty() {
            Self::commit_text(&signal_ctx, &commit).await.ok();
        }
        Self::update_preedit_text(&signal_ctx, "", 0, false)
            .await
            .ok();

        unim_log!(
            "DBUS",
            "[DBus] Reset: context_id={}, commit={}자",
            self.id,
            commit.chars().count()
        );
        Ok(())
    }

    /// 컨텍스트 파괴
    ///
    /// 연결 종료 회수(`context_registry::reclaim_owner`)와 같은 공통 경로를 탄다 — 엔진 통지,
    /// last_active 캐시 무효화, object_server 에서 핸들러 제거(라우팅 테이블·시그널 구독 누적 방지).
    async fn destroy(
        &self,
        #[zbus(header)] caller_hdr: zbus::message::Header<'_>,
    ) -> zbus::fdo::Result<()> {
        self.check_caller(&caller_hdr).await?;
        context_registry::destroy_context(
            &self.connection,
            &self.engine_tx,
            &self.contexts,
            Some(&self.last_active_input_context_path),
            ContextKind::Unim,
            self.id,
        )
        .await;

        unim_log!("DBUS", "[DBus] Context 파괴: id={}", self.id);
        Ok(())
    }

    /// Preedit 텍스트 업데이트 시그널
    #[zbus(signal)]
    async fn update_preedit_text(
        signal_ctx: &SignalContext<'_>,
        text: &str,
        cursor_pos: u32,
        visible: bool,
    ) -> zbus::Result<()>;

    /// 텍스트 커밋 시그널
    #[zbus(signal)]
    async fn commit_text(signal_ctx: &SignalContext<'_>, text: &str) -> zbus::Result<()>;

    // =========================================
    // 팝업 관련 시그널 — **internal-only** (popup-service forwarding 전용)
    // =========================================
    //
    // 외부 frontend(GNOME extension / popup-service GTK4 popup window) 는 본
    // `org.atit.unim.InputContext` 인터페이스의 popup signal 을 직접 구독하지
    // 않는다. popup-service 의 `org.atit.unim.Popup` interface (path
    // `/org/atit/unim/popup`) 가 단일 SoT 로 popup signal 을 발행한다.
    //
    // daemon 측 popup signal 은 popup-service 의 forward_daemon_popup_signals
    // task 가 구독하여 `org.atit.unim.Popup` signal 로 1:1 재발행하는 internal
    // 통신 표면으로만 사용된다. 직접 구독은 deprecated — popup-service Popup
    // interface 를 사용할 것.
    //
    // 참고: docs/architecture/dbus-popup-migration-plan.md Phase 2 (signal re-emit).

    /// 한자 팝업 표시 시그널
    ///
    /// `top_row`는 활성 영문 키맵의 가장 위 9문자 (예: "QWERTYUIO", "',.PYFGCR").
    /// expanded(9x9) 컬럼 헤더와 Letter 키 점프에 사용한다. 특수문자 팝업과 동일 source.
    #[zbus(signal)]
    async fn show_hanja_popup(
        signal_ctx: &SignalContext<'_>,
        target: &str,
        candidates: Vec<(String, String)>,
        top_row: &str,
        cursor_x: i32,
        cursor_y: i32,
        cursor_width: i32,
        cursor_height: i32,
    ) -> zbus::Result<()>;

    /// 특수문자 팝업 표시 시그널
    #[zbus(signal)]
    async fn show_special_popup(
        signal_ctx: &SignalContext<'_>,
        target: &str,
        characters: Vec<String>,
        top_row: &str,
        cursor_x: i32,
        cursor_y: i32,
        cursor_width: i32,
        cursor_height: i32,
    ) -> zbus::Result<()>;

    /// 이모지 팝업 표시 시그널 v2 (PR #1 emoji overhaul, OPTION X engine-driven).
    ///
    /// 한자/특수문자 시그널과 동일하게 카테고리·페이지·MRU 데이터를 push 한다 —
    /// GUI 가 별도 sync RPC 를 호출할 필요가 없다. (PR #5 에서 v1 4-인자 시그널은
    /// 완전히 제거됨.)
    ///
    /// payload:
    /// - `target_cat_id`: 시작 카테고리 id ("Recent" / "SmileysPeople" / ... / "Flags").
    /// - `items`: 시작 카테고리의 emoji 풀 (전체).
    /// - `top_row`: 활성 영문 키맵 상단 9 문자.
    /// - `recent`: 'Recent' 탭 캐시 (MRU 81개).
    /// - `categories`: 좌측 9 탭 메타 — `(id, ko, en, count)` 튜플 9개 (Recent + 8).
    #[zbus(signal)]
    #[allow(clippy::too_many_arguments)]
    async fn show_emoji_popup_v2(
        signal_ctx: &SignalContext<'_>,
        target_cat_id: &str,
        items: Vec<String>,
        top_row: &str,
        recent: Vec<String>,
        categories: Vec<(String, String, String, u32)>,
        cursor_x: i32,
        cursor_y: i32,
        cursor_width: i32,
        cursor_height: i32,
        home_row: &str,
    ) -> zbus::Result<()>;

    /// 팝업 숨김 시그널
    #[zbus(signal)]
    async fn hide_popup(signal_ctx: &SignalContext<'_>) -> zbus::Result<()>;

    /// 팝업 네비게이션 시그널 (페이지/선택 변경)
    #[zbus(signal)]
    async fn popup_navigate(
        signal_ctx: &SignalContext<'_>,
        page: i32,
        total_pages: i32,
        selected: i32,
        rows: i32,
        cols: i32,
        sel_row: i32,
        sel_col: i32,
    ) -> zbus::Result<()>;

    /// 팝업 렌더 시그널 — engine `PopupViewModel` 의 DBus 표현 (Phase B 통합 SoT).
    ///
    /// popup 활성 시 매 상태 변화마다 발행. frontend (GNOME / gui-gtk) 는 본 시그널만
    /// 구독하면 헤더·푸터·셀·탭·확장 아이콘 모두 즉시 렌더 가능 — 서식 문자열·visibility
    /// 조건이 daemon 측 SoT.
    ///
    /// 인자 묶음 (zbus 의 단일 시그널 인자 수 한계 회피용 그룹화):
    /// - `texts`: `(target, header_text, footer_text, expand_text)`.
    /// - `layout`: `(rows, cols, sel_row, sel_col, current_page, total_pages)` (u32 6개).
    /// - `flags`: `(show_footer, expand_visible)`.
    /// - `cells`: column-major 길이 `rows*cols`, 각 `(text, meaning, flags_bits)`.
    ///   `flags_bits` 비트는 [`popup_render_flags`] 참조 — has_data/selected/col_hl/row_hl/bookmarked.
    /// - `col_headers`/`row_headers`: `(text, is_active)`.
    /// - `tab_labels`: 이모지 좌측 탭 라벨 (단축키 prefix 포함).
    #[zbus(signal)]
    #[allow(clippy::too_many_arguments)]
    async fn popup_render(
        signal_ctx: &SignalContext<'_>,
        kind: u32,
        texts: (String, String, String, String),
        layout: (u32, u32, u32, u32, u32, u32),
        flags: (bool, bool),
        cells: Vec<(String, String, u32)>,
        col_headers: Vec<(String, bool)>,
        row_headers: Vec<(String, bool)>,
        tab_labels: Vec<String>,
        active_tab_index: u32,
    ) -> zbus::Result<()>;

    /// 한자 즐겨찾기 상태 변경 시그널 (Space 토글 등으로 상태가 바뀐 경우)
    #[zbus(signal)]
    async fn hanja_bookmark_changed(
        signal_ctx: &SignalContext<'_>,
        index: u32,
        bookmarked: bool,
    ) -> zbus::Result<()>;

    /// 한자 후보 재정렬 시그널 (즐겨찾기 토글 시 즐겨찾기 우선 정렬 후 발행).
    ///
    /// frontend는 candidates+meanings+bookmarks를 그대로 받아 후보 리스트를
    /// 통째로 교체하고 (page, sel_row, sel_col)로 커서를 점프시킨다.
    /// new_cursor는 토글된 한자의 새 전체 인덱스(편의용).
    /// `was_bookmarked` 는 토글 직전 상태 — frontend 가 OFF→ON 인지 ON→OFF 인지
    /// 분기해 시각 신호(예: 별 해제 시 원위치 점프 flash)를 띄우는 용도.
    #[allow(clippy::too_many_arguments)]
    #[zbus(signal)]
    async fn hanja_candidates_reordered(
        signal_ctx: &SignalContext<'_>,
        target: &str,
        hanjas: Vec<String>,
        meanings: Vec<String>,
        bookmarks: Vec<bool>,
        new_cursor: u32,
        page: i32,
        sel_row: i32,
        sel_col: i32,
        bookmarked: bool,
        was_bookmarked: bool,
    ) -> zbus::Result<()>;

    // =========================================
    // 외부 트리거 액션 (단축키 우회)
    // =========================================

    /// 외부 컴포넌트(예: GNOME Wayland extension)가 단축키 우회를 위해 발행하는
    /// 일반화된 액션 트리거.
    ///
    /// GNOME Wayland 컴포지터가 `Super+.` 같은 시스템 조합 키를 가로채 IM 모듈에
    /// 키가 도달하지 못하는 환경을 위해, extension이 `grab_accelerator()`로 직접
    /// 단축키를 캡처한 뒤 본 RPC를 호출해 데몬에 동작을 요청한다.
    /// X11/XIM 등 IM 모듈이 키를 직접 수신하는 환경에서는 호출되지 않는다.
    ///
    /// 지원 액션:
    /// - `"emoji_popup"`: 이모지 팝업 시그널 발행. Standalone 모드에서만 발행하며
    ///   Embedded 모드에서는 IM 모듈이 자체 처리한다 (no-op).
    ///
    /// 알 수 없는 액션은 경고 로그만 남기고 `Ok(())` 반환 — 향후 액션 추가 시
    /// 구버전 데몬과 신버전 extension의 호환성을 보장한다.
    async fn trigger_action(
        &self,
        #[zbus(header)] caller_hdr: zbus::message::Header<'_>,
        #[zbus(signal_context)] signal_ctx: SignalContext<'_>,
        action: &str,
    ) -> zbus::fdo::Result<()> {
        self.check_caller(&caller_hdr).await?;
        unim_log!(
            "DBUS",
            "[DBus] TriggerAction: context_id={}, action='{}'",
            self.id,
            action
        );
        match action {
            "emoji_popup" => {
                let cfg_snapshot = Config::load_from_default_path();
                let (x, y, w, h) = *self.cursor_rect.lock().unwrap();
                let (target_cat_id, items, top_row, recent, categories, home_row) =
                    build_emoji_show_payload(&cfg_snapshot.engine.english.layout);
                Self::show_emoji_popup_v2(
                    &signal_ctx,
                    &target_cat_id,
                    items.clone(),
                    &top_row,
                    recent.clone(),
                    categories.clone(),
                    x,
                    y,
                    w,
                    h,
                    &home_row,
                )
                .await
                .ok();
                unim_log!(
                    "DBUS",
                    "[DBus] ShowEmojiPopupV2 시그널 발행 (trigger_action): cat='{}', items={}, recent={}, cats={}, pos=({},{},{},{}), home={}자",
                    target_cat_id,
                    items.len(),
                    recent.len(),
                    categories.len(),
                    x,
                    y,
                    w,
                    h,
                    home_row.chars().count()
                );
            }
            // 향후 확장 지점 (예: "hanja_popup", "special_popup")
            other => {
                unim_log!(
                    "DBUS",
                    "[DBus] TriggerAction: 알 수 없는 action='{}' — 무시 (호환성 유지)",
                    other
                );
            }
        }
        Ok(())
    }

    // =========================================
    // 커서 위치 보고
    // =========================================

    /// 프런트엔드가 커서 위치를 보고 (팝업 포지셔닝용)
    ///
    /// 컨텍스트 전용 캐시(`cursor_rect`)와 전역 캐시(`last_cursor_rect`)를 동시 갱신.
    /// 전역 캐시는 InputMethod-level `trigger_action`이 fallback 좌표로 사용한다.
    async fn report_cursor_rect(
        &self,
        #[zbus(header)] caller_hdr: zbus::message::Header<'_>,
        x: i32,
        y: i32,
        width: i32,
        height: i32,
    ) -> zbus::fdo::Result<()> {
        self.check_caller(&caller_hdr).await?;
        *self.cursor_rect.lock().unwrap() = (x, y, width, height);
        *self.last_cursor_rect.lock().unwrap() = (x, y, width, height);
        // last_active도 함께 갱신 — cursor를 보고하는 context가 사용자가 입력 중인
        // context. focus_in 보다 더 빈번/최신 신호이므로 창 전환 race를 보완한다.
        *self.last_active_input_context_path.lock().unwrap() = Some(self.path.clone());
        unim_log!(
            "DBUS",
            "[DBus] CursorRect: context_id={}, x={}, y={}, w={}, h={}",
            self.id,
            x,
            y,
            width,
            height
        );
        Ok(())
    }

    /// 입력 필드 목적 설정 (비밀번호/PIN 필드 감지용)
    ///
    /// 비밀번호/PIN 진입으로 엔진이 열린 팝업을 닫았으면(응답 true) `HidePopup` 만 발행한다
    /// — 재커밋 없음(비번 필드에 원문 재삽입 금지, HANJA_WORD_SPEC §2.8). 이것이 없으면
    /// 후보 창이 비번 필드 위에 다음 팝업 RPC 때까지 남는다. 프런트 호출 시그니처는 불변.
    async fn set_content_type(
        &self,
        #[zbus(header)] caller_hdr: zbus::message::Header<'_>,
        #[zbus(signal_context)] signal_ctx: SignalContext<'_>,
        purpose: u32,
    ) -> zbus::fdo::Result<()> {
        self.check_caller(&caller_hdr).await?;
        let _order = self.defer.ordered().await;
        let (response_tx, response_rx) = oneshot::channel();
        let sent = self
            .engine_tx
            .send(EngineRequest::SetContentTypeWithReply {
                context_id: self.id,
                purpose,
                response: response_tx,
            })
            .await
            .is_ok();
        let popup_closed = sent && response_rx.await.unwrap_or(false);
        if popup_closed {
            // 팝업을 닫은 엔진은 이 컨텍스트 소유이므로 전역 last_active 가 아닌 자기 path 에
            // HidePopup 만 발행(Reset 선례) — CommitText 없음.
            Self::hide_popup(&signal_ctx).await.ok();
        }
        unim_log!(
            "DBUS",
            "[DBus] SetContentType: context_id={}, purpose={}, popup_closed={}",
            self.id,
            purpose,
            popup_closed
        );
        Ok(())
    }

    /// Surrounding text 설정 (커서 주변 텍스트 전달)
    ///
    /// 한자키 판정 보류(R7~R9)가 걸린 컨텍스트면 응답을 받는 변형으로 보내 반영 직후 재판정하고,
    /// 판정이 끝났으면 이 컨텍스트 path 로 팝업 시그널을 낸다. 그 밖에는 종전처럼 응답 없이 보낸다.
    async fn set_surrounding_text(
        &self,
        #[zbus(header)] caller_hdr: zbus::message::Header<'_>,
        #[zbus(signal_context)] signal_ctx: SignalContext<'_>,
        text: &str,
        cursor_pos: u32,
        anchor_pos: u32,
    ) -> zbus::fdo::Result<()> {
        self.check_caller(&caller_hdr).await?;
        if self.defer.is_armed() {
            // 보고로 열린 팝업의 발행도 타이머·Esc 와 순서를 맞춘다(`DeferGate`).
            let _order = self.defer.exclusive().await;
            let (tx, rx) = oneshot::channel();
            let sent = self
                .engine_tx
                .send(EngineRequest::SetSurroundingTextDeferred {
                    context_id: self.id,
                    text: text.to_string(),
                    cursor_pos,
                    anchor_pos,
                    response: tx,
                })
                .await
                .is_ok();
            if sent {
                if let Ok(DeferOutcome::Resolved(popup)) = rx.await {
                    Self::emit_deferred_popup(
                        &signal_ctx,
                        &self.cursor_rect,
                        &popup.popup_action,
                        &popup.render_state,
                        self.id,
                        "report",
                    )
                    .await;
                }
            }
            return Ok(());
        }
        self.engine_tx
            .send(EngineRequest::SetSurroundingText {
                context_id: self.id,
                text: text.to_string(),
                cursor_pos,
                anchor_pos,
            })
            .await
            .ok();
        // 로그는 엔진 워커가 처리 시점에 남긴다(DBus 계층에서는 엔진 반영 순서를 알 수 없다).
        Ok(())
    }

    /// 클라이언트 능력 선언 — 응답 없이 보낸다(InputContext 는 직렬 처리). 비트는
    /// `0x1 REPLACE_SURROUNDING`·`0x2 SELECTION_RELIABLE`·`0x4 POINTER_HINTS`.
    /// 보내지 않으면 0(종전 동작). 프런트는 FocusIn 직후마다 보낸다(멱등).
    async fn set_client_capabilities(
        &self,
        #[zbus(header)] caller_hdr: zbus::message::Header<'_>,
        caps: u32,
    ) -> zbus::fdo::Result<()> {
        self.check_caller(&caller_hdr).await?;
        self.engine_tx
            .send(EngineRequest::SetClientCapabilities {
                context_id: self.id,
                caps,
            })
            .await
            .ok();
        Ok(())
    }

    /// 프런트가 엔진 밖에서 관측한 사건 보고 — 응답 없이 보낸다.
    /// `kind`: 1 KEY·2 POINTER_PLAIN·3 POINTER_SELECT·4 PRIMARY_CHANGED·5 SELECTION_UNKNOWN·6 FIELD_FOCUS·7 PRIMARY_EMPTY·8 POINTER_APP.
    /// `kind != 1` 이면 keyval·state 는 0. 알 수 없는 kind 는 엔진이 무시하고 로그를 남긴다.
    async fn surrounding_hint(
        &self,
        #[zbus(header)] caller_hdr: zbus::message::Header<'_>,
        kind: u32,
        keyval: u32,
        state: u32,
    ) -> zbus::fdo::Result<()> {
        self.check_caller(&caller_hdr).await?;
        self.engine_tx
            .send(EngineRequest::SurroundingHint {
                context_id: self.id,
                kind,
                keyval,
                state,
            })
            .await
            .ok();
        Ok(())
    }

    /// Smart Backspace (자모 단위 삭제)
    /// 반환값: (삭제할 문자 수, 대체 텍스트) 또는 (0, "")
    ///
    /// **미배선(실험적)** — 현재 호출자는 테스트뿐. 전 배선은 v0.4.x 이후 (FUNC-LINUX-05).
    async fn smart_backspace(
        &self,
        #[zbus(header)] caller_hdr: zbus::message::Header<'_>,
        #[zbus(signal_context)] signal_ctx: SignalContext<'_>,
    ) -> zbus::fdo::Result<(u32, String)> {
        self.check_caller(&caller_hdr).await?;
        let (response_tx, response_rx) = oneshot::channel();

        self.engine_tx
            .send(EngineRequest::SmartBackspace {
                context_id: self.id,
                response: response_tx,
            })
            .await
            .map_err(|_| zbus::fdo::Error::Failed("Engine not available".to_string()))?;

        let result = response_rx
            .await
            .map_err(|_| zbus::fdo::Error::Failed("Engine response failed".to_string()))?;

        if let Some((delete_chars, replacement)) = result {
            unim_log!(
                "DBUS",
                "[DBus] SmartBackspace: delete={}, replacement={}자",
                delete_chars,
                replacement.chars().count()
            );
            // 기존 글자 삭제
            Self::delete_surrounding_text(&signal_ctx, -(delete_chars as i32), delete_chars)
                .await
                .ok();
            // 대체 텍스트 커밋 (있는 경우)
            if !replacement.is_empty() {
                Self::commit_text(&signal_ctx, &replacement).await.ok();
            }
            Ok((delete_chars, replacement))
        } else {
            Ok((0, String::new()))
        }
    }

    /// delete_surrounding_text 시그널 (엔진 → 프론트엔드)
    #[zbus(signal)]
    async fn delete_surrounding_text(
        signal_ctx: &SignalContext<'_>,
        offset: i32,
        n_chars: u32,
    ) -> zbus::Result<()>;

    /// AutoTypeFix 교정 시그널 (엔진 → 프론트엔드)
    /// delete_chars 글자를 삭제 → commit_text 커밋 → preedit_text를 preedit으로 설정
    #[zbus(signal)]
    async fn auto_typefix_apply(
        signal_ctx: &SignalContext<'_>,
        delete_chars: u32,
        commit_text: &str,
        preedit_text: &str,
    ) -> zbus::Result<()>;

    /// 상용구 교체 시그널 — **순수 Wayland 컨텍스트 전용**(`AutoTypefixApply` 대신 발행).
    ///
    /// Wayland input-method 의 `delete_surrounding_text` 는 UTF-8 바이트 단위인데, 프런트는
    /// `AutoTypefixApply` 의 글자 수와 commit 문자열로 바이트 수를 추정한다(한글↔ASCII 한 종류
    /// 가정). 상용구는 ASCII·한글이 섞인 글을 지우고 임의의 글을 넣으므로 추정이 틀린다. 그래서
    /// 데몬이 정확한 바이트 수를 실어 보낸다. 나머지 프런트(GTK·Qt·XIM·GNOME)는 이 시그널을
    /// 구독하지 않고, 같은 프레임에 `AutoTypefixApply` 도 나가지 않는다(이중 적용 방지).
    #[zbus(signal)]
    async fn auto_typefix_apply_bytes(
        signal_ctx: &SignalContext<'_>,
        delete_bytes: u32,
        commit_text: &str,
        preedit_text: &str,
    ) -> zbus::Result<()>;

    /// 커서 주변 교체 시그널 (엔진 → 프론트엔드) — 대상③ 한자 확정(HANJA_WORD_SPEC §4.6).
    /// 커서 기준 앞 `delete_before`자·뒤 `delete_after`자(유니코드 코드포인트)를 지우고
    /// `commit_text` 를 커밋한다. GTK·Qt 프런트는 문서를 다시 조회해 해당 구간이
    /// `expect_text` 와 완전 일치할 때만 실행한다.
    #[zbus(signal)]
    async fn replace_surrounding_text(
        signal_ctx: &SignalContext<'_>,
        delete_before: u32,
        delete_after: u32,
        commit_text: &str,
        expect_text: &str,
    ) -> zbus::Result<()>;

    // =========================================
    // 한자 / 특수문자 / 이모지 popup 관련 메서드 — **internal-only**
    // =========================================
    //
    // 외부 frontend 는 본 `org.atit.unim.InputContext` 인터페이스의 popup method
    // (GetHanjaCandidates / SelectHanja / GetHanjaBookmarkStates /
    // ToggleHanjaBookmark / PopupChangePage / TogglePopupExpand / CancelHanja /
    // GetSpecialCharCandidates / SelectSpecialChar / CancelSpecialChar) 를
    // 직접 호출하지 않는다.
    //
    // popup-service 의 `org.atit.unim.Popup` interface 가 단일 외부 표면이며,
    // 본 method 들은 popup-service `PopupServer` 가 popup-owner context 에
    // forward 하는 internal-only 호출 표면으로만 사용된다.
    //
    // 참고: docs/architecture/dbus-popup-migration-plan.md Phase 3 (method forward).

    /// 한자 후보 목록 조회
    /// 반환값: (변환 대상, [(한자, 뜻풀이), ...])
    async fn get_hanja_candidates(
        &self,
        #[zbus(header)] caller_hdr: zbus::message::Header<'_>,
        #[zbus(signal_context)] signal_ctx: SignalContext<'_>,
    ) -> zbus::fdo::Result<(String, Vec<(String, String)>)> {
        self.check_caller(&caller_hdr).await?;
        let (response_tx, response_rx) = oneshot::channel();

        self.engine_tx
            .send(EngineRequest::GetHanjaCandidates {
                context_id: self.id,
                response: response_tx,
            })
            .await
            .map_err(|_| zbus::fdo::Error::Failed("Engine not available".to_string()))?;

        let (response, closed_popup) = response_rx
            .await
            .map_err(|_| zbus::fdo::Error::Failed("Engine response failed".to_string()))?;

        unim_log!(
            "DBUS",
            "[DBus] GetHanjaCandidates: target={}자, count={}, top_row={}자",
            response.target.chars().count(),
            response.candidates.len(),
            response.top_row.chars().count()
        );

        // unim-gui-gtk가 팝업을 표시하도록 시그널 발행
        if !response.candidates.is_empty() {
            let (x, y, w, h) = *self.cursor_rect.lock().unwrap();
            Self::show_hanja_popup(
                &signal_ctx,
                &response.target,
                response.candidates.clone(),
                &response.top_row,
                x,
                y,
                w,
                h,
            )
            .await
            .ok();
            // 통합 popup_render — 헤더/푸터/셀/expand 아이콘 등 즉시 렌더.
            if let Some(rs) = &response.render_state {
                Self::emit_popup_render(&signal_ctx, rs).await;
            }
            unim_log!(
                "DBUS",
                "[DBus] GetHanjaCandidates -> ShowHanjaPopup 시그널 발행 (Standalone)"
            );
        }

        // 대상③ 후보 소진(I4): 열려 있던 팝업이 이 호출로 닫혔다 — 이어지는 ProcessKey 폴백이
        // 이모지 팝업을 열 수 있도록 자기 path 에 HidePopup 을 낸다(재커밋 없음).
        if closed_popup {
            Self::hide_popup(&signal_ctx).await.ok();
            unim_log!("DBUS", "[DBus] GetHanjaCandidates: 팝업 닫힘 → HidePopup");
        }

        Ok((response.target, response.candidates))
    }

    /// 한자 선택
    /// 반환값: 선택된 한자 (실패 시 빈 문자열)
    async fn select_hanja(
        &self,
        #[zbus(header)] caller_hdr: zbus::message::Header<'_>,
        #[zbus(signal_context)] _signal_ctx: SignalContext<'_>,
        index: u32,
    ) -> zbus::fdo::Result<String> {
        self.check_caller(&caller_hdr).await?;
        let (response_tx, response_rx) = oneshot::channel();

        self.engine_tx
            .send(EngineRequest::SelectHanja {
                context_id: self.id,
                index: index as usize,
                response: response_tx,
            })
            .await
            .map_err(|_| zbus::fdo::Error::Failed("Engine not available".to_string()))?;

        let outcome = response_rx
            .await
            .map_err(|_| zbus::fdo::Error::Failed("Engine response failed".to_string()))?;

        // CommitText(또는 AutoTypefixApply) / HidePopup 을 popup-owner path 로 redirect 발행 —
        // GNOME extension 자체 context 에서 RPC 가 들어와도 commit 은 GTK4_IM 등 실제 입력
        // 대상 path 로 보낸다. last_active path 가 없으면 self.path 로 fallback.
        let (hanja, delete_chars) = match outcome {
            SelectHanjaOutcome::Commit(text) => {
                self.redirect_commit_and_hide(&text).await;
                (text, 0)
            }
            // 대상①(확정 접두 > 0): 접두 삭제 + 커밋을 교체 채널로 (§4.1).
            SelectHanjaOutcome::Replace { delete_chars, text } => {
                self.redirect_replace_and_hide(delete_chars, &text).await;
                (text, delete_chars)
            }
            // 대상③(커서 주변 단어): 앞 a자·뒤 b자 교체를 expect 대조 시그널로 (§4.6).
            SelectHanjaOutcome::ReplaceSurrounding(rs) => {
                self.redirect_replace_surrounding_and_hide(&rs).await;
                let n = rs.delete_before;
                (rs.commit_text, n)
            }
            // 한자 모드 아님 / 범위 밖 — 종전처럼 빈 문자열로 CommitText 생략·HidePopup 만.
            SelectHanjaOutcome::None => {
                self.redirect_commit_and_hide("").await;
                (String::new(), 0)
            }
        };

        // 선택 텍스트 평문은 남기지 않는다(비번 조각 보호, §2.8) — 글자 수만.
        unim_log!(
            "DBUS",
            "[DBus] SelectHanja: index={}, result={}자, delete={}",
            index,
            hanja.chars().count(),
            delete_chars
        );

        Ok(hanja)
    }

    /// 현재 한자 후보 목록의 즐겨찾기 상태 조회
    ///
    /// 반환값은 `GetHanjaCandidates` 응답의 `candidates` 와 동일한 순서이며
    /// 각 후보의 즐겨찾기 여부(true=등록됨)를 나타낸다.
    async fn get_hanja_bookmark_states(
        &self,
        #[zbus(header)] caller_hdr: zbus::message::Header<'_>,
    ) -> zbus::fdo::Result<Vec<bool>> {
        self.check_caller(&caller_hdr).await?;
        let (response_tx, response_rx) = oneshot::channel();

        self.engine_tx
            .send(EngineRequest::GetHanjaBookmarkStates {
                context_id: self.id,
                response: response_tx,
            })
            .await
            .map_err(|_| zbus::fdo::Error::Failed("Engine not available".to_string()))?;

        let states = response_rx
            .await
            .map_err(|_| zbus::fdo::Error::Failed("Engine response failed".to_string()))?;

        unim_log!(
            "DBUS",
            "[DBus] GetHanjaBookmarkStates: count={}",
            states.len()
        );
        Ok(states)
    }

    /// 한자 후보 즐겨찾기 토글
    ///
    /// 반환값: `(new_index, bookmarked)` — 토글 후 즐겨찾기 우선 정렬이
    /// 자동 적용되므로 인덱스가 바뀔 수 있다. 한자 모드가 아니거나 인덱스가
    /// 범위를 벗어나면 실패(Error).
    ///
    /// 토글 직후 후보 재정렬·커서 점프 정보를 담은
    /// `HanjaCandidatesReordered` 시그널을 발행한다.
    async fn toggle_hanja_bookmark(
        &self,
        #[zbus(header)] caller_hdr: zbus::message::Header<'_>,
        #[zbus(signal_context)] signal_ctx: SignalContext<'_>,
        index: u32,
    ) -> zbus::fdo::Result<(u32, bool)> {
        self.check_caller(&caller_hdr).await?;
        let (response_tx, response_rx) = oneshot::channel();

        self.engine_tx
            .send(EngineRequest::ToggleHanjaBookmark {
                context_id: self.id,
                index: index as usize,
                response: response_tx,
            })
            .await
            .map_err(|_| zbus::fdo::Error::Failed("Engine not available".to_string()))?;

        let (idx, bookmarked, popup_action, render_state) = response_rx
            .await
            .map_err(|_| zbus::fdo::Error::Failed("Engine response failed".to_string()))?
            .ok_or_else(|| zbus::fdo::Error::Failed("한자 모드 아님 또는 범위 밖".to_string()))?;

        // 호환성을 위해 단일 인덱스 시그널도 함께 발행 (구버전 frontend용)
        Self::hanja_bookmark_changed(&signal_ctx, idx as u32, bookmarked)
            .await
            .ok();

        // 정렬·커서 시그널 발행 — 신버전 frontend는 이걸 받아 일괄 갱신
        if let Some(PopupAction::HanjaCandidatesReordered {
            target,
            candidates,
            bookmarks,
            new_cursor,
            page,
            sel_row,
            sel_col,
            bookmarked: bm,
            was_bookmarked: was_bm,
        }) = popup_action
        {
            let hanjas: Vec<String> = candidates.iter().map(|(h, _)| h.clone()).collect();
            let meanings: Vec<String> = candidates.iter().map(|(_, m)| m.clone()).collect();
            Self::hanja_candidates_reordered(
                &signal_ctx,
                &target,
                hanjas,
                meanings,
                bookmarks,
                new_cursor as u32,
                page as i32,
                sel_row as i32,
                sel_col as i32,
                bm,
                was_bm,
            )
            .await
            .ok();
        }

        // 통합 popup_render — frontend 가 이걸로 즐겨찾기 토글 + 재정렬 일괄 적용.
        if let Some(rs) = render_state {
            Self::emit_popup_render(&signal_ctx, &rs).await;
        }

        unim_log!(
            "DBUS",
            "[DBus] ToggleHanjaBookmark: index={}, bookmarked={}",
            idx,
            bookmarked
        );
        Ok((idx as u32, bookmarked))
    }

    /// 팝업 페이지 이동 (마우스 ◀/▶ 버튼 클릭용).
    ///
    /// `direction`: -1 또는 0 = 이전 페이지, +1 (그 외) = 다음 페이지.
    /// 첫/마지막 페이지에서 wrap-around 한다. cursor (sel_row, sel_col) 은
    /// 가능한 한 보존된다 (셀이 없으면 마지막 유효 위치로 보정).
    ///
    /// 한자/특수문자/이모지 모든 popup 종류에서 동작. popup 이 활성 아니거나
    /// total_pages <= 1 이면 no-op (시그널 미발행). 페이지가 바뀌면 기존
    /// `PopupNavigate` 시그널을 발행해 frontend 가 일괄 갱신하도록 한다.
    async fn popup_change_page(
        &self,
        #[zbus(header)] caller_hdr: zbus::message::Header<'_>,
        #[zbus(signal_context)] signal_ctx: SignalContext<'_>,
        direction: i32,
    ) -> zbus::fdo::Result<()> {
        self.check_caller(&caller_hdr).await?;
        let (response_tx, response_rx) = oneshot::channel();

        self.engine_tx
            .send(EngineRequest::PopupChangePage {
                context_id: self.id,
                direction,
                response: response_tx,
            })
            .await
            .map_err(|_| zbus::fdo::Error::Failed("Engine not available".to_string()))?;

        let payload = response_rx
            .await
            .map_err(|_| zbus::fdo::Error::Failed("Engine response failed".to_string()))?;

        if let Some(rs) = payload {
            // Legacy popup_navigate (frontend 점진 마이그레이션 동안 dual-emit).
            Self::popup_navigate(
                &signal_ctx,
                rs.current_page as i32,
                rs.total_pages as i32,
                rs.sel_row as i32,
                rs.rows as i32,
                rs.cols as i32,
                rs.sel_row as i32,
                rs.sel_col as i32,
            )
            .await
            .ok();
            // 통합 popup_render — frontend 가 본 시그널만 구독해도 헤더/푸터/셀/탭 모두 갱신.
            Self::emit_popup_render(&signal_ctx, &rs).await;
            unim_log!(
                "DBUS",
                "[DBus] PopupChangePage: dir={}, page={}/{}, sel=({},{})",
                direction,
                rs.current_page,
                rs.total_pages,
                rs.sel_row,
                rs.sel_col
            );
        } else {
            unim_log!(
                "DBUS",
                "[DBus] PopupChangePage: dir={}, no-op (single page or no popup)",
                direction
            );
        }
        Ok(())
    }

    /// 한자 popup 확장 모드 토글 (마우스 ⊞/⊟ 아이콘 클릭용).
    ///
    /// 호출 context 가 popup-owner 와 다를 수 있으므로 engine_worker 가
    /// `resolve_popup_owner` 로 보정. 토글 후 변경된 layout (cols=1↔9) 을
    /// `PopupNavigate` 시그널로 발행해 frontend 가 그리드 재구성.
    /// 활성 한자 popup 이 없으면 no-op.
    async fn toggle_popup_expand(
        &self,
        #[zbus(header)] caller_hdr: zbus::message::Header<'_>,
        #[zbus(signal_context)] signal_ctx: SignalContext<'_>,
    ) -> zbus::fdo::Result<()> {
        self.check_caller(&caller_hdr).await?;
        let (response_tx, response_rx) = oneshot::channel();

        self.engine_tx
            .send(EngineRequest::TogglePopupExpand {
                context_id: self.id,
                response: response_tx,
            })
            .await
            .map_err(|_| zbus::fdo::Error::Failed("Engine not available".to_string()))?;

        let payload = response_rx
            .await
            .map_err(|_| zbus::fdo::Error::Failed("Engine response failed".to_string()))?;

        if let Some(rs) = payload {
            // Legacy popup_navigate (dual-emit).
            Self::popup_navigate(
                &signal_ctx,
                rs.current_page as i32,
                rs.total_pages as i32,
                rs.sel_row as i32,
                rs.rows as i32,
                rs.cols as i32,
                rs.sel_row as i32,
                rs.sel_col as i32,
            )
            .await
            .ok();
            // 통합 popup_render.
            Self::emit_popup_render(&signal_ctx, &rs).await;
            unim_log!(
                "DBUS",
                "[DBus] TogglePopupExpand: page={}/{}, cols={} (1=compact, 9=expanded)",
                rs.current_page,
                rs.total_pages,
                rs.cols
            );
        } else {
            unim_log!("DBUS", "[DBus] TogglePopupExpand: no-op (no active popup)");
        }
        Ok(())
    }

    /// 한자 모드 취소 (남은 preedit을 커밋하고 반환)
    async fn cancel_hanja(
        &self,
        #[zbus(header)] caller_hdr: zbus::message::Header<'_>,
        #[zbus(signal_context)] _signal_ctx: SignalContext<'_>,
    ) -> zbus::fdo::Result<String> {
        self.check_caller(&caller_hdr).await?;
        let (response_tx, response_rx) = oneshot::channel();

        self.engine_tx
            .send(EngineRequest::CancelHanja {
                context_id: self.id,
                response: response_tx,
            })
            .await
            .ok();

        let commit_text = if let Ok(Some(preedit)) = response_rx.await {
            // CommitText 를 popup-owner path 로 redirect (select_hanja 와 동일 사유).
            // HidePopup 도 함께 발행 — popup 외부 마우스 클릭 cancel 후 GTK4_IM 모듈이
            // popup 을 닫게 한다. 한자 모드였으면 빈 문자열(대상② — 선택 영역은 앱에
            // 그대로 있다)이어도 HidePopup 은 발행한다(빈 텍스트면 CommitText 생략).
            self.redirect_commit_and_hide(&preedit).await;
            preedit
        } else {
            String::new()
        };

        unim_log!(
            "DBUS",
            "[DBus] CancelHanja: context_id={}, commit={}자",
            self.id,
            commit_text.chars().count()
        );
        Ok(commit_text)
    }

    // =========================================
    // 특수문자 변환 관련 메서드
    // =========================================

    /// 특수문자 후보 목록 조회
    /// 반환값: (변환 대상 초성, [특수문자, ...], 상단 행 레이블)
    async fn get_special_char_candidates(
        &self,
        #[zbus(header)] caller_hdr: zbus::message::Header<'_>,
        #[zbus(signal_context)] signal_ctx: SignalContext<'_>,
    ) -> zbus::fdo::Result<(String, Vec<String>, String)> {
        self.check_caller(&caller_hdr).await?;
        let (response_tx, response_rx) = oneshot::channel();

        self.engine_tx
            .send(EngineRequest::GetSpecialCharCandidates {
                context_id: self.id,
                response: response_tx,
            })
            .await
            .map_err(|_| zbus::fdo::Error::Failed("Engine not available".to_string()))?;

        let response = response_rx
            .await
            .map_err(|_| zbus::fdo::Error::Failed("Engine response failed".to_string()))?;

        unim_log!(
            "DBUS",
            "[DBus] GetSpecialCharCandidates: target={}자, count={}, top_row={}자",
            response.target.chars().count(),
            response.characters.len(),
            response.top_row.chars().count()
        );

        // unim-gui-gtk가 팝업을 표시하도록 시그널 발행
        if !response.characters.is_empty() {
            let (x, y, w, h) = *self.cursor_rect.lock().unwrap();
            Self::show_special_popup(
                &signal_ctx,
                &response.target,
                response.characters.clone(),
                &response.top_row,
                x,
                y,
                w,
                h,
            )
            .await
            .ok();
            // 통합 popup_render.
            if let Some(rs) = &response.render_state {
                Self::emit_popup_render(&signal_ctx, rs).await;
            }
            unim_log!(
                "DBUS",
                "[DBus] GetSpecialCharCandidates -> ShowSpecialPopup 시그널 발행 (Standalone)"
            );
        }

        Ok((response.target, response.characters, response.top_row))
    }

    /// 특수문자 선택
    /// 반환값: 선택된 특수문자 (실패 시 빈 문자열)
    async fn select_special_char(
        &self,
        #[zbus(header)] caller_hdr: zbus::message::Header<'_>,
        #[zbus(signal_context)] _signal_ctx: SignalContext<'_>,
        index: u32,
    ) -> zbus::fdo::Result<String> {
        self.check_caller(&caller_hdr).await?;
        let (response_tx, response_rx) = oneshot::channel();

        self.engine_tx
            .send(EngineRequest::SelectSpecialChar {
                context_id: self.id,
                index: index as usize,
                response: response_tx,
            })
            .await
            .map_err(|_| zbus::fdo::Error::Failed("Engine not available".to_string()))?;

        let ch = response_rx
            .await
            .map_err(|_| zbus::fdo::Error::Failed("Engine response failed".to_string()))?
            .unwrap_or_default();

        // CommitText / HidePopup 을 popup-owner path 로 redirect (select_hanja 와 동일).
        self.redirect_commit_and_hide(&ch).await;

        unim_log!(
            "DBUS",
            "[DBus] SelectSpecialChar: index={}, result={}자",
            index,
            ch.chars().count()
        );

        Ok(ch)
    }

    /// 특수문자 모드 취소 (남은 preedit을 커밋하고 반환)
    async fn cancel_special_char(
        &self,
        #[zbus(header)] caller_hdr: zbus::message::Header<'_>,
        #[zbus(signal_context)] _signal_ctx: SignalContext<'_>,
    ) -> zbus::fdo::Result<String> {
        self.check_caller(&caller_hdr).await?;
        let (response_tx, response_rx) = oneshot::channel();

        self.engine_tx
            .send(EngineRequest::CancelSpecialChar {
                context_id: self.id,
                response: response_tx,
            })
            .await
            .ok();

        let commit_text = if let Ok(Some(preedit)) = response_rx.await {
            if !preedit.is_empty() {
                self.redirect_commit_and_hide(&preedit).await;
            }
            preedit
        } else {
            String::new()
        };

        unim_log!(
            "DBUS",
            "[DBus] CancelSpecialChar: context_id={}, commit={}자",
            self.id,
            commit_text.chars().count()
        );
        Ok(commit_text)
    }

    /// 이모지 커밋 (GUI 팝업에서 선택한 이모지를 현재 컨텍스트로 커밋)
    ///
    /// `HidePopup` 시그널도 함께 발행하여 다른 구독자의 팝업 상태를 정리합니다.
    /// engine 의 popup_state 도 `CancelEmojiPopup` 로 비워 키보드 엔터 경로와 정합.
    async fn commit_emoji(
        &self,
        #[zbus(header)] caller_hdr: zbus::message::Header<'_>,
        #[zbus(signal_context)] signal_ctx: SignalContext<'_>,
        emoji: &str,
    ) -> zbus::fdo::Result<()> {
        self.check_caller(&caller_hdr).await?;
        if !emoji.is_empty() {
            Self::commit_text(&signal_ctx, emoji).await.ok();
            unim::emoji::touch_recent(emoji);
        }

        // engine popup_state 정리 (popup-owner 라우팅) — 키보드 엔터의
        // cancel_emoji_popup() 와 동일 cleanup. 응답은 진단 로그만 남기고 무시.
        let (cleanup_tx, cleanup_rx) = oneshot::channel();
        if self.engine_tx.send(EngineRequest::CancelEmojiPopup {
            context_id: self.id,
            committed: !emoji.is_empty(),
            response: cleanup_tx,
        }).await.is_ok() {
            match cleanup_rx.await {
                Ok(Some(cleaned_id)) => unim_log!(
                    "DBUS",
                    "[DBus] CommitEmoji(ctx={}) popup_state cleanup OK (cleaned context={})",
                    self.id,
                    cleaned_id
                ),
                Ok(None) => unim_log!(
                    "DBUS",
                    "[DBus] CommitEmoji(ctx={}) popup_state cleanup: 활성 popup 없음 (no-op)",
                    self.id
                ),
                Err(_) => {}
            }
        }

        Self::hide_popup(&signal_ctx).await.ok();
        unim_log!(
            "DBUS",
            "[DBus] CommitEmoji: context_id={}, emoji={}자, HidePopup 시그널 발행 OK",
            self.id,
            emoji.chars().count()
        );
        Ok(())
    }
}

// ─────────────────────────────────────────────────────────────────────────────
// active_frontends 단위 테스트 (daemon 없이 순수 메모리 상태 검증)
//
// zbus 메서드는 `#[zbus(header)]` 인자 때문에 직접 부르기 어렵다 — 등록·해제·정리 로직을
// `(name, sender)` 순수 헬퍼로 분리해 두었으므로 헬퍼를 직접 호출한다.
// ─────────────────────────────────────────────────────────────────────────────
#[cfg(test)]
mod tests {
    use super::{
        drop_owner, frontend_names, is_connection_closed, register_frontend_inner,
        unregister_frontend_inner, FrontendMap,
    };

    const SHELL: &str = ":1.42";
    const OTHER: &str = ":1.77";

    /// 멱등성: 같은 호출자가 같은 이름을 두 번 등록해도 이름 1개, 두 번째는 변화 없음
    #[test]
    fn test_register_frontend_idempotent() {
        let mut m = FrontendMap::new();
        assert!(register_frontend_inner(&mut m, "gnome-shell", SHELL), "첫 등록은 true");
        assert!(!register_frontend_inner(&mut m, "gnome-shell", SHELL), "재등록은 false (no-op)");
        assert_eq!(m.len(), 1);
        assert_eq!(m["gnome-shell"].len(), 1);
    }

    /// 같은 이름에 다른 등록자가 추가돼도 이름 집합은 불변(signal 불필요)
    #[test]
    fn test_register_second_owner_keeps_name_set() {
        let mut m = FrontendMap::new();
        assert!(register_frontend_inner(&mut m, "gnome-shell-notify", SHELL));
        assert!(!register_frontend_inner(&mut m, "gnome-shell-notify", OTHER));
        assert_eq!(m["gnome-shell-notify"].len(), 2);
    }

    /// 등록 후 조회: 정렬된 Vec 반환
    #[test]
    fn test_get_active_frontends_sorted() {
        let mut m = FrontendMap::new();
        register_frontend_inner(&mut m, "unim-xim", OTHER);
        register_frontend_inner(&mut m, "gnome-shell", SHELL);
        register_frontend_inner(&mut m, "unim-wayland", OTHER);
        assert_eq!(frontend_names(&m), vec!["gnome-shell", "unim-wayland", "unim-xim"]);
    }

    /// unregister: 제거 후 비어 있음, 없는 이름 제거는 false
    #[test]
    fn test_unregister_frontend_idempotent() {
        let mut m = FrontendMap::new();
        register_frontend_inner(&mut m, "gnome-shell", SHELL);
        assert!(unregister_frontend_inner(&mut m, "gnome-shell", SHELL), "존재하는 이름 제거 true");
        assert!(
            !unregister_frontend_inner(&mut m, "gnome-shell", SHELL),
            "이미 없는 이름 제거 false (no-op)"
        );
        assert!(m.is_empty());
    }

    /// 타인 등록 해제 불가: 호출자가 등록하지 않은 이름은 지워지지 않는다
    #[test]
    fn test_unregister_cannot_remove_others_registration() {
        let mut m = FrontendMap::new();
        register_frontend_inner(&mut m, "gnome-shell-notify", SHELL);
        assert!(!unregister_frontend_inner(&mut m, "gnome-shell-notify", OTHER));
        assert!(m.contains_key("gnome-shell-notify"));
        assert!(m["gnome-shell-notify"].contains(SHELL));
    }

    /// 다른 등록자가 남으면 이름은 유지, 마지막 등록자가 빠지면 이름이 사라진다
    #[test]
    fn test_unregister_keeps_name_while_other_owner_remains() {
        let mut m = FrontendMap::new();
        register_frontend_inner(&mut m, "n", SHELL);
        register_frontend_inner(&mut m, "n", OTHER);
        assert!(!unregister_frontend_inner(&mut m, "n", SHELL), "이름 유지 → false");
        assert!(m.contains_key("n"));
        assert!(unregister_frontend_inner(&mut m, "n", OTHER), "마지막 등록자 → 이름 제거");
        assert!(m.is_empty());
    }

    /// 등록자 소멸 시 이름 제거(해제 없이 죽은 확장) — 모든 이름에서 지운다
    #[test]
    fn test_drop_owner_removes_names_of_dead_owner() {
        let mut m = FrontendMap::new();
        register_frontend_inner(&mut m, "gnome-shell", SHELL);
        register_frontend_inner(&mut m, "gnome-shell-notify", SHELL);
        register_frontend_inner(&mut m, "unim-popup-service", OTHER);
        assert!(drop_owner(&mut m, SHELL), "이름 집합이 바뀜 → signal 필요");
        assert_eq!(frontend_names(&m), vec!["unim-popup-service"]);
    }

    /// 다른 등록자가 남으면 이름 유지(집합 불변 → signal 불필요)
    #[test]
    fn test_drop_owner_keeps_name_when_other_owner_remains() {
        let mut m = FrontendMap::new();
        register_frontend_inner(&mut m, "gnome-shell-notify", SHELL);
        register_frontend_inner(&mut m, "gnome-shell-notify", OTHER);
        assert!(!drop_owner(&mut m, SHELL));
        assert!(m["gnome-shell-notify"].contains(OTHER));
        assert!(!m["gnome-shell-notify"].contains(SHELL));
    }

    /// 등록 이력 없는 호출자가 사라져도 아무 일 없음
    #[test]
    fn test_drop_unknown_owner_is_noop() {
        let mut m = FrontendMap::new();
        register_frontend_inner(&mut m, "gnome-shell", SHELL);
        assert!(!drop_owner(&mut m, ":1.999"));
        assert_eq!(m.len(), 1);
    }

    /// signal 발산 조건: 새 이름일 때만 true
    #[test]
    fn test_signal_emit_condition() {
        let mut m = FrontendMap::new();
        assert!(register_frontend_inner(&mut m, "unim-gui-gtk", OTHER), "signal emit 해야 함");
        assert!(!register_frontend_inner(&mut m, "unim-gui-gtk", OTHER), "signal emit 불필요");
    }

    /// NameOwnerChanged 판정: unique name 이고 new_owner 가 비었을 때만 연결 종료
    #[test]
    fn test_is_connection_closed() {
        assert!(is_connection_closed(":1.42", None));
        assert!(is_connection_closed(":1.42", Some("")));
        // well-known 이름 소유자 변경은 등록자 정리 대상이 아니다
        assert!(!is_connection_closed("org.atit.unim.InputMethod", None));
        // unique name 에 새 소유자가 있으면(발생하지 않지만) 연결 종료가 아님
        assert!(!is_connection_closed(":1.42", Some(":1.43")));
    }
}

// ─────────────────────────────────────────────────────────────────────────────
// DeferGate 단위 테스트 — 기한 재판정의 팝업 발행과 Esc 의 HidePopup 발행 순서
// ─────────────────────────────────────────────────────────────────────────────
#[cfg(test)]
mod defer_gate_tests {
    use super::DeferGate;
    use std::sync::{Arc, Mutex};
    use std::time::Duration;

    /// 타이머가 "워커가 팝업을 연 뒤 ~ ShowXxx 발행 전" 구간에 있을 때 Esc 가 도착한 상황을 재현한다.
    /// 잠금이 없으면 Esc 의 Hide 가 먼저 나가 화면에 팝업만 남는다 — 있으면 Show → Hide 로 닫힌다.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn esc_hide_never_precedes_deadline_show() {
        let gate = Arc::new(DeferGate::new());
        let log: Arc<Mutex<Vec<&'static str>>> = Arc::default();
        gate.arm();

        let timer = {
            let (gate, log) = (Arc::clone(&gate), Arc::clone(&log));
            tokio::spawn(async move {
                let _order = gate.exclusive().await;
                log.lock().unwrap().push("worker_opened");
                // 워커 응답이 오고 시그널을 내기까지의 틈 — 여기서 Esc 가 들어온다.
                tokio::time::sleep(Duration::from_millis(40)).await;
                log.lock().unwrap().push("show");
            })
        };
        tokio::time::sleep(Duration::from_millis(10)).await;
        let esc = {
            let (gate, log) = (Arc::clone(&gate), Arc::clone(&log));
            tokio::spawn(async move {
                let _order = gate.ordered().await;
                log.lock().unwrap().push("esc_hide");
            })
        };
        timer.await.unwrap();
        esc.await.unwrap();
        assert_eq!(*log.lock().unwrap(), vec!["worker_opened", "show", "esc_hide"]);
    }

    /// 타이머가 없는 컨텍스트(S 컨텍스트·보류 없는 push)는 잠금을 잡지 않는다 — 핫패스 지연 0.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn unarmed_context_never_takes_the_lock() {
        let gate = DeferGate::new();
        let _held = gate.exclusive().await; // 누군가 잠금을 쥐고 있어도
        let got = tokio::time::timeout(Duration::from_millis(200), gate.ordered())
            .await
            .expect("armed==0 이면 대기 없이 반환");
        assert!(got.is_none());
        gate.arm();
        assert!(gate.is_armed());
        gate.disarm();
        assert!(!gate.is_armed());
    }
}
