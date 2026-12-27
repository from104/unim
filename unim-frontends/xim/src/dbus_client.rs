//! `DBus` 클라이언트 모듈
//!
//! XIM 프론트엔드에서 unim-daemon과 통신하기 위한 비동기 `DBus` 클라이언트입니다.

use std::sync::mpsc as std_mpsc;
use std::sync::atomic::{AtomicUsize, Ordering as AtomicOrdering};

/// 큐에 넣었지만 핸들러가 아직 받지 않은 AutoTypeFix(교체) 시그널 수. 핸들러가 교체 체인 뒤
/// 보류 키를 다시 처리할 때, 방금 처리한 키가 새 교체를 냈는지 보는 데 쓴다.
pub static AUTOFIX_SIGNALS_QUEUED: AtomicUsize = AtomicUsize::new(0);
use tokio::sync::mpsc;
use unim::unim_log;

use unim_dbus::client::{self, InputContextProxy, InputMethodProxy};
use zbus::zvariant::ObjectPath;
use zbus::Connection;

/// 팝업 이벤트 (`DBus` 시그널 기반)
#[derive(Debug)]
#[allow(dead_code)]
pub enum PopupEvent {
    /// 한자 팝업 표시
    ShowHanja {
        target: String,
        candidates: Vec<(String, String)>,
        /// 활성 영문 키맵 `top_row` (특수문자와 동일 source).
        top_row: String,
        cursor_x: i32,
        cursor_y: i32,
    },
    /// 특수문자 팝업 표시
    ShowSpecial {
        target: String,
        characters: Vec<String>,
        top_row: String,
        cursor_x: i32,
        cursor_y: i32,
    },
    /// 이모지 팝업 표시 (PR #5: `ShowEmojiPopupV2` 시그널).
    ///
    /// 한자/특수문자와 다르게 카테고리 메타·MRU·페이지 데이터를 한꺼번에 받는다.
    /// XIM 은 Embedded 모드에서만 자체 `emoji_window` 를 띄우고, Standalone 모드에서는
    /// 본 이벤트를 무시한다 (GTK standalone GUI / GNOME extension 이 표시 담당).
    ShowEmoji {
        target_cat_id: String,
        items: Vec<String>,
        top_row: String,
        recent: Vec<String>,
        categories: Vec<(String, String, String, u32)>,
        cursor_x: i32,
        cursor_y: i32,
    },
    /// 팝업 숨김
    Hide,
    /// 팝업 네비게이션 (페이지/선택 변경)
    Navigate {
        page: i32,
        total_pages: i32,
        selected: i32,
        rows: i32,
        cols: i32,
        sel_row: i32,
        sel_col: i32,
    },
    /// `AutoTypeFix` 교정 (백스페이스 N회 + 교정 텍스트 커밋)
    AutoTypeFix {
        delete_chars: u32,
        commit_text: String,
        preedit_text: String,
    },
    /// Standalone 팝업 마우스 클릭 시 커밋 텍스트
    CommitText { text: String },
    /// 한자 즐겨찾기 변경 (엔진 → 프런트엔드)
    HanjaBookmarkChanged { index: u32, bookmarked: bool },
    /// 한자 후보 재정렬 (즐겨찾기 토글 직후, 커서 점프 포함)
    HanjaCandidatesReordered {
        target: String,
        candidates: Vec<(String, String)>,
        bookmarks: Vec<bool>,
        new_cursor: u32,
        page: i32,
        sel_row: i32,
        sel_col: i32,
        bookmarked: bool,
        was_bookmarked: bool,
    },
}

