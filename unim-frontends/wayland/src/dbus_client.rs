//! DBus 클라이언트 모듈
//!
//! unim-daemon과 비동기 통신을 위한 DBus 클라이언트입니다.
//! tokio 백그라운드 스레드에서 실행됩니다.
//! 팝업 DBus 시그널도 구독하여 메인 루프로 전달합니다.

use std::sync::mpsc as std_mpsc;
use std::sync::{Arc, OnceLock};
use tokio::sync::mpsc;
use unim::unim_log;

use unim_dbus::client::{InputContextProxy, InputMethodProxy};
use zbus::zvariant::ObjectPath;
use zbus::Connection;

/// DBus 요청 타입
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
    /// 확정 접두 정합성 검증에 쓴다(HANJA_WORD_SPEC §2.2.3·§2.4·§4.2).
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
    /// 엔진이 Space를 ToggleHanjaBookmark로 변환한다. 이 variant는 현재 호출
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
    /// AutoTypeFix 교정 (delete_surrounding_text + 교정 텍스트 커밋)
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

/// DBus 응답 타입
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
    /// 커밋 텍스트 (focus_out 등에서)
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

/// DBus 클라이언트
pub struct DbusClient {
    _tx: mpsc::Sender<DbusRequest>,
}

/// 팝업·교체 이벤트를 메인 루프로 보낸다. 보낸 뒤 `mio` 대기를 깨운다 — 키 이벤트가 오지
/// 않아도 교체(상용구·자동 오타 교정)가 바로 적용된다.
#[derive(Clone)]
pub struct PopupSender {
    tx: std_mpsc::Sender<PopupEvent>,
    waker: Arc<OnceLock<mio::Waker>>,
}

impl PopupSender {
    /// `waker` 는 메인 루프가 `mio::Poll` 을 만든 뒤 채운다. 채우기 전에는 보내기만 한다.
    pub fn new(tx: std_mpsc::Sender<PopupEvent>, waker: Arc<OnceLock<mio::Waker>>) -> Self {
        Self { tx, waker }
    }

    pub fn send(&self, event: PopupEvent) -> Result<(), std_mpsc::SendError<PopupEvent>> {
        let r = self.tx.send(event);
        if let Some(w) = self.waker.get() {
            let _ = w.wake();
        }
        r
    }
}

