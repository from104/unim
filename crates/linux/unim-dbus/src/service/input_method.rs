//! `InputMethod` D-Bus 객체

// zbus `#[interface]` 가 시그널마다 만드는 함수·트레이트의 인자 수는 D-Bus 시그니처가 정한다.
// 트레이트는 impl 밖에 생겨 impl 에 붙인 allow 가 닿지 않으므로 파일 전체에 둔다.
#![allow(clippy::too_many_arguments)]

use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::Arc;
use tokio::sync::{mpsc, oneshot, RwLock};
use zbus::object_server::SignalEmitter;
use zbus::{interface, Connection};
use crate::context_registry::{self, ContextKind, ContextRegistry};
use crate::interfaces::InputMode;
use crate::notify_task::NotifyOut;
use unim::config::{Config, InputCategory};
use unim::unim_log;
use unim::voice_text::voice_leading_space;
use unim_popup_types::{
    EmojiShowPayload,
    PopupRenderPayload,
};
use super::{CONFIG_LOCK_WAIT, MAX_CONFIG_JSON_BYTES, all_keys_invalid, warn_invalid_keys};
use super::frontends::{FrontendMap, frontend_names, register_frontend_inner, spawn_frontend_watcher, unregister_frontend_inner};
use super::input_context::{InputContextHandler, build_emoji_show_payload, detect_frontend_type};
use super::types::{EngineRequest, ExternalCommitPrep, context_id_from_path};

