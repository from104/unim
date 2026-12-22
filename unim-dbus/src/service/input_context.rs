//! `InputContext` D-Bus 객체

// zbus `#[interface]` 가 시그널마다 만드는 함수·트레이트의 인자 수는 D-Bus 시그니처가 정한다.
// 트레이트는 impl 밖에 생겨 impl 에 붙인 allow 가 닿지 않으므로 파일 전체에 둔다.
#![allow(clippy::too_many_arguments)]

use std::sync::Arc;
use tokio::sync::{mpsc, oneshot};
use zbus::object_server::SignalEmitter;
use zbus::{interface, Connection};
use crate::context_registry::{self, ContextKind, ContextRegistry};
use unim::config::Config;
use unim::input_engine::PopupAction;
use unim::unim_log;
use super::defer_gate::DeferGate;
use super::input_method::InputMethodService;
use super::popup_trust::{POPUP_RELAY_METHODS, POPUP_SERVICE_BUS_NAME, trusted_popup_service_pid};
use super::types::{DeferOutcome, EmojiShowPayloadTuple, EngineRequest, SelectHanjaOutcome};

/// `InputContext` 인터페이스 구현을 위한 핸들러
///
/// 이 핸들러는 엔진을 직접 소유하지 않고, 채널을 통해 엔진 스레드와 통신합니다.
pub struct InputContextHandler {
    /// 컨텍스트 ID
    pub(super) id: u32,
    /// 프론트엔드 클라이언트 이름 (프론트엔드 종류 식별용)
    pub(super) client_name: String,
    /// 엔진 스레드로 요청을 보내는 채널
    pub(super) engine_tx: mpsc::Sender<EngineRequest>,
    /// `DBus` 연결 (시그널 발송용)
    pub(super) connection: Connection,
    /// 캐싱된 커서 위치 (x, y, width, height) — 본 컨텍스트 전용
    pub(super) cursor_rect: Arc<std::sync::Mutex<(i32, i32, i32, i32)>>,
    /// 판정 보류(R7~R10) 타이머 태스크 수 — 0 이 아니면 `SetSurroundingText` 를 응답을 받는 변형으로
    /// 보내 재판정한다(그 밖의 컨텍스트는 종전대로 응답 없이 보낸다). 태스크가 끝날 때 줄인다.
    pub(super) defer: Arc<DeferGate>,
    /// 본 컨텍스트의 `DBus` 객체 path (예: `/org/atit/unim/InputContext_15`).
    /// `focus_in`/`destroy` 시 글로벌 `last_active_input_context_path` 캐시를
    /// 갱신/무효화할 때 사용한다.
    pub(super) path: String,
    /// 전역 `cursor_rect` 캐시 (`InputMethodService::last_cursor_rect`와 동일 Arc).
    /// `report_cursor_rect`가 호출되면 본 컨텍스트뿐 아니라 전역 캐시도 갱신해
    /// InputMethod-level `trigger_action`이 fallback 좌표로 사용할 수 있게 한다.
    pub(super) last_cursor_rect: Arc<std::sync::Mutex<(i32, i32, i32, i32)>>,
    /// 전역 `last_active_input_context_path` 캐시 (`InputMethodService`와 동일 Arc).
    /// `focus_in` 시 frontend가 GNOME(extension 자체 컨텍스트)이 아니면 본 path를 저장.
    /// `destroy` 시 본 path가 캐시 값과 같으면 None으로 비워준다.
    pub(super) last_active_input_context_path: Arc<std::sync::Mutex<Option<String>>>,
    /// 컨텍스트 소유자 레지스트리 (`InputMethodService` 와 동일 핸들). `destroy` 가 제거한다.
    pub(super) contexts: ContextRegistry,
    /// 시험 전용 가상 시계 (`InputMethodService::with_test_clock`). 실서비스는 `None`.
    pub(super) test_clock: Option<Arc<crate::engine_worker::TestClock>>,
    /// 컨텍스트를 만든 연결의 unique name. 메서드 호출자 확인(`check_caller`)에 쓴다.
    /// p2p(시험) 연결은 sender 가 없어 `None` — 확인을 건너뛴다.
    pub(super) owner: Option<String>,
}

