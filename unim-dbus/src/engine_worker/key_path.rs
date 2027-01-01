//! 키 하나의 처리 순서

use std::ops::ControlFlow;
use std::time::{Duration, Instant};
use tokio::sync::oneshot;
use crate::service::EngineResponse;
use unim::auto_typefix::FixUndo;
use unim::input_engine::{AtfToggleKind, InputEngine};
use unim::keycode::{KeyCode, ModifierState};
use unim::notify::NotifyEvent;
use unim::input_engine::{HanjaReplacement, SnippetReplacement};
use unim::unim_log;
use super::{Worker, WorkerState, drain_commit};
use super::atf_undo::{atf_active_for_field, observe_rollback_event};
use super::clock::mono_ms;
use super::focus::app_modes_insert;
use super::key_repeat::{RepeatKeyKind, VOICE_REPEAT_INFER_WINDOW, infer_repeat_fallback, infer_repeat_within, should_suppress_repeat, voice_key_is_repeat};
use super::rebuild::build_render_state;
use super::snippet_host::{is_wayland_context, snippet_frame, spawn_snippet_register};
use super::word_gate::extract_app_id;

/// 키만 소비하고 조합은 건드리지 않은 응답(음성 토글 등)에 현재 preedit 을 에코한다.
///
/// `preedit: None` 은 `DBus` 계층에서 `""` 로 평탄화돼 XIM 같은 프런트가 '조합 종료' 로
/// 오해석한다 — 화면 preedit 을 지우고, 뒤이은 스팟 변화에 Reset 이 조합을 조기 확정한다
/// (키 반복 억제 응답과 같은 이유). 동일 문자열 에코는 프런트에서 무해하다.
/// 소비되지 않은 키(수식키 단독 등)는 그대로 둔다 — 프런트가 빈 응답을 '변화 없음' 으로 본다.
pub(super) fn echo_preedit_if_untouched(
    consumed: bool,
    preedit: Option<String>,
    commit: Option<String>,
    engine_preedit: &str,
) -> (Option<String>, Option<String>) {
    if consumed && preedit.is_none() && commit.is_none() && !engine_preedit.is_empty() {
        (Some(engine_preedit.to_string()), None)
    } else {
        (preedit, commit)
    }
}

/// 처리할 키 하나.
#[derive(Clone, Copy)]
pub(super) struct KeyInput {
    pub(super) context_id: u32,
    pub(super) keycode: u32,
    pub(super) state: u32,
    pub(super) key: KeyCode,
    pub(super) modifier: ModifierState,
    /// 비밀번호/PIN 필드 여부(런타임 AND-게이트) — `press_key` 는 `content_purpose`
    /// 를 바꾸지 않으므로 이 키 이벤트 동안 안정. 관찰·rollback·undo 세 지점을
    /// 이 값 하나로 차단해 비번 키스트로크가 버퍼·학습·로그에 닿지 않게 한다.
    pub(super) password_block: bool,
}

/// 키 하나를 처리하며 모아, 엔진을 놓은 뒤에 마저 처리할 일.
#[derive(Default)]
pub(super) struct KeyFollowup {
    /// Global 모드 변경 시 다른 context 들에 전파할 새 mode.
    pub(super) global_mode_propagate: Option<unim::config::InputCategory>,
    /// 한자 단어 교체 프레임 여부 — ATF Global 동기화 게이트에 쓴다(`HANJA_WORD_SPEC` §4.1 상호배제).
    pub(super) hanja_replaced: bool,
    /// 상용구 교체 프레임 여부 — 한자 교체와 마찬가지로 ATF 모드 전환이 아니므로
    /// Global 모드 동기화 게이트에서 뺀다.
    pub(super) snippet_replaced: bool,
    /// ATF 토글 단축키가 매칭한 대상 플래그. 반전·persist·통지는 키 처리가 끝난 뒤에 한다.
    pub(super) atf_toggle_pending: Option<AtfToggleKind>,
    /// 상황 알림: 이 요청에서 생긴 이벤트를 모아 응답 직후 `dispatch` 로 1회 심사한다
    /// (규칙 6 — 요청 단위 우선순위. `NOTIFY_SPEC` §3.2).
    pub(super) notify_events: Vec<NotifyEvent>,
}

/// 키를 엔진에 넣은 뒤 응답을 만들 때까지 고쳐 가는 값.
pub(super) struct KeyStep {
    pub(super) consumed: bool,
    pub(super) current_mode: unim::config::InputCategory,
    pub(super) mode_changed: Option<bool>,
    pub(super) preedit: Option<String>,
    pub(super) commit: Option<String>,
    /// 약어가 아직 완성되지 않았지만 등록된 약어의 앞부분이면 오타 교정을 미룬다
    /// (상용구가 우선). 이번 키 반영 뒤 상태로 본다.
    pub(super) snippet_blocks_atf: bool,
    /// 교체 채널로 나갈 (지울 글자 수, 확정문, preedit).
    pub(super) replacement: Option<(u32, String, String)>,
    /// 순수 Wayland 에서 교정이 지울 글의 UTF-8 바이트 수. 프런트는 글을 몰라 짐작하다 앞 글까지 지울 수 있다.
    pub(super) fix_bytes: Option<u32>,
    /// 순방향 교정처럼 마지막 음절을 엔진에 다시 넣었는가.
    pub(super) has_replay: bool,
}

