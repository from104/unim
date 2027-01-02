//! `DBus` 클라이언트 구현 (프론트엔드 측)
//!
//! XIM, Wayland 프론트엔드 등에서 사용할 `DBus` 클라이언트 프록시를 제공합니다.

use zbus::{proxy, Connection, Result};

/// `InputMethod` 서비스 프록시
#[proxy(
    interface = "org.atit.unim.InputMethod",
    default_service = "org.atit.unim.InputMethod",
    default_path = "/org/atit/unim/InputMethod"
)]
pub trait InputMethod {
    /// 새 입력 컨텍스트 생성 (`window_id`: 창 식별자, 빈 문자열이면 `client_name` 사용)
    fn create_input_context(&self, client_name: &str, window_id: &str) -> Result<String>;

    /// 전역 입력 모드 설정
    fn set_global_mode(&self, is_korean: bool) -> Result<()>;

    /// 전역 입력 모드 조회
    fn get_global_mode(&self) -> Result<bool>;

    /// 설정값 조회
    fn get_config(&self, key: &str) -> Result<String>;

    /// 설정값 변경
    fn set_config(&self, key: &str, value: &str) -> Result<()>;

    /// 전체 설정을 JSON 문자열로 조회 (`ConfigChangedJson` signal과 동일 직렬화)
    fn get_config_json(&self) -> Result<String>;

    /// 이미 저장한 설정 파일을 다시 읽고 `ConfigChangedJson` 으로 알리게 한다
    fn reload_config(&self) -> Result<()>;

    /// 전체 설정을 JSON 문자열로 수신하여 저장·반영·브로드캐스트
    fn set_config_json(&self, json: &str) -> Result<()>;

    /// 외부 단축키 우회 트리거 — `InputContext` 비보유 클라이언트(CLI, 외부 단축키 도구)용.
    ///
    /// `InputContextProxy::trigger_action`은 `InputContext`를 가진 클라이언트(GNOME extension)용,
    /// 본 메서드는 어느 `InputContext`인지 알 수 없는 환경(KDE/Hyprland/Sway, AHK 등)에서
    /// 동일한 동작을 가능하게 한다. cursor 좌표는 마지막으로 보고된 전역 캐시 사용.
    /// 지원 액션: `"emoji_popup"`. 알 수 없는 액션은 데몬이 무시한다.
    ///
    /// 데몬은 본 호출에 대해 `org.atit.unim.InputContext` 인터페이스의
    /// `ShowEmojiPopup` 시그널을 `InputMethod` path에서 발행한다 — 기존 GUI 구독
    /// (`path_namespace=/org/atit/unim`, `interface=org.atit.unim.InputContext`)이
    /// 그대로 수신한다. 별도의 InputMethod-level 시그널은 추가하지 않는다 (중복 방지).
    fn trigger_action(&self, action: &str) -> Result<()>;

    /// 글로벌 이모지 커밋 — `InputContext` 비보유 경로에서 마지막 활성 입력 컨텍스트로 redirect.
    ///
    /// GNOME extension처럼 자체 `InputContext`를 가진 클라이언트라도 `GTK4_IM_MODULE=unim` 환경에서는
    /// extension의 컨텍스트로 commit하면 `GTK4_IM` 모듈을 우회하여 사용자 앱에 도달하지 못한다.
    /// 본 메서드는 데몬이 캐시한 `last_active_input_context_path`(GTK3/4·Qt5/6·XIM·Wayland 중
    /// 마지막 포커스된 컨텍스트)를 향해 `CommitText` + `HidePopup` 시그널을 발행하여
    /// IM 모듈이 이를 받아 사용자 앱에 그대로 commit되게 한다. emoji MRU 즐겨찾기도 갱신.
    ///
    /// 캐시가 비어있으면 데몬이 경고 로그만 남기고 no-op (호환성 유지).
    fn commit_emoji(&self, emoji: &str) -> Result<()>;

