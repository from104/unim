//! `DBus` 클라이언트 모듈
//!
//! unim-daemon과 비동기 통신을 위한 `DBus` 클라이언트입니다.
//! tokio 백그라운드 스레드에서 실행됩니다.
//! 팝업 `DBus` 시그널도 구독하여 메인 루프로 전달합니다.

use std::sync::mpsc as std_mpsc;
use tokio::sync::mpsc;
use unim::unim_log;

use unim_dbus::client::{self, InputContextProxy, InputMethodProxy};
use zbus::zvariant::ObjectPath;
use zbus::Connection;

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
    /// 입력 필드 목적(ContentType) 송신 — Password/Pin 시 엔진이 한글·ATF 차단.
    /// gtk-common `unim_dbus_set_content_type` 와 동일 계약 `(u)`.
    SetContentType { context_path: String, purpose: u32 },
    /// Surrounding text 송신 — 한자 선택 변환(대상②) 감지와 한자 단어 교체의
    /// 확정 접두 정합성 검증에 쓴다(`HANJA_WORD_SPEC` §2.2.3·§2.4·§4.2).
    ///
    /// 오프셋은 **문자** 단위다. input-method-v2 의 `surrounding_text` 는 바이트
    /// 오프셋이므로 `state.rs` 가 Done 시점에 변환해서 넘긴다.
    SetSurroundingText {
        context_path: String,
        text: String,
        cursor: u32,
        anchor: u32,
    },
    /// 포커스 아웃
    FocusOut {
        context_path: String,
        response: Option<std_mpsc::Sender<DbusResponse>>,
    },
    /// 리셋
    #[allow(dead_code)]
    Reset { context_path: String },
    /// 한자 후보 조회
    #[allow(dead_code)]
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
    CancelHanja {
        context_path: String,
        response: Option<std_mpsc::Sender<DbusResponse>>,
    },
    /// 특수문자 후보 조회
    #[allow(dead_code)]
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
    CancelSpecialChar {
        context_path: String,
        response: Option<std_mpsc::Sender<DbusResponse>>,
    },
    /// 커서 위치 보고 (팝업 포지셔닝용)
    #[allow(dead_code)]
    ReportCursorRect {
        context_path: String,
        x: i32,
        y: i32,
        width: i32,
        height: i32,
    },
    /// 한자 즐겨찾기 상태 일괄 조회 (현재 후보 순서와 동일).
    /// 한자 팝업 표시 직후 한 번 호출하여 초기 ☆/★ 상태를 페인트한다.
    #[allow(dead_code)]
    GetHanjaBookmarkStates {
        context_path: String,
        response: Option<std_mpsc::Sender<DbusResponse>>,
    },
    /// 한자 즐겨찾기 토글 (마우스 우클릭 등 향후 확장 대비).
    ///
    /// Wayland는 popup 키를 로컬에서 처리하지 않고 모든 키를 엔진으로 보내므로
    /// 엔진이 Space를 `ToggleHanjaBookmark`로 변환한다. 이 variant는 현재 호출
    /// 경로가 없지만 다른 프런트엔드와 시그니처를 맞추어 둔다.
    #[allow(dead_code)]
    ToggleHanjaBookmark { context_path: String, index: u32 },
}