impl Worker {
    /// 팝업 바이패스: 다른 context에 한자/특수문자 팝업이 활성이고
    /// 현재 context의 윈도우가 UNIM 자체 GUI 프로세스(인디케이터/설정/팝업 서비스)이면
    /// 키를 소비하지 않음 → 키가 팝업 윈도우로 전달되도록 한다.
    fn popup_bypass(&self, context_id: u32) -> bool {
        self.contexts.iter().any(|(&id, engine)| {
            id != context_id && (engine.is_hanja_mode() || engine.is_special_char_mode())
        }) && self.st.context_windows
            .get(&context_id)
            .is_some_and(|wid| {
                wid.starts_with("unim-indicator")
                    || wid.starts_with("unim-settings")
                    || wid.starts_with("unim-popup-service")
            })
    }

    /// 키 하나를 처리하고 응답한다.
    pub(super) fn process_key(
        &mut self,
        context_id: u32,
        keycode: u32,
        state: u32,
        response: oneshot::Sender<EngineResponse>,
    ) {
        if self.popup_bypass(context_id) {
            unim_log!(
                "ENGINE_WORKER",
                "[Engine Worker] ProcessKey 바이패스 (팝업 활성, UNIM GUI 윈도우): context_id={}",
                context_id
            );
            let _ = response.send(EngineResponse::default());
            return;
        }

        let mut follow = KeyFollowup::default();
        let mut resp = match self.contexts.get_mut(&context_id) {
            Some(engine) => {
                let input = KeyInput {
                    context_id,
                    keycode,
                    state,
                    // keycode를 KeyCode로 변환
                    key: KeyCode::from_evdev_keycode(u16::try_from(keycode).unwrap_or(u16::MAX)),
                    modifier: ModifierState::from_x11_mask(state),
                    password_block: engine.content_purpose().should_block_hangul(),
                };
                if !input.password_block {
                    crate::key_echo::note(keycode, state);
                }
                match self.st.press_key(engine, input, &mut follow) {
                    ControlFlow::Continue(resp) => resp,
                    ControlFlow::Break(early) => {
                        let _ = response.send(early);
                        return;
                    }
                }
            }
            None => EngineResponse::default(),
        };

        if let Some(kind) = follow.atf_toggle_pending {
            self.st.toggle_atf(context_id, kind, &mut resp, &mut follow.notify_events);
        }

        // AutoTypeFix 모드 전환 시 Global 동기화 (contexts borrow 해제 후)
        if resp.auto_typefix.is_some()
            && !follow.hanja_replaced
            && !follow.snippet_replaced
            && self.st.config.engine.mode_sharing == unim::config::ModeSharingMode::Global
        {
            let new_mode = self.st.config.engine.default_category;
            // 상태 파일은 위 ATF 모드 전환 블록의 자기 컨텍스트 set_input_category 가 이미 썼다(`sync_input_category` 문서 참조).
            for (&cid, eng) in &mut self.contexts {
                if cid != context_id {
                    eng.sync_input_category(new_mode);
                }
            }
        }

        let _ = response.send(resp);

        // 상황 알림: 응답을 먼저 돌려준 뒤 이 요청의 이벤트를 1회 심사·발송한다.
        // (try_send 라 키 경로를 막지 않는다 — 가득 차면 폐기.)
        if !follow.notify_events.is_empty() {
            let purpose = self.contexts
                .get(&context_id)
                .map(unim::input_engine::InputEngine::content_purpose).unwrap_or_default();
            self.st.notify.dispatch(follow.notify_events, purpose, &self.st.config);
        }

        // Global 모드에서 한/영 토글 발생 시 다른 활성 context 들에도 동일
        // 모드 즉시 적용 — 같은 앱 안 여러 윈도우 / 다른 앱 무관하게 모드
        // 일관성 보장 (Global 정책의 의도). 위 engine 빌림이 종료된 후 처리.
        if let Some(new_mode) = follow.global_mode_propagate {
            // 상태 파일은 토글한 자기 컨텍스트가 이미 썼다(`sync_input_category` 문서 참조).
            for (cid, eng) in &mut self.contexts {
                if *cid != context_id {
                    eng.sync_input_category(new_mode);
                }
            }
        }
    }
}