/// `DBus` 요청 타입
#[derive(Debug)]
pub enum DbusRequest {
    /// 새 입력 컨텍스트 생성
    CreateContext {
        client_name: String,
        window_id: String,
        response: Option<std_mpsc::Sender<DbusResponse>>,
    },
    /// 컨텍스트 파괴
    DestroyContext { context_path: String },
    /// 키 이벤트 처리
    ProcessKey {
        context_path: String,
        keyval: u32,
        keycode: u32,
        state: u32,
        response: Option<std_mpsc::Sender<DbusResponse>>,
    },
    /// 포커스 인
    FocusIn {
        context_path: String,
        window_id: String,
    },
    /// 포커스 아웃
    FocusOut {
        context_path: String,
        response: Option<std_mpsc::Sender<DbusResponse>>,
    },
    /// 리셋
    Reset { context_path: String },
    /// 한자 후보 조회
    GetHanjaCandidates {
        context_path: String,
        response: Option<std_mpsc::Sender<DbusResponse>>,
    },
    /// 한자 선택
    #[allow(dead_code)]
    SelectHanja {
        context_path: String,
        index: u32,
        response: Option<std_mpsc::Sender<DbusResponse>>,
    },
    /// 한자 취소 (트리거 문자 반환)
    #[allow(dead_code)]
    CancelHanja {
        context_path: String,
        response: Option<std_mpsc::Sender<DbusResponse>>,
    },
    /// 특수문자 후보 조회
    GetSpecialCharCandidates {
        context_path: String,
        response: Option<std_mpsc::Sender<DbusResponse>>,
    },
    /// 특수문자 선택
    #[allow(dead_code)]
    SelectSpecialChar {
        context_path: String,
        index: u32,
        response: Option<std_mpsc::Sender<DbusResponse>>,
    },
    /// 특수문자 취소 (트리거 문자 반환)
    #[allow(dead_code)]
    CancelSpecialChar {
        context_path: String,
        response: Option<std_mpsc::Sender<DbusResponse>>,
    },
    /// 커서 위치 보고 (팝업 포지셔닝용)
    ReportCursorRect {
        context_path: String,
        x: i32,
        y: i32,
        width: i32,
        height: i32,
    },
    /// 한자 즐겨찾기 상태 조회 (Vec<bool> 응답)
    #[allow(dead_code)]
    GetHanjaBookmarkStates {
        context_path: String,
        response: Option<std_mpsc::Sender<DbusResponse>>,
    },
    /// 한자 즐겨찾기 토글 (엔진이 persist + `HanjaBookmarkChanged` 시그널 발행)
    ///
    /// XIM은 popup 키를 로컬에서 처리하지 않고 모든 키를 엔진으로 보내므로,
    /// 엔진이 Space를 직접 `ToggleBookmark`로 변환한다. 이 variant는 향후 마우스
    /// 기반 토글(우클릭 등) 대비용으로 남겨둔다.
    #[allow(dead_code)]
    ToggleHanjaBookmark { context_path: String, index: u32 },
    /// 팝업 페이지 이동 (마우스 ◀/▶ 좌클릭 또는 우클릭 다음 페이지).
    /// `direction`: 0 = 이전, 1 = 다음. Phase 6.
    #[allow(dead_code)]
    PopupChangePage { context_path: String, direction: i32 },
}

/// `DBus` 응답 타입
#[derive(Debug)]
pub enum DbusResponse {
    /// 컨텍스트 생성 성공
    ContextCreated { path: String },
    /// 컨텍스트 생성 실패
    ContextCreationFailed,
    /// 키 처리 결과
    KeyProcessed {
        consumed: bool,
        preedit: Option<String>,
        commit: Option<String>,
    },
    /// 커밋 텍스트 (`focus_out` 등에서)
    CommitText {
        #[allow(dead_code)]
        text: String,
    },
    /// 한자 후보 목록
    HanjaCandidates {
        target: String,
        candidates: Vec<(String, String)>,
    },
    /// 한자 선택 결과
    HanjaSelected {
        #[allow(dead_code)]
        commit: String,
    },
    /// 특수문자 후보 목록
    SpecialCharCandidates {
        target: String,
        characters: Vec<String>,
        #[allow(dead_code)]
        top_row: String,
    },
    /// 특수문자 선택 결과
    SpecialCharSelected {
        #[allow(dead_code)]
        commit: String,
    },
    /// 한자 즐겨찾기 상태 조회 결과
    HanjaBookmarkStates {
        #[allow(dead_code)]
        states: Vec<bool>,
    },
}

/// `DBus` 클라이언트
pub struct DbusClient {
    _tx: mpsc::Sender<DbusRequest>,
}