impl DbusClient {
    /// 새 DBus 클라이언트 생성 및 백그라운드 태스크 시작
    pub fn new(popup_tx: PopupSender) -> (Self, mpsc::Sender<DbusRequest>) {
        let (tx, rx) = mpsc::channel::<DbusRequest>(256);

        let tx_clone = tx.clone();
        std::thread::spawn(move || {
            let rt = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .expect("tokio 런타임 생성 실패");

            rt.block_on(async {
                if let Err(e) = run_dbus_client(rx, popup_tx).await {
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

/// DBus 클라이언트 비동기 실행
async fn run_dbus_client(
    mut rx: mpsc::Receiver<DbusRequest>,
    popup_tx: PopupSender,
) -> zbus::Result<()> {
    let connection = Connection::session().await?;
    unim_log!("WAYLAND_DBUS", "세션 버스 연결 성공");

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

                        if let Some(tx) = response {
                            let _ = tx.send(DbusResponse::ContextCreated { path });
                        }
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
                let result = if let Ok(proxy) = build_ctx_proxy(&connection, &context_path).await {
                    match proxy.process_key_event(keyval, keycode, state).await {
                        Ok((consumed, preedit, commit)) => DbusResponse::KeyProcessed {
                            consumed,
                            preedit,
                            commit,
                        },
                        Err(e) => {
                            unim_log!("WAYLAND_DBUS", "키 처리 실패: {}", e);
                            DbusResponse::KeyProcessed {
                                consumed: false,
                                preedit: String::new(),
                                commit: String::new(),
                            }
                        }
                    }
                } else {
                    DbusResponse::KeyProcessed {
                        consumed: false,
                        preedit: String::new(),
                        commit: String::new(),
                    }
                };

                // 교체 시그널은 데몬이 응답보다 먼저 보낸다. 응답을 넘기기 전에 한 번 양보해, 이미 받은
                // 시그널을 같은 런타임의 구독 태스크가 메인 루프 채널로 옮기게 한다 — 메인 루프는 응답
                // 직후 채널을 비우므로 교체가 다음 키보다 앞선다.
                tokio::task::yield_now().await;
                if let Some(tx) = response {
                    let _ = tx.send(result);
                }
            }

            DbusRequest::FocusIn {
                context_path,
                window_id,
            } => {
                if let Ok(proxy) = build_ctx_proxy(&connection, &context_path).await {
                    let _ = proxy.focus_in(&window_id).await;
                    unim_log!("WAYLAND_DBUS", "FocusIn: {}", context_path);
                }
            }

            DbusRequest::SetContentType {
                context_path,
                purpose,
            } => {
                if let Ok(proxy) = build_ctx_proxy(&connection, &context_path).await {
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
                if let Ok(proxy) = build_ctx_proxy(&connection, &context_path).await {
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
                if let Ok(proxy) = build_ctx_proxy(&connection, &context_path).await {
                    match proxy.focus_out().await {
                        Ok(commit_text) => {
                            unim_log!("WAYLAND_DBUS", "FocusOut: {}", context_path);
                            if let Some(tx) = response {
                                let _ = tx.send(DbusResponse::CommitText { text: commit_text });
                            }
                        }
                        Err(_) => {
                            if let Some(tx) = response {
                                let _ = tx.send(DbusResponse::CommitText {
                                    text: String::new(),
                                });
                            }
                        }
                    }
                }
            }

            DbusRequest::Reset { context_path } => {
                if let Ok(proxy) = build_ctx_proxy(&connection, &context_path).await {
                    let _ = proxy.reset().await;
                    unim_log!("WAYLAND_DBUS", "Reset: {}", context_path);
                }
            }

            DbusRequest::GetHanjaCandidates {
                context_path,
                response,
            } => {
                if let Ok(proxy) = build_ctx_proxy(&connection, &context_path).await {
                    match proxy.get_hanja_candidates().await {
                        Ok((target, candidates)) => {
                            unim_log!(
                                "WAYLAND_DBUS",
                                "한자 후보: target={}자, count={}",
                                target.chars().count(),
                                candidates.len()
                            );
                            if let Some(tx) = response {
                                let _ =
                                    tx.send(DbusResponse::HanjaCandidates { target, candidates });
                            }
                        }
                        Err(e) => {
                            unim_log!("WAYLAND_DBUS", "한자 후보 조회 실패: {}", e);
                            if let Some(tx) = response {
                                let _ = tx.send(DbusResponse::HanjaCandidates {
                                    target: String::new(),
                                    candidates: Vec::new(),
                                });
                            }
                        }
                    }
                }
            }

            DbusRequest::SelectHanja {
                context_path,
                index,
                response,
            } => {
                if let Ok(proxy) = build_ctx_proxy(&connection, &context_path).await {
                    match proxy.select_hanja(index).await {
                        Ok(commit) => {
                            unim_log!(
                                "WAYLAND_DBUS",
                                "한자 선택: index={}, commit={}자",
                                index,
                                commit.chars().count()
                            );
                            if let Some(tx) = response {
                                let _ = tx.send(DbusResponse::HanjaSelected { commit });
                            }
                        }
                        Err(e) => {
                            unim_log!("WAYLAND_DBUS", "한자 선택 실패: {}", e);
                            if let Some(tx) = response {
                                let _ = tx.send(DbusResponse::HanjaSelected {
                                    commit: String::new(),
                                });
                            }
                        }
                    }
                }
            }

            DbusRequest::CancelHanja {
                context_path,
                response,
            } => {
                if let Ok(proxy) = build_ctx_proxy(&connection, &context_path).await {
                    match proxy.cancel_hanja().await {
                        Ok(text) => {
                            unim_log!("WAYLAND_DBUS", "한자 취소: commit={}자", text.chars().count());
                            if let Some(tx) = response {
                                let _ = tx.send(DbusResponse::CommitText { text });
                            }
                        }
                        Err(e) => {
                            unim_log!("WAYLAND_DBUS", "한자 취소 실패: {}", e);
                            if let Some(tx) = response {
                                let _ = tx.send(DbusResponse::CommitText {
                                    text: String::new(),
                                });
                            }
                        }
                    }
                }
            }

            DbusRequest::GetSpecialCharCandidates {
                context_path,
                response,
            } => {
                if let Ok(proxy) = build_ctx_proxy(&connection, &context_path).await {
                    match proxy.get_special_char_candidates().await {
                        Ok((target, characters, top_row)) => {
                            unim_log!(
                                "WAYLAND_DBUS",
                                "특수문자 후보: target={}자, count={}, top_row={}자",
                                target.chars().count(),
                                characters.len(),
                                top_row.chars().count()
                            );
                            if let Some(tx) = response {
                                let _ = tx.send(DbusResponse::SpecialCharCandidates {
                                    target,
                                    characters,
                                    top_row,
                                });
                            }
                        }
                        Err(e) => {
                            unim_log!("WAYLAND_DBUS", "특수문자 후보 조회 실패: {}", e);
                            if let Some(tx) = response {
                                let _ = tx.send(DbusResponse::SpecialCharCandidates {
                                    target: String::new(),
                                    characters: Vec::new(),
                                    top_row: String::new(),
                                });
                            }
                        }
                    }
                }
            }

            DbusRequest::SelectSpecialChar {
                context_path,
                index,
                response,
            } => {
                if let Ok(proxy) = build_ctx_proxy(&connection, &context_path).await {
                    match proxy.select_special_char(index).await {
                        Ok(commit) => {
                            unim_log!(
                                "WAYLAND_DBUS",
                                "특수문자 선택: index={}, commit={}자",
                                index,
                                commit.chars().count()
                            );
                            if let Some(tx) = response {
                                let _ = tx.send(DbusResponse::SpecialCharSelected { commit });
                            }
                        }
                        Err(e) => {
                            unim_log!("WAYLAND_DBUS", "특수문자 선택 실패: {}", e);
                            if let Some(tx) = response {
                                let _ = tx.send(DbusResponse::SpecialCharSelected {
                                    commit: String::new(),
                                });
                            }
                        }
                    }
                }
            }

            DbusRequest::CancelSpecialChar {
                context_path,
                response,
            } => {
                if let Ok(proxy) = build_ctx_proxy(&connection, &context_path).await {
                    match proxy.cancel_special_char().await {
                        Ok(text) => {
                            unim_log!("WAYLAND_DBUS", "특수문자 취소: commit={}자", text.chars().count());
                            if let Some(tx) = response {
                                let _ = tx.send(DbusResponse::CommitText { text });
                            }
                        }
                        Err(e) => {
                            unim_log!("WAYLAND_DBUS", "특수문자 취소 실패: {}", e);
                            if let Some(tx) = response {
                                let _ = tx.send(DbusResponse::CommitText {
                                    text: String::new(),
                                });
                            }
                        }
                    }
                }
            }

            DbusRequest::ReportCursorRect {
                context_path,
                x,
                y,
                width,
                height,
            } => {
                if let Ok(proxy) = build_ctx_proxy(&connection, &context_path).await {
                    let _ = proxy.report_cursor_rect(x, y, width, height).await;
                }
            }

            DbusRequest::GetHanjaBookmarkStates {
                context_path,
                response,
            } => {
                let mut states: Vec<bool> = Vec::new();
                if let Ok(proxy) = build_ctx_proxy(&connection, &context_path).await {
                    match proxy.get_hanja_bookmark_states().await {
                        Ok(s) => states = s,
                        Err(e) => {
                            unim_log!("WAYLAND_DBUS", "GetHanjaBookmarkStates 실패: {}", e);
                        }
                    }
                }
                if let Some(tx) = response {
                    let _ = tx.send(DbusResponse::HanjaBookmarkStates { states });
                }
            }

            DbusRequest::ToggleHanjaBookmark {
                context_path,
                index,
            } => {
                if let Ok(proxy) = build_ctx_proxy(&connection, &context_path).await {
                    // 엔진이 persist + HanjaBookmarkChanged/Reordered 시그널 발행
                    let _ = proxy.toggle_hanja_bookmark(index).await;
                }
            }

        }
    }

    Ok(())
}

/// InputContext 프록시 빌드 헬퍼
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

/// InputContext 팝업 시그널 구독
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

    // 4개 시그널 스트림 동시 구독
    let mut hanja_stream = match proxy.receive_show_hanja_popup().await {
        Ok(s) => s,
        Err(e) => {
            unim_log!("WAYLAND_DBUS", "ShowHanjaPopup 시그널 구독 실패: {}", e);
            return;
        }
    };
    let mut special_stream = match proxy.receive_show_special_popup().await {
        Ok(s) => s,
        Err(e) => {
            unim_log!("WAYLAND_DBUS", "ShowSpecialPopup 시그널 구독 실패: {}", e);
            return;
        }
    };
    let mut emoji_stream = match proxy.receive_show_emoji_popup_v2().await {
        Ok(s) => s,
        Err(e) => {
            unim_log!("WAYLAND_DBUS", "ShowEmojiPopupV2 시그널 구독 실패: {}", e);
            return;
        }
    };
    let mut hide_stream = match proxy.receive_hide_popup().await {
        Ok(s) => s,
        Err(e) => {
            unim_log!("WAYLAND_DBUS", "HidePopup 시그널 구독 실패: {}", e);
            return;
        }
    };
    let mut autofix_stream = match proxy.receive_auto_typefix_apply().await {
        Ok(s) => s,
        Err(e) => {
            unim_log!("WAYLAND_DBUS", "AutoTypefixApply 시그널 구독 실패: {}", e);
            return;
        }
    };
    // 상용구 교체는 `AutoTypefixApply` 와 같은 프레임에 겹쳐 나오지 않는다(데몬이 둘 중 하나만
    // 발행). 그래서 두 스트림 사이의 도착 순서를 따질 필요가 없다.
    let mut snippet_stream = match proxy.receive_auto_typefix_apply_bytes().await {
        Ok(s) => s,
        Err(e) => {
            unim_log!("WAYLAND_DBUS", "AutoTypefixApplyBytes 시그널 구독 실패: {}", e);
            return;
        }
    };
    let mut navigate_stream = match proxy.receive_popup_navigate().await {
        Ok(s) => s,
        Err(e) => {
            unim_log!("WAYLAND_DBUS", "PopupNavigate 시그널 구독 실패: {}", e);
            return;
        }
    };
    let mut bookmark_stream = match proxy.receive_hanja_bookmark_changed().await {
        Ok(s) => s,
        Err(e) => {
            unim_log!(
                "WAYLAND_DBUS",
                "HanjaBookmarkChanged 시그널 구독 실패: {}",
                e
            );
            return;
        }
    };
    let mut reordered_stream = match proxy.receive_hanja_candidates_reordered().await {
        Ok(s) => s,
        Err(e) => {
            unim_log!(
                "WAYLAND_DBUS",
                "HanjaCandidatesReordered 시그널 구독 실패: {}",
                e
            );
            return;
        }
    };

    unim_log!("WAYLAND_DBUS", "팝업 시그널 구독 시작: {}", context_path);

    loop {
        tokio::select! {
            Some(signal) = hanja_stream.next() => {
                if let Ok(args) = signal.args() {
                    let _ = popup_tx.send(PopupEvent::ShowHanja {
                        target: args.target,
                        candidates: args.candidates,
                        top_row: args.top_row,
                    });
                }
            }
            Some(signal) = special_stream.next() => {
                if let Ok(args) = signal.args() {
                    let _ = popup_tx.send(PopupEvent::ShowSpecial {
                        target: args.target,
                        characters: args.characters,
                        top_row: args.top_row,
                    });
                }
            }
            Some(signal) = emoji_stream.next() => {
                if let Ok(args) = signal.args() {
                    let _ = popup_tx.send(PopupEvent::ShowEmoji {
                        target_cat_id: args.target_cat_id,
                        items: args.items,
                        top_row: args.top_row,
                        recent: args.recent,
                        categories: args.categories,
                    });
                }
            }
            Some(_signal) = hide_stream.next() => {
                let _ = popup_tx.send(PopupEvent::Hide);
            }
            Some(signal) = autofix_stream.next() => {
                if let Ok(args) = signal.args() {
                    let _ = popup_tx.send(PopupEvent::AutoTypeFix {
                        delete_chars: args.delete_chars,
                        commit_text: args.commit_text.to_string(),
                        preedit_text: args.preedit_text.to_string(),
                    });
                }
            }
            Some(signal) = snippet_stream.next() => {
                if let Ok(args) = signal.args() {
                    let _ = popup_tx.send(PopupEvent::SnippetReplace {
                        delete_bytes: args.delete_bytes,
                        commit_text: args.commit_text.to_string(),
                        preedit_text: args.preedit_text.to_string(),
                    });
                }
            }
            Some(signal) = navigate_stream.next() => {
                if let Ok(args) = signal.args() {
                    let _ = popup_tx.send(PopupEvent::Navigate {
                        page: args.page,
                        total_pages: args.total_pages,
                        selected: args.selected,
                        rows: args.rows,
                        cols: args.cols,
                        sel_row: args.sel_row,
                        sel_col: args.sel_col,
                    });
                }
            }
            Some(signal) = bookmark_stream.next() => {
                if let Ok(args) = signal.args() {
                    let _ = popup_tx.send(PopupEvent::HanjaBookmarkChanged {
                        index: args.index,
                        bookmarked: args.bookmarked,
                    });
                }
            }
            Some(signal) = reordered_stream.next() => {
                if let Ok(args) = signal.args() {
                    let candidates: Vec<(String, String)> = args
                        .hanjas
                        .iter()
                        .enumerate()
                        .map(|(i, h)| {
                            let m = args.meanings.get(i).cloned().unwrap_or_default();
                            (h.clone(), m)
                        })
                        .collect();
                    let _ = popup_tx.send(PopupEvent::HanjaCandidatesReordered {
                        target: args.target.to_string(),
                        candidates,
                        bookmarks: args.bookmarks.clone(),
                        new_cursor: args.new_cursor,
                        page: args.page,
                        sel_row: args.sel_row,
                        sel_col: args.sel_col,
                        bookmarked: args.bookmarked,
                    });
                }
            }
            else => break,
        }
    }

    unim_log!("WAYLAND_DBUS", "팝업 시그널 구독 종료: {}", context_path);
}