impl WorkerState {
    /// 음성 연산 장치·엔진·모델 설정이 바뀌었으면 떠 있는 음성 서비스를 내린다.
    pub(super) fn quit_voice_if_settings_changed(&mut self) {
        if self.config.engine.voice.backend != self.voice.backend {
            unim_log!(
                "ENGINE_WORKER",
                "[Engine Worker] 음성 연산 장치 {} → {} — 음성 서비스 종료 요청",
                self.voice.backend.as_str(),
                self.config.engine.voice.backend.as_str()
            );
            self.voice.backend = self.config.engine.voice.backend;
            crate::voice_client::call_detached_if_running("Quit");
        }
        if self.config.engine.voice.engine != self.voice.engine {
            unim_log!(
                "ENGINE_WORKER",
                "[Engine Worker] 음성 인식 엔진 {} → {} — 음성 서비스 종료 요청",
                self.voice.engine.as_str(),
                self.config.engine.voice.engine.as_str()
            );
            self.voice.engine = self.config.engine.voice.engine;
            crate::voice_client::call_detached_if_running("Quit");
        }
        if self.config.engine.voice.model != self.voice.model {
            unim_log!(
                "ENGINE_WORKER",
                "[Engine Worker] 음성 인식 모델 {} → {} — 음성 서비스 종료 요청",
                self.voice.model.as_str(),
                self.config.engine.voice.model.as_str()
            );
            self.voice.model = self.config.engine.voice.model.clone();
            crate::voice_client::call_detached_if_running("Quit");
        }
    }

    /// 음성 단축키 자동반복 여부와 음성 입력 상태를 엔진에 알린다.
    fn update_voice_state(&mut self, engine: &mut InputEngine, input: KeyInput) {
        let KeyInput { context_id, keycode, state, key, modifier, .. } = input;
        // 음성 입력 단축키 자동반복 판정 — 홀드 한 번에 Toggle 이 두 번 불리지 않게 엔진에
        // 알린다(반복은 소비만 하고 신호 없음). ignore_key_repeat 설정과 무관하게 항상 동작.
        // aware 프런트(Qt/GNOME/Wayland)는 state 비트, unaware(GTK3/4·XIM)는 시간창 추정.
        let hotkey = engine.is_voice_hotkey(key, modifier)
            || engine.is_screen_keyboard_hotkey(key, modifier)
            || engine.is_atf_hotkey(key, modifier);
        let voice_repeat = if hotkey {
            let now = std::time::Instant::now();
            let inferred = infer_repeat_within(
                self.last_voice_presses.get(&context_id),
                keycode,
                now,
                VOICE_REPEAT_INFER_WINDOW,
            );
            self.last_voice_presses.insert(context_id, (keycode, now));
            voice_key_is_repeat(state, inferred)
        } else {
            false
        };
        engine.set_voice_key_repeat(voice_repeat);
        // 음성 입력이 듣는 중이면 맨 Esc 는 엔진이 소비하고 중지 신호를 세운다.
        // 키마다 갱신하므로 컨텍스트가 몇 개든(살아 있는 전부) 값이 항상 같다.
        engine.set_voice_active(crate::voice_client::is_active());
    }

    /// [P0] `ignore_key_repeat` 집행 — Windows `text_service/key_sink.rs` 이식.
    /// (ATF 갈래는 `press_key` 의 `ATF_HOTKEY_DEBOUNCE` 가 기존 커버 → 제외해
    ///  off 시 변화 0 보장. off 면 첫 조건 탈락 + 트래커 미갱신으로 오버헤드 0.)
    fn suppress_key_repeat(&mut self, engine: &InputEngine, input: KeyInput) -> Option<EngineResponse> {
        let KeyInput { context_id, keycode, state, key, modifier, .. } = input;
        if !self.config.engine.ignore_key_repeat {
            return None;
        }
        // 키패드 자판의 글쇠는 글자 키로, `/` 는 전환키로 본다. `-`(지우기)는 Backspace 처럼 반복한다.
        let pad = engine.wants_keypad(key, modifier) && key != KeyCode::KpSubtract;
        let now = std::time::Instant::now();
        let inferred =
            infer_repeat_fallback(self.last_key_presses.get(&context_id), keycode, now);
        let suppress = should_suppress_repeat(
            true,
            state,
            inferred,
            RepeatKeyKind::of(
                engine.is_toggle_key(key) || (pad && key == KeyCode::KpDivide),
                key.is_character_key() || pad,
            ),
            // 영문 숫자패드 글쇠도 반복되면 글자가 바뀐다.
            pad || engine.input_category() == unim::config::InputCategory::Korean,
        );
        // 억제 여부 무관 갱신 — 연속 반복이 계속 창 안에 머물러 계속 억제되도록.
        self.last_key_presses.insert(context_id, (keycode, now));
        if suppress {
            unim_log!(
                "ENGINE_WORKER",
                "[Engine Worker] key repeat 억제: ctx={}, keycode={}",
                context_id,
                keycode
            );
            // 억제 중에도 현재 조합(preedit)을 그대로 에코한다. None → DBus
            // 계층(service.rs)이 "" 로 평탄화 → 4개 프런트 전부 'preedit
            // 클리어'로 오해석해 조합 중 preedit-end 발사/조합 증발(ghostty
            // 잠금 계열). 동일 문자열 에코는 GTK last_preedit dedup(무발사),
            // Qt m_composing 유지, GNOME/Wayland 무해한 동일값 갱신이 된다.
            return Some(EngineResponse {
                consumed: true,
                preedit: Some(engine.preedit_str().to_string()),
                ..Default::default()
            });
        }
        None
    }