impl DbusClient {
    /// 새 `DBus` 클라이언트 생성 및 백그라운드 태스크 시작
    pub fn new(popup_tx: std_mpsc::Sender<PopupEvent>) -> (Self, mpsc::Sender<DbusRequest>) {
        let (tx, rx) = mpsc::channel::<DbusRequest>(256);

        // 백그라운드 스레드에서 tokio 런타임 실행
        let tx_clone = tx.clone();
        std::thread::spawn(move || {
            let rt = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .expect("tokio 런타임 생성 실패");

            rt.block_on(async {
                if let Err(e) = run_dbus_client(rx, popup_tx).await {
                    unim_log!("XIM_DBUS", "DBus 클라이언트 오류: {}", e);
                }
            });
        });

        (
            Self {
                _tx: tx_clone.clone(),
            },
            tx_clone,
        )
    }
}

/// `DBus` 클라이언트 실행 (비동기)
async fn run_dbus_client(
    mut rx: mpsc::Receiver<DbusRequest>,
    popup_tx: std_mpsc::Sender<PopupEvent>,
) -> zbus::Result<()> {
    // DBus 세션 버스에 연결
    let connection = Connection::session().await?;
    unim_log!("XIM_DBUS", "[XIM-DBus] 세션 버스 연결 성공");
    let watched = connection.clone();
    tokio::spawn(async move { unim_dbus::bus_lost::restart_when_lost(&watched, "XIM_DBUS").await });

    // InputMethod 프록시 생성
    let im_proxy = InputMethodProxy::new(&connection).await?;
    unim_log!("XIM_DBUS", "[XIM-DBus] InputMethod 프록시 생성 완료");

    // 요청 처리 루프
    // 컨텍스트별 팝업 시그널 구독 태스크. DestroyContext 때 끊지 않으면 IC 하나마다
    // 태스크 1개와 match rule 9개가 영구히 남는다(연결당 match rule 상한에 닿으면 XIM 마비).
    let mut popup_tasks: std::collections::HashMap<String, tokio::task::JoinHandle<()>> =
        std::collections::HashMap::new();
    while let Some(request) = rx.recv().await {
        match request {
            DbusRequest::CreateContext {
                client_name,
                window_id,
                response,
            } => match im_proxy
                .create_input_context(&client_name, &window_id)
                .await
            {
                Ok(path) => {
                    unim_log!("XIM_DBUS", "[XIM-DBus] 컨텍스트 생성: {}", path);

                    // 팝업 시그널 구독 시작
                    let popup_tx_clone = popup_tx.clone();
                    let conn_clone = connection.clone();
                    let path_clone = path.clone();
                    let task = tokio::spawn(async move {
                        subscribe_popup_signals(&conn_clone, &path_clone, popup_tx_clone).await;
                    });
                    if let Some(old) = popup_tasks.insert(path.clone(), task) {
                        old.abort();
                    }

                    answer(response, DbusResponse::ContextCreated { path });
                }
                Err(e) => {
                    unim_log!("XIM_DBUS", "[XIM-DBus] 컨텍스트 생성 실패: {}", e);
                    // 실패 응답 전송 - 핸들러가 타임아웃까지 대기하지 않도록
                    answer(response, DbusResponse::ContextCreationFailed);
                }
            },

            DbusRequest::DestroyContext { context_path } => {
                // 시그널 스트림을 드롭해야 match rule 이 버스에서 내려간다.
                if let Some(task) = popup_tasks.remove(&context_path) {
                    task.abort();
                }
                if let Ok(proxy) = build_ctx_proxy(&connection, &context_path).await {
                    let _ = proxy.destroy().await;
                    unim_log!("XIM_DBUS", "[XIM-DBus] 컨텍스트 파괴: {}", context_path);
                }
            }

            DbusRequest::ProcessKey {
                context_path,
                keyval,
                keycode,
                state,
                response,
            } => {
                let result =
                    process_key_event(&connection, &context_path, keyval, keycode, state).await;

                answer(response, result);
            }

            request => handle_context_request(&connection, request).await,
        }
    }

    Ok(())
}

