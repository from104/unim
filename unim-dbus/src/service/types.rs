//! 엔진 스레드와 주고받는 요청·응답

use tokio::sync::oneshot;
use unim::input_engine::{AtfToggleKind, PopupAction};
use unim_popup_types::{
    EmojiShowPayload, HanjaCandidateResponse,
    PopupRenderPayload, SpecialCharResponse,
};

// PopupAction은 unim::input_engine에서 정의됨 (re-export)

/// `SelectHanja` 의 워커 내부 결과 — 확정 채널을 구분한다(`HANJA_WORD_SPEC` §4.1).
///
/// `DBus` 반환 시그니처(`(u)->s`)는 불변이며, 어느 경우든 서식 적용 문자열을 돌려준다.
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

/// `ReplaceSurroundingText` 시그널 페이로드 — 대상③ 확정(`HANJA_WORD_SPEC` §4.6).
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
    /// `last_active` 캐시는 `FocusOut` 에서 비워지지 않아서, 이 판정이 없으면 UNIM 을 쓰지 않는
    /// 창으로 옮긴 뒤 받아쓴 글이 직전 창(대화방 등)에 조용히 들어갈 수 있다.
    NotFocused,
    /// 비밀번호·PIN 필드 — 커밋하지 않는다. 조합도 건드리지 않는다.
    Blocked,
    /// 커밋 가능. `context_id` 는 실제 대상(요청과 다르면 지금 포커스 중인 컨텍스트로 대체됨),
    /// `flushed` 는 먼저 확정한 조합 중 글자(없으면 None), `before` 는 받아쓴 글이 들어갈 자리 바로 앞 글자
    /// (flushed 가 있으면 그 마지막 글자, 아니면 앱이 알려 준 커서 앞 글자 — 모르면 None).
    Ready { context_id: u32, flushed: Option<String>, before: Option<char> },
}

/// 인스턴스 경로(`/org/atit/unim/InputContext_5`)에서 `context_id`(5)를 뽑는다.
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
    /// 응답: `(new_index, bookmarked, popup_action, render_state)`. `popup_action` 은
    /// 보통 `HanjaCandidatesReordered` 이며 RPC 측에서 legacy 시그널로 발행한다.
    /// `render_state` 는 토글 후 `view_model` 스냅샷 — `popup_render` 시그널로도 발행.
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
    /// (`HANJA_WORD_SPEC` §2.8, 워커에는 시그널 발행 수단이 없다).
    SetContentTypeWithReply {
        context_id: u32,
        purpose: u32,
        response: oneshot::Sender<bool>,
    },
    /// 클라이언트 능력 선언(`SetClientCapabilities`) — 응답 없음. 비트는
    /// `unim::input_engine::SURROUNDING_CAP_*`. 엔진 재생성을 건너 유지된다(carry).
    SetClientCapabilities { context_id: u32, caps: u32 },
    /// `IBus` 호환 컨텍스트가 커서 앞 글 지우기(`DeleteSurroundingText`)를 받을 수 있는가 —
    /// 클라이언트 `SetCapabilities` 의 `IBUS_CAP_SURROUNDING_TEXT` 비트. 응답 없음. 상용구는
    /// 이 비트가 있는 `IBus` 컨텍스트에서만 켠다(지우기가 무시되면 약어가 남고 내용이 붙는다).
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
    /// 글로벌 `TypeFix` 변환 요청 (마지막 포커스된 컨텍스트 대상)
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
    /// 워커는 마지막 포커스 컨텍스트의 `popup_state` 가 emoji 인 경우에만 처리한다.
    /// 응답으로 갱신된 카테고리 메타·페이지 풀(EmojiShowPayload)과 함께 통합
    /// view-model(PopupRenderPayload) 도 돌려주어 service.rs 가 `ShowEmojiPopupV2`
    /// 와 `PopupRender` 두 시그널을 재발행한다. `PopupRender` 가 함께 발행돼야
    /// extension/GUI 가 평면 cells 갱신을 적용한다.
    /// 응답이 `None` 이면 emoji popup 이 활성화되지 않았거나 idx 가 범위 밖이라 무시됨.
    SetEmojiCategory {
        idx: u32,
        response: oneshot::Sender<Option<(EmojiShowPayload, Option<PopupRenderPayload>)>>,
    },
    /// 팝업 페이지 이동 (마우스 ◀/▶ 버튼 등 외부 RPC).
    ///
    /// `direction`: -1 또는 0 = 이전 페이지, 그 외(+1 등) = 다음 페이지. wrap-around.
    /// 응답: 페이지가 바뀌면 `Some(PopupRenderPayload)` (전체 `view_model` 스냅샷,
    /// service.rs 가 `popup_navigate` + `popup_render` 두 시그널로 변환). 단일
    /// 페이지·popup 비활성·context 부재 시 `None`.
    PopupChangePage {
        context_id: u32,
        direction: i32,
        response: oneshot::Sender<Option<PopupRenderPayload>>,
    },

    /// 한자 popup 확장 모드 토글 (마우스 ⊞/⊟ 아이콘 클릭).
    ///
    /// popup-owner context 로 라우팅 (GNOME extension·gui-gtk 처럼 popup 이 다른
    /// context 에 살 때 호출 context 기준이 아닌 `popup_state` 가 살아있는 context 를
    /// 찾아 `toggle_hanja_expanded()` 를 적용). 응답: 전체 `PopupRenderPayload` —
    /// service.rs 가 `popup_navigate` + `popup_render` 시그널로 변환.
    /// 활성 한자 popup 이 없으면 `None`.
    TogglePopupExpand {
        context_id: u32,
        response: oneshot::Sender<Option<PopupRenderPayload>>,
    },

    /// emoji popup 취소 — engine 의 `popup_state` 를 None 으로 리셋.
    ///
    /// 마우스 클릭으로 emoji 가 commit 되었을 때 호출. 키보드 엔터 경로 (`popup_dispatch`
    /// 가 `SelectAtIndex` 처리 시 `cancel_emoji_popup()` 호출) 와 동일하게 engine state 를
    /// 정리한다. popup-owner context 로 라우팅 (popup 이 살아있는 context 를 찾아 cleanup).
    /// 응답: 정리된 `context_id` (popup 활성 context 가 없으면 None).
    CancelEmojiPopup {
        context_id: u32,
        /// 이모지를 문서에 커밋했는가 — true 면 워커가 대상③ 신선도를 낡음으로 표시한다.
        committed: bool,
        response: oneshot::Sender<Option<u32>>,
    },

    /// chord idle flush — 윈도우 만료 시 자동 flush (preedit 유지 모드).
    ///
    /// `process_key_event` 에서 chord 진행 중 `tokio::spawn` + `tokio::time::sleep` 으로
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

