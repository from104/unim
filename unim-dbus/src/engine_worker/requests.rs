//! 컨텍스트·설정·사전 요청 처리

use tokio::sync::oneshot;
use crate::service::{
    DeferOutcome, EngineRequest,
    ExternalCommitPrep,
};
use unim::auto_typefix::BackspaceStep;
use unim::config::ContentPurpose;
use unim::input_engine::DeferTrigger;
use unim::notify::NotifyEvent;
use unim::unim_log;
use super::{Worker, client_tag_from_frontend, external_commit_blocked, new_daemon_engine, reset_engine_and_capture_commit};
use super::clock::mono_ms;
use super::focus::{apply_content_type, handle_focus_in, voice_interrupt_on_focus_in, voice_interrupt_on_focus_out};
use super::hanja_pull::{apply_surrounding_text, defer_due, defer_poll, popup_open};
use super::atf_undo::survives_reset;
use super::snippet_host::{apply_snippet_host, set_ibus_surrounding_context};
use super::word_gate::{WordGateVerdict, apply_word_gate, context_desired_word_mode, context_word_gate_verdict, extract_app_id, log_word_gate};

impl Worker {
    /// 컨텍스트를 만들고 없앤다.
    pub(super) fn on_context_life(&mut self, request: EngineRequest) {
        match request {
            EngineRequest::CreateContext {
                id,
                window_id,
                response,
            } => {
                let mut engine = new_daemon_engine(&self.st.config, &window_id);

                // PerApp 모드에서는 앱별 저장된 모드 적용
                if self.st.config.engine.mode_sharing == unim::config::ModeSharingMode::PerApp {
                    let app_id = extract_app_id(&window_id);
                    if let Some(&saved_mode) = self.st.app_modes.get(app_id) {
                        engine.set_input_category(saved_mode);
                        unim_log!(
                            "ENGINE_WORKER",
                            "[Engine Worker] 앱별 모드 복원: app_id={}, mode={:?}",
                            app_id,
                            saved_mode
                        );
                    }
                }

                self.st.context_windows.insert(id, window_id);
                self.contexts.insert(id, engine);
                // word 모드 게이트: InputEngine::new 가 Word 면 accumulate 를 선주입하므로,
                // 컨텍스트별 게이트(터미널/XIM/Smart 앱판정·모아치기 강등)로 재판정한다.
                let verdict = context_word_gate_verdict(&self.st.config, &self.st.context_windows, id);
                log_word_gate(
                    "create",
                    id,
                    &self.st.context_windows,
                    self.st.config.engine.korean.commit_unit,
                    verdict,
                );
                if let Some(engine) = self.contexts.get_mut(&id) {
                    apply_word_gate(engine, matches!(verdict, Some(WordGateVerdict::Allowed)));
                }
                unim_log!("ENGINE_WORKER", "[Engine Worker] 컨텍스트 생성: id={}", id);
                let _ = response.send(());
            }
            EngineRequest::DestroyContext { id, response } => {
                // 컨텍스트 ID에 묶인 모든 per-context 상태를 함께 정리한다.
                // (이관 누락 시 context_id가 단조 증가하는 IBus Portal 경로에서 HashMap이 무제한 누적됨)
                self.st.finish_learning_in(id);
                let had_popup = self.contexts.remove(&id).is_some_and(|e| popup_open(&e));
                set_ibus_surrounding_context(id, false);
                self.st.context_windows.remove(&id);
                self.st.keystroke_buffers.remove(&id);
                self.st.undo_states.remove(&id);
                self.st.recent_corrections.remove(&id);
                self.st.last_key_presses.remove(&id);
                self.st.last_voice_presses.remove(&id);
                if let Some(line) = self.st.replace_verify.cancel(id) {
                    unim_log!("ENGINE_WORKER", "{}", line);
                }
                self.st.context_frontends.remove(&id);
                // 알림 게이트: 컨텍스트별 1회·비밀번호 칸 기록 정리 (규칙 4 맵은 여기서만 지운다).
                self.st.notify.gate.on_destroy(id);
                if self.st.last_focused_context_id == Some(id) {
                    self.st.last_focused_context_id = None;
                }
                self.st.focused_now.remove(&id);
                unim_log!(
                    "ENGINE_WORKER",
                    "[Engine Worker] 컨텍스트 파괴: id={}, popup={}",
                    id,
                    had_popup
                );
                let _ = response.send(had_popup);
            }
            _ => unreachable!("on_context_life: 다른 묶음의 요청"),
        }
    }