/// 이미 만든 컨텍스트에 대한 상태 통보(포커스·리셋·커서 위치 등)를 처리한다.
async fn handle_context_request(connection: &Connection, request: DbusRequest) {
    match request {
        DbusRequest::FocusIn {
            context_path,
            window_id,
        } => {
            if let Ok(proxy) = build_ctx_proxy(connection, &context_path).await {
                let _ = proxy.focus_in(&window_id).await;
                unim_log!("XIM_DBUS", "[XIM-DBus] FocusIn: {}", context_path);
            }
        }

        DbusRequest::FocusOut {
            context_path,
            response,
        } => {
            let mut text = String::new();
            if let Ok(proxy) = build_ctx_proxy(connection, &context_path).await {
                // focus_out()이 커밋 텍스트를 반환
                text = proxy.focus_out().await.unwrap_or_default();
                unim_log!(
                    "XIM_DBUS",
                    "[XIM-DBus] FocusOut: {} (commit: {}자)",
                    context_path,
                    text.chars().count()
                );
            }
            answer(response, DbusResponse::CommitText { text });
        }

        DbusRequest::Reset { context_path } => {
            if let Ok(proxy) = build_ctx_proxy(connection, &context_path).await {
                let _ = proxy.reset().await;
                unim_log!("XIM_DBUS", "[XIM-DBus] Reset: {}", context_path);
            }
        }

        DbusRequest::ReportCursorRect {
            context_path,
            x,
            y,
            width,
            height,
        } => {
            if let Ok(proxy) = build_ctx_proxy(connection, &context_path).await {
                let _ = proxy.report_cursor_rect(x, y, width, height).await;
            }
        }

        DbusRequest::ToggleHanjaBookmark {
            context_path,
            index,
        } => {
            if let Ok(proxy) = build_ctx_proxy(connection, &context_path).await {
                // 엔진이 persist + HanjaBookmarkChanged 시그널 발행.
                // 반환값은 사용하지 않는다 (시그널로 UI 갱신).
                let _ = proxy.toggle_hanja_bookmark(index).await;
            }
        }

        DbusRequest::PopupChangePage {
            context_path,
            direction,
        } => {
            if let Ok(proxy) = build_ctx_proxy(connection, &context_path).await {
                // 엔진이 PopupNavigate 시그널 발행 → cursor 보존된 페이지 점프.
                let _ = proxy.popup_change_page(direction).await;
            }
        }

        request => handle_candidate_request(connection, request).await,
    }
}

/// 요청한 쪽에 답한다(기다리는 쪽이 없으면 버린다).
fn answer(response: Option<std_mpsc::Sender<DbusResponse>>, value: DbusResponse) {
    if let Some(tx) = response {
        let _ = tx.send(value);
    }
}

/// 한자·특수문자 후보 요청을 처리한다. 프록시를 못 만들면 답하지 않고 통로를 닫는다.
async fn handle_candidate_request(connection: &Connection, request: DbusRequest) {
    match request {
        DbusRequest::GetHanjaCandidates { context_path, response } => {
            if let Ok(proxy) = build_ctx_proxy(connection, &context_path).await {
                answer(response, hanja_candidates(&proxy).await);
            }
        }
        DbusRequest::SelectHanja { context_path, index, response } => {
            if let Ok(proxy) = build_ctx_proxy(connection, &context_path).await {
                let commit = committed(&format!("한자 선택 index={index}"), proxy.select_hanja(index).await);
                answer(response, DbusResponse::HanjaSelected { commit });
            }
        }
        DbusRequest::CancelHanja { context_path, response } => {
            if let Ok(proxy) = build_ctx_proxy(connection, &context_path).await {
                let text = committed("한자 취소", proxy.cancel_hanja().await);
                answer(response, DbusResponse::CommitText { text });
            }
        }
        DbusRequest::GetSpecialCharCandidates { context_path, response } => {
            if let Ok(proxy) = build_ctx_proxy(connection, &context_path).await {
                answer(response, special_candidates(&proxy).await);
            }
        }
        DbusRequest::SelectSpecialChar { context_path, index, response } => {
            if let Ok(proxy) = build_ctx_proxy(connection, &context_path).await {
                let commit = committed(&format!("특수문자 선택 index={index}"), proxy.select_special_char(index).await);
                answer(response, DbusResponse::SpecialCharSelected { commit });
            }
        }
        DbusRequest::CancelSpecialChar { context_path, response } => {
            if let Ok(proxy) = build_ctx_proxy(connection, &context_path).await {
                let text = committed("특수문자 취소", proxy.cancel_special_char().await);
                answer(response, DbusResponse::CommitText { text });
            }
        }
        DbusRequest::GetHanjaBookmarkStates { context_path, response } => {
            let mut states: Vec<bool> = Vec::new();
            if let Ok(proxy) = build_ctx_proxy(connection, &context_path).await {
                match proxy.get_hanja_bookmark_states().await {
                    Ok(s) => states = s,
                    Err(e) => unim_log!("XIM_DBUS", "[XIM-DBus] GetHanjaBookmarkStates 실패: {}", e),
                }
            }
            answer(response, DbusResponse::HanjaBookmarkStates { states });
        }
        _ => unreachable!("앞의 두 함수가 먼저 처리하는 요청"),
    }
}