/// 팝업 이벤트 (시그널 기반)
#[derive(Debug)]
pub enum PopupEvent {
    /// 한자 팝업 표시 (Standalone 모드에서는 unim-gui-gtk 가 전담 — 필드 미사용)
    #[allow(dead_code)]
    ShowHanja {
        target: String,
        candidates: Vec<(String, String)>,
        top_row: String,
    },
    /// 특수문자 팝업 표시 (Standalone 모드에서는 unim-gui-gtk 가 전담 — 필드 미사용)
    #[allow(dead_code)]
    ShowSpecial {
        target: String,
        characters: Vec<String>,
        top_row: String,
    },
    /// 이모지 팝업 표시 (Standalone 모드에서는 unim-gui-gtk / GNOME extension 이 전담 — 필드 미사용)
    #[allow(dead_code)]
    ShowEmoji {
        target_cat_id: String,
        items: Vec<String>,
        top_row: String,
        recent: Vec<String>,
        categories: Vec<(String, String, String, u32)>,
    },
    /// 팝업 숨김
    Hide,
    /// `AutoTypeFix` 교정 (`delete_surrounding_text` + 교정 텍스트 커밋)
    AutoTypeFix {
        delete_chars: u32,
        commit_text: String,
        preedit_text: String,
    },
    /// 상용구 교체 — 지울 글의 UTF-8 바이트 수가 정확히 온다(`AutoTypefixApplyBytes`).
    SnippetReplace {
        delete_bytes: u32,
        commit_text: String,
        preedit_text: String,
    },
    /// 팝업 네비게이션 (페이지·선택 변경) — Standalone 모드: unim-gui-gtk 전담
    #[allow(dead_code)]
    Navigate {
        page: i32,
        total_pages: i32,
        selected: i32,
        rows: i32,
        cols: i32,
        sel_row: i32,
        sel_col: i32,
    },
    /// 한자 즐겨찾기 상태 변경 (엔진 → 프런트엔드) — Standalone 모드: unim-gui-gtk 전담
    #[allow(dead_code)]
    HanjaBookmarkChanged { index: u32, bookmarked: bool },
    /// 한자 후보 재정렬 (즐겨찾기 토글 직후, 커서 점프 포함) — Standalone 모드: unim-gui-gtk 전담
    #[allow(dead_code)]
    HanjaCandidatesReordered {
        target: String,
        candidates: Vec<(String, String)>,
        bookmarks: Vec<bool>,
        new_cursor: u32,
        page: i32,
        sel_row: i32,
        sel_col: i32,
        bookmarked: bool,
    },
}

/// `DBus` 응답 타입
#[derive(Debug)]
pub enum DbusResponse {
    /// 컨텍스트 생성 성공
    ContextCreated { path: String },
    /// 키 처리 결과
    KeyProcessed {
        consumed: bool,
        preedit: String,
        commit: String,
    },
    /// 커밋 텍스트 (`focus_out` 등에서)
    CommitText { text: String },
    /// 한자 후보 목록
    HanjaCandidates {
        #[allow(dead_code)]
        target: String,
        #[allow(dead_code)]
        candidates: Vec<(String, String)>,
    },
    /// 한자 선택 결과
    HanjaSelected {
        #[allow(dead_code)]
        commit: String,
    },
    /// 특수문자 후보 목록
    SpecialCharCandidates {
        #[allow(dead_code)]
        target: String,
        #[allow(dead_code)]
        characters: Vec<String>,
        #[allow(dead_code)]
        top_row: String,
    },
    /// 특수문자 선택 결과
    SpecialCharSelected {
        #[allow(dead_code)]
        commit: String,
    },
    /// 한자 즐겨찾기 상태 일괄 조회 결과 (현재 후보 순서와 동일)
    #[allow(dead_code)]
    HanjaBookmarkStates { states: Vec<bool> },
}

/// 팝업 이벤트 송신기. 보낸 뒤 메인 루프(mio poll)를 깨운다 — 깨우지 않으면 poll 이
/// 다음 Wayland 이벤트까지 자고 있어 `AutoTypeFix` 같은 교체 신호 반영이 늦는다.
#[derive(Clone)]
pub struct PopupSender {
    tx: std_mpsc::Sender<PopupEvent>,
    waker: std::sync::Arc<mio::Waker>,
}

impl PopupSender {
    pub fn new(tx: std_mpsc::Sender<PopupEvent>, waker: std::sync::Arc<mio::Waker>) -> Self {
        Self { tx, waker }
    }

    pub fn send(&self, event: PopupEvent) -> Result<(), std_mpsc::SendError<PopupEvent>> {
        let result = self.tx.send(event);
        let _ = self.waker.wake();
        result
    }
}

/// `DBus` 클라이언트
pub struct DbusClient {
    _tx: mpsc::Sender<DbusRequest>,
}