/// `client_name`으로부터 프론트엔드 종류를 식별
pub(super) fn detect_frontend_type(client_name: &str) -> &'static str {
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
/// 리스트를 그대로 담는다 (`popup_state` `cat_index=0` 의 동작과 일치).
///
/// 반환: `(target_cat_id, items, top_row, recent, categories, home_row)`.
pub(super) fn build_emoji_show_payload(english_layout: &str) -> EmojiShowPayloadTuple {
    let recent = unim::emoji::load_recent();
    let mut categories: Vec<(String, String, String, u32)> = Vec::with_capacity(9);
    categories.push((
        "Recent".to_string(),
        "최근 사용".to_string(),
        "Recent".to_string(),
        u32::try_from(recent.len()).unwrap_or(u32::MAX),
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
        let member = hdr.member().map_or("", |m| m.as_str());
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
}

// [직렬 디스패치] `spawn = false` 는 메서드마다 태스크를 새로 만들지 않고 받은 순서대로 처리하게 한다.
// (zbus 4.4 는 이 속성을 반대로 읽어 `spawn = true` 로 적었다.)
// 같은 연결에서 SetSurroundingText(응답 없이 보냄) → GetHanjaCandidates/ProcessKeyEvent 가
// 도착한 순서대로 엔진 채널에 들어가게 하려는 것이다(태스크가 갈라지면 순서가 뒤집혀
// 낡은 선택으로 한자 변환이 일어난다).
// 테스트(unim-dbus/tests/surrounding_order.rs)가 spawn_tasks_for_methods()==false 를 단언한다.
#[interface(name = "org.atit.unim.InputContext", spawn = false)]
impl InputContextHandler {
    /// 키 이벤트 처리
    /// 반환값: (consumed, preedit, commit)
    async fn process_key_event(
        &self,
        #[zbus(header)] caller_hdr: zbus::message::Header<'_>,
        #[zbus(signal_emitter)] signal_ctx: SignalEmitter<'_>,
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

        let mut response = response_rx
            .await
            .map_err(|_| zbus::fdo::Error::Failed("Engine response failed".to_string()))?;

        let preedit = response.preedit.take().unwrap_or_default();
        let commit = response.commit.take().unwrap_or_default();

        // 모드 변경 시그널 발송
        if let Some(is_korean) = response.mode_changed {
            unim_log!("DBUS", "[DBus] 모드 변경 감지: is_korean={}", is_korean);
            let im_signal_ctx =
                zbus::object_server::SignalEmitter::new(&self.connection, crate::INPUT_METHOD_PATH).map_err(
                    |e| zbus::fdo::Error::Failed(format!("Signal context error: {e}")),
                )?;
            InputMethodService::global_mode_changed(&im_signal_ctx, is_korean)
                .await
                .ok();
        }

        // 팝업 시그널 자동 발행 + PopupRender (Phase B 통합 SoT). 판정 보류의 재판정 결과도 같은 경로를 쓴다.
        Self::emit_popup_response(
            &signal_ctx,
            &self.cursor_rect,
            response.popup_action.as_ref(),
            response.render_state.as_ref(),
        )
        .await;

        Self::emit_replacements(&signal_ctx, &response).await;
        self.emit_atf_toggled(&response).await?;
        if let Some((epoch, window_ms)) = response.chord_pending {
            self.arm_chord_idle_flush(epoch, window_ms);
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

    /// 포커스 획득 - 현재 컨텍스트의 모드를 시그널로 발송 (`window_id`: 창 식별자)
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
            let signal_ctx = zbus::object_server::SignalEmitter::new(&self.connection, crate::INPUT_METHOD_PATH)
                .map_err(|e| {
                zbus::fdo::Error::Failed(format!("Signal context error: {e}"))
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
        #[zbus(signal_emitter)] signal_ctx: SignalEmitter<'_>,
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
        #[zbus(signal_emitter)] signal_ctx: SignalEmitter<'_>,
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
    /// `last_active` 캐시 무효화, `object_server` 에서 핸들러 제거(라우팅 테이블·시그널 구독 누적 방지).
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
    pub(super) async fn update_preedit_text(
        signal_ctx: &SignalEmitter<'_>,
        text: &str,
        cursor_pos: u32,
        visible: bool,
    ) -> zbus::Result<()>;

    /// 텍스트 커밋 시그널
    #[zbus(signal)]
    pub(super) async fn commit_text(signal_ctx: &SignalEmitter<'_>, text: &str) -> zbus::Result<()>;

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
    pub(super) async fn show_hanja_popup(
        signal_ctx: &SignalEmitter<'_>,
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
    pub(super) async fn show_special_popup(
        signal_ctx: &SignalEmitter<'_>,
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
    /// - `target_cat_id`: 시작 카테고리 id ("Recent" / "`SmileysPeople`" / ... / "Flags").
    /// - `items`: 시작 카테고리의 emoji 풀 (전체).
    /// - `top_row`: 활성 영문 키맵 상단 9 문자.
    /// - `recent`: 'Recent' 탭 캐시 (MRU 81개).
    /// - `categories`: 좌측 9 탭 메타 — `(id, ko, en, count)` 튜플 9개 (Recent + 8).
    #[zbus(signal)]
    pub(super) async fn show_emoji_popup_v2(
        signal_ctx: &SignalEmitter<'_>,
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
    pub(super) async fn hide_popup(signal_ctx: &SignalEmitter<'_>) -> zbus::Result<()>;

    /// 팝업 네비게이션 시그널 (페이지/선택 변경)
    #[zbus(signal)]
    pub(super) async fn popup_navigate(
        signal_ctx: &SignalEmitter<'_>,
        page: i32,
        total_pages: i32,
        selected: i32,
        rows: i32,
        cols: i32,
        sel_row: i32,
        sel_col: i32,
    ) -> zbus::Result<()>;

    /// 팝업 렌더 시그널 — engine `PopupViewModel` 의 `DBus` 표현 (Phase B 통합 `SoT`).
    ///
    /// popup 활성 시 매 상태 변화마다 발행. frontend (GNOME / gui-gtk) 는 본 시그널만
    /// 구독하면 헤더·푸터·셀·탭·확장 아이콘 모두 즉시 렌더 가능 — 서식 문자열·visibility
    /// 조건이 daemon 측 `SoT`.
    ///
    /// 인자 묶음 (zbus 의 단일 시그널 인자 수 한계 회피용 그룹화):
    /// - `texts`: `(target, header_text, footer_text, expand_text)`.
    /// - `layout`: `(rows, cols, sel_row, sel_col, current_page, total_pages)` (u32 6개).
    /// - `flags`: `(show_footer, expand_visible)`.
    /// - `cells`: column-major 길이 `rows*cols`, 각 `(text, meaning, flags_bits)`.
    ///   `flags_bits` 비트는 [`popup_render_flags`] 참조 — `has_data/selected/col_hl/row_hl/bookmarked`.
    /// - `col_headers`/`row_headers`: `(text, is_active)`.
    /// - `tab_labels`: 이모지 좌측 탭 라벨 (단축키 prefix 포함).
    #[zbus(signal)]
    pub(super) async fn popup_render(
        signal_ctx: &SignalEmitter<'_>,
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
    pub(super) async fn hanja_bookmark_changed(
        signal_ctx: &SignalEmitter<'_>,
        index: u32,
        bookmarked: bool,
    ) -> zbus::Result<()>;

    /// 한자 후보 재정렬 시그널 (즐겨찾기 토글 시 즐겨찾기 우선 정렬 후 발행).
    ///
    /// frontend는 candidates+meanings+bookmarks를 그대로 받아 후보 리스트를
    /// 통째로 교체하고 (page, `sel_row`, `sel_col`)로 커서를 점프시킨다.
    /// `new_cursor`는 토글된 한자의 새 전체 인덱스(편의용).
    /// `was_bookmarked` 는 토글 직전 상태 — frontend 가 OFF→ON 인지 ON→OFF 인지
    /// 분기해 시각 신호(예: 별 해제 시 원위치 점프 flash)를 띄우는 용도.
    #[zbus(signal)]
    pub(super) async fn hanja_candidates_reordered(
        signal_ctx: &SignalEmitter<'_>,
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
    pub(super) async fn trigger_action(
        &self,
        #[zbus(header)] caller_hdr: zbus::message::Header<'_>,
        #[zbus(signal_emitter)] signal_ctx: SignalEmitter<'_>,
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
    /// — 재커밋 없음(비번 필드에 원문 재삽입 금지, `HANJA_WORD_SPEC` §2.8). 이것이 없으면
    /// 후보 창이 비번 필드 위에 다음 팝업 RPC 때까지 남는다. 프런트 호출 시그니처는 불변.
    async fn set_content_type(
        &self,
        #[zbus(header)] caller_hdr: zbus::message::Header<'_>,
        #[zbus(signal_emitter)] signal_ctx: SignalEmitter<'_>,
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
        #[zbus(signal_emitter)] signal_ctx: SignalEmitter<'_>,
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
            if sent
                && let Ok(DeferOutcome::Resolved(popup)) = rx.await {
                    Self::emit_deferred_popup(
                        &signal_ctx,
                        &self.cursor_rect,
                        popup.popup_action.as_ref(),
                        popup.render_state.as_ref(),
                        self.id,
                        "report",
                    )
                    .await;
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
    /// 보내지 않으면 0(종전 동작). 프런트는 `FocusIn` 직후마다 보낸다(멱등).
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
    /// `kind`: 1 KEY·2 `POINTER_PLAIN·3` `POINTER_SELECT·4` `PRIMARY_CHANGED·5` `SELECTION_UNKNOWN·6` `FIELD_FOCUS·7` `PRIMARY_EMPTY·8` `POINTER_APP`.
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
        #[zbus(signal_emitter)] signal_ctx: SignalEmitter<'_>,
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
            Self::delete_surrounding_text(&signal_ctx, -(i32::try_from(delete_chars).unwrap_or(i32::MAX)), delete_chars)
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

    /// `delete_surrounding_text` 시그널 (엔진 → 프론트엔드)
    #[zbus(signal)]
    async fn delete_surrounding_text(
        signal_ctx: &SignalEmitter<'_>,
        offset: i32,
        n_chars: u32,
    ) -> zbus::Result<()>;

    /// `AutoTypeFix` 교정 시그널 (엔진 → 프론트엔드)
    /// `delete_chars` 글자를 삭제 → `commit_text` 커밋 → `preedit_text`를 preedit으로 설정
    #[zbus(signal)]
    pub(super) async fn auto_typefix_apply(
        signal_ctx: &SignalEmitter<'_>,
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
    pub(super) async fn auto_typefix_apply_bytes(
        signal_ctx: &SignalEmitter<'_>,
        delete_bytes: u32,
        commit_text: &str,
        preedit_text: &str,
    ) -> zbus::Result<()>;

    /// 커서 주변 교체 시그널 (엔진 → 프론트엔드) — 대상③ 한자 확정(`HANJA_WORD_SPEC` §4.6).
    /// 커서 기준 앞 `delete_before`자·뒤 `delete_after`자(유니코드 코드포인트)를 지우고
    /// `commit_text` 를 커밋한다. GTK·Qt 프런트는 문서를 다시 조회해 해당 구간이
    /// `expect_text` 와 완전 일치할 때만 실행한다.
    #[zbus(signal)]
    pub(super) async fn replace_surrounding_text(
        signal_ctx: &SignalEmitter<'_>,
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
        #[zbus(signal_emitter)] signal_ctx: SignalEmitter<'_>,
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
        #[zbus(signal_emitter)] signal_ctx: SignalEmitter<'_>,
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
        Self::hanja_bookmark_changed(&signal_ctx, u32::try_from(idx).unwrap_or(u32::MAX), bookmarked)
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
                u32::try_from(new_cursor).unwrap_or(u32::MAX),
                i32::try_from(page).unwrap_or(i32::MAX),
                i32::try_from(sel_row).unwrap_or(i32::MAX),
                i32::try_from(sel_col).unwrap_or(i32::MAX),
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
        Ok((u32::try_from(idx).unwrap_or(u32::MAX), bookmarked))
    }

    /// 팝업 페이지 이동 (마우스 ◀/▶ 버튼 클릭용).
    ///
    /// `direction`: -1 또는 0 = 이전 페이지, +1 (그 외) = 다음 페이지.
    /// 첫/마지막 페이지에서 wrap-around 한다. cursor (`sel_row`, `sel_col`) 은
    /// 가능한 한 보존된다 (셀이 없으면 마지막 유효 위치로 보정).
    ///
    /// 한자/특수문자/이모지 모든 popup 종류에서 동작. popup 이 활성 아니거나
    /// `total_pages` <= 1 이면 no-op (시그널 미발행). 페이지가 바뀌면 기존
    /// `PopupNavigate` 시그널을 발행해 frontend 가 일괄 갱신하도록 한다.
    async fn popup_change_page(
        &self,
        #[zbus(header)] caller_hdr: zbus::message::Header<'_>,
        #[zbus(signal_emitter)] signal_ctx: SignalEmitter<'_>,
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
                i32::try_from(rs.current_page).unwrap_or(i32::MAX),
                i32::try_from(rs.total_pages).unwrap_or(i32::MAX),
                i32::try_from(rs.sel_row).unwrap_or(i32::MAX),
                i32::try_from(rs.rows).unwrap_or(i32::MAX),
                i32::try_from(rs.cols).unwrap_or(i32::MAX),
                i32::try_from(rs.sel_row).unwrap_or(i32::MAX),
                i32::try_from(rs.sel_col).unwrap_or(i32::MAX),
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
    /// 호출 context 가 popup-owner 와 다를 수 있으므로 `engine_worker` 가
    /// `resolve_popup_owner` 로 보정. 토글 후 변경된 layout (cols=1↔9) 을
    /// `PopupNavigate` 시그널로 발행해 frontend 가 그리드 재구성.
    /// 활성 한자 popup 이 없으면 no-op.
    async fn toggle_popup_expand(
        &self,
        #[zbus(header)] caller_hdr: zbus::message::Header<'_>,
        #[zbus(signal_emitter)] signal_ctx: SignalEmitter<'_>,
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
                i32::try_from(rs.current_page).unwrap_or(i32::MAX),
                i32::try_from(rs.total_pages).unwrap_or(i32::MAX),
                i32::try_from(rs.sel_row).unwrap_or(i32::MAX),
                i32::try_from(rs.rows).unwrap_or(i32::MAX),
                i32::try_from(rs.cols).unwrap_or(i32::MAX),
                i32::try_from(rs.sel_row).unwrap_or(i32::MAX),
                i32::try_from(rs.sel_col).unwrap_or(i32::MAX),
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
        #[zbus(signal_emitter)] signal_ctx: SignalEmitter<'_>,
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
    /// engine 의 `popup_state` 도 `CancelEmojiPopup` 로 비워 키보드 엔터 경로와 정합.
    pub(super) async fn commit_emoji(
        &self,
        #[zbus(header)] caller_hdr: zbus::message::Header<'_>,
        #[zbus(signal_emitter)] signal_ctx: SignalEmitter<'_>,
        emoji: &str,
    ) -> zbus::fdo::Result<()> {
        self.check_caller(&caller_hdr).await?;
        if !emoji.is_empty() {
            Self::commit_text(&signal_ctx, emoji).await.ok();
            let _ = unim::emoji::touch_recent(emoji);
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