/// 선택·취소 호출이 돌려준 확정 글. 실패하면 빈 글이다(로그에는 글자 수만 남긴다).
fn committed(what: &str, result: zbus::Result<String>) -> String {
    match result {
        Ok(text) => {
            unim_log!("XIM_DBUS", "[XIM-DBus] {}: commit={}자", what, text.chars().count());
            text
        }
        Err(e) => {
            unim_log!("XIM_DBUS", "[XIM-DBus] {} 실패: {}", what, e);
            String::new()
        }
    }
}

/// 한자 후보를 물어 답을 만든다. 실패하면 빈 목록이다.
async fn hanja_candidates(proxy: &InputContextProxy<'_>) -> DbusResponse {
    let (target, candidates) = match proxy.get_hanja_candidates().await {
        Ok((target, candidates)) => {
            unim_log!(
                "XIM_DBUS",
                "[XIM-DBus] 한자 후보: target={}자, count={}",
                target.chars().count(),
                candidates.len()
            );
            (target, candidates)
        }
        Err(e) => {
            unim_log!("XIM_DBUS", "[XIM-DBus] 한자 후보 조회 실패: {}", e);
            Default::default()
        }
    };
    DbusResponse::HanjaCandidates { target, candidates }
}

/// 특수문자 후보를 물어 답을 만든다. 실패하면 빈 목록이다.
async fn special_candidates(proxy: &InputContextProxy<'_>) -> DbusResponse {
    let (target, characters, top_row) = match proxy.get_special_char_candidates().await {
        Ok((target, characters, top_row)) => {
            unim_log!(
                "XIM_DBUS",
                "[XIM-DBus] 특수문자 후보: target={}자, count={}, top_row={}자",
                target.chars().count(),
                characters.len(),
                top_row.chars().count()
            );
            (target, characters, top_row)
        }
        Err(e) => {
            unim_log!("XIM_DBUS", "[XIM-DBus] 특수문자 후보 조회 실패: {}", e);
            Default::default()
        }
    };
    DbusResponse::SpecialCharCandidates { target, characters, top_row }
}

/// 컨텍스트 경로의 프록시를 만든다.
async fn build_ctx_proxy<'a>(
    connection: &'a Connection,
    context_path: &'a str,
) -> zbus::Result<InputContextProxy<'a>> {
    let obj_path = ObjectPath::try_from(context_path)?;
    InputContextProxy::builder(connection)
        .path(obj_path)?
        .build()
        .await
}

/// 시그널 구독 결과를 푼다. 실패하면 이유를 남기고 `None`.
fn subscribed<T>(name: &str, result: zbus::Result<T>) -> Option<T> {
    match result {
        Ok(stream) => Some(stream),
        Err(e) => {
            unim_log!("XIM_DBUS", "[XIM-DBus] {} 구독 실패: {}", name, e);
            None
        }
    }
}