    /// 외부 입력원(음성 등)의 텍스트를 마지막 활성 입력 컨텍스트에 커밋한다.
    ///
    /// `source` 는 로그용 출처 이름(예: `"voice"`). 조합 중인 글자는 먼저 확정한다.
    /// 반환: 실제 커밋 여부 — 빈 텍스트·활성 컨텍스트 없음·포커스 빠짐·비밀번호/PIN 필드면 false.
    fn commit_external_text(&self, text: &str, source: &str) -> Result<bool>;

    /// 이모지 팝업 카테고리 변경 — GUI 가 마우스 클릭으로 좌측 탭을 직접 전환할 때 호출.
    ///
    /// 데몬은 마지막 포커스 컨텍스트의 `popup_state(Emoji)` 의 `cat_index/items` 를 갱신한 후
    /// `ShowEmojiPopupV2` 시그널을 `last_active_input_context_path` 로 재발행한다.
    /// 모든 V2 구독자(GTK4 GUI, GNOME extension, XIM, Wayland)가 동일하게 카테고리
    /// 전환에 반응한다.
    ///
    /// idx 가 범위 밖이거나 emoji popup 이 활성화되지 않으면 no-op.
    fn set_emoji_category(&self, idx: u32) -> Result<()>;

    /// 이모지 MRU(Recent) 목록 조회 — popup-service Popup interface forward 용.
    fn get_emoji_recent(&self) -> Result<Vec<String>>;

    /// 프런트엔드 등록 (멱등; 이미 등록된 이름 재호출은 no-op)
    fn register_frontend(&self, name: &str) -> Result<()>;

    /// 프런트엔드 등록 해제 (없으면 no-op)
    fn unregister_frontend(&self, name: &str) -> Result<()>;

    /// 현재 등록된 프런트엔드 목록 조회 (정렬된 Vec<String>)
    fn get_active_frontends(&self) -> Result<Vec<String>>;

    /// 받아쓴 글(음성)을 넣을 칸이 지금 있는가 — 음성 막대 마이크 표시용
    fn input_target_ready(&self) -> Result<bool>;

    /// 넣을 칸 유무 변경 시그널(없음은 0.3초 늦춰 알린다)
    #[zbus(signal)]
    fn input_target_changed(&self, ready: bool) -> Result<()>;

    /// 전역 모드 변경 시그널
    #[zbus(signal)]
    fn global_mode_changed(&self, is_korean: bool) -> Result<()>;

    /// 레거시 단일 키 설정 변경 시그널
    #[zbus(signal)]
    fn config_changed(&self, key: String, value: String) -> Result<()>;

    /// 전체 Config JSON payload 설정 변경 시그널
    #[zbus(signal)]
    fn config_changed_json(&self, json: String) -> Result<()>;

    /// 활성 프런트엔드 목록 변경 시그널 (변경 시마다 전체 목록 브로드캐스트)
    #[zbus(signal)]
    fn active_frontends_changed(&self, names: Vec<String>) -> Result<()>;
}

/// `InputContext` 프록시 생성을 위한 trait
#[proxy(
    interface = "org.atit.unim.InputContext",
    default_service = "org.atit.unim.InputMethod"
)]
pub trait InputContext {
    /// 키 이벤트 처리 - 반환: (consumed, preedit, commit)
    fn process_key_event(
        &self,
        keyval: u32,
        keycode: u32,
        state: u32,
    ) -> Result<(bool, String, String)>;

    /// 포커스 획득 (`window_id`: 창 식별자)
    fn focus_in(&self, window_id: &str) -> Result<()>;

    /// 포커스 상실 - 반환: 커밋된 텍스트
    fn focus_out(&self) -> Result<String>;

    /// 입력 상태 초기화
    fn reset(&self) -> Result<()>;

    /// 컨텍스트 파괴
    fn destroy(&self) -> Result<()>;

    /// 한자 후보 목록 조회 - 반환: (target, Vec<(hanja, meaning)>)
    fn get_hanja_candidates(&self) -> Result<(String, Vec<(String, String)>)>;

    /// 한자 선택 - 반환: 선택된 한자 문자열
    fn select_hanja(&self, index: u32) -> Result<String>;