    /// 오래된 되돌리기·재트리거 기록을 버리고, 지우는 키를 관찰한다.
    fn observe_before_key(&mut self, input: KeyInput) {
        let KeyInput { context_id, key, .. } = input;
        if self.undo_states.get(&context_id).is_some_and(FixUndo::is_idle) {
            self.undo_states.remove(&context_id);
        }

        // 만료된 recent_corrections 정리 (관찰 창)
        let observation_window =
            Duration::from_secs(u64::from(self.config.engine.auto_typefix.observation_timeout_secs));
        if let Some(list) = self.recent_corrections.get_mut(&context_id) {
            list.retain(|r| r.corrected_at.elapsed() <= observation_window);
            if list.is_empty() {
                self.recent_corrections.remove(&context_id);
            }
        }

        // Backspace: 지우는 행위 감지 (preedit BS도 키 레벨에서는 동일).
        // 여기선 플래그만 세팅. 실제 blacklist 등록은 동일 ASCII 재트리거 시.
        // 비번 필드에서는 관찰하지 않는다(recent_corrections 잔류 차단).
        if key == KeyCode::Backspace
            && self.config.engine.auto_typefix.suppress.rollback
            && !input.password_block
        {
            observe_rollback_event(&mut self.recent_corrections, context_id, true, false);
        }
    }

    /// 오타 교정을 판정하지 않는 키 뒤에 키 버퍼와 되돌리기를 문서에 맞춘다. `interrupts` 는 팝업이 떴거나 키패드 자판의
    /// 글쇠인가, `replaced` 는 문서의 글이 글쇠 밖의 방법으로 바뀌었는가다.
    fn pass_typefix(&mut self, input: KeyInput, step: &KeyStep, interrupts: bool, replaced: bool) {
        if interrupts {
            // 모드 변경은 `note_mode_change` 가 이미 처리했다.
            self.keystroke_buffers.entry(input.context_id).or_default().interrupt_word();
        } else if step.mode_changed.is_some() && !replaced {
            self.track_after_fix(input, step);
            return;
        }
        self.undo_states.remove(&input.context_id);
    }

