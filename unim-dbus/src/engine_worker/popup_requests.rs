//! 한자·이모지·특수문자 팝업 요청 처리

use std::time::Instant;
use crate::service::{
    EmojiShowPayload, EngineRequest, PopupRenderPayload,
};
use unim::input_engine::{InputEngine, PageDirection};
use unim::popup::PopupKind;
use unim::unim_log;
use super::Worker;
use super::hanja_pull::{cancel_hanja_if_active, select_hanja_outcome, start_hanja_pull};
use super::rebuild::{build_render_state, resolve_popup_owner};

impl Worker {
    /// 한자 후보를 만들고 고른다.
    pub(super) fn on_hanja_select(&mut self, request: EngineRequest) {
        match request {
            EngineRequest::GetHanjaCandidates {
                context_id,
                response,
            } => {
                // 활성 영문 키맵의 top_row를 응답에 포함시켜 frontend의 9x9 컬럼 헤더가
                // 키맵 변경에 동기화되도록 한다 (특수문자 응답과 동일 source).
                let top_row =
                    unim::config::english_layout_top_row_labels(&self.st.config.engine.english.layout)
                        .to_string();
                let (resp, closed_popup) = if let Some(engine) = self.contexts.get_mut(&context_id) {
                    // 먼저 한자 변환을 시작하여 후보를 생성
                    let closed = start_hanja_pull(engine);
                    // Pull 방식 요청이므로 Push용 popup_pending_action 소비하여 제거
                    // (이후 ProcessKeyEvent에서 stale 시그널이 발행되지 않도록)
                    engine.take_popup_action();

                    let render_state = build_render_state(engine);
                    (
                        crate::service::HanjaCandidateResponse {
                            target: engine.get_hanja_target().to_string(),
                            candidates: engine.get_hanja_candidates(),
                            top_row,
                            render_state,
                        },
                        closed,
                    )
                } else {
                    (
                        crate::service::HanjaCandidateResponse {
                            target: String::new(),
                            candidates: Vec::new(),
                            top_row,
                            render_state: None,
                        },
                        false,
                    )
                };
                let _ = response.send((resp, closed_popup));
            }
            EngineRequest::SelectHanja {
                context_id,
                index,
                response,
            } => {
                // popup-owner 라우팅 (ToggleHanjaBookmark 와 동일 사유 — 마우스 클릭이
                // GNOME extension 자체 context 로 들어와도 popup 은 GTK4_IM 등 다른
                // context 에 살아있을 수 있다).
                let target_id = resolve_popup_owner(&self.contexts, context_id);
                let outcome = if let Some(engine) = self.contexts.get_mut(&target_id) {
                    let (outcome, replaced) = select_hanja_outcome(engine, index);
                    // 팝업 선택은 확정 글이 꼬리 밖으로 문서에 들어간다 — 상용구 꼬리를 비운다
                    // (선택이 실제로 일어났을 때만: 한자 모드가 아닌데 온 요청이 꼬리를 지우지 않게).
                    if !matches!(outcome, crate::service::SelectHanjaOutcome::None) {
                        engine.snippet_reset();
                    }
                    // 대상③ 마우스 확정 — 교체 검증 스냅샷(시그널은 popup-owner path 로 나간다).
                    if let crate::service::SelectHanjaOutcome::ReplaceSurrounding(rs) = &outcome {
                        let (st, sc, _) = engine.surrounding_text();
                        if let Some(line) = self.st.replace_verify.issue(
                            target_id,
                            self.st.context_frontends
                                .get(&target_id)
                                .map_or("", String::as_str),
                            st,
                            sc,
                            rs.delete_before,
                            rs.delete_after,
                            &rs.commit_text,
                            Instant::now(),
                        ) {
                            unim_log!("ENGINE_WORKER", "{}", line);
                        }
                    }
                    if replaced {
                        // 교체 채널 확정 후 ATF 키스트로크 버퍼는 문서와 어긋나므로 폐기(§4.1).
                        self.st.keystroke_buffers.remove(&target_id);
                    }
                    outcome
                } else {
                    crate::service::SelectHanjaOutcome::None
                };
                let _ = response.send(outcome);
            }
            _ => unreachable!("on_hanja_select: 다른 묶음의 요청"),
        }
    }