    /// `FocusOut`·`Reset`: 조합을 비우고 확정할 글을 돌려준다.
    pub(super) fn on_reset(&mut self, request: EngineRequest) {
        match request {
            EngineRequest::FocusOut {
                context_id,
                response,
            } => {
                if let Some(line) = self.st.replace_verify.cancel(context_id) {
                    unim_log!("ENGINE_WORKER", "{}", line);
                }
                let _ = self.st.finish_learning();
                // AutoTypeFix: 포커스 아웃 시 word_buffer, undo 상태, 재트리거 기록 초기화
                self.st.keystroke_buffers.remove(&context_id);
                self.st.undo_states.remove(&context_id);
                self.st.recent_corrections.remove(&context_id);
                // 실제로 포커스를 가졌던 컨텍스트의 이탈만 멈춤 후보다(짧은 유예 안에 같은 컨텍스트로
                // FocusIn 이 돌아오면 취소 — 창 재activate).
                if self.st.focused_now.remove(&context_id) {
                    let win = self.st.context_windows.get(&context_id).map_or("", String::as_str);
                    voice_interrupt_on_focus_out(&self.st.config, context_id, win);
                }
                // 알림 규칙 2(컨텍스트당 1회) 리셋 — 규칙 4(비밀번호 칸 기록)는 건드리지 않는다.
                self.st.notify.gate.on_focus_out(context_id);

                // PerApp / Context-local 모드이면 엔진 초기화 후에도 이전 모드를 유지.
                // Global 모드에서는 전역 default_category가 다시 적용되도록 preserve=false.
                let preserve_mode =
                    self.st.config.engine.mode_sharing != unim::config::ModeSharingMode::Global;
                // 재생성 후 재적용할 word 게이트 (engine 빌림 전에 산출 — 이중 빌림 회피).
                let desired_word =
                    context_desired_word_mode(&self.st.config, &self.st.context_windows, context_id);
                let window_id = self.st.context_windows
                    .get(&context_id)
                    .map_or("", String::as_str);
                let commit = self.contexts.get_mut(&context_id).and_then(|engine| {
                    reset_engine_and_capture_commit(
                        engine,
                        &self.st.config,
                        preserve_mode,
                        desired_word,
                        window_id,
                    )
                });
                unim_log!(
                    "ENGINE_WORKER",
                    "[Engine Worker] FocusOut: context_id={}, commit={}자",
                    context_id,
                    commit.as_ref().map_or(0, |c| c.chars().count())
                );
                let _ = response.send(commit);
            }
            EngineRequest::Reset {
                context_id,
                response,
            } => {
                // Reset은 사용자가 명시적으로 요청한 리셋 — 현재 입력 모드는 항상 유지.
                // 재생성 후 word 게이트 재적용(마우스 클릭 유발 GTK im reset 등에서 터미널/XIM/
                // 모아치기 강등이 무력화되지 않도록 — engine 빌림 전에 desired 산출).
                let desired_word =
                    context_desired_word_mode(&self.st.config, &self.st.context_windows, context_id);
                let window_id = self.st.context_windows
                    .get(&context_id)
                    .map_or("", String::as_str);
                let commit = self.contexts.get_mut(&context_id).and_then(|engine| {
                    let commit =
                        reset_engine_and_capture_commit(engine, &self.st.config, true, desired_word, window_id);
                    // 클릭·Ctrl 조합도 Reset 으로 오므로 확정한 조합이 아직 커서 앞에 있는지 모른다.
                    engine.snippet_reset_after("");
                    commit
                });
                self.st.finish_learning_on_reset();
                if let Some(undo) = self.st.undo_states.get_mut(&context_id)
                    && !survives_reset(undo, commit.as_deref().unwrap_or_default())
                {
                    self.st.undo_states.remove(&context_id);
                }
                if let Some(buf) = self.st.keystroke_buffers.get_mut(&context_id) {
                    buf.note_reset(commit.as_ref().is_some_and(|c| !c.is_empty()));
                }
                let _ = response.send(commit);
            }
            _ => unreachable!("on_reset: 다른 묶음의 요청"),
        }
    }