impl DbusClient {
    /// 새 `DBus` 클라이언트 생성 및 백그라운드 태스크 시작.
    ///
    /// `by_compositor`: 합성기(`KWin`)가 전용 소켓(`WAYLAND_SOCKET`)을 넘겨 띄운 프로세스인가.
    pub fn new(popup_tx: PopupSender, by_compositor: bool) -> (Self, mpsc::Sender<DbusRequest>) {
        let (tx, rx) = mpsc::channel::<DbusRequest>(256);

        let tx_clone = tx.clone();
        std::thread::spawn(move || {
            let rt = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .expect("tokio 런타임 생성 실패");

            rt.block_on(async {
                if let Err(e) = run_dbus_client(rx, popup_tx, by_compositor).await {
                    unim_log!("WAYLAND_DBUS", "DBus 클라이언트 오류: {}", e);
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

/// D-Bus 연결이 끊기면 다시 시작한다. 돌아오지 않는다.
///
/// `KWin` 이 넘긴 Wayland 소켓은 한 번만 쓸 수 있어 제자리에서 다시 시작하지 못한다. `KWin` 은 입력기가
/// 신호로 죽었을 때만 새로 띄우므로(`inputmethod.cpp` 의 `QProcess::CrashExit`) SIGTERM 으로 끝낸다.
async fn restart_when_lost(connection: &Connection, by_compositor: bool) {
    use unim_dbus::bus_lost::{self, BusLost};
    if !by_compositor {
        bus_lost::restart_when_lost(connection, "WAYLAND_DBUS").await;
    }
    match bus_lost::wait(connection).await {
        BusLost::ConnectionOnly(_) => {
            unim_log!("WAYLAND_DBUS", "[BusLost] D-Bus 연결이 끊겨 합성기에 다시 띄우기를 맡깁니다");
            let _ = nix::sys::signal::raise(nix::sys::signal::Signal::SIGTERM);
        }
        BusLost::BusGone => {
            unim_log!("WAYLAND_DBUS", "[BusLost] 세션 버스가 없어져 끝냅니다");
            std::process::exit(0);
        }
    }
}

/// `DBus` 클라이언트 비동기 실행
async fn run_dbus_client(
    mut rx: mpsc::Receiver<DbusRequest>,
    popup_tx: PopupSender,
    by_compositor: bool,
) -> zbus::Result<()> {
    let connection = Connection::session().await?;
    unim_log!("WAYLAND_DBUS", "세션 버스 연결 성공");
    let watched = connection.clone();
    tokio::spawn(async move { restart_when_lost(&watched, by_compositor).await });

    let im_proxy = InputMethodProxy::new(&connection).await?;
    unim_log!("WAYLAND_DBUS", "InputMethod 프록시 생성 완료");

    while let Some(request) = rx.recv().await {
        match request {
            DbusRequest::CreateContext {
                client_name,
                window_id,
                response,
            } => {
                match im_proxy
                    .create_input_context(&client_name, &window_id)
                    .await
                {
                    Ok(path) => {
                        unim_log!("WAYLAND_DBUS", "컨텍스트 생성: {}", path);

                        // 팝업 시그널 구독 시작
                        let popup_tx_clone = popup_tx.clone();
                        let conn_clone = connection.clone();
                        let path_clone = path.clone();
                        tokio::spawn(async move {
                            subscribe_popup_signals(&conn_clone, &path_clone, popup_tx_clone).await;
                        });

                        answer(response, DbusResponse::ContextCreated { path });
                    }
                    Err(e) => {
                        unim_log!("WAYLAND_DBUS", "컨텍스트 생성 실패: {}", e);
                    }
                }
            }

            DbusRequest::DestroyContext { context_path } => {
                if let Ok(proxy) = build_ctx_proxy(&connection, &context_path).await {
                    let _ = proxy.destroy().await;
                    unim_log!("WAYLAND_DBUS", "컨텍스트 파괴: {}", context_path);
                }
            }

            DbusRequest::ProcessKey {
                context_path,
                keyval,
                keycode,
                state,
                response,
            } => {
                let result = process_key(&connection, &context_path, keyval, keycode, state).await;

                // 교체 시그널은 데몬이 응답보다 먼저 보낸다. 응답을 넘기기 전에 한 번 양보해, 이미 받은
                // 시그널을 같은 런타임의 구독 태스크가 메인 루프 채널로 옮기게 한다 — 메인 루프는 응답
                // 직후 채널을 비우므로 교체가 다음 키보다 앞선다.
                tokio::task::yield_now().await;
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
                unim_log!("WAYLAND_DBUS", "FocusIn: {}", context_path);
            }
        }

        DbusRequest::SetContentType {
            context_path,
            purpose,
        } => {
            if let Ok(proxy) = build_ctx_proxy(connection, &context_path).await {
                let _ = proxy.set_content_type(purpose).await;
                unim_log!("WAYLAND_DBUS", "SetContentType: purpose={}", purpose);
            }
        }

        DbusRequest::SetSurroundingText {
            context_path,
            text,
            cursor,
            anchor,
        } => {
            if let Ok(proxy) = build_ctx_proxy(connection, &context_path).await {
                let _ = proxy.set_surrounding_text(&text, cursor, anchor).await;
                // 본문은 로그에 남기지 않는다(비밀번호 필드 노출 방지) — 길이만.
                unim_log!(
                    "WAYLAND_DBUS",
                    "SetSurroundingText: {}자, cursor={}, anchor={}",
                    text.chars().count(),
                    cursor,
                    anchor
                );
            }
        }

        DbusRequest::FocusOut {
            context_path,
            response,
        } => {
            if let Ok(proxy) = build_ctx_proxy(connection, &context_path).await {
                match proxy.focus_out().await {
                    Ok(commit_text) => {
                        unim_log!("WAYLAND_DBUS", "FocusOut: {}", context_path);
                        answer(response, DbusResponse::CommitText { text: commit_text });
                    }
                    Err(_) => {
                        answer(response, DbusResponse::CommitText {
                                text: String::new(),
                            });
                    }
                }
            }
        }

        DbusRequest::Reset { context_path } => {
            if let Ok(proxy) = build_ctx_proxy(connection, &context_path).await {
                let _ = proxy.reset().await;
                unim_log!("WAYLAND_DBUS", "Reset: {}", context_path);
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
                // 엔진이 persist + HanjaBookmarkChanged/Reordered 시그널 발행
                let _ = proxy.toggle_hanja_bookmark(index).await;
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
                    Err(e) => unim_log!("WAYLAND_DBUS", "GetHanjaBookmarkStates 실패: {}", e),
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
            unim_log!("WAYLAND_DBUS", "{}: commit={}자", what, text.chars().count());
            text
        }
        Err(e) => {
            unim_log!("WAYLAND_DBUS", "{} 실패: {}", what, e);
            String::new()
        }
    }
}

/// 한자 후보를 물어 답을 만든다. 실패하면 빈 목록이다.
async fn hanja_candidates(proxy: &InputContextProxy<'_>) -> DbusResponse {
    let (target, candidates) = match proxy.get_hanja_candidates().await {
        Ok((target, candidates)) => {
            unim_log!(
                "WAYLAND_DBUS",
                "한자 후보: target={}자, count={}",
                target.chars().count(),
                candidates.len()
            );
            (target, candidates)
        }
        Err(e) => {
            unim_log!("WAYLAND_DBUS", "한자 후보 조회 실패: {}", e);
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
                "WAYLAND_DBUS",
                "특수문자 후보: target={}자, count={}, top_row={}자",
                target.chars().count(),
                characters.len(),
                top_row.chars().count()
            );
            (target, characters, top_row)
        }
        Err(e) => {
            unim_log!("WAYLAND_DBUS", "특수문자 후보 조회 실패: {}", e);
            Default::default()
        }
    };
    DbusResponse::SpecialCharCandidates { target, characters, top_row }
}

/// 키 하나를 데몬에 넘긴다. 실패하면 「소비하지 않음」 으로 답한다.
async fn process_key(
    connection: &Connection,
    context_path: &str,
    keyval: u32,
    keycode: u32,
    state: u32,
) -> DbusResponse {
    let mut result = (false, String::new(), String::new());
    if let Ok(proxy) = build_ctx_proxy(connection, context_path).await {
        match proxy.process_key_event(keyval, keycode, state).await {
            Ok(r) => result = r,
            Err(e) => unim_log!("WAYLAND_DBUS", "키 처리 실패: {}", e),
        }
    }
    let (consumed, preedit, commit) = result;
    DbusResponse::KeyProcessed { consumed, preedit, commit }
}

/// `InputContext` 프록시 빌드 헬퍼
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
            unim_log!("WAYLAND_DBUS", "{} 시그널 구독 실패: {}", name, e);
            None
        }
    }
}

/// `InputContext` 팝업 시그널 구독
async fn subscribe_popup_signals(
    connection: &Connection,
    context_path: &str,
    popup_tx: PopupSender,
) {
    use futures_util::StreamExt;

    let proxy = match build_ctx_proxy(connection, context_path).await {
        Ok(p) => p,
        Err(e) => {
            unim_log!("WAYLAND_DBUS", "팝업 시그널 구독 실패: {}", e);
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
    let Some(mut autofix_stream) = subscribed("AutoTypefixApply", proxy.receive_auto_typefix_apply().await) else {
        return;
    };
    // 상용구 교체는 `AutoTypefixApply` 와 같은 프레임에 겹쳐 나오지 않는다(데몬이 둘 중 하나만
    // 발행). 그래서 두 스트림 사이의 도착 순서를 따질 필요가 없다.
    let Some(mut snippet_stream) = subscribed("AutoTypefixApplyBytes", proxy.receive_auto_typefix_apply_bytes().await) else {
        return;
    };
    let Some(mut navigate_stream) = subscribed("PopupNavigate", proxy.receive_popup_navigate().await) else {
        return;
    };
    let Some(mut bookmark_stream) = subscribed("HanjaBookmarkChanged", proxy.receive_hanja_bookmark_changed().await) else {
        return;
    };
    let Some(mut reordered_stream) = subscribed("HanjaCandidatesReordered", proxy.receive_hanja_candidates_reordered().await) else {
        return;
    };

    unim_log!("WAYLAND_DBUS", "팝업 시그널 구독 시작: {}", context_path);

    loop {
        // 인자를 못 읽은 시그널은 `None` — 건너뛴다.
        let event = tokio::select! {
            Some(signal) = hanja_stream.next() => show_hanja_event(&signal),
            Some(signal) = special_stream.next() => show_special_event(&signal),
            Some(signal) = emoji_stream.next() => show_emoji_event(&signal),
            Some(_signal) = hide_stream.next() => Some(PopupEvent::Hide),
            Some(signal) = autofix_stream.next() => autofix_event(&signal),
            Some(signal) = snippet_stream.next() => snippet_event(&signal),
            Some(signal) = navigate_stream.next() => navigate_event(&signal),
            Some(signal) = bookmark_stream.next() => bookmark_event(&signal),
            Some(signal) = reordered_stream.next() => reordered_event(&signal),
            else => break,
        };
        if let Some(event) = event {
            let _ = popup_tx.send(event);
        }
    }

    unim_log!("WAYLAND_DBUS", "팝업 시그널 구독 종료: {}", context_path);
}

/// 한자 팝업 표시.
fn show_hanja_event(signal: &client::ShowHanjaPopup) -> Option<PopupEvent> {
    let args = signal.args().ok()?;
    Some(PopupEvent::ShowHanja {
        target: args.target,
        candidates: args.candidates,
        top_row: args.top_row,
    })
}

/// 특수문자 팝업 표시.
fn show_special_event(signal: &client::ShowSpecialPopup) -> Option<PopupEvent> {
    let args = signal.args().ok()?;
    Some(PopupEvent::ShowSpecial {
        target: args.target,
        characters: args.characters,
        top_row: args.top_row,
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
    })
}

/// 자동 교정(글자 수로 지운다).
fn autofix_event(signal: &client::AutoTypefixApply) -> Option<PopupEvent> {
    let args = signal.args().ok()?;
    Some(PopupEvent::AutoTypeFix {
        delete_chars: args.delete_chars,
        commit_text: args.commit_text.clone(),
        preedit_text: args.preedit_text.clone(),
    })
}

/// 상용구 교체(바이트 수로 지운다).
fn snippet_event(signal: &client::AutoTypefixApplyBytes) -> Option<PopupEvent> {
    let args = signal.args().ok()?;
    Some(PopupEvent::SnippetReplace {
        delete_bytes: args.delete_bytes,
        commit_text: args.commit_text.clone(),
        preedit_text: args.preedit_text.clone(),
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
    })
}