    /// 한자 팝업을 닫거나 즐겨찾기를 다룬다.
    pub(super) fn on_hanja_popup(&mut self, request: EngineRequest) {
        match request {
            EngineRequest::CancelHanja {
                context_id,
                response,
            } => {
                let target_id = resolve_popup_owner(&self.contexts, context_id);
                let target = match self.contexts.get_mut(&target_id) {
                    // cancel 전에 팝업 진입 당시 preedit 전체를 저장해 즉시 커밋할 수 있도록
                    // 반환한다(단어 모드·다음절 preedit 포함 — 종전 `get_hanja_target()` 은
                    // 앞 preedit 을 흘렸다). 대상②(선택 영역)는 "" — 커밋 없이 팝업만 닫는다.
                    // 한자 모드였으면 빈 문자열이라도 Some 으로 돌려 HidePopup 을 보장한다.
                    Some(engine) => {
                        let target = cancel_hanja_if_active(engine);
                        if target.is_some() {
                            engine.snippet_reset(); // 취소가 돌려주는 글이 꼬리 밖으로 문서에 들어간다
                        }
                        target
                    }
                    None => None,
                };
                let _ = response.send(target);
            }
            EngineRequest::GetHanjaBookmarkStates {
                context_id,
                response,
            } => {
                let target_id = resolve_popup_owner(&self.contexts, context_id);
                let states = self.contexts
                    .get(&target_id)
                    .map(unim::input_engine::InputEngine::hanja_bookmark_states).unwrap_or_default();
                let _ = response.send(states);
            }
            EngineRequest::ToggleHanjaBookmark {
                context_id,
                index,
                response,
            } => {
                // popup-owner 로 라우팅: 호출 context (예: GNOME extension 자체 context)
                // 에 popup 이 없을 수 있다. 그 경우 popup_state 가 활성인 다른 context 로
                // fallback 한다. 구독은 모든 context의 시그널을 글로벌로 받는데,
                // RPC 만 호출 context 로 가는 비대칭을 보정.
                let target_id = resolve_popup_owner(&self.contexts, context_id);
                let result = if let Some(engine) = self.contexts.get_mut(&target_id) {
                    let toggled = engine.toggle_hanja_bookmark(index);
                    // 토글이 자체 emit한 PopupAction(HanjaCandidatesReordered)을
                    // 함께 빼내 RPC 호출자가 시그널로 발행하도록 한다.
                    let action = engine.take_popup_action();
                    let render = build_render_state(engine);
                    toggled.map(|(idx, b, _was)| (idx, b, action, render))
                } else {
                    None
                };
                let _ = response.send(result);
            }
            _ => unreachable!("on_hanja_popup: 다른 묶음의 요청"),
        }
    }

    /// 팝업의 쪽 넘김·펼침·이모지 닫기.
    pub(super) fn on_popup(&mut self, request: EngineRequest) {
        match request {
            EngineRequest::PopupChangePage {
                context_id,
                direction,
                response,
            } => {
                // popup-owner 로 라우팅 (ToggleHanjaBookmark 와 동일 사유).
                let target_id = resolve_popup_owner(&self.contexts, context_id);
                let payload: Option<PopupRenderPayload> =
                    if let Some(engine) = self.contexts.get_mut(&target_id) {
                        // direction <= 0: Prev, > 0: Next.
                        let dir = if direction <= 0 {
                            PageDirection::Prev
                        } else {
                            PageDirection::Next
                        };
                        let changed = engine.popup_change_page(dir).is_some();
                        // popup_change_page 가 PageJump 액션을 pending 에 넣어둠 — 여기서 비워준다
                        // (시그널로는 PopupNavigate 만 발행하므로 PageJump 는 폐기).
                        let _ = engine.take_popup_action();
                        if changed {
                            build_render_state(engine)
                        } else {
                            None
                        }
                    } else {
                        None
                    };
                let _ = response.send(payload);
            }
            EngineRequest::TogglePopupExpand {
                context_id,
                response,
            } => {
                // popup-owner 로 라우팅 (PopupChangePage 와 동일 사유).
                // GNOME extension·gui-gtk 에서 마우스로 ⊞/⊟ 아이콘 클릭 시 호출 —
                // popup_state 가 Hanja 면 toggle_hanja_expanded() 적용 후 갱신된
                // view_model 을 반환.
                let target_id = resolve_popup_owner(&self.contexts, context_id);
                let payload: Option<PopupRenderPayload> =
                    if let Some(engine) = self.contexts.get_mut(&target_id) {
                        let toggled = if let Some(state) = engine.popup_state_mut() {
                            if state.kind() == unim::popup::PopupKind::Hanja {
                                state.toggle_hanja_expanded();
                                true
                            } else {
                                false
                            }
                        } else {
                            false
                        };
                        if toggled {
                            build_render_state(engine)
                        } else {
                            None
                        }
                    } else {
                        None
                    };
                let _ = response.send(payload);
            }
            EngineRequest::CancelEmojiPopup {
                context_id,
                committed,
                response,
            } => {
                // popup-owner 로 라우팅 — popup_state 가 살아있는 context 를 찾아
                // cancel_emoji_popup() 호출. 키보드 엔터 경로 (popup_dispatch 의
                // commit_at_index) 와 동일한 cleanup 을 마우스 클릭 commit 에서도
                // 보장 — popup_state 잔재 race 차단.
                let target_id = resolve_popup_owner(&self.contexts, context_id);
                let cleaned = if let Some(engine) = self.contexts.get_mut(&target_id) {
                    if engine.popup_state().is_some() {
                        engine.cancel_emoji_popup();
                        if committed {
                            engine.note_surrounding_commit(); // 이모지가 문서에 들어갔다
                            engine.note_text_committed(); // 낱말 안 앞 글자
                        }
                        Some(target_id)
                    } else {
                        None
                    }
                } else {
                    None
                };
                let _ = response.send(cleaned);
            }
            EngineRequest::SetEmojiCategory { idx, response } => {
                let payload = self.emoji_category_payload(idx);
                // PopupRenderPayload 도 함께 만들어 ShowEmojiPopupV2 와 함께 발행되도록
                // 한다. 갱신된 popup_state 가 SoT 라 popup-owner engine 에서 build_render_state
                // 호출. payload(None) 인 경우 render 도 None — service.rs 측 skip.
                let render: Option<PopupRenderPayload> = if payload.is_some() {
                    self.emoji_popup_owner()
                        .and_then(|id| self.contexts.get(&id))
                        .and_then(build_render_state)
                } else {
                    None
                };
                let _ = response.send(payload.map(|p| (p, render)));
            }
            _ => unreachable!("on_popup: 다른 묶음의 요청"),
        }
    }