    /// 프런트가 알려 주는 입력 칸·능력 정보.
    pub(super) fn on_client_info(&mut self, request: EngineRequest) {
        match request {
            EngineRequest::ReportCursorRect { .. } => {
                // 커서 위치는 service.rs의 InputContextHandler에서 직접 처리
                // 엔진 워커는 무시
            }
            EngineRequest::SetContentType {
                context_id,
                purpose,
            } => {
                let prev = self.contexts.get(&context_id).map(unim::input_engine::InputEngine::content_purpose);
                apply_content_type(
                    &mut self.contexts,
                    &mut self.st.keystroke_buffers,
                    &mut self.st.undo_states,
                    &mut self.st.recent_corrections,
                    context_id,
                    purpose,
                );
                let new = self.contexts.get(&context_id).map(unim::input_engine::InputEngine::content_purpose);
                if new.is_some_and(|p| p.should_block_hangul()) {
                    self.st.finish_learning_in(context_id);
                }
                if self.st.last_focused_context_id == Some(context_id) {
                    self.st.notify.on_content_type(&self.st.config, context_id, prev, new);
                } else {
                    self.st.notify.on_content_type_unfocused(context_id, prev, new);
                }
            }
            EngineRequest::SetContentTypeWithReply {
                context_id,
                purpose,
                response,
            } => {
                let prev = self.contexts.get(&context_id).map(unim::input_engine::InputEngine::content_purpose);
                let popup_closed = apply_content_type(
                    &mut self.contexts,
                    &mut self.st.keystroke_buffers,
                    &mut self.st.undo_states,
                    &mut self.st.recent_corrections,
                    context_id,
                    purpose,
                );
                let _ = response.send(popup_closed);
                let new = self.contexts.get(&context_id).map(unim::input_engine::InputEngine::content_purpose);
                if new.is_some_and(|p| p.should_block_hangul()) {
                    self.st.finish_learning_in(context_id);
                }
                if self.st.last_focused_context_id == Some(context_id) {
                    self.st.notify.on_content_type(&self.st.config, context_id, prev, new);
                } else {
                    self.st.notify.on_content_type_unfocused(context_id, prev, new);
                }
            }
            EngineRequest::NoteFrontend { context_id, name } => {
                if let Some(engine) = self.contexts.get_mut(&context_id) {
                    // IBus 호환 컨텍스트는 생성 시 "ibus" 로 확정 — 덮어쓰지 않는다.
                    if engine.client_tag() != "ibus" {
                        engine.set_client_tag(client_tag_from_frontend(&name));
                    }
                }
                self.st.context_frontends.insert(context_id, name);
            }
            EngineRequest::SetIbusSurroundingCap { context_id, capable } => {
                let wid = self.st.context_windows.get(&context_id).cloned().unwrap_or_default();
                if wid.starts_with("ibus-") {
                    set_ibus_surrounding_context(context_id, capable);
                    if let Some(engine) = self.contexts.get_mut(&context_id) {
                        apply_snippet_host(engine, &self.st.config, &wid);
                    }
                }
            }
            EngineRequest::SetClientCapabilities { context_id, caps } => {
                if let Some(engine) = self.contexts.get_mut(&context_id) {
                    engine.set_surrounding_word_caps(caps);
                }
                unim_log!(
                    "ENGINE_WORKER",
                    "[Engine Worker] SetClientCapabilities: context_id={}, caps=0x{:x}",
                    context_id,
                    caps
                );
            }
            _ => unreachable!("on_client_info: 다른 묶음의 요청"),
        }
    }

