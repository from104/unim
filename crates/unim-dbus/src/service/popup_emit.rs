//! 팝업·교체 시그널 보내기

use std::sync::Arc;
use tokio::sync::oneshot;
use zbus::object_server::SignalEmitter;
use unim::input_engine::{AtfToggleKind, PopupAction};
use unim::unim_log;
use unim_popup_types::PopupRenderPayload;
use super::input_context::InputContextHandler;
use super::input_method::InputMethodService;
use super::types::{DeferOutcome, EngineRequest, EngineResponse, ReplaceSurrounding};

impl InputContextHandler {
    /// `CommitText` 와 `HidePopup` 시그널을 popup-owner path 로 redirect 발행.
    ///
    /// GNOME extension 자체 `InputContext` 에서 RPC (SelectHanja/CancelHanja/
    /// SelectSpecialChar/CancelSpecialChar) 가 들어와도, 실제 입력 대상은 다른
    /// frontend (`GTK4_IM` 등) 의 path 다. `last_active` path 가 popup-owner 와
    /// 일치한다는 가정하에 그 path 로 시그널을 발행해 사용자 앱에 commit 도달하게 한다.
    /// `last_active` 가 비어있으면 self.path 로 fallback (호출자 = popup-owner 인 단순
    /// 케이스 — 기존 동작 유지).
    ///
    /// `text` 가 비어있으면 `CommitText` 는 발행하지 않고 `HidePopup` 만 발행한다.
    pub(super) async fn redirect_commit_and_hide(&self, text: &str) {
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
    /// 를 보내 프런트가 앞의 확정 접두를 지우고 한자를 커밋하게 한다(`HANJA_WORD_SPEC` §4.1).
    /// `preedit_text` 가 "" 라 조합 음절도 함께 비워진다.
    pub(super) async fn redirect_replace_and_hide(&self, delete_chars: u32, text: &str) {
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
    /// 문서를 `expect` 와 대조한 뒤 교체하므로 순서는 교체 → 팝업 닫기(`HANJA_WORD_SPEC` §4.6).
    pub(super) async fn redirect_replace_surrounding_and_hide(&self, rs: &ReplaceSurrounding) {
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

    /// 팝업을 여는 시그널(한자·특수문자·이모지)을 낸다.
    async fn emit_popup_show(
        signal_ctx: &SignalEmitter<'_>,
        cursor_rect: &std::sync::Mutex<(i32, i32, i32, i32)>,
        popup: &PopupAction,
    ) {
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
            _ => unreachable!("emit_popup_show: 여는 동작이 아니다"),
        }
    }

    /// 떠 있는 팝업의 닫기·이동·즐겨찾기 변경 시그널을 낸다.
    async fn emit_popup_change(signal_ctx: &SignalEmitter<'_>, popup: &PopupAction) {
        // 시그널 인자는 i32 다.
        let signed = |v: usize| i32::try_from(v).unwrap_or(i32::MAX);
        match popup {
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
                    signed(*page),
                    signed(*total_pages),
                    signed(*selected),
                    signed(*rows),
                    signed(*cols),
                    signed(*sel_row),
                    signed(*sel_col),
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
                let row = u32::try_from(*index).unwrap_or(u32::MAX);
                Self::hanja_bookmark_changed(signal_ctx, row, *bookmarked).await.ok();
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
                    u32::try_from(*new_cursor).unwrap_or(u32::MAX),
                    signed(*page),
                    signed(*sel_row),
                    signed(*sel_col),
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
                unim_log!("DBUS", "[DBus] PageJump: page_index={} (process_key 경로 — no-op)", page_index);
            }
            _ => unreachable!("emit_popup_change: 여는 동작은 emit_popup_show 가 낸다"),
        }
    }

    /// 확정된 글 교체 시그널(ATF·상용구·한자 단어, 커서 주변 단어)을 낸다.
    pub(super) async fn emit_replacements(signal_ctx: &SignalEmitter<'_>, response: &EngineResponse) {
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
                // 순수 Wayland 상용구·오타 교정 교체: 바이트 수를 정확히 실은 전용 시그널(이중 발행 없음).
                Self::auto_typefix_apply_bytes(
                    signal_ctx,
                    delete_bytes,
                    commit_text,
                    preedit_text,
                )
                .await
                .ok();
            } else {
                Self::auto_typefix_apply(signal_ctx, *delete_chars, commit_text, preedit_text)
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
                signal_ctx,
                rs.delete_before,
                rs.delete_after,
                &rs.commit_text,
                &rs.expect_text,
            )
            .await
            .ok();
        }
    }

    /// ATF 토글 단축키로 바뀐 설정을 알린다.
    pub(super) async fn emit_atf_toggled(&self, response: &EngineResponse) -> zbus::fdo::Result<()> {
        // AutoTypeFix 토글 단축키: engine_worker 가 config 를 반전·persist 한 뒤 새 값을
        // 실어 보냈으면, GUI/GNOME 확장이 토글 상태를 즉시 반영하도록 config_changed 를
        // 방출한다. 이 시그널은 팩토리(InputMethodService) 인터페이스 소속이라 per-context
        // signal_ctx 로는 못 보낸다 — global_mode_changed 선례대로 INPUT_METHOD_PATH 에
        // 바인딩한 SignalEmitter 로 방출해 set_config 경로와 같은 오브젝트 경로로 도달시킨다.
        // 키명은 config_get/set 규약과 일치(auto_typefix[_forward|_reverse])시켜 리스너가
        // 별도 매핑 없이 인식한다.
        if let Some((kind, new_value)) = response.atf_toggled {
            let key = match kind {
                AtfToggleKind::Enabled => "auto_typefix",
                AtfToggleKind::Forward => "auto_typefix_forward",
                AtfToggleKind::Reverse => "auto_typefix_reverse",
                AtfToggleKind::Keypad => "keypad_enabled",
            };
            let value = new_value.to_string();
            unim_log!(
                "DBUS",
                "[DBus] AutoTypeFix 토글 단축키: {} = {}",
                key,
                value
            );
            let im_signal_ctx =
                zbus::object_server::SignalEmitter::new(&self.connection, crate::INPUT_METHOD_PATH).map_err(
                    |e| zbus::fdo::Error::Failed(format!("Signal context error: {e}")),
                )?;
            InputMethodService::config_changed(&im_signal_ctx, key, &value)
                .await
                .ok();
            // config_changed 는 (key,value) 구독자(인디케이터 등)용. GNOME 확장은
            // ConfigChangedJson(전체 config) 만 구독하므로 동반 방출해야 메뉴 체크가
            // 즉시 갱신된다(SetConfigJson 선례). 페이로드는 engine_worker 가 토글·persist
            // 직후 직렬화해 실어 보낸 전체 config JSON.
            if let Some(ref json) = response.atf_config_json {
                InputMethodService::config_changed_json(&im_signal_ctx, json)
                    .await
                    .ok();
            }
        }
        Ok(())
    }

    /// 모아치기 입력이 멈추면 `window_ms` 뒤 조합 버퍼를 비우도록 타이머를 건다.
    ///
    /// 만료 시 `ChordIdleFlush` 를 워커에 보낸다. 워커는 epoch 를 확인한 뒤 비우고 확정 글을
    /// 돌려주며, 시그널(`CommitText`·`UpdatePreeditText`)은 여기서 낸다.
    pub(super) fn arm_chord_idle_flush(&self, epoch: u64, window_ms: u16) {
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
                zbus::object_server::SignalEmitter::new(&connection_clone, path_clone.as_str())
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
                let cursor_pos = u32::try_from(preedit.chars().count()).unwrap_or(u32::MAX);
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

    /// 팝업 시그널 발행 — `ProcessKey` 응답과 판정 보류(R9) 재판정 결과가 함께 쓴다.
    ///
    /// `popup_action` 을 알맞은 시그널로, 이어서 `render_state` 를 `PopupRender` 로 내보낸다.
    /// 팝업 위치는 **발행 시점**의 `cursor_rect` 를 읽는다(보류 중 커서가 움직였을 수 있다).
    pub(super) async fn emit_popup_response(
        signal_ctx: &SignalEmitter<'_>,
        cursor_rect: &std::sync::Mutex<(i32, i32, i32, i32)>,
        popup_action: Option<&PopupAction>,
        render_state: Option<&PopupRenderPayload>,
    ) {
        // Push 방식: 인디케이터가 팝업 표시
        if let Some(popup) = popup_action {
            match popup {
                PopupAction::ShowHanja { .. }
                | PopupAction::ShowSpecial { .. }
                | PopupAction::ShowEmoji { .. } => {
                    Self::emit_popup_show(signal_ctx, cursor_rect, popup).await;
                }
                _ => Self::emit_popup_change(signal_ctx, popup).await,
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
    pub(super) fn arm_defer(&self, deadline_ms: u64) {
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
                        if let Ok(ctx) = zbus::object_server::SignalEmitter::new(&connection, path.as_str()) {
                            Self::emit_deferred_popup(
                                &ctx,
                                &cursor_rect,
                                popup.popup_action.as_ref(),
                                popup.render_state.as_ref(),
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
    pub(super) async fn emit_deferred_popup(
        signal_ctx: &SignalEmitter<'_>,
        cursor_rect: &std::sync::Mutex<(i32, i32, i32, i32)>,
        popup_action: Option<&PopupAction>,
        render_state: Option<&PopupRenderPayload>,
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

    /// `PopupRender` 시그널 발행 헬퍼 — engine `view_model` 페이로드를 unpack 하여 emit.
    /// frontend (GNOME / gui-gtk) 가 본 시그널로 헤더·푸터·셀·탭·확장 아이콘 모두 즉시 렌더.
    pub(super) async fn emit_popup_render(signal_ctx: &SignalEmitter<'_>, rs: &PopupRenderPayload) {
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