    /// 이모지 팝업이 떠 있는 컨텍스트 — 마지막 포커스가 우선이고, 아니면 아무거나.
    fn emoji_popup_owner(&self) -> Option<u32> {
        self.st
            .last_focused_context_id
            .filter(|id| self.contexts.get(id).is_some_and(InputEngine::is_emoji_popup_active))
            .or_else(|| {
                self.contexts
                    .iter()
                    .find(|(_, e)| e.is_emoji_popup_active())
                    .map(|(id, _)| *id)
            })
    }

    /// GNOME extension 등 GUI 의 마우스 클릭 탭 전환을 위해 emoji popup
    /// 활성 컨텍스트의 `popup_state(PopupKind::Emoji)` 의 `cat_index/items`
    /// 를 갱신하고 payload 를 응답한다.
    ///
    /// popup-owner 라우팅: extension 자체 IC 가 popup 을 표시하지만
    /// `last_focused_context_id` 는 다른 `frontend(GTK4_IM/Qt/XIM` 등) 의
    /// context 일 수 있다. 키보드 Tab 은 `ProcessKey` 가 호출 `context_id`
    /// 로 들어오지만 `SetEmojiCategory` 는 글로벌 RPC 라 `popup_state` 가
    /// 살아있는 context 를 직접 찾아야 한다.
    fn emoji_category_payload(&mut self, idx: u32) -> Option<EmojiShowPayload> {
        let ctx_id = self.emoji_popup_owner()?;
        let engine = self.contexts.get_mut(&ctx_id)?;
        // popup_state 가 emoji 인지 재확인 (방어)
        if !engine.is_emoji_popup_active() {
            unim_log!(
                "ENGINE_WORKER",
                "[Engine Worker] SetEmojiCategory(idx={}): emoji popup 비활성 — skip",
                idx
            );
            return None;
        }
        let idx_usize = idx as usize;
        // 카테고리 인덱스 범위 검증
        let cat_count = engine
            .popup_state()
            .map_or(0, |s| s.emoji_categories().len());
        if idx_usize >= cat_count {
            unim_log!(
                "ENGINE_WORKER",
                "[Engine Worker] SetEmojiCategory(idx={}): 범위 밖 (cats={}) — skip",
                idx,
                cat_count
            );
            return None;
        }
        // popup_state 갱신 (cat_index/items/페이지 리셋)
        engine.refresh_emoji_category_items(idx_usize);

        // 갱신된 popup_state 에서 ShowEmojiPopupV2 payload 추출
        let state = engine.popup_state()?;
        if state.kind() != PopupKind::Emoji {
            return None;
        }
        let cats: Vec<(String, String, String, u32)> = state
            .emoji_categories()
            .iter()
            .map(|c| {
                (
                    c.id.clone(),
                    c.label_ko.clone(),
                    c.label_en.clone(),
                    u32::try_from(c.total).unwrap_or(u32::MAX),
                )
            })
            .collect();
        let target_cat_id = cats
            .get(idx_usize)
            .map(|c| c.0.clone()).unwrap_or_default();
        let items: Vec<String> = state.emoji_items().to_vec();
        let recent: Vec<String> = state.emoji_recent().to_vec();
        let top_row = unim::config::english_layout_top_row_labels(
            &self.st.config.engine.english.layout,
        )
        .to_string();
        let home_row = unim::config::english_layout_home_row_labels(
            &self.st.config.engine.english.layout,
        )
        .to_string();
        unim_log!(
            "ENGINE_WORKER",
            "[Engine Worker] SetEmojiCategory(idx={}): cat='{}', items={}, cats={}, home={}자",
            idx,
            target_cat_id,
            items.len(),
            cats.len(),
            home_row.chars().count()
        );
        Some(EmojiShowPayload {
            target_cat_id,
            items,
            top_row,
            recent,
            categories: cats,
            home_row,
        })
    }