    /// 엔진을 거치지 않은 키·클릭 뒤에 오타 교정 버퍼를 문서에 맞춘다. 두면 이미 지운 글자까지 세어 교정이 앞 글을 지운다.
    fn note_unseen_event(&mut self, context_id: u32, kind: u32, keyval: u32, state: u32) {
        const KEYSYM_BACKSPACE: u32 = 0xff08;
        const KEYSYM_MODIFIERS: std::ops::RangeInclusive<u32> = 0xffe1..=0xffee;
        const SHIFT_MASK: u32 = 1;
        const COMMAND_MASK: u32 = (1 << 2) | (1 << 3) | (1 << 6);
        let plain_backspace = kind == unim::input_engine::SURROUNDING_HINT_KEY
            && keyval == KEYSYM_BACKSPACE
            && state & (COMMAND_MASK | SHIFT_MASK) == 0;
        // 앱이 한 글자를 지웠다. 되돌릴 차례의 Backspace 는 프런트가 데몬에 보냈어야 한다.
        if let Some(undo) = self.st.undo_states.get_mut(&context_id)
            && !(plain_backspace && undo.press_backspace("", false) == BackspaceStep::Erase)
        {
            self.st.undo_states.remove(&context_id);
        }
        let modifier_only = kind == unim::input_engine::SURROUNDING_HINT_KEY && KEYSYM_MODIFIERS.contains(&keyval);
        let goes_on = modifier_only
            || plain_backspace
                && self.st.learning.as_mut().is_some_and(|(id, word)| {
                    *id == context_id && word.note_key(unim::keycode::KeyCode::Backspace, unim::keycode::ModifierState::default())
                });
        if !goes_on {
            let _ = self.st.finish_learning();
        }
        let Some(buf) = self.st.keystroke_buffers.get_mut(&context_id) else {
            return;
        };
        if kind != unim::input_engine::SURROUNDING_HINT_KEY {
            buf.forget();
        } else if keyval == KEYSYM_BACKSPACE && state & COMMAND_MASK == 0 {
            if let Some(engine) = self.contexts.get(&context_id) {
                unim::auto_typefix::note_other_key(
                    buf,
                    &self.st.config,
                    unim::keycode::KeyCode::Backspace,
                    unim::keycode::ModifierState::default(),
                    engine.input_category(),
                    engine.preedit_str(),
                );
            }
        } else if !KEYSYM_MODIFIERS.contains(&keyval) {
            buf.forget();
        }
    }

    /// 커서 주변 글과 그에 걸린 보류 판정.
    pub(super) fn on_surrounding(&mut self, request: EngineRequest) {
        match request {
            EngineRequest::SurroundingHint {
                context_id,
                kind,
                keyval,
                state,
            } => {
                // 프런트가 앱에 바로 넘긴 키·앱 안 클릭 뒤에는 커서 앞이 교정한 글이라는 보장이 없다.
                if matches!(
                    kind,
                    unim::input_engine::SURROUNDING_HINT_KEY
                        | unim::input_engine::SURROUNDING_HINT_POINTER_PLAIN
                        | unim::input_engine::SURROUNDING_HINT_POINTER_SELECT
                        | unim::input_engine::SURROUNDING_HINT_POINTER_APP
                ) {
                    self.note_unseen_event(context_id, kind, keyval, state);
                }
                // 로그는 엔진이 남긴다(키 이름만, 글자 평문 금지).
                if let Some(engine) = self.contexts.get_mut(&context_id) {
                    engine.set_now_ms(mono_ms());
                    engine.set_voice_active(crate::voice_client::is_active());
                    engine.surrounding_hint(kind, keyval, state);
                    // 프런트가 우회시킨 키(GNOME 의 Ctrl/Alt/Super 조합)·마우스 눌림 = 음성 멈춤.
                    if engine.take_voice_interrupt() {
                        unim_log!("ENGINE_WORKER", "[Engine Worker] 음성 입력 중 우회 키·마우스 힌트 → Voice.Cancel");
                        crate::voice_client::note_stop_requested();
                        crate::voice_client::call_detached_if_running("Cancel");
                    }
                    // GNOME 확장은 필드 포커스 아웃에 FocusOut 을 보내지만, 같은 창 안의
                    // 필드 포커스 인에는 FocusIn 대신 이 FIELD_FOCUS 힌트만 보낸다(창 FocusIn 은
                    // 창이 바뀔 때만). 여기서 다시 포커스로 표시하지 않으면 셸 패널·다른 칸을
                    // 다녀온 뒤 음성 입력 같은 외부 확정이 "포커스 빠짐"으로 거부된다.
                    if kind == unim::input_engine::SURROUNDING_HINT_FIELD_FOCUS {
                        self.st.focused_now.insert(context_id);
                        self.st.last_focused_context_id = Some(context_id);
                    }
                }
            }
            EngineRequest::SetSurroundingText {
                context_id,
                text,
                cursor_pos,
                anchor_pos,
            } => {
                apply_surrounding_text(
                    &mut self.contexts,
                    &mut self.st.replace_verify,
                    context_id,
                    text,
                    cursor_pos,
                    anchor_pos,
                );
            }
            EngineRequest::SetSurroundingTextDeferred {
                context_id,
                text,
                cursor_pos,
                anchor_pos,
                response,
            } => {
                apply_surrounding_text(
                    &mut self.contexts,
                    &mut self.st.replace_verify,
                    context_id,
                    text,
                    cursor_pos,
                    anchor_pos,
                );
                let outcome = self.contexts
                    .get_mut(&context_id)
                    .map_or(DeferOutcome::Idle, |e| defer_poll(e, DeferTrigger::Report));
                let _ = response.send(outcome);
            }
            EngineRequest::DeferDue {
                context_id,
                response,
            } => {
                let outcome = self.contexts.get_mut(&context_id).map_or(DeferOutcome::Idle, defer_due);
                let _ = response.send(outcome);
            }
            _ => unreachable!("on_surrounding: 다른 묶음의 요청"),
        }
    }