/// `InputContext` 팝업 시그널 구독 (`ShowHanjaPopup`, `ShowSpecialPopup`, `HidePopup`, `PopupNavigate`)
async fn subscribe_popup_signals(
    connection: &Connection,
    context_path: &str,
    popup_tx: std_mpsc::Sender<PopupEvent>,
) {
    use futures_util::StreamExt;

    let proxy = match build_ctx_proxy(connection, context_path).await {
        Ok(p) => p,
        Err(e) => {
            unim_log!("XIM_DBUS", "[XIM-DBus] 팝업 시그널 구독 실패: {}", e);
            return;
        }
    };

    // 9개 시그널 스트림 동시 구독
    let Some(mut hanja_stream) = subscribed("ShowHanjaPopup", proxy.receive_show_hanja_popup().await) else {
        return;
    };
    let Some(mut special_stream) = subscribed("ShowSpecialPopup", proxy.receive_show_special_popup().await) else {
        return;
    };
    let Some(mut emoji_stream) = subscribed("ShowEmojiPopupV2", proxy.receive_show_emoji_popup_v2().await) else {
        return;
    };
    let Some(mut hide_stream) = subscribed("HidePopup", proxy.receive_hide_popup().await) else {
        return;
    };
    let Some(mut navigate_stream) = subscribed("PopupNavigate", proxy.receive_popup_navigate().await) else {
        return;
    };
    let Some(mut autofix_stream) = subscribed("AutoTypefixApply", proxy.receive_auto_typefix_apply().await) else {
        return;
    };
    let Some(mut commit_stream) = subscribed("CommitText", proxy.receive_commit_text().await) else {
        return;
    };
    let Some(mut bookmark_stream) = subscribed("HanjaBookmarkChanged", proxy.receive_hanja_bookmark_changed().await) else {
        return;
    };
    let Some(mut reordered_stream) = subscribed("HanjaCandidatesReordered", proxy.receive_hanja_candidates_reordered().await) else {
        return;
    };

    unim_log!(
        "XIM_DBUS",
        "[XIM-DBus] 팝업 시그널 구독 시작: {}",
        context_path
    );

    loop {
        // 인자를 못 읽은 시그널은 `None` — 건너뛴다.
        let event = tokio::select! {
            Some(signal) = hanja_stream.next() => show_hanja_event(&signal),
            Some(signal) = special_stream.next() => show_special_event(&signal),
            Some(signal) = emoji_stream.next() => show_emoji_event(&signal),
            Some(_signal) = hide_stream.next() => Some(PopupEvent::Hide),
            Some(signal) = navigate_stream.next() => navigate_event(&signal),
            Some(signal) = autofix_stream.next() => autofix_event(&signal),
            Some(signal) = commit_stream.next() => commit_event(&signal),
            Some(signal) = bookmark_stream.next() => bookmark_event(&signal),
            Some(signal) = reordered_stream.next() => reordered_event(&signal),
            else => break,
        };
        if let Some(event) = event {
            let _ = popup_tx.send(event);
        }
    }

    unim_log!(
        "XIM_DBUS",
        "[XIM-DBus] 팝업 시그널 구독 종료: {}",
        context_path
    );
}

/// 한자 팝업 표시.
fn show_hanja_event(signal: &client::ShowHanjaPopup) -> Option<PopupEvent> {
    let args = signal.args().ok()?;
    Some(PopupEvent::ShowHanja {
        target: args.target,
        candidates: args.candidates,
        top_row: args.top_row,
        cursor_x: args.cursor_x,
        cursor_y: args.cursor_y,
    })
}

/// 특수문자 팝업 표시.
fn show_special_event(signal: &client::ShowSpecialPopup) -> Option<PopupEvent> {
    let args = signal.args().ok()?;
    Some(PopupEvent::ShowSpecial {
        target: args.target,
        characters: args.characters,
        top_row: args.top_row,
        cursor_x: args.cursor_x,
        cursor_y: args.cursor_y,
    })
}