    /// 특수문자 후보를 만들고 고르고 닫는다.
    pub(super) fn on_special_char(&mut self, request: EngineRequest) {
        match request {
            EngineRequest::GetSpecialCharCandidates {
                context_id,
                response,
            } => {
                let top_row =
                    unim::config::english_layout_top_row_labels(&self.st.config.engine.english.layout)
                        .to_string();
                let resp = if let Some(engine) = self.contexts.get_mut(&context_id) {
                    // start_hanja_conversion이 이미 특수문자 fallback을 처리하므로
                    // 엔진의 특수문자 모드 상태를 확인
                    if engine.is_special_char_mode() {
                        let render_state = build_render_state(engine);
                        crate::service::SpecialCharResponse {
                            target: engine.get_special_char_target().to_string(),
                            characters: engine
                                .get_special_char_candidates()
                                .iter()
                                .map(std::string::ToString::to_string)
                                .collect(),
                            top_row,
                            render_state,
                        }
                    } else {
                        crate::service::SpecialCharResponse {
                            target: String::new(),
                            characters: Vec::new(),
                            top_row,
                            render_state: None,
                        }
                    }
                } else {
                    crate::service::SpecialCharResponse {
                        target: String::new(),
                        characters: Vec::new(),
                        top_row,
                        render_state: None,
                    }
                };
                let _ = response.send(resp);
            }
            EngineRequest::SelectSpecialChar {
                context_id,
                index,
                response,
            } => {
                let target_id = resolve_popup_owner(&self.contexts, context_id);
                let result = if let Some(engine) = self.contexts.get_mut(&target_id) {
                    let picked = engine.select_special_char(index).map(|c| c.to_string());
                    if picked.is_some() {
                        engine.snippet_reset(); // 선택한 글이 꼬리 밖으로 문서에 들어간다
                    }
                    picked
                } else {
                    None
                };
                let _ = response.send(result);
            }
            EngineRequest::CancelSpecialChar {
                context_id,
                response,
            } => {
                let target_id = resolve_popup_owner(&self.contexts, context_id);
                let target = if let Some(engine) = self.contexts
                    .get_mut(&target_id)
                    // 특수문자 모드가 아닐 때는 아무것도 건드리지 않는다. `cancel_special_char` 는
                    // 조합 중 글자까지 지우므로, 포커스 이탈마다 이 요청을 먼저 보내는 Wayland
                    // 프런트엔드에서는 바로 뒤 FocusOut 이 확정할 글자가 사라졌다.
                    .filter(|e| e.is_special_char_mode())
                {
                    // cancel 전에 special_char_target(원래 초성)을 저장하여 즉시 커밋할 수 있도록 반환
                    let t = engine.get_special_char_target().to_string();
                    let result = if t.is_empty() { None } else { Some(t) };
                    engine.cancel_special_char();
                    engine.snippet_reset(); // 되돌려 주는 글이 꼬리 밖으로 문서에 들어간다
                    if result.is_some() {
                        engine.note_text_committed(); // 원문 재커밋 — 낱말 안 앞 글자
                    }
                    result
                } else {
                    None
                };
                let _ = response.send(target);
            }
            _ => unreachable!("on_special_char: 다른 묶음의 요청"),
        }
    }
}