    /// 현재 한자 후보 목록의 즐겨찾기 상태 조회 (`GetHanjaCandidates` 순서와 동일)
    fn get_hanja_bookmark_states(&self) -> Result<Vec<bool>>;

    /// 한자 후보 즐겨찾기 토글 - 반환: (index, bookmarked)
    fn toggle_hanja_bookmark(&self, index: u32) -> Result<(u32, bool)>;

    /// 팝업(한자/특수문자/이모지) 페이지 이동 — 마우스 ◀/▶ 버튼 등 외부 RPC 진입점.
    ///
    /// `direction`: 0 = 이전 페이지, 1 = 다음 페이지.
    /// 첫/마지막 페이지에서 wrap-around 한다. cursor (`sel_row`, `sel_col`) 은
    /// 가능한 한 보존된다 (셀이 없으면 마지막 유효 행/열로 보정).
    /// `total_pages` <= 1 이거나 popup 활성 아니면 no-op (시그널 미발행).
    /// 페이지가 바뀌면 `PopupNavigate` 시그널을 발행한다.
    fn popup_change_page(&self, direction: i32) -> Result<()>;

    /// 한자 모드 취소 - 반환: 커밋된 트리거 문자
    fn cancel_hanja(&self) -> Result<String>;

    /// 한자 popup compact↔expanded 모드 토글 — popup-service Popup interface forward 용.
    ///
    /// 호출 컨텍스트와 popup-owner 컨텍스트가 다를 수 있어 daemon 측에서
    /// `resolve_popup_owner` 로 라우팅 보정한다.
    fn toggle_popup_expand(&self) -> Result<()>;

    /// 특수문자 후보 조회 - 반환: (target, characters, `top_row`)
    fn get_special_char_candidates(&self) -> Result<(String, Vec<String>, String)>;

    /// 특수문자 선택 - 반환: 선택된 문자열
    fn select_special_char(&self, index: u32) -> Result<String>;

    /// 특수문자 모드 취소 - 반환: 커밋된 트리거 문자
    fn cancel_special_char(&self) -> Result<String>;

    /// 커서 위치 보고 (팝업 포지셔닝용)
    fn report_cursor_rect(&self, x: i32, y: i32, width: i32, height: i32) -> Result<()>;

    /// 입력 필드 목적 설정 (비밀번호/PIN 감지)
    fn set_content_type(&self, purpose: u32) -> Result<()>;

    /// Surrounding text 설정
    fn set_surrounding_text(&self, text: &str, cursor_pos: u32, anchor_pos: u32) -> Result<()>;

    /// 클라이언트 능력 선언 (비트: 0x1 `REPLACE_SURROUNDING` · 0x2 `SELECTION_RELIABLE` ·
    /// 0x4 `POINTER_HINTS`). 미선언은 0 — 대상③(커서 주변 단어) 꺼짐.
    fn set_client_capabilities(&self, caps: u32) -> Result<()>;

    /// 프런트가 엔진 밖에서 관측한 사건 보고 (1 KEY · 2 `POINTER_PLAIN` · 3 `POINTER_SELECT` ·
    /// 4 `PRIMARY_CHANGED` · 5 `SELECTION_UNKNOWN`). kind≠1 이면 keyval·state 는 0.
    fn surrounding_hint(&self, kind: u32, keyval: u32, state: u32) -> Result<()>;

    /// Smart Backspace (자모 단위 삭제)
    /// 반환: (삭제 문자 수, 대체 텍스트)
    fn smart_backspace(&self) -> Result<(u32, String)>;

    /// 외부 단축키 우회 트리거
    ///
    /// GNOME Wayland 등 컴포지터가 시스템 조합 키를 가로채는 환경에서, extension
    /// 이 단축키를 직접 캡처해 데몬에 동작을 요청할 때 사용한다.
    /// 지원 액션: `"emoji_popup"`. 알 수 없는 액션은 데몬이 무시한다.
    fn trigger_action(&self, action: &str) -> Result<()>;

    /// `delete_surrounding_text` 시그널
    #[zbus(signal)]
    fn delete_surrounding_text(&self, offset: i32, n_chars: u32) -> Result<()>;