/// `ToggleHanjaBookmark` 응답 — `(new_index, bookmarked, popup_action, render_state)`.
/// type alias 로 추출해 `EngineRequest` 의 `very_complex_type` 경고를 회피.
pub type ToggleHanjaBookmarkResult =
    (usize, bool, Option<PopupAction>, Option<PopupRenderPayload>);

/// `build_emoji_show_payload` 반환 — `(target_cat_id, items, top_row, recent, categories, home_row)`.
/// type alias 로 추출해 `very_complex_type` 경고를 회피.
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
#[derive(Debug, Default)]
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
    /// `AutoTypeFix` 교정 결과 (삭제할 문자 수, commit 텍스트, preedit 텍스트)
    pub auto_typefix: Option<(u32, String, String)>,
    /// 상용구 교체 프레임이고 컨텍스트가 순수 Wayland 일 때, 지울 글의 UTF-8 **바이트 수**.
    /// Wayland input-method 의 `delete_surrounding_text` 는 바이트 단위인데 프런트는 글자 수와
    /// commit 문자열로 바이트 수를 추정한다(한글↔ASCII 한 종류만 가정). 상용구는 ASCII·한글이
    /// 섞인 글을 지우고 임의의 글(이모지 등)을 넣으므로 추정이 틀린다. `Some` 이면 서비스가
    /// `AutoTypefixApply` 대신 `AutoTypefixApplyBytes` 를 발행한다. 다른 프런트는 쓰지 않는다.
    pub auto_typefix_bytes: Option<u32>,
    /// 이 프레임의 `auto_typefix` 가 상용구 교체(확장·되돌리기)인가. `IBus` 호환 경로는 상용구
    /// 교체만 `DeleteSurroundingText` 로 적용하고 그 밖의 교체 페이로드는 지금처럼 버린다.
    pub snippet_replace: bool,
    /// `PopupRender` 페이로드 — popup 활성 상태일 때 매 키 처리 후 산출되어 frontend
    /// 가 시각 갱신에 사용. popup 비활성이면 None.
    pub render_state: Option<PopupRenderPayload>,
    /// chord idle flush 타이머 정보 — chord 진행 중일 때 Some((epoch, `window_ms`)).
    ///
    /// service.rs 가 `tokio::spawn` 으로 `window_ms` 후 `ChordIdleFlush` 를 `engine_tx` 에 전송.
    /// epoch 는 취소 판별용 (reset/layout-change 등이 epoch 를 증가시켜 타이머 무효화).
    /// None 이면 chord 진행 중 아님 — 타이머 불필요.
    pub chord_pending: Option<(u64, u16)>,
    /// `AutoTypeFix` 토글 단축키가 매칭된 경우 `Some((대상 플래그, 새 값))`.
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
    /// 그래서 `SetConfigJson` 선례처럼 전체 config JSON 을 동반 방출해야 확장 메뉴 체크가
    /// 즉시 갱신된다. `InputContextHandler` 는 공유 config 에 접근하지 못하므로, 그 config 를
    /// 소유하고 토글을 실측한 `engine_worker` 가 직렬화해 실어 보낸다(stale 위험 0).
    /// `atf_toggled` 가 Some 일 때만 Some.
    pub atf_config_json: Option<String>,
    /// 대상③ 확정(`HanjaSource::SurroundingWord`) — 서비스가 `ReplaceSurroundingText` 를
    /// 자기 `InputContext` path 로, `HidePopup` 뒤에 발행한다(`AutoTypefixApply` 와 같은 위치).
    pub replace_surrounding: Option<ReplaceSurrounding>,
    /// 한자키 판정 보류(R7·R8, push 전용) — 키는 소비·팝업 없음으로 응답하고, 서비스가 이 기한(워커
    /// 단조 ms)에 타이머를 걸어 `DeferDue` 를 보낸다. `None` 이면 보류 없음.
    pub deferred_hanja: Option<u64>,
}