/// `InputMethod` 서비스 (팩토리 역할)
pub struct InputMethodService {
    /// 컨텍스트 카운터
    pub(super) context_counter: AtomicU32,
    /// 설정
    pub(super) config: Arc<RwLock<Config>>,
    /// 전역 입력 모드
    pub(super) global_mode: Arc<RwLock<InputMode>>,
    /// 엔진 스레드로 요청을 보내는 채널
    pub(super) engine_tx: mpsc::Sender<EngineRequest>,
    /// `DBus` Connection (동적 객체 등록용)
    pub(super) connection: Connection,
    /// 전역 캐시: 가장 최근 보고된 커서 위치 (x, y, width, height)
    ///
    /// `InputContextHandler::report_cursor_rect`가 호출될 때마다 컨텍스트별 캐시와
    /// 함께 갱신된다. InputMethod-level `trigger_action`("`emoji_popup`") 처럼
    /// 어느 컨텍스트인지 알 수 없는 외부 단축키 우회 호출에서 fallback 위치로 사용한다.
    /// 한 번도 보고가 없으면 `(0, 0, 0, 0)` — GUI 측이 자체 fallback 위치를 결정.
    pub(super) last_cursor_rect: Arc<std::sync::Mutex<(i32, i32, i32, i32)>>,
    /// 전역 캐시: 마지막으로 포커스를 받은 **실제 입력 컨텍스트**의 `DBus` path.
    ///
    /// GNOME extension의 자체 `InputContext`(`client_name = "gnome-extension"`)는
    /// 사용자 앱이 아닌 extension 자신의 컨텍스트이므로 본 캐시에서 **제외**된다.
    /// GTK3/4·Qt5/6·XIM·Wayland 등 사용자 앱 측 컨텍스트만 후보가 된다.
    ///
    /// 글로벌 `TriggerAction("emoji_popup")` 및 `CommitEmoji` 호출 시 데몬은 이
    /// path를 향해 시그널을 redirect한다. `GTK4_IM` 모듈이 캐시한 `ACTIVE_CONTEXT_PATH`와
    /// 일치시켜, 단축키 캡처 주체(GNOME extension)와 입력 주체(`GTK4_IM`)가 분리된
    /// 환경에서도 emoji가 사용자 앱에 정확히 들어가게 한다.
    pub(super) last_active_input_context_path: Arc<std::sync::Mutex<Option<String>>>,
    /// 현재 등록된 프런트엔드 맵: 이름 → 등록자(호출자 unique name) 집합
    /// (ephemeral; 데몬 재시작 시 초기화). 등록자를 기록해 두어야 확장이 해제 없이 죽어도
    /// `NameOwnerChanged` 로 정리할 수 있다(`NOTIFY_SPEC` §3.2 E2).
    pub(super) active_frontends: Arc<RwLock<FrontendMap>>,
    /// 컨텍스트 소유자(생성 호출자 unique name) → 컨텍스트 매핑. 연결이 `Destroy` 없이 죽으면
    /// `NameOwnerChanged` 로 회수한다(`context_registry` 모듈). `IBus` 호환 레이어와 공유한다.
    pub(super) contexts: ContextRegistry,
    /// 알림 채널 송신 측 (`TriggerAction("notify_test")` 용). `with_notify` 로 주입.
    pub(super) notify_tx: Option<mpsc::Sender<NotifyOut>>,
    /// 시험 전용 가상 시계(`with_test_clock`) — 한자키 판정 보류 타이머가 실시간 대신 쓴다. 실서비스는 `None`.
    pub(super) test_clock: Option<Arc<crate::engine_worker::TestClock>>,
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
                if let Ok(ctx) = SignalEmitter::new(&connection, crate::INPUT_METHOD_PATH) {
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

fn config_unreadable_error() -> zbus::fdo::Error {
    zbus::fdo::Error::Failed("설정 파일을 읽지 못하는 중입니다 (기존 설정 보호)".to_string())
}

impl InputMethodService {
    /// 새 서비스 생성
    ///
    /// `engine_tx`는 엔진 스레드와 통신하기 위한 채널의 송신 측입니다.
    /// `connection`은 동적으로 `InputContext` 객체를 등록하기 위해 필요합니다.
    #[must_use]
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

    /// 설정 파일이 바뀌었으면(기동 때 읽지 못한 경우 포함) 다시 읽는다.
    ///
    /// 단축키 토글은 엔진 워커가, CLI 는 다른 프로세스가 파일에 바로 쓴다. 이 `Config` 는 폴링을
    /// 타지 않으므로 값을 내주기 전에 부르지 않으면 옛 값이 나간다.
    async fn refresh_config(&self) {
        if self.config.read().await.needs_reload() {
            let _ = self.config.write().await.reload_now();
        }
    }

    /// 시험 전용: 한자키 판정 보류 타이머가 `clock`(워커와 같은 인스턴스)을 보게 한다.
    /// 실시간 sleep 없이 기한·안정 창을 결정적으로 시험하기 위한 것이며 데몬은 쓰지 않는다.
    #[must_use]
    pub fn with_test_clock(mut self, clock: Arc<crate::engine_worker::TestClock>) -> Self {
        self.test_clock = Some(clock);
        self
    }

    /// 알림 채널을 연결하고 백그라운드 태스크 2개를 띄운다 (데몬 기동 시 한 번).
    ///
    /// - 알림 전담 태스크: `Notify` 시그널·fdo 호출·`replaces_id`·백오프 소유(`NOTIFY_SPEC` §3.2)
    /// - 등록자 감시: `NameOwnerChanged` 로 죽은 프런트엔드 등록 정리
    ///
    /// tokio 런타임 안에서 호출해야 한다. `notify_tx` 는 엔진 워커와 같은 채널의 송신 측이다.
    #[must_use]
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

    /// 전역 `cursor_rect` 캐시 핸들 (`InputContextHandler`에 공유 주입)
    pub fn last_cursor_rect(&self) -> Arc<std::sync::Mutex<(i32, i32, i32, i32)>> {
        Arc::clone(&self.last_cursor_rect)
    }

    /// 전역 `last_active_input_context_path` 캐시 핸들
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

    /// 컨텍스트 소유자 레지스트리 핸들 (`IBus` 호환 레이어와 공유)
    pub fn context_registry(&self) -> ContextRegistry {
        self.contexts.clone()
    }

    /// 엔진 채널 복제
    pub fn engine_channel(&self) -> mpsc::Sender<EngineRequest> {
        self.engine_tx.clone()
    }

    /// 이모지 팝업의 카테고리 전환을 워커에 청한다. 팝업이 없거나 `idx` 가 범위 밖이면 `None`.
    async fn request_emoji_category(
        &self,
        idx: u32,
    ) -> Option<(EmojiShowPayload, Option<PopupRenderPayload>)> {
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
            return None;
        }
        match rx.await {
            Ok(Some(t)) => Some(t),
            Ok(None) => {
                unim_log!(
                    "DBUS",
                    "[DBus] SetEmojiCategory(idx={}): emoji popup 비활성 또는 idx 범위 밖 — 시그널 재발행 skip",
                    idx
                );
                None
            }
            Err(_) => {
                unim_log!(
                    "DBUS",
                    "[DBus] SetEmojiCategory(idx={}): 응답 채널 수신 실패",
                    idx
                );
                None
            }
        }
    }

    /// 카테고리 전환 뒤 `PopupRender` 를 같은 컨텍스트로 다시 낸다.
    async fn reemit_emoji_render(
        &self,
        path: &zbus::zvariant::ObjectPath<'_>,
        idx: u32,
        rs: &PopupRenderPayload,
    ) {
        let render_result = self
            .connection
            .emit_signal(
                None::<&str>,
                path,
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

    /// 마우스로 이모지를 확정한 뒤 엔진의 이모지 팝업 상태를 닫는다.
    async fn close_emoji_popup(&self, caller_id: u32) {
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
    }

    /// 외부 글 확정 준비: 비밀번호·포커스 게이트를 거치고 조합을 털어 `(대상 컨텍스트, 조합 글자, 넣을 글)`
    /// 을 돌려준다. 넣으면 안 되면 이유를 로그로 남기고 `None`.
    async fn prepare_external_commit(
        &self,
        context_id: u32,
        text: &str,
        source: &str,
    ) -> Option<(u32, String, String)> {
        let (tx, rx) = oneshot::channel();
        if self
            .engine_tx
            .send(EngineRequest::PrepareExternalCommit { context_id, response: tx })
            .await
            .is_err()
        {
            unim_log!("DBUS", "[DBus] CommitExternalText: 엔진 송신 실패 — skip");
            return None;
        }
        match rx.await {
            Ok(ExternalCommitPrep::Ready { context_id: t, flushed, before }) => {
                let text = voice_leading_space(source, text, before);
                Some((t, flushed.unwrap_or_default(), text))
            }
            Ok(ExternalCommitPrep::Blocked) => {
                unim_log!(
                    "DBUS",
                    "[DBus] CommitExternalText: 비밀번호/PIN 필드 — 거부 (context_id={}, source={})",
                    context_id,
                    source
                );
                None
            }
            Ok(ExternalCommitPrep::NotFocused) => {
                unim_log!(
                    "DBUS",
                    "[DBus] CommitExternalText: 포커스 빠진 컨텍스트 — 거부 (context_id={}, source={})",
                    context_id,
                    source
                );
                None
            }
            Ok(ExternalCommitPrep::NoContext) | Err(_) => {
                unim_log!(
                    "DBUS",
                    "[DBus] CommitExternalText: 엔진에 컨텍스트 없음 — skip (context_id={}, source={})",
                    context_id,
                    source
                );
                None
            }
        }
    }

    /// 외부 글 확정 시그널을 순서대로 낸다. `CommitText` 를 보내지 못하면 `false`.
    async fn emit_external_commit(
        &self,
        path: &zbus::zvariant::ObjectPath<'_>,
        flushed: &str,
        text: &str,
    ) -> bool {
        const IFACE: &str = "org.atit.unim.InputContext";

        let conn = &self.connection;
        let emit_failed = |what: &str, e: zbus::Error| {
            unim_log!(
                "DBUS",
                "[DBus] CommitExternalText {} 발행 실패: {} (path={})",
                what,
                e,
                path
            );
        };
        if let Err(e) = conn.emit_signal(None::<&str>, path, IFACE, "HidePopup", &()).await {
            emit_failed("HidePopup", e);
        }
        // 조합 글자와 외부 글자를 **한 번의** CommitText 로 보낸다. 둘로 나눠 보내면 XIM 에서
        // 순서가 뒤집힌다 — libX11 은 아직 읽지 않은 XIM_COMMIT 을 목록 앞에 끼워 쌓는다(LIFO,
        // imDefLkup.c `_XimRegCommitInfo`). XIM 이 둘째 신호를 잠깐 기다려 합치던 방식은 바쁜
        // 기계에서 기다림을 넘겨 " 음성한" 이 됐다(CI 2026-12-06 2회). 프런트엔드는 받은 글이
        // 보이는 조합 글자로 시작하면 조합창을 비운다(GTK3·GTK4·XIM). GNOME 확장·Qt 는 확정이
        // 오면 조합을 늘 비운다.
        let combined_flush = !flushed.is_empty();
        if !combined_flush
            && let Err(e) = conn
                .emit_signal(None::<&str>, path, IFACE, "UpdatePreeditText", &(String::new(), 0u32, false))
                .await
            {
                emit_failed("UpdatePreeditText", e);
            }
        let commit = if combined_flush { format!("{flushed}{text}") } else { text.to_string() };
        if let Err(e) = conn
            .emit_signal(None::<&str>, path, IFACE, "CommitText", &(commit,))
            .await
        {
            emit_failed("CommitText", e);
            return false;
        }
        if combined_flush
            && let Err(e) = conn
                .emit_signal(None::<&str>, path, IFACE, "UpdatePreeditText", &(String::new(), 0u32, false))
                .await
            {
                emit_failed("UpdatePreeditText", e);
            }
        true
    }
}

#[interface(name = "org.atit.unim.InputMethod")]
impl InputMethodService {
    /// 새 입력 컨텍스트 생성 (`window_id`: 창 식별자, 빈 문자열이면 `client_name` 사용)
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
            .map_err(|e| zbus::fdo::Error::Failed(format!("Engine not available: {e}")))?;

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
        handler.owner = hdr.sender().map(std::string::ToString::to_string);
        let obj_path = zbus::zvariant::ObjectPath::try_from(path.as_str())
            .map_err(|e| zbus::fdo::Error::Failed(format!("Invalid path: {e}")))?;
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
                "Failed to register InputContext: {e}"
            )));
        }

        // 호출자 연결이 Destroy 없이 죽어도 회수되도록 소유자를 기록한다(p2p 는 sender 없음 → 제외).
        context_registry::track_context(
            &self.connection,
            &self.engine_tx,
            &self.contexts,
            Some(&self.last_active_input_context_path),
            hdr.sender().map(zbus::names::UniqueName::as_str),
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
        #[zbus(signal_emitter)] signal_ctx: SignalEmitter<'_>,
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
        #[zbus(signal_emitter)] signal_ctx: SignalEmitter<'_>,
        #[zbus(header)] hdr: zbus::message::Header<'_>,
        name: String,
    ) -> zbus::fdo::Result<()> {
        let sender = hdr.sender().map(std::string::ToString::to_string).unwrap_or_default();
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
        #[zbus(signal_emitter)] signal_ctx: SignalEmitter<'_>,
        #[zbus(header)] hdr: zbus::message::Header<'_>,
        name: String,
    ) -> zbus::fdo::Result<()> {
        let sender = hdr.sender().map(std::string::ToString::to_string).unwrap_or_default();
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
    #[allow(clippy::unused_self, reason = "zbus #[interface] 메서드는 객체 상태를 쓰지 않아도 &self 를 받아야 한다")]
    fn input_target_ready(&self) -> bool {
        INPUT_TARGET_SHOWN.load(std::sync::atomic::Ordering::SeqCst)
    }

    /// 눌린 글쇠의 번호를 부른 연결에만 `KeyPressed(evdev, state)` 신호로 알린다(비밀번호 칸은 뺀다).
    /// 화면 키보드와 숫자패드 팝업만 부를 수 있다. 10초 안에 다시 부르지 않으면 그만둔다.
    #[allow(clippy::unused_self, reason = "zbus #[interface] 메서드는 객체 상태를 쓰지 않아도 &self 를 받아야 한다")]
    async fn watch_keys(
        &self,
        #[zbus(header)] hdr: zbus::message::Header<'_>,
        #[zbus(connection)] conn: &zbus::Connection,
        on: bool,
    ) -> zbus::fdo::Result<()> {
        let denied = || zbus::fdo::Error::AccessDenied("only the UNIM on-screen keyboard may watch keys".into());
        let who = hdr.sender().ok_or_else(denied)?;
        if crate::key_echo::watch(conn, who.clone(), on).await { Ok(()) } else { Err(denied()) }
    }

    /// 넣을 칸 유무가 바뀜(없음은 0.3초 늦춰 알린다). 음성 막대가 마이크를 사선·붉은색으로 그린다.
    #[zbus(signal)]
    async fn input_target_changed(signal_ctx: &SignalEmitter<'_>, ready: bool) -> zbus::Result<()>;

    /// 현재 등록된 프런트엔드 목록 조회 (정렬된 Vec<String>)
    async fn get_active_frontends(&self) -> Vec<String> {
        frontend_names(&*self.active_frontends.read().await)
    }

    /// 활성 프런트엔드 목록 변경 시그널
    #[zbus(signal)]
    pub(super) async fn active_frontends_changed(
        signal_ctx: &SignalEmitter<'_>,
        names: Vec<String>,
    ) -> zbus::Result<()>;

    /// 상황 알림 표시 요청 (`NOTIFY_SPEC` §3.2, SPEC §5.2).
    ///
    /// 실제 발행은 알림 전담 태스크(`notify_task`)가 `gnome-shell-notify` 등록자가 있을 때만
    /// 한다. 여기 선언은 인트로스펙션용이다. `title`/`body` 는 로그에 남기지 않는다.
    #[zbus(signal)]
    async fn notify(
        signal_ctx: &SignalEmitter<'_>,
        kind: &str,
        title: &str,
        body: &str,
        duration_ms: u32,
        flags: u32,
    ) -> zbus::Result<()>;

    /// 전역 모드 변경 시그널
    #[zbus(signal)]
    pub(super) async fn global_mode_changed(
        signal_ctx: &SignalEmitter<'_>,
        is_korean: bool,
    ) -> zbus::Result<()>;

    /// 설정 변경 시그널 (레거시 단일 키)
    #[zbus(signal)]
    pub(super) async fn config_changed(
        signal_ctx: &SignalEmitter<'_>,
        key: &str,
        value: &str,
    ) -> zbus::Result<()>;

    /// 설정 전체 변경 시그널 (`SetConfigJson` 통짜 수신 → JSON 브로드캐스트)
    ///
    /// payload는 전체 Config의 JSON 직렬화. GNOME extension / GTK GUI /
    /// Qt GUI 등 모든 클라이언트가 이 한 번의 시그널로 전 설정을 갱신한다.
    #[zbus(signal)]
    pub(super) async fn config_changed_json(signal_ctx: &SignalEmitter<'_>, json: &str) -> zbus::Result<()>;

    /// 글로벌 `TypeFix` 변환 (마지막 포커스된 컨텍스트 대상)
    /// direction: 0=자동, 1=영→한, 2=한→영
    /// 반환값: (커서로부터의 오프셋, 삭제할 문자 수, 대체 텍스트) 또는 (0, 0, "")
    /// - `offset_from_cursor`: 음수=커서 앞, 0=현재/뒤에서 삭제 시작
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

    /// 역방향 사용자 사전: 전체 목록 조회 (word, note, `added_at`).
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
    /// `~/.config/unim/emoji-recent.json` 에서 사용자별 MRU (최대 81개) 를 읽어
    /// 반환한다. 일반적으로는 `ShowEmojiPopupV2` 시그널의 `recent` payload 가
    /// frontend 에 푸시되므로 이 RPC 를 호출할 필요가 없지만, GUI 가 명시적
    /// refresh 가 필요할 때 사용한다.
    #[allow(clippy::unused_self, reason = "zbus #[interface] 메서드는 객체 상태를 쓰지 않아도 &self 를 받아야 한다")]
    fn get_emoji_recent(&self) -> Vec<String> {
        unim::emoji::load_recent()
    }

    /// 설정값 조회
    async fn get_config(&self, key: &str) -> zbus::fdo::Result<String> {
        self.refresh_config().await;
        let config = self.config.read().await;
        crate::config_kv::get(&config, key)
    }

    /// 트레이 메뉴의 자판·음성 모델 빠른 선택 목록을 JSON([`unim::quick_menu::QuickMenu`])으로 조회.
    ///
    /// GNOME 확장용이다. 고른 값은 `SetConfig`(`korean_layout`·`english_layout`·`voice_model`)로 쓴다.
    /// `korean_ui` 는 이름을 한국어로 줄지.
    async fn get_quick_menu(&self, korean_ui: bool) -> zbus::fdo::Result<String> {
        use unim::quick_menu::QuickMenuSource;
        static SOURCES: [std::sync::Mutex<Option<QuickMenuSource>>; 2] =
            [std::sync::Mutex::new(None), std::sync::Mutex::new(None)];
        // 처음에는 자판 파일을 모두 읽으므로 글쇠 처리와 같은 스레드에서 하지 않는다.
        let json = tokio::task::spawn_blocking(move || {
            let mut source = SOURCES[usize::from(korean_ui)].lock().unwrap_or_else(std::sync::PoisonError::into_inner);
            serde_json::to_string(&source.get_or_insert_with(|| QuickMenuSource::new(korean_ui)).load())
        })
        .await;
        match json {
            Ok(Ok(json)) => Ok(json),
            Ok(Err(e)) => Err(zbus::fdo::Error::Failed(e.to_string())),
            Err(e) => Err(zbus::fdo::Error::Failed(e.to_string())),
        }
    }

    /// 설정값 변경 및 시그널 브로드캐스트
    async fn set_config(
        &self,
        #[zbus(signal_emitter)] signal_ctx: SignalEmitter<'_>,
        key: &str,
        value: &str,
    ) -> zbus::fdo::Result<()> {
        {
            // 읽고 쓰는 사이에 다른 프로그램이 저장하지 못하게 잠근다.
            let _file_lock = tokio::task::spawn_blocking(|| Config::lock_default_file(CONFIG_LOCK_WAIT))
                .await
                .map_err(|e| zbus::fdo::Error::Failed(e.to_string()))?
                .map_err(|e| zbus::fdo::Error::Failed(format!("Config 파일 잠금 실패: {e}")))?;
            let mut config = self.config.write().await;
            // CLI·단축키·직접 편집으로 바뀐 파일을 먼저 읽는다. 그러지 않으면 아래에서 설정 전체를
            // 쓸 때 그 변경이 옛 값으로 되돌아간다.
            config.reload_now();
            if config.load_failed {
                return Err(config_unreadable_error());
            }
            let before = config.clone();
            crate::config_kv::set(&mut config, key, value)?;
            // 파일에도 저장
            //
            // 저장 성공 시 mtime 스냅샷을 방금 쓴 파일 시간으로 맞춰, 위의 `reload_now` 가 자기
            // 저장을 외부 변경으로 보지 않게 한다(`save_to_path` 는 `last_modified` 를 갱신하지 않는다).
            // 엔진 워커는 자기 소유 Config 를 따로 들고 파일을 읽으므로 이 동기화의 영향을 받지 않는다.
            if let Err(e) = config.save_to_default_path() {
                unim_log!("DBUS", "[DBus] Config save failed: {}", e);
                *config = before;
                return Err(zbus::fdo::Error::Failed(format!("Config 파일 저장 실패: {e}")));
            }
            config.sync_last_modified();
        }
        crate::engine_worker::note_config_saved();

        // 시그널 브로드캐스트
        // voice_microphone 은 저장된 값이 trim 된 값이므로 신호도 같은 값으로 보낸다.
        let value = if key == "voice_microphone" { value.trim() } else { value };
        Self::config_changed(&signal_ctx, key, value).await?;
        unim_log!("DBUS", "[DBus] Config changed: {} = {}", key, value);
        Ok(())
    }

    /// 전체 설정을 JSON 문자열로 조회
    ///
    /// `ConfigChangedJson` signal payload와 동일한 직렬화. GNOME extension 등
    /// JS 클라이언트가 시작 시점의 전체 Config를 읽기 위한 메서드.
    async fn get_config_json(&self) -> zbus::fdo::Result<String> {
        self.refresh_config().await;
        let config = self.config.read().await;
        // 기본값을 설정인 것처럼 내주면 호출자가 고쳐서 SetConfigJson 으로 되돌려 보낼 수 있다.
        if config.load_failed {
            return Err(config_unreadable_error());
        }
        let json = serde_json::to_string(&*config)
            .map_err(|e| zbus::fdo::Error::Failed(format!("Config JSON 직렬화 실패: {e}")))?;
        Ok(json)
    }

    /// 호출자가 설정 파일을 이미 저장했으니 다시 읽고 `ConfigChangedJson` 으로 알린다.
    ///
    /// [`Self::set_config_json`] 과 달리 파일을 쓰지 않으므로, 호출자가 저장한 뒤 다른 프로그램이 바꾼 값을
    /// 되돌리지 않는다.
    async fn reload_config(&self, #[zbus(signal_emitter)] signal_ctx: SignalEmitter<'_>) -> zbus::fdo::Result<()> {
        self.config.write().await.reload_forced();
        let json = self.get_config_json().await?;
        crate::engine_worker::note_config_saved();
        Self::config_changed_json(&signal_ctx, &json).await?;
        Ok(())
    }

    /// 전체 설정을 JSON 문자열로 수신하여 저장·반영·브로드캐스트
    ///
    /// 0.5.x 의 `SetConfigYaml`·`GetConfigYaml` 을 대신한다(설정 파일이 config.json 으로 바뀌면서
    /// YAML 메서드는 없앴다). 읽기는 [`Self::get_config_json`].
    ///
    /// 동작 순서:
    /// 1. JSON 파싱 — 실패 시 `InvalidArgs`
    /// 2. `AutoTypeFixConfig::clamp_ranges()` 방어 호출
    /// 3. `save_to_default_path()` — 실패 시 `Failed`
    /// 4. 공유 Config(Arc<RwLock>) 갱신 (lock 범위 최소화)
    /// 5. lock 해제 후 `ConfigChangedJson` signal 방출 (payload = JSON)
    async fn set_config_json(
        &self,
        #[zbus(signal_emitter)] signal_ctx: SignalEmitter<'_>,
        config_json: String,
    ) -> zbus::fdo::Result<()> {
        // 0. 크기 상한 — 실제 설정 파일은 수십 KB 다. 큰 문서로 데몬 메모리·CPU 를 묶지 않게 한다.
        if config_json.len() > MAX_CONFIG_JSON_BYTES {
            return Err(zbus::fdo::Error::InvalidArgs(format!(
                "JSON 이 너무 크다({} 바이트, 상한 {})",
                config_json.len(),
                MAX_CONFIG_JSON_BYTES
            )));
        }
        // 1. 파싱
        let mut new_config: Config = serde_json::from_str(&config_json)
            .map_err(|e| zbus::fdo::Error::InvalidArgs(format!("JSON 파싱 실패: {e}")))?;

        // 2. 범위 방어
        new_config.engine.auto_typefix.clamp_ranges();
        new_config.engine.notify.clamp_ranges();

        // 2.5. 키 목록 진단 — 설정앱(GTK 레거시·Slint 공통)의 실제 쓰기 경로는 legacy
        // SetConfig 가 아니라 이 메서드다. 전 항목 무효인 필수 키 목록은 SetConfig 와
        // 동일 정책으로 반려하고(엔진 파서가 전부 걸러 빈 목록 저장과 동일해짐),
        // 부분 무효는 경고 로그만 남기고 저장한다(warn-not-block).
        {
            type KeyCheckEntry<'a> = (&'a str, &'a [String], fn(&str) -> bool);

            use unim::input_engine::InputEngine;
            let eng = &new_config.engine;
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
                        "At least one valid key required ({field})"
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
            warn_invalid_keys("screen_keyboard_keys", &eng.screen_keyboard_keys, is_atf);
            warn_invalid_keys("keypad_keys", &eng.keypad_keys, is_atf);
            // 상용구: 엔진이 버리는 표기·규칙 밖 트리거는 기본값/무시로 읽히므로 경고만 한다
            // (손으로 고친 값 하나가 다른 설정 저장까지 막지 않게). 단일 키 SetConfig 는 반려한다.
            warn_invalid_keys("snippet_register_keys", &eng.snippet.register_keys, is_atf);
            warn_invalid_keys("snippet_undo_keys", &eng.snippet.undo_keys, is_atf);
            if unim::snippet::validate_trigger(&eng.snippet.trigger).is_err() {
                unim_log!(
                    "DBUS",
                    "[DBus] SetConfigJson snippet_trigger: 규칙 밖 표기 — 엔진이 기본값(..)으로 읽음"
                );
            }
        }

        // 3. 파일 저장 — 지금 파일을 읽지 못하면 받은 JSON 도 기본값에서 나왔을 수 있어 거부한다.
        self.refresh_config().await;
        if self.config.read().await.load_failed {
            return Err(config_unreadable_error());
        }
        if let Err(e) = new_config.save_to_default_path() {
            unim_log!("DBUS", "[DBus] SetConfigJson save 실패: {}", e);
            return Err(zbus::fdo::Error::Failed(format!(
                "Config 파일 저장 실패: {e}"
            )));
        }

        // 4. 공유 Config 갱신 — lock 스코프 최소화
        let json = {
            let mut cfg = self.config.write().await;
            *cfg = new_config;
            // 방금 쓴 파일의 mtime 을 스냅샷에 반영한다(이유는 set_config 쪽 주석).
            cfg.sync_last_modified();
            // JSON 직렬화도 lock 안에서 (Config 복제 비용 회피)
            serde_json::to_string(&*cfg)
                .map_err(|e| zbus::fdo::Error::Failed(format!("Config JSON 직렬화 실패: {e}")))?
        };
        // lock drop 완료
        crate::engine_worker::note_config_saved();

        // 5. signal 방출 — payload는 JSON (GNOME extension JS 호환성)
        Self::config_changed_json(&signal_ctx, &json).await?;

        unim_log!(
            "DBUS",
            "[DBus] SetConfigJson: {} bytes, ConfigChangedJson emitted ({} bytes)",
            config_json.len(),
            json.len()
        );
        Ok(())
    }

    // =========================================
    // 외부 트리거 액션 — 글로벌(InputContext 비보유) 진입점
    // =========================================

    /// 외부 단축키 도구(KDE System Settings, Hyprland config, Sway, AHK 등)가 호출하는
    /// **`InputContext` 비보유** 트리거. CLI wrapper(`unim-cli trigger <action>`)도 동일 경로 사용.
    ///
    /// `InputContextHandler::trigger_action`은 GNOME extension처럼 자체 `InputContext`를 가진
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
    /// `org.atit.unim.InputContext` 인터페이스로 `InputMethod` path에서 수동 발행한다.
    /// (별도 InputMethod-level signal을 추가하면 zbus `#[proxy]` 매크로 충돌 발생.)
    pub(super) async fn trigger_action(&self, action: &str) -> zbus::fdo::Result<()> {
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
                    .map_err(|e| zbus::fdo::Error::Failed(format!("Invalid path: {e}")))?;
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
    /// 1. 워커에 `SetEmojiCategory { idx }` 보내 마지막 포커스 컨텍스트의 `popup_state`
    ///    (`PopupKind::Emoji`) 의 `cat_index/items` 를 갱신.
    /// 2. 워커가 갱신된 payload (`target_cat_id`, items, `top_row`, recent, categories)
    ///    를 응답으로 돌려주면 `ShowEmojiPopupV2` 시그널을 `last_active_input_context_path`
    ///    경로로 재발행하여 모든 V2 구독자(GTK4 GUI, GNOME extension, XIM, Wayland)가
    ///    동일하게 카테고리 전환에 반응하도록 한다.
    ///
    /// emoji popup 이 활성화되지 않았거나 idx 가 범위 밖이면 워커가 `None` 을 반환하여
    /// 시그널 발행을 생략한다 (호환성: RPC 자체는 실패하지 않는다).
    #[allow(clippy::many_single_char_names, reason = "좌표·크기(x·y·w·h)와 짧은 수식 변수는 관례 이름이 더 읽기 쉽다")]
    async fn set_emoji_category(&self, idx: u32) -> zbus::fdo::Result<()> {
        let Some((payload, render)) = self.request_emoji_category(idx).await else {
            return Ok(());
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
            self.reemit_emoji_render(&path, idx, &rs).await;
        }

        Ok(())
    }

    /// 글로벌 이모지 커밋 — **internal-only** (popup-service forward 전용).
    /// 외부 frontend 는 popup-service `org.atit.unim.Popup::CommitEmoji` 호출.
    ///
    /// GNOME extension은 자체 `InputContext`를 가지나, `GTK4_IM_MODULE=unim` 환경에서는
    /// extension의 context로 commit하면 `GTK4_IM` 모듈을 우회하여 사용자 앱에 도달하지 못한다.
    /// 본 메서드는 마지막으로 포커스를 받은 **실제 입력 컨텍스트 path**(`last_active_input_context_path`)로
    /// `CommitText` / `HidePopup` 시그널을 redirect하여 `GTK4_IM·Qt·XIM` 모듈이 받아 사용자 앱에
    /// 그대로 commit되게 한다. emoji MRU 즐겨찾기 갱신도 함께 수행.
    ///
    /// `last_active_input_context_path`가 비어있거나 path가 더이상 유효하지 않으면 경고 로그만
    /// 남기고 `Ok(())` 반환 — 호환성을 위해 실패하지 않는다.
    pub(super) async fn commit_emoji(&self, emoji: &str) -> zbus::fdo::Result<()> {
        if emoji.is_empty() {
            return Ok(());
        }
        // MRU 최근 사용 갱신 (~/.config/unim/emoji-recent.json).
        let _ = unim::emoji::touch_recent(emoji);

        let Some(target_path_str) = self.last_active_input_context_path.lock().unwrap().clone() else {
            unim_log!(
                "DBUS",
                "[DBus] CommitEmoji(global): last_active 없음 — MRU 만 갱신, popup state cleanup skip"
            );
            return Ok(());
        };

        // last_active path → context_id 추출 (e.g., "/org/atit/unim/InputContext_5" → 5).
        // 추출 실패해도 cleanup 은 popup-owner 라우팅으로 fallback.
        let caller_id = context_id_from_path(&target_path_str).unwrap_or(0);

        self.close_emoji_popup(caller_id).await;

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
            Ok(()) => unim_log!(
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

        let Some((target_id, flushed, text)) =
            self.prepare_external_commit(context_id, text, source).await
        else {
            return Ok(false);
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

        if !self.emit_external_commit(&path, &flushed, &text).await {
            return Ok(false);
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