    /// Preedit 텍스트 업데이트 시그널
    #[zbus(signal)]
    fn update_preedit_text(&self, text: String, cursor_pos: u32, visible: bool) -> Result<()>;

    /// 텍스트 커밋 시그널
    #[zbus(signal)]
    fn commit_text(&self, text: String) -> Result<()>;

    /// 한자 팝업 표시 시그널
    ///
    /// `top_row`는 활성 영문 키맵의 가장 위 9문자 (특수문자와 동일 source).
    /// expanded(9x9) 컬럼 헤더와 Letter 키 점프에 사용한다.
    #[zbus(signal)]
    fn show_hanja_popup(
        &self,
        target: String,
        candidates: Vec<(String, String)>,
        top_row: String,
        cursor_x: i32,
        cursor_y: i32,
        cursor_width: i32,
        cursor_height: i32,
    ) -> Result<()>;

    /// 특수문자 팝업 표시 시그널
    #[zbus(signal)]
    fn show_special_popup(
        &self,
        target: String,
        characters: Vec<String>,
        top_row: String,
        cursor_x: i32,
        cursor_y: i32,
        cursor_width: i32,
        cursor_height: i32,
    ) -> Result<()>;

    /// 이모지 팝업 표시 시그널 v2 (PR #1 emoji overhaul, OPTION X engine-driven).
    ///
    /// 한자/특수문자 시그널과 동일하게 카테고리·페이지·MRU 데이터를 push 한다 —
    /// GUI/extension 이 별도 sync RPC 를 호출할 필요가 없다.
    ///
    /// payload:
    /// - `target_cat_id`: 시작 카테고리 id ("Recent" / "`SmileysPeople`" / ... / "Flags").
    /// - `items`: 시작 카테고리의 emoji 풀 (전체).
    /// - `top_row`: 활성 영문 키맵 상단 9 문자.
    /// - `recent`: 'Recent' 탭 캐시 (MRU 81개).
    /// - `categories`: 좌측 9 탭 메타 — `(id, ko, en, count)` 튜플 9개 (Recent + 8).
    /// - `cursor_x/y/width/height`: 커서 위치 (X11 물리 픽셀).
    /// - `home_row`: 활성 영문 키맵 홈 행 9 문자 (hjkl... 등).
    #[zbus(signal)]
    #[allow(clippy::too_many_arguments)]
    fn show_emoji_popup_v2(
        &self,
        target_cat_id: String,
        items: Vec<String>,
        top_row: String,
        recent: Vec<String>,
        categories: Vec<(String, String, String, u32)>,
        cursor_x: i32,
        cursor_y: i32,
        cursor_width: i32,
        cursor_height: i32,
        home_row: String,
    ) -> Result<()>;

    /// `AutoTypeFix` 교정 시그널 (엔진 → 프론트엔드)
    /// `delete_chars` 삭제 → `commit_text` 커밋 → `preedit_text`를 preedit으로
    #[zbus(signal)]
    fn auto_typefix_apply(
        &self,
        delete_chars: u32,
        commit_text: String,
        preedit_text: String,
    ) -> Result<()>;

    /// 상용구 교체 시그널 — 순수 Wayland 컨텍스트 전용(`auto_typefix_apply` 대신 온다).
    /// 지울 글을 글자 수가 아니라 UTF-8 **바이트 수**로 준다(`delete_surrounding_text` 단위).
    #[zbus(signal)]
    fn auto_typefix_apply_bytes(
        &self,
        delete_bytes: u32,
        commit_text: String,
        preedit_text: String,
    ) -> Result<()>;

    /// 커서 주변 교체 시그널 (엔진 → 프론트엔드) — 대상③ 한자 확정.
    /// 커서 기준 앞 `delete_before`자·뒤 `delete_after`자(코드포인트)를 지우고 `commit_text` 를
    /// 커밋한다. 프런트는 해당 구간이 `expect_text` 와 일치할 때만 실행한다.
    #[zbus(signal)]
    fn replace_surrounding_text(
        &self,
        delete_before: u32,
        delete_after: u32,
        commit_text: String,
        expect_text: String,
    ) -> Result<()>;