/// 이모지 팝업 표시.
fn show_emoji_event(signal: &client::ShowEmojiPopupV2) -> Option<PopupEvent> {
    let args = signal.args().ok()?;
    Some(PopupEvent::ShowEmoji {
        target_cat_id: args.target_cat_id,
        items: args.items,
        top_row: args.top_row,
        recent: args.recent,
        categories: args.categories,
        cursor_x: args.cursor_x,
        cursor_y: args.cursor_y,
    })
}

/// 팝업 페이지·선택 이동.
fn navigate_event(signal: &client::PopupNavigate) -> Option<PopupEvent> {
    let args = signal.args().ok()?;
    Some(PopupEvent::Navigate {
        page: args.page,
        total_pages: args.total_pages,
        selected: args.selected,
        rows: args.rows,
        cols: args.cols,
        sel_row: args.sel_row,
        sel_col: args.sel_col,
    })
}

/// 자동 교정(글자 수로 지운다).
fn autofix_event(signal: &client::AutoTypefixApply) -> Option<PopupEvent> {
    let args = signal.args().ok()?;
    AUTOFIX_SIGNALS_QUEUED.fetch_add(1, AtomicOrdering::SeqCst);
    Some(PopupEvent::AutoTypeFix {
        delete_chars: args.delete_chars,
        commit_text: args.commit_text.clone(),
        preedit_text: args.preedit_text.clone(),
    })
}

/// 팝업 마우스 확정 글. 빈 글은 버린다.
fn commit_event(signal: &client::CommitText) -> Option<PopupEvent> {
    let args = signal.args().ok()?;
    let text = args.text.clone();
    (!text.is_empty()).then_some(PopupEvent::CommitText { text })
}

/// 한자 즐겨찾기 변경.
fn bookmark_event(signal: &client::HanjaBookmarkChanged) -> Option<PopupEvent> {
    let args = signal.args().ok()?;
    Some(PopupEvent::HanjaBookmarkChanged {
        index: args.index,
        bookmarked: args.bookmarked,
    })
}

/// 즐겨찾기 토글 뒤 한자 후보 재정렬.
fn reordered_event(signal: &client::HanjaCandidatesReordered) -> Option<PopupEvent> {
    let args = signal.args().ok()?;
    let candidates: Vec<(String, String)> = args
        .hanjas
        .iter()
        .enumerate()
        .map(|(i, h)| {
            let m = args.meanings.get(i).cloned().unwrap_or_default();
            (h.clone(), m)
        })
        .collect();
    Some(PopupEvent::HanjaCandidatesReordered {
        target: args.target.clone(),
        candidates,
        bookmarks: args.bookmarks.clone(),
        new_cursor: args.new_cursor,
        page: args.page,
        sel_row: args.sel_row,
        sel_col: args.sel_col,
        bookmarked: args.bookmarked,
        was_bookmarked: args.was_bookmarked,
    })
}

/// 키 이벤트 처리 (별도 함수로 분리)
async fn process_key_event(
    connection: &Connection,
    context_path: &str,
    keyval: u32,
    keycode: u32,
    state: u32,
) -> DbusResponse {
    let ctx_proxy = match build_ctx_proxy(connection, context_path).await {
        Ok(proxy) => proxy,
        Err(e) => {
            unim_log!("XIM_DBUS", "[XIM-DBus] 프록시 생성 실패: {}", e);
            return DbusResponse::KeyProcessed {
                consumed: false,
                preedit: None,
                commit: None,
            };
        }
    };

    // 키 이벤트 처리 - 반환값: (consumed, preedit, commit)
    let (consumed, preedit, commit) =
        match ctx_proxy.process_key_event(keyval, keycode, state).await {
            Ok(result) => result,
            Err(e) => {
                unim_log!("XIM_DBUS", "[XIM-DBus] 키 처리 실패: {}", e);
                return DbusResponse::KeyProcessed {
                    consumed: false,
                    preedit: None,
                    commit: None,
                };
            }
        };

    DbusResponse::KeyProcessed {
        consumed,
        preedit: Some(preedit),
        commit: if commit.is_empty() {
            None
        } else {
            Some(commit)
        },
    }
}