    /// 이미 친 글을 고치거나 동시치기를 마감한다.
    pub(super) fn on_text_edit(&mut self, request: EngineRequest) {
        match request {
            EngineRequest::GlobalTypeFix {
                direction,
                response,
            } => {
                let result = if let Some(ctx_id) = self.st.last_focused_context_id {
                    if let Some(engine) = self.contexts.get_mut(&ctx_id) {
                        unim_log!(
                            "ENGINE_WORKER",
                            "[Engine Worker] GlobalTypeFix: context_id={}, direction={}",
                            ctx_id,
                            direction
                        );
                        let r = engine.typefix_convert(direction);
                        if r.is_some() {
                            engine.mark_surrounding_stale(); // 교정이 문서를 바꿨다
                            engine.snippet_reset(); // 꼬리 밖에서 문서가 바뀌었다
                            self.st.undo_states.remove(&ctx_id);
                        }
                        r
                    } else {
                        None
                    }
                } else {
                    unim_log!(
                        "ENGINE_WORKER",
                        "[Engine Worker] GlobalTypeFix: 포커스된 컨텍스트 없음"
                    );
                    None
                };
                let _ = response.send(result);
            }
            EngineRequest::SmartBackspace {
                context_id,
                response,
            } => {
                let result = if let Some(engine) = self.contexts.get_mut(&context_id) {
                    let r = engine.smart_backspace();
                    if r.is_some() {
                        engine.snippet_reset(); // 확정된 글을 지웠다 — 꼬리와 어긋난다
                        self.st.undo_states.remove(&context_id);
                    }
                    r
                } else {
                    None
                };
                let _ = response.send(result);
            }
            EngineRequest::ChordIdleFlush {
                context_id,
                epoch,
                response,
            } => {
                // epoch 검증: 불일치 시 이미 reset/force_flush/layout-change 등으로
                // chord 가 폐기된 것이므로 무시한다.
                let payload = if let Some(engine) = self.contexts.get_mut(&context_id) {
                    if engine.chord_epoch_valid(epoch) {
                        unim_log!(
                            "ENGINE_WORKER",
                            "[Engine Worker] ChordIdleFlush: context_id={}, epoch={}",
                            context_id,
                            epoch
                        );
                        // idle 만료: preedit 유지 모드 (사용자 명세 v4 후속 결정).
                        // commit 은 비자모/composer 종결분만, preedit 은 진행 중 음절.
                        let flushed = engine.chord_idle_flush_pending();
                        // 글쇠 없이 확정된 글도 센다. 빠뜨리면 교정이 그만큼 덜 지운다.
                        if let Some(buf) = self.st.keystroke_buffers.get_mut(&context_id)
                            && !buf.is_empty()
                        {
                            buf.update_on_commit(flushed.0.as_deref().unwrap_or_default());
                            buf.update_on_preedit(&flushed.1);
                        }
                        if let Some(undo) = self.st.undo_states.get_mut(&context_id)
                            && !undo.note_text(flushed.0.as_deref().unwrap_or_default())
                        {
                            self.st.undo_states.remove(&context_id);
                        }
                        Some(flushed)
                    } else {
                        unim_log!(
                            "ENGINE_WORKER",
                            "[Engine Worker] ChordIdleFlush 무시: context_id={}, epoch={} (stale)",
                            context_id,
                            epoch
                        );
                        // stale: 선행 timer 가 이미 처리 후 후속 timer 발화 — 시그널 발사 skip.
                        None
                    }
                } else {
                    None
                };
                let _ = response.send(payload);
            }
            _ => unreachable!("on_text_edit: 다른 묶음의 요청"),
        }
    }