    /// 팝업 숨김 시그널
    #[zbus(signal)]
    fn hide_popup(&self) -> Result<()>;

    /// 한자 즐겨찾기 변경 시그널 (엔진 → 프론트엔드)
    #[zbus(signal)]
    fn hanja_bookmark_changed(&self, index: u32, bookmarked: bool) -> Result<()>;

    /// 한자 후보 재정렬 시그널 (즐겨찾기 토글 후 즐겨찾기 우선 정렬).
    ///
    /// `was_bookmarked` 는 토글 직전 상태 — frontend 가 ON→OFF (별 해제) 케이스에
    /// 한해 "원위치 점프 flash" 등 시각 신호를 띄울 때 사용한다.
    #[allow(clippy::too_many_arguments)]
    #[zbus(signal)]
    fn hanja_candidates_reordered(
        &self,
        target: String,
        hanjas: Vec<String>,
        meanings: Vec<String>,
        bookmarks: Vec<bool>,
        new_cursor: u32,
        page: i32,
        sel_row: i32,
        sel_col: i32,
        bookmarked: bool,
        was_bookmarked: bool,
    ) -> Result<()>;

    /// 팝업 네비게이션 시그널 (페이지/선택 변경)
    #[zbus(signal)]
    fn popup_navigate(
        &self,
        page: i32,
        total_pages: i32,
        selected: i32,
        rows: i32,
        cols: i32,
        sel_row: i32,
        sel_col: i32,
    ) -> Result<()>;

    /// 통합 `view_model` 시그널 (`POPUP_SPEC` §2.5 `PopupRender`) — 데몬이 팝업 상태가
    /// 바뀔 때마다 발행. 인자 묶음은 서버 시그니처와 같다: `texts=(target, header,
    /// footer, expand_text)`, `layout=(rows, cols, sel_row, sel_col, page, total_pages)`,
    /// `flags=(show_footer, expand_visible)`.
    #[allow(clippy::too_many_arguments, clippy::type_complexity)]
    #[zbus(signal)]
    fn popup_render(
        &self,
        kind: u32,
        texts: (String, String, String, String),
        layout: (u32, u32, u32, u32, u32, u32),
        flags: (bool, bool),
        cells: Vec<(String, String, u32)>,
        col_headers: Vec<(String, bool)>,
        row_headers: Vec<(String, bool)>,
        tab_labels: Vec<String>,
        active_tab_index: u32,
    ) -> Result<()>;
}

/// `DBus` 클라이언트 연결 관리자
pub struct UnimClient {
    connection: Connection,
}

impl UnimClient {
    /// 세션 버스에 연결
    ///
    /// # Errors
    ///
    /// 실패하면 `Err` 를 돌려준다(오류 형은 반환 형 참고).
    pub async fn connect() -> Result<Self> {
        let connection = Connection::session().await?;
        Ok(Self { connection })
    }

    /// `InputMethod` 서비스 프록시 획득
    ///
    /// # Errors
    ///
    /// 실패하면 `Err` 를 돌려준다(오류 형은 반환 형 참고).
    pub async fn input_method(&self) -> Result<InputMethodProxy<'_>> {
        InputMethodProxy::new(&self.connection).await
    }

    /// 특정 경로의 `InputContext` 프록시 획득
    ///
    /// # Errors
    ///
    /// 실패하면 `Err` 를 돌려준다(오류 형은 반환 형 참고).
    pub async fn input_context<'a>(&'a self, path: &'a str) -> Result<InputContextProxy<'a>> {
        InputContextProxy::builder(&self.connection)
            .path(path)?
            .build()
            .await
    }

    /// 새 입력 컨텍스트 생성 후 경로 반환
    ///
    /// # Errors
    ///
    /// 실패하면 `Err` 를 돌려준다(오류 형은 반환 형 참고).
    pub async fn create_context(&self, client_name: &str, window_id: &str) -> Result<String> {
        let im = self.input_method().await?;
        im.create_input_context(client_name, window_id).await
    }
}