    /// 키를 엔진에 넣고 응답을 만든다. `Break` 는 뒤처리 없이 바로 돌려줄 응답이다.
    pub(super) fn press_key(
        &mut self,
        engine: &mut InputEngine,
        input: KeyInput,
        follow: &mut KeyFollowup,
    ) -> ControlFlow<EngineResponse, EngineResponse> {
        let KeyInput { context_id, key, modifier, .. } = input;
        self.update_voice_state(engine, input);
        if let Some(echo) = self.suppress_key_repeat(engine, input) {
            return ControlFlow::Break(echo);
        }
        self.observe_before_key(input);
        self.continue_learning(input, follow);

        // Ctrl+Z·Backspace: AutoTypeFix 되돌리기.
        // 비번 필드에서는 undo 경로 자체를 우회(undo_states 는 진입 시 이미 클리어됨).
        if !input.password_block
            && let Some(undo_resp) = self.try_autotypefix_undo(engine, input, follow)
        {
            return ControlFlow::Continue(undo_resp);
        }
        // 처리 전 상태 저장
        let prev_mode = engine.input_category();

        // 키 처리
        engine.set_now_ms(mono_ms());
        // 키패드 자판의 글쇠는 본 자판 오타가 될 수 없다 — 자동 오타 교정에서 뺀다.
        let pad_key = engine.wants_keypad(key, modifier);
        let result = engine.press_key(key, modifier, &self.config);
        // 한자키 판정 보류(push 전용, R7·R8): 키는 소비·팝업 없음으로 즉시 응답하고,
        // 응답의 `deferred_hanja`(기한)로 서비스가 타이머를 건다. 재판정은
        // SetSurroundingText(F2, `SetSurroundingTextDeferred`) 또는 기한(`DeferDue`)에 한다.

        // 비밀번호/PIN 칸이라 한/영 전환을 거부했는가 — 직후에 읽어야 한다
        // (아래 ATF replay 의 press_key 가 플래그를 다시 리셋한다).
        if engine.last_toggle_blocked() {
            follow.notify_events.push(NotifyEvent::mode_toggle_suppressed(context_id));
        }

        // ATF 토글 단축키 드레인: press_key 가 매칭 시 pending 에 적재한다.
        // 매칭이 없으면 None. config 반전은 atf_config 불변 대여 종료 후 수행.
        follow.atf_toggle_pending = engine.take_atf_toggle();
        drain_key_signals(engine, input.password_block);

        // 모드 변경 감지
        let current_mode = engine.input_category();
        let mode_changed = (prev_mode != current_mode).then(|| {
            self.note_mode_change(context_id, current_mode, follow);
            current_mode == unim::config::InputCategory::Korean
        });

        let preedit = result.preedit_changed.then(|| engine.preedit_str().to_string());
        // 확정 버퍼 배출 — 규칙과 근거는 `drain_commit` 문서 주석 참조
        // (`commit_changed` 가 아니라 버퍼 자체로 판정한다).
        let commit = drain_commit(engine);

        // 팝업 동작 감지
        let popup_action = engine.take_popup_action();
        let (hanja_repl, snip) = self.take_replacements(engine, context_id, follow);

        let mut step = KeyStep {
            consumed: result.consumed,
            current_mode,
            mode_changed,
            preedit,
            commit,
            snippet_blocks_atf: engine.snippet_blocks_atf(),
            replacement: None,
            fix_bytes: None,
            has_replay: false,
        };
        // 모음 끌어오기 교체(음절 모드): 앞 확정 글자 n 개를 지우고 이번 키 확정문과
        // preedit 을 넣는다. 한자 단어 교체와 같은 통로이고, ATF 감지·되돌리기
        // (UndoState·blacklist)와는 무관하다. 문서가 바뀌었으므로 ATF 키 버퍼는 버린다.
        let snippet_mark = engine.snippet_mark();
        let pull_retract = engine.take_pull_retract();
        if pull_retract > 0 {
            self.keystroke_buffers
                .entry(context_id)
                .or_default()
                .interrupt_word();
        }

        // === AutoTypeFix: 키스트로크 버퍼 기반 감지 ===
        if atf_active_for_field(self.config.engine.auto_typefix.enabled, engine.content_purpose())
            // IBus 호환 경로는 교체를 앱에 전하지 않는다. 고치면 화면은 그대로인데 엔진만 바뀐다.
            && engine.client_tag() != "ibus"
            && step.mode_changed.is_none()
            && popup_action.is_none()
            && hanja_repl.is_none()
            && !follow.snippet_replaced
            && pull_retract == 0
            && !pad_key
        {
            step.replacement = self.detect_typefix(engine, input, &mut step, follow);
            if step.replacement.is_none() {
                self.track_after_fix(input, &step);
            }
        } else {
            let replaced = follow.snippet_replaced || hanja_repl.is_some();
            self.pass_typefix(input, &step, popup_action.is_some() || pad_key, replaced);
        }
        // ATF 교정이 적용됐다 — 문서가 꼬리 밖에서 바뀌었으므로 상용구 꼬리를 교정 뒤 글로 맞춘다
        // (교정 뒤 마지막 음절 replay 가 꼬리에 다시 쌓은 글은 버린다).
        match &step.replacement {
            // 조합 없이 끝난 교정: 넣은 글의 끝 글자로 다음 경계를 안다.
            Some((_, commit, preedit)) if preedit.is_empty() && !commit.is_empty() => {
                engine.snippet_reset_after(commit);
            }
            // 순방향: 지우는 글자 수는 이번 키까지 친 영문 전체다(`replay_forward_fix`).
            Some((deleted, commit, _)) => {
                engine.snippet_follow_typefix(&snippet_mark, *deleted as usize, commit);
            }
            None => {}
        }

        let replace_surrounding = hanja_repl
            .and_then(|r| self.emit_hanja_replacement(engine, context_id, r, &mut step));
        // 상용구 확장·되돌리기: 같은 교체 채널. `has_replay=false` 라 아래 분기가
        // 이 프레임의 확정(트리거 글자 포함)과 preedit 을 억제하고(`(Some(""), None)`),
        // delete_chars 는 그대로 나간다(문서에 이미 있는 글자 수).
        // 약어·내용은 로그에 남기지 않고 글자 수만 남긴다.
        let snippet_bytes =
            snip.and_then(|r| self.emit_snippet_replacement(context_id, &r, &mut step));
        if pull_retract > 0 {
            emit_pull_replacement(engine, pull_retract, &mut step);
        }
        // 조합이 없을 때의 숫자패드 `-`: 앱에 Backspace 를 한 번 보낸다. 확정문·preedit 이 모두 빈
        // `(1, "", "")` 는 프런트가 글자 삭제 대신 Backspace 글쇠로 옮긴다(선택 영역도 지워지게).
        if engine.take_key_backspace() {
            step.replacement = Some((1, String::new(), String::new()));
        }
        // ATF 교정 프레임은 문서를 바꿨다 — 대상③ 신선도를 낡음으로(한자 교체는 엔진이
        // 이미 표시했다).
        if step.replacement.is_some() && !follow.hanja_replaced {
            engine.mark_surrounding_stale();
        }

        let auto_typefix_bytes = snippet_bytes.or(step.fix_bytes);
        ControlFlow::Continue(self.build_response(
            engine,
            context_id,
            step,
            follow,
            EngineResponse {
                popup_action,
                auto_typefix_bytes,
                replace_surrounding,
                ..Default::default()
            },
        ))
    }