    /// 역방향 사용자 사전을 고치고 읽는다.
    pub(super) fn on_user_dict(&mut self, request: EngineRequest) {
        match request {
            EngineRequest::UserDictAdd {
                word,
                note,
                response,
            } => {
                let note_opt = if note.trim().is_empty() {
                    None
                } else {
                    Some(note)
                };
                let ok = self.st.user_dict.add(&word, note_opt);
                if ok {
                    if let Err(e) = self.st.user_dict.save_to_default_path() {
                        unim_log!(
                            "ENGINE_WORKER",
                            "[Engine Worker] user-dict 저장 실패: {}",
                            e
                        );
                    } else {
                        unim_log!(
                            "ENGINE_WORKER",
                            "[Engine Worker] user-dict 추가: {}자 (총 {}개)",
                            word.chars().count(),
                            self.st.user_dict.len()
                        );
                    }
                }
                let _ = response.send(ok);
            }
            EngineRequest::UserDictRemove { word, response } => {
                let ok = self.st.user_dict.remove_by_word(&word);
                if ok {
                    if let Err(e) = self.st.user_dict.save_to_default_path() {
                        unim_log!(
                            "ENGINE_WORKER",
                            "[Engine Worker] user-dict 저장 실패: {}",
                            e
                        );
                    } else {
                        unim_log!(
                            "ENGINE_WORKER",
                            "[Engine Worker] user-dict 제거: {}자 (총 {}개)",
                            word.chars().count(),
                            self.st.user_dict.len()
                        );
                    }
                }
                let _ = response.send(ok);
            }
            EngineRequest::UserDictList { response } => {
                let list: Vec<(String, String, u64)> = self.st.user_dict
                    .reverse_words
                    .iter()
                    .map(|e| {
                        (
                            e.word.clone(),
                            e.note.clone().unwrap_or_default(),
                            e.added_at,
                        )
                    })
                    .collect();
                let _ = response.send(list);
            }
            EngineRequest::UserDictUpdate {
                index,
                word,
                note,
                response,
            } => {
                let note_opt = if note.trim().is_empty() {
                    None
                } else {
                    Some(note)
                };
                let ok = self.st.user_dict.update_at(index as usize, &word, note_opt);
                if ok
                    && let Err(e) = self.st.user_dict.save_to_default_path() {
                        unim_log!(
                            "ENGINE_WORKER",
                            "[Engine Worker] user-dict 저장 실패: {}",
                            e
                        );
                    }
                let _ = response.send(ok);
            }
            EngineRequest::RegisterUserDictFromSelection { response } => {
                let _ = response.send(self.register_user_dict_from_selection());
            }
            _ => unreachable!("on_user_dict: 다른 묶음의 요청"),
        }
    }

    /// 마지막 포커스된 컨텍스트의 surrounding text에서 선택 영역을 추출하여
    /// 사용자 사전에 등록한다(`TypeFix` 와 같은 방식). 등록한 낱말을 돌려주고, 못 했으면 빈 문자열이다.
    fn register_user_dict_from_selection(&mut self) -> String {
        let Some(engine) = self
            .st
            .last_focused_context_id
            .and_then(|id| self.contexts.get(&id))
        else {
            return String::new();
        };
        let (text, cursor, anchor) = engine.surrounding_text();
        let (cursor, anchor) = (cursor as usize, anchor as usize);
        let chars: Vec<char> = text.chars().collect();
        // 보고된 위치가 글자 수를 넘으면(단위 불일치·악의적 호출) 등록하지 않는다.
        // 예전 코드는 end 만 잘라 chars[start..end] 가 panic(=abort)해 데몬이 죽었다.
        // 자르지 않고 거부하는 것은 selection_span 과 같은 규칙(HANJA_WORD_SPEC §2.4.1).
        if chars.is_empty() || cursor == anchor || cursor.max(anchor) > chars.len() {
            unim_log!(
                "ENGINE_WORKER",
                "[Engine Worker] user-dict 단축키: 선택 영역 없음"
            );
            return String::new();
        }
        let selection: String = chars[cursor.min(anchor)..cursor.max(anchor)].iter().collect();
        // 한글이면 영문으로 변환, 이미 알파벳이면 그대로
        let candidate = if selection.chars().all(|c| c.is_ascii_alphabetic()) {
            selection.clone()
        } else {
            unim::typefix::kor_to_eng(
                &selection,
                &self.st.config.engine.korean.layout,
                &self.st.config.engine.english.layout,
            )
        };
        let trimmed = candidate.trim();
        if trimmed.is_empty() || !trimmed.chars().all(|c| c.is_ascii_alphabetic()) {
            unim_log!(
                "ENGINE_WORKER",
                "[Engine Worker] user-dict 단축키: 변환 결과 비유효 {}자",
                candidate.chars().count()
            );
            return String::new();
        }
        if !self.st.user_dict.add(trimmed, None) {
            unim_log!(
                "ENGINE_WORKER",
                "[Engine Worker] user-dict 단축키 등록 실패(중복/비유효): {}자",
                trimmed.chars().count()
            );
            return String::new();
        }
        if let Err(e) = self.st.user_dict.save_to_default_path() {
            unim_log!(
                "ENGINE_WORKER",
                "[Engine Worker] user-dict 저장 실패: {}",
                e
            );
            return String::new();
        }
        unim_log!(
            "ENGINE_WORKER",
            "[Engine Worker] user-dict 단축키 등록: {}자 (원본: {}자)",
            trimmed.chars().count(),
            selection.chars().count()
        );
        trimmed.to_string()
    }