    /// 엔진이 이번 키에서 낸 한자·상용구 교체를 꺼내고, 문서와 어긋난 ATF 기록을 버린다.
    fn take_replacements(
        &mut self,
        engine: &mut InputEngine,
        context_id: u32,
        follow: &mut KeyFollowup,
    ) -> (Option<HanjaReplacement>, Option<SnippetReplacement>) {
        // 한자 단어 교체 페이로드(대상① 확정 접두 > 0 확정 프레임에서만 Some).
        // 소비 후 ATF 키스트로크 버퍼는 문서와 어긋나므로 폐기한다(§4.1).
        let hanja_repl = engine.take_hanja_replacement();
        follow.hanja_replaced = hanja_repl.is_some();
        if follow.hanja_replaced {
            self.keystroke_buffers
                .entry(context_id)
                .or_default()
                .interrupt_word();
        }
        // 상용구 교체 페이로드(확장·되돌리기). 한자 교체와 같은 교체 채널을 탄다.
        // 한 프레임에 둘이 겹치는 일은 없다(한자키 vs 트리거 글자). 겹치면 한자
        // 쪽을 따르고 상용구 꼬리는 문서와 어긋났으므로 비운다.
        let snip = engine.take_snippet_replacement();
        let snip = if snip.is_some() && follow.hanja_replaced {
            engine.snippet_reset();
            None
        } else {
            snip
        };
        follow.snippet_replaced = snip.is_some();
        if follow.snippet_replaced {
            // 이 키의 확정(트리거 글자)은 아래 교체 분기가 버린다. ATF 키스트로크
            // 버퍼는 문서와 어긋나므로 폐기한다.
            self.keystroke_buffers.remove(&context_id);
        }
        (hanja_repl, snip)
    }

    /// 사용자가 한/영을 바꿨다 — 재트리거 관찰·버퍼 초기화·앱별/전역 모드 기록.
    fn note_mode_change(
        &mut self,
        context_id: u32,
        current_mode: unim::config::InputCategory,
        follow: &mut KeyFollowup,
    ) {
        // 모드 전환 관찰 → 플래그만 세팅. 실제 blacklist 등록은 동일 ASCII
        // 재트리거 시점(AutoTypeFix 결과 발생 직전)에서 수행.
        // AutoTypeFix에 의한 자동 전환(아래 블록)은 별도 경로이므로 기록하지 않는다.
        if self.config.engine.auto_typefix.suppress.rollback {
            observe_rollback_event(
                &mut self.recent_corrections,
                context_id,
                false,
                true,
            );
        }
        // 모드 변경 시 키스트로크 버퍼 초기화
        self.keystroke_buffers
            .entry(context_id)
            .or_default()
            .note_mode_switch();

        // PerApp 모드에서는 앱별 모드 저장
        if self.config.engine.mode_sharing == unim::config::ModeSharingMode::PerApp
            && let Some(window_id) = self.context_windows.get(&context_id) {
                let app_id = extract_app_id(window_id);
                app_modes_insert(&mut self.app_modes, app_id, current_mode);
                unim_log!(
                    "ENGINE_WORKER",
                    "[Engine Worker] 앱별 모드 저장: app_id={}, mode={:?}",
                    app_id,
                    current_mode
                );
            }
        // Global 모드: default_category 도 함께 갱신. FocusOut 시
        // reset 이 default 를 적용하더라도 같은 모드 유지되고, 다른
        // context FocusIn 시에도 동일 모드로 동기화 (블록 종료 후
        // `global_mode_propagate` 변수로 처리).
        if self.config.engine.mode_sharing == unim::config::ModeSharingMode::Global {
            self.config.engine.default_category = current_mode;
            follow.global_mode_propagate = Some(current_mode);
            unim_log!(
                "ENGINE_WORKER",
                "[Engine Worker] Global 모드 갱신: default_category={:?}",
                current_mode
            );
        }
    }