    pub(super) fn focus_in(&mut self, context_id: u32, window_id: &str, response: oneshot::Sender<bool>) {
        if let Some(line) = self.st.replace_verify.cancel(context_id) {
            unim_log!("ENGINE_WORKER", "{}", line);
        }
        // 이미 파괴된 컨텍스트에 늦게 온 FocusIn: 포커스 기록을 바꾸지 않는다 — 남은 id 는
        // 지울 사람이 없고, 마지막 포커스를 죽은 id 로 덮으면 글로벌 TypeFix 등이 멈춘다.
        if !self.contexts.contains_key(&context_id) {
            unim_log!(
                "ENGINE_WORKER",
                "[FocusIn] 없는 컨텍스트 {} — 무시",
                context_id
            );
            let _ = response.send(false);
            return;
        }
        // 마지막 포커스된 컨텍스트 추적 (글로벌 TypeFix용)
        let refocus = self.st.last_focused_context_id == Some(context_id);
        let prev_focus = self.st.last_focused_context_id
            .filter(|p| *p != context_id)
            .and_then(|p| self.contexts.get(&p).map(|e| (p, e.content_purpose())));
        self.st.last_focused_context_id = Some(context_id);
        self.st.focused_now.insert(context_id);
        voice_interrupt_on_focus_in(context_id, window_id);

        let _ = self.st.finish_learning();
        let is_korean = handle_focus_in(
            &mut self.contexts,
            &mut self.st.app_modes,
            &mut self.st.context_windows,
            &mut self.st.keystroke_buffers,
            &mut self.st.undo_states,
            &mut self.st.recent_corrections,
            &self.st.config,
            context_id,
            window_id,
        );
        // 다른 컨텍스트에서 옮겨 왔으면 비밀번호 진입/이탈 알림(같은 컨텍스트 재포커스는 전이 없음)
        if !refocus
            && let Some(new_purpose) =
                self.contexts.get(&context_id).map(unim::input_engine::InputEngine::content_purpose)
            {
                self.st.notify.on_focus_change(&self.st.config, prev_focus, context_id, new_purpose);
            }
        unim_log!(
            "ENGINE_WORKER",
            "[Engine Worker] FocusIn: context_id={}, window_id={}, is_korean={}",
            context_id,
            window_id,
            is_korean
        );
        let _ = response.send(is_korean);
    }