    /// 한자 단어 교체: 기존 교체 채널(`auto_typefix` → `AutoTypefixApply`)에
    /// 실어 보낸다. `build_response` 의 역방향 분기(`!step.has_replay`)가 응답을 preedit ""·
    /// commit 없음으로 만들어 프런트가 조합 음절을 먼저 지운다(§2.6·§4.1).
    /// 대상③(커서 주변 단어)은 `AutoTypefixApply` 가 아니라 전용 시그널
    /// (`ReplaceSurroundingText`)로 내보낸다 — 응답은 preedit·commit 변경 없음
    /// (엔진이 consumed 를 돌려준다, I5).
    fn emit_hanja_replacement(
        &mut self,
        engine: &mut InputEngine,
        context_id: u32,
        r: HanjaReplacement,
        step: &mut KeyStep,
    ) -> Option<crate::service::ReplaceSurrounding> {
        // 한자 단어 교체(대상①·③)는 문서를 꼬리 밖에서 바꾼다.
        engine.snippet_reset();
        if r.source == unim::input_engine::HanjaSource::SurroundingWord {
            unim_log!(
                "ENGINE_WORKER",
                "[Engine Worker] 대상③ 교체: a={}, b={}, text={}자",
                r.delete_chars,
                r.delete_after_chars,
                r.text.chars().count()
            );
            // 교체 검증용 스냅샷(발행 직전 surrounding — 메모리 전용, 로그 평문 없음).
            let (st, sc, _) = engine.surrounding_text();
            if let Some(line) = self.replace_verify.issue(
                context_id,
                self.context_frontends
                    .get(&context_id)
                    .map_or("", String::as_str),
                st,
                sc,
                r.delete_chars,
                r.delete_after_chars,
                &r.text,
                Instant::now(),
            ) {
                unim_log!("ENGINE_WORKER", "{}", line);
            }
            Some(crate::service::ReplaceSurrounding {
                delete_before: r.delete_chars,
                delete_after: r.delete_after_chars,
                commit_text: r.text,
                expect_text: r.expect_text,
            })
        } else {
            unim_log!(
                "ENGINE_WORKER",
                "[Engine Worker] 한자 단어 교체: delete={}, text={}자",
                r.delete_chars,
                r.text.chars().count()
            );
            step.replacement = Some((r.delete_chars, r.text, String::new()));
            step.has_replay = false;
            None
        }
    }

    /// 상용구 교체를 `step` 에 싣는다. 순수 Wayland 면 지울 바이트 수를 돌려준다.
    fn emit_snippet_replacement(
        &self,
        context_id: u32,
        r: &SnippetReplacement,
        step: &mut KeyStep,
    ) -> Option<u32> {
        let wayland = is_wayland_context(&self.context_frontends, &self.context_windows, context_id);
        let (frame, bytes) = snippet_frame(r, wayland);
        unim_log!(
            "ENGINE_WORKER",
            "[Engine Worker] 상용구 {:?}: delete={}, insert={}자",
            r.kind,
            r.delete_chars,
            r.insert.chars().count()
        );
        step.replacement = Some(frame);
        step.has_replay = false;
        bytes
    }

    /// 교체·preedit·확정문을 응답으로 묶고, 모드 전환을 알린다. `base` 는 이미 정해진 필드다.
    fn build_response(
        &self,
        engine: &mut InputEngine,
        context_id: u32,
        mut step: KeyStep,
        follow: &mut KeyFollowup,
        base: EngineResponse,
    ) -> EngineResponse {
        // AutoTypeFix 트리거 시:
        // 순방향 (영→한, replay_keys 있음): commit 억제 + delete_chars-1
        //   영어 모드에서 현재 키 commit을 막아야 시그널이 깔끔하게 교체
        // 역방향 (한→영, replay_keys 없음): commit/preedit 그대로 유지
        //   한글 조합은 이미 화면에 있고, 시그널이 교체 처리
        let (final_preedit, final_commit) =
            if let Some(ref mut atf) = step.replacement {
                if step.has_replay {
                    // 순방향: commit 억제, delete_chars 1 감소
                    if atf.0 > 0 {
                        atf.0 -= 1;
                    }
                    (Some(String::new()), None)
                } else {
                    // 역방향: commit/preedit 억제, delete_chars 유지
                    // 한글은 키:글자 비율이 1:1이 아니므로
                    // committed_chars + has_preedit이 정확한 화면 글자 수
                    (Some(String::new()), None)
                }
            } else {
                echo_preedit_if_untouched(
                    step.consumed,
                    step.preedit,
                    step.commit,
                    engine.preedit_str(),
                )
            };

        let render_state = build_render_state(engine);
        // chord 진행 중이면 idle flush 타이머 정보를 응답에 포함.
        // service.rs 가 tokio::spawn 으로 타이머를 시작한다.
        let chord_pending = engine.chord_pending_info();

        // [비프 ①ProcessKey — mode_changed 최종 소비 지점] 사용자 토글과 ATF
        // 자동 한/영 전환을 모두 이 지점에서 확정된 mode_changed 로 통지한다.
        // (:1052 계산 직후가 아님 — ATF 자동 전환 블록이 mode_changed 를 mut
        // 재설정하므로 최종 소비 지점 훅이어야 두 경로 모두 통지된다. Windows
        // text_service.rs 의 트리거 무관 통지와 패리티.) 접근성 옵션(기본 false).
        if self.config.engine.toggle_announce_beep
            && let Some(is_korean) = step.mode_changed {
                crate::beep::announce_mode(is_korean);
            }
        // 상황 알림 mode_changed — 같은 최종 소비 지점. ATF 유발 전환은 게이트
        // (`offer_batch`)가 교정 알림이 통과했을 때 제거한다(규칙 6).
        if let Some(is_korean) = step.mode_changed {
            follow.notify_events.push(NotifyEvent::mode_changed(context_id, is_korean));
        }

        EngineResponse {
            consumed: step.consumed,
            preedit: final_preedit,
            commit: final_commit,
            mode_changed: step.mode_changed,
            auto_typefix: step.replacement,
            snippet_replace: follow.snippet_replaced,
            render_state,
            chord_pending,
            // `atf_toggled`·`atf_config_json` 은 `toggle_atf` 가 실측값으로 채운다.
            // 응답을 만드는 이 시점의 보류(ATF 재생이 press_key 를 다시 불렀으면 이미 취소됨).
            deferred_hanja: engine.deferred_hanja_deadline(),
            ..base
        }
    }
}

/// 모음 끌어오기 교체를 `step` 에 싣는다.
fn emit_pull_replacement(engine: &InputEngine, pull_retract: usize, step: &mut KeyStep) {
    unim_log!(
        "ENGINE_WORKER",
        "[Engine Worker] 끌어오기 교체: delete={}, commit={}자, preedit={}자",
        pull_retract,
        step.commit.as_deref().map_or(0, |c| c.chars().count()),
        engine.preedit_str().chars().count()
    );
    step.replacement = Some((
        u32::try_from(pull_retract).unwrap_or(u32::MAX),
        step.commit.clone().unwrap_or_default(),
        engine.preedit_str().to_string(),
    ));
    step.has_replay = false;
}

/// 엔진이 이미 소비한 단축키의 신호(상용구 등록·음성 켜고 끄기)를 꺼내 실행한다.
fn drain_key_signals(engine: &mut InputEngine, password_block: bool) {
    // 상용구 등록 단축키 드레인: 키는 이미 엔진이 소비했다. 등록 창은 별도
    // 프로세스라 기다리지 않는다. 비밀번호/PIN 칸은 엔진이 신호를 내지 않지만
    // 선택 글이 새지 않도록 한 번 더 막는다.
    if let Some(selection) = engine.take_snippet_register() {
        if password_block {
            unim_log!(
                "ENGINE_WORKER",
                "[snippet] 등록 단축키 — 비밀번호/PIN 칸이라 창 실행 생략"
            );
        } else {
            spawn_snippet_register(selection);
        }
    }

    // 음성 입력 토글 단축키 드레인: 키는 이미 엔진이 소비했다. 서비스는 D-Bus
    // 활성화에 수 초 걸릴 수 있으므로 **기다리지 않고** 별도 스레드에서 호출한다
    // (실패는 그쪽에서 경고 로그만 — 키 처리 경로는 절대 막지 않는다).
    if engine.take_voice_toggle() {
        // 비밀번호/PIN 칸에서는 음성 입력을 켜지 않는다(말한 내용이 입력될 수 있는
        // 민감 칸). 키는 이미 소비됐고 로그만 남긴다 — ATF 비번 차단과 같은 판정.
        if password_block {
            unim_log!(
                "ENGINE_WORKER",
                "[Engine Worker] 음성 입력 토글 단축키 — 비밀번호/PIN 칸이라 Toggle 호출 생략"
            );
        } else {
            unim_log!("ENGINE_WORKER", "[Engine Worker] 음성 입력 토글 단축키 → Voice.Toggle");
            if crate::voice_client::is_active() {
                crate::voice_client::note_stop_requested(); // 켜진 상태의 Toggle = 끄기
            }
            crate::voice_client::call_detached("Toggle");
        }
    }

    // 화면 키보드는 비밀번호 칸에서도 켤 수 있다(글쇠를 보낼 뿐 글을 읽지 않는다).
    if engine.take_screen_keyboard_toggle() {
        super::snippet_host::spawn_program("unim-osk", &["--toggle"]);
    }

    // 음성 입력 중 Esc 드레인: 엔진이 이미 소비했다(조합·팝업·비밀번호 칸이면 신호 없음).
    // 지금까지 말한 글은 유지하고 끈다 — Toggle 로 끄는 것과 같다(Cancel 아님).
    if engine.take_voice_stop() {
        unim_log!("ENGINE_WORKER", "[Engine Worker] 음성 입력 중 Esc → Voice.Stop");
        crate::voice_client::note_stop_requested();
        crate::voice_client::call_detached("Stop");
    }

    // 음성 입력 중 본문·커서를 바꾸는 키: 이미 커밋된 글은 두고 인식·처리 중인 마지막
    // 구간은 버리며 끈다(Cancel). 키는 엔진이 소비하지 않았고 평소처럼 처리됐다.
    if engine.take_voice_interrupt() {
        unim_log!("ENGINE_WORKER", "[Engine Worker] 음성 입력 중 키 입력 → Voice.Cancel");
        crate::voice_client::note_stop_requested();
        crate::voice_client::call_detached_if_running("Cancel");
    }
}