    /// 외부 입력원(음성)이 글을 넣기 전에 조합을 비운다.
    pub(super) fn prepare_external_commit(&mut self, context_id: u32, response: oneshot::Sender<ExternalCommitPrep>) {
        // 대상: 서비스가 기억한 last_active 가 지금 포커스 중이면 그것, 아니면 마지막으로
        // FocusIn 한 컨텍스트(아직 포커스 중일 때만). GTK4 는 포커스 없는 입력칸도
        // set_cursor_location → ReportCursorRect 를 보내 last_active 를 덮어쓴다(L3 실측).
        // 대체 대상은 네이티브 컨텍스트(NoteFrontend 를 보낸 것)만 — 경로를
        // `INPUT_CONTEXT_PATH_PREFIX` 로 다시 만들기 때문이다(IBus 호환 경로는 다르다).
        let context_id = if self.st.focused_now.contains(&context_id) {
            context_id
        } else {
            self.st.last_focused_context_id
                .filter(|id| self.st.focused_now.contains(id) && self.st.context_frontends.contains_key(id))
                .unwrap_or(context_id)
        };
        let desired_word =
            context_desired_word_mode(&self.st.config, &self.st.context_windows, context_id);
        let window_id = self.st.context_windows
            .get(&context_id)
            .map_or("", String::as_str);
        let prep = match self.contexts.get_mut(&context_id) {
            None => ExternalCommitPrep::NoContext,
            Some(_) if !self.st.focused_now.contains(&context_id) => ExternalCommitPrep::NotFocused,
            Some(engine) if external_commit_blocked(engine.content_purpose()) => {
                ExternalCommitPrep::Blocked
            }
            // Reset 과 같은 flush — 현재 입력 모드 유지, word 게이트 재적용.
            Some(engine) => {
                let before_cursor = engine.char_before_cursor();
                let flushed = reset_engine_and_capture_commit(
                    engine,
                    &self.st.config,
                    true,
                    desired_word,
                    window_id,
                );
                engine.snippet_reset(); // 받아쓴 글이 꼬리 밖으로 문서에 들어간다
                // 받아쓴 글이 문서에 들어간다 — surrounding 낡음 표시(대상③ 신선도).
                engine.note_surrounding_commit();
                // 글이 비어 있으면 서비스가 이 요청을 보내지 않는다(`commit_external_text`).
                // 위 flush(엔진 재생성)가 내린 "낱말 안 앞 글자 있음" 표시를 되살린다.
                engine.note_text_committed();
                let before = flushed.as_deref().and_then(|f| f.chars().last()).or(before_cursor);
                ExternalCommitPrep::Ready { context_id, flushed, before }
            }
        };
        if matches!(prep, ExternalCommitPrep::Ready { .. }) {
            // 음성 앞의 타이핑이 남긴 ATF 상태를 버린다 — 이어 친 글자의 교정이나
            // Ctrl+Z 되돌리기가 받아쓴 글을 건너 지우지 않게(SetContentType 비번 진입 선례).
            self.st.keystroke_buffers.remove(&context_id);
            self.st.undo_states.remove(&context_id);
            self.st.recent_corrections.remove(&context_id);
            self.st.finish_learning_in(context_id);
        }
        let _ = response.send(prep);
    }

    /// 모든 창의 한/영 상태를 한 번에 바꾼다(트레이·인디케이터).
    pub(super) fn set_global_mode(&mut self, is_korean: bool) {
        let category = if is_korean {
            unim::config::InputCategory::Korean
        } else {
            unim::config::InputCategory::English
        };

        // config의 기본 카테고리는 항상 업데이트 (새 컨텍스트 생성/리셋 시 적용)
        self.st.config.engine.default_category = category;

        // Global 모드에서만 모든 컨텍스트의 입력 카테고리 변경
        if self.st.config.engine.mode_sharing == unim::config::ModeSharingMode::Global {
            // 상태 파일은 컨텍스트마다가 아니라 한 번만 쓴다(`sync_input_category` 문서 참조).
            let mut changed = false;
            for engine in self.contexts.values_mut() {
                changed |= engine.sync_input_category(category);
            }
            if changed {
                let _ = unim::status::set_status(if is_korean {
                    unim::status::InputCategory::Korean
                } else {
                    unim::status::InputCategory::English
                });
            }
            unim_log!(
                "ENGINE_WORKER",
                "[Engine Worker] 전역 모드 변경: {:?}",
                category
            );
            // [비프 ②SetGlobalMode — Global 분기] 라이브 컨텍스트가 실제로 전환되는
            // 경로다(GNOME 확장 트레이 토글 indicator.js·unim-indicator 가 실사용).
            // 접근성 옵션(기본 false).
            if self.st.config.engine.toggle_announce_beep {
                crate::beep::announce_mode(is_korean);
            }
            // 상황 알림 mode_changed: 응답 채널·context_id 가 없는 단방향 요청이라
            // `context_id=0`(전역 표지)으로 만들되, 게이트(규칙 1·5)를 거친다.
            self.st.notify.dispatch(
                vec![NotifyEvent::mode_changed(0, is_korean)],
                ContentPurpose::Normal,
                &self.st.config,
            );
        } else {
            // [비프 ②SetGlobalMode — PerApp 분기 무음] PerApp 에서는 default_category
            // 만 갱신되고 현재 포커스 컨텍스트의 입력 모드는 불변이다. 여기서 비프를
            // 울리면 "현재 창의 모드가 바뀌었다"는 잘못된 신호를 주므로(상태 오보 방지)
            // 의도적으로 무음으로 둔다.
            unim_log!(
                "ENGINE_WORKER",
                "[Engine Worker] PerApp 모드 - 전역 동기화 생략"
            );
        }
    }
}
