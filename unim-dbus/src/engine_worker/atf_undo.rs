//! `AutoTypeFix` 되돌리기와 롤백 관찰

use std::collections::HashMap;
use std::time::{Duration, Instant};
use crate::service::EngineResponse;
use unim::auto_typefix::{BackspaceStep, FixUndo, LearningWord, UndoneWord};
use unim::config::{ContentPurpose, EnglishLayout, KoreanLayout};
use unim::input_engine::InputEngine;
use unim::keycode::{KeyCode, ModifierState};
use unim::notify::NotifyEvent;
use unim::typefix_blacklist::Direction;
use unim::unim_log;
use super::WorkerState;
use super::key_path::{KeyFollowup, KeyInput, KeyStep};
use super::key_repeat::voice_key_is_repeat;
use super::snippet_host::is_wayland_context;

/// 마지막 글쇠 직후의 Reset 은 프런트가 교체를 마치며 스스로 보낸 것일 수 있다(XIM). 이보다 늦은 Reset 은
/// 사용자가 캐럿을 옮긴 것으로 본다.
const SELF_RESET_WINDOW: Duration = Duration::from_millis(400);

/// Reset 을 받은 뒤에도 되돌릴 수 있으면 참. `commit` 은 그때 확정된 조합이다.
pub(super) fn survives_reset(undo: &mut FixUndo, commit: &str) -> bool {
    undo.since_last_key() <= SELF_RESET_WINDOW && undo.note_text(commit)
}

/// 커서 앞이 교정 뒤의 글 그대로인가. 아니면 글자 수만 믿고 지우다 엉뚱한 글을 지운다.
///
/// 커서 앞 글을 알려 주지 않는 앱(터미널 등)은 문서를 볼 수 없으므로 우리가 센 글을 믿는다.
fn check_screen(undo: &FixUndo, engine: &InputEngine, by_backspace: bool) -> Result<(), &'static str> {
    let live = engine.preedit_str();
    if !by_backspace && !undo.is_untouched(live) {
        return Err("changed");
    }
    let (text, cursor, anchor) = engine.surrounding_text();
    if text.is_empty() {
        return Ok(());
    }
    if engine.surrounding_stale() {
        // 앱이 아직 알리지 않았다. Backspace 는 넘겨도 어차피 글을 지우는 키라, 키마다 세어 온 글을 믿는다.
        return if by_backspace { Ok(()) } else { Err("stale") };
    }
    if cursor != anchor {
        return Err("selection");
    }
    let before: String = text.chars().take(cursor as usize).collect();
    if undo.matches(&before, live) { Ok(()) } else { Err("mismatch") }
}

/// 최근 `AutoTypeFix` 교정 기록. 관찰 창 내에서 사용자가
/// **BS(preedit 삭제 포함) AND 모드 전환**을 모두 수행하면
/// 오탐으로 간주해 blacklist에 tentative로 등록한다.
///
/// 두 이벤트의 순서는 무관(BS→전환, 전환→BS, BS→전환→BS 모두 허용).
/// 각각 단독으로는 정당한 편집/전환일 수 있으므로 AND 게이트로 구분한다.
pub(super) struct RecentCorrection {
    pub(super) ascii: String,
    pub(super) direction: Direction,
    pub(super) korean_layout: KoreanLayout,
    pub(super) english_layout: EnglishLayout,
    pub(super) corrected_at: Instant,
    pub(super) erasure_observed: bool,
    pub(super) mode_switch_observed: bool,
}

pub(super) fn atf_active_for_field(atf_enabled: bool, purpose: ContentPurpose) -> bool {
    atf_enabled && !purpose.should_block_hangul()
}

fn is_plain_backspace(key: KeyCode, modifier: ModifierState) -> bool {
    key == KeyCode::Backspace
        && !modifier.control
        && !modifier.shift
        && !modifier.alt
        && !modifier.super_key
}

/// 되돌리기 키(맨 Ctrl+Z)인가.
fn is_undo_key(key: KeyCode, modifier: ModifierState) -> bool {
    key == KeyCode::Z && modifier.control && !modifier.shift && !modifier.alt && !modifier.super_key
}

impl WorkerState {
    /// Ctrl+Z 나 Backspace 로 교정을 되돌리는 응답을 만든다. 되돌릴 교정이 없거나 화면이 그때와 다르면 `None` —
    /// 키는 평소처럼 처리된다.
    ///
    /// 응답은 교정과 같은 교체 채널을 쓴다. 떠 있던 조합은 교체의 빈 preedit 이 지우므로 엔진
    /// 조합도 버린다. 남기면 다음 키에 되살아난다.
    pub(super) fn try_autotypefix_undo(
        &mut self,
        engine: &mut InputEngine,
        input: KeyInput,
        follow: &mut KeyFollowup,
    ) -> Option<EngineResponse> {
        let KeyInput { context_id, key, modifier, state, .. } = input;
        let by_backspace = is_plain_backspace(key, modifier);
        if !by_backspace && !is_undo_key(key, modifier) {
            return None;
        }
        let undo = self.undo_states.get_mut(&context_id)?;
        if by_backspace {
            // 후보 창이 떠 있으면 Backspace 는 그 창의 것이다.
            let step = if super::hanja_pull::popup_open(engine) {
                BackspaceStep::Stop
            } else {
                undo.press_backspace(engine.preedit_str(), voice_key_is_repeat(state, false))
            };
            match step {
                BackspaceStep::Undo => {}
                BackspaceStep::Erase => return None,
                BackspaceStep::Stop => {
                    self.undo_states.remove(&context_id);
                    return None;
                }
            }
        }
        let undo = self.undo_states.remove(&context_id)?;
        if let Err(reason) = check_screen(&undo, engine, by_backspace) {
            unim_log!(
                "ENGINE_WORKER",
                "[Engine Worker] AutoTypeFix 되돌리기 안 함: reason={} → 앱에 전달",
                reason
            );
            return None;
        }
        let restored = undo.restored(by_backspace);
        // 빈칸까지 되살렸으면 다음은 새 낱말이다. 아니면 이어 치는 글을 친 그대로 둔다.
        if restored.ends_with(' ') {
            self.keystroke_buffers.remove(&context_id);
        } else {
            self.keystroke_buffers
                .entry(context_id)
                .or_default()
                .leave_as_typed();
        }
        self.reset_engine_for_fix(engine, context_id);
        // 교정이 바꾼 입력 상태도 되돌린다. 이어 치는 글이 되살린 글과 같은 글자로 들어간다.
        let mode_changed = (engine.input_category() != undo.mode_before).then(|| {
            engine.set_input_category(undo.mode_before);
            self.config.engine.default_category = undo.mode_before;
            undo.mode_before == unim::config::InputCategory::Korean
        });
        // 되살린 글이 공백 없이 커서 앞에 놓인다(홀로 쌍초성 풀어쓰기 판정).
        if !restored.ends_with(char::is_whitespace) {
            engine.note_text_committed();
        }
        // 이 키는 `press_key` 를 거치지 않고 문서를 바꾼다.
        engine.mark_surrounding_stale();
        engine.snippet_reset_after(&restored);
        self.learn_undone(context_id, undo.word.clone(), restored.ends_with(' '), follow);

        let on_page = undo.on_page();
        let delete_chars = u32::try_from(on_page.chars().count()).unwrap_or(u32::MAX);
        // 순수 Wayland 는 바이트 수로 지운다. 확정문만 보고 추정하면 `안녕 ` 처럼 섞인 글에서 어긋난다.
        let bytes = is_wayland_context(&self.context_frontends, &self.context_windows, context_id)
            .then(|| u32::try_from(on_page.len()).unwrap_or(u32::MAX));
        unim_log!(
            "ENGINE_WORKER",
            "[Engine Worker] AutoTypeFix 되돌리기: backspace={}, delete={}자 → {}자",
            by_backspace,
            delete_chars,
            restored.chars().count()
        );
        if let Some(is_korean) = mode_changed {
            follow.notify_events.push(NotifyEvent::mode_changed(context_id, is_korean));
        }
        Some(EngineResponse {
            consumed: true,
            auto_typefix: Some((delete_chars, restored, String::new())),
            auto_typefix_bytes: bytes,
            mode_changed,
            ..Default::default()
        })
    }

    /// 되돌린 낱말을 「자동 교정 안 되는 단어」로 배운다. 낱말을 아직 치고 있으면(`ended` 가 아니면) 끝난 뒤에 배운다.
    /// 사용자가 이 배우기를 꺼 두었으면 하지 않는다.
    fn learn_undone(&mut self, context_id: u32, word: UndoneWord, ended: bool, follow: &mut KeyFollowup) {
        if !self.config.engine.auto_typefix.suppress.rollback {
            return;
        }
        // 배웠으니 같은 낱말을 다시 칠 때까지 지켜볼 것이 없다.
        if let Some(list) = self.recent_corrections.get_mut(&context_id) {
            list.retain(|r| r.direction != word.direction || r.ascii != word.ascii);
        }
        self.start_learning(context_id, word, ended, follow);
    }

    pub(super) fn start_learning(
        &mut self,
        context_id: u32,
        word: UndoneWord,
        ended: bool,
        follow: &mut KeyFollowup,
    ) {
        follow.notify_events.extend(self.finish_learning());
        self.learning = Some((context_id, LearningWord::new(word)));
        if ended {
            follow.notify_events.extend(self.finish_learning());
        }
    }

    /// 배우던 낱말에 이 글쇠를 보탠다. 낱말이 끝났으면 배운다.
    pub(super) fn continue_learning(&mut self, input: KeyInput, follow: &mut KeyFollowup) {
        let KeyInput { context_id, key, modifier, password_block, .. } = input;
        let goes_on = self
            .learning
            .as_mut()
            .is_some_and(|(id, word)| *id == context_id && !password_block && word.note_key(key, modifier));
        if !goes_on {
            follow.notify_events.extend(self.finish_learning());
        }
    }

    /// 사용자가 캐럿을 옮겼을 만한 때의 Reset 이면 배우던 낱말은 끝났다.
    pub(super) fn finish_learning_on_reset(&mut self) {
        if self.learning.as_ref().is_some_and(|(_, word)| word.is_stale(SELF_RESET_WINDOW)) {
            let _ = self.finish_learning();
        }
    }

    /// 이 칸에서 배우던 낱말이 여기서 끝났다. 알리지는 않는다.
    pub(super) fn finish_learning_in(&mut self, context_id: u32) {
        if self.learning.as_ref().is_some_and(|(id, _)| *id == context_id) {
            let _ = self.finish_learning();
        }
    }

    /// 배우던 낱말을 등록한다. 반환: 알릴 것.
    pub(super) fn finish_learning(&mut self) -> Option<NotifyEvent> {
        let (context_id, word) = self.learning.take()?;
        let word = word.finish()?;
        self.blacklist.add_or_hit_tentative(
            &word.ascii,
            word.direction,
            &word.korean_layout,
            &word.english_layout,
        );
        if let Err(e) = self.blacklist.save_to_default_path() {
            unim_log!(
                "ENGINE_WORKER",
                "[Engine Worker] blacklist 저장 실패: {}",
                e
            );
        }
        Some(NotifyEvent::blacklist_learned(
            context_id,
            &word.ascii,
            self.config.engine.auto_typefix.tentative_expiry_hours,
        ))
    }

    /// 되돌리기 키가 아닌 키를 엔진이 처리한 뒤, 교정 뒤로 문서에 들어간 글을 센다. 센 글이 문서와 어긋날 수 있는
    /// 키면 되돌리기를 버린다.
    pub(super) fn track_after_fix(&mut self, input: KeyInput, step: &KeyStep) {
        let KeyInput { context_id, key, modifier, .. } = input;
        let Some(undo) = self.undo_states.get_mut(&context_id) else {
            return;
        };
        let commit = step.commit.as_deref().unwrap_or_default();
        let shortcut = modifier.control || modifier.alt || modifier.super_key;
        let keep = if step.mode_changed.is_some() || is_plain_backspace(key, modifier) {
            undo.note_text(commit)
        } else if key.is_modifier() {
            // 수정자만 눌러도 조합이 확정될 수 있다.
            commit.is_empty()
        } else {
            step.consumed && !shortcut && key.is_character_key() && undo.note_key(commit)
        };
        if !keep {
            self.undo_states.remove(&context_id);
        }
    }
}

/// 방향별 rollback 관찰 게이트.
///
/// 롤백이 "관찰 완료"로 간주되기 위한 조건. 실제 blacklist 등록은 이 함수 결과만으로
/// 일어나지 않고, 동일 ASCII의 `AutoTypeFix` **재트리거** 시점에 일어난다 ([`is_retrigger`]).
///
/// - **Forward**: BS **AND** 모드 전환을 모두 관찰.
///   (순방향은 `replay_keys`로 preedit이 살아있어 BS가 IM → engine까지 forward됨.)
/// - **Reverse**: BS **OR** 모드 전환 중 하나만 관찰되어도 충분.
///   역방향은 `clear_preedit=true` 이후 GTK/Qt IM module이 BS를 consume하지 않아
///   `engine_worker`까지 도달하지 않는 구조적 제약이 있으므로, 관찰창 내의 수동
///   모드 전환만으로도 롤백 시도로 간주한다.
pub(super) fn rollback_threshold_met(r: &RecentCorrection) -> bool {
    match r.direction {
        Direction::Forward => r.erasure_observed && r.mode_switch_observed,
        Direction::Reverse => r.erasure_observed || r.mode_switch_observed,
    }
}

/// 역방향 `AutoTypeFix`의 최종 삭제 글자 수를 결정한다 — **P0 데이터 손실 가드**.
///
/// word(라이브 조합) 모드에서는 한글 전체가 preedit(문서에 확정된 글자 0자)이므로
/// 코어 `check_reverse`가 `replace_composition = true` 를 산출한다
/// ([`unim::auto_typefix`] reverse.rs). 이때 `real_delete`(트리거 전 키스트로크의
/// 한글 글자 수)를 그대로 프런트에 넘기면 `delete_surrounding(-real_delete)` 가
/// **조합 이전부터 있던 무관한 문서 텍스트를 삭제**해 비가역 데이터 손실을 낸다.
/// word 라이브 조합 치환은 응답 preedit 클리어 + 시그널 `commit_text` 만으로
/// 완결되므로 삭제는 0이어야 한다.
///
/// 음절 모드(`replace_composition = false`)에서는 확정 텍스트가 실존하므로
/// `real_delete` 를 그대로 반환한다 — 기존 경로와 바이트 동일.
pub(super) fn effective_reverse_delete(replace_composition: bool, real_delete: u32) -> u32 {
    if replace_composition {
        0
    } else {
        real_delete
    }
}

/// 현재 시도가 "재트리거" 인지 판정하며, 매칭 항목의 레이아웃을 반환한다.
///
/// 관찰창 내 `RecentCorrection` 중 **동일 ASCII + 동일 방향**으로
/// [`rollback_threshold_met`] 이 `true` 인 항목이 있으면 `Some((kl, el))`.
/// 반환된 레이아웃은 사용자가 실제로 타이핑한 당시의 레이아웃이며, blacklist
/// 등록에 그대로 사용된다.
///
/// 재트리거 판정이 나면 2차 `AutoTypeFix`를 억제(None)하고 해당 ASCII를
/// blacklist tentative로 등록한다 — 즉 "롤백 관찰 + 같은 단어 재입력"만이
/// 등록 조건. 롤백 관찰 자체는 플래그로만 남아 있어, 재입력이 없으면
/// `observation_timeout` 이후 자연 만료되어 오탐이 남지 않는다.
pub(super) fn find_retrigger_layouts(
    recent: &[RecentCorrection],
    ascii: &str,
    direction: Direction,
) -> Option<(unim::config::KoreanLayout, unim::config::EnglishLayout)> {
    recent
        .iter()
        .find(|r| r.direction == direction && r.ascii == ascii && rollback_threshold_met(r))
        .map(|r| (r.korean_layout.clone(), r.english_layout.clone()))
}

/// BS / 모드 전환 관찰을 `RecentCorrection` 플래그에 반영한다. 순서 무관.
///
/// 등록은 여기서 하지 않는다 — `find_retrigger_layouts` 기반 재트리거 감지 시점까지 연기된다.
pub(super) fn observe_rollback_event(
    recent_corrections: &mut HashMap<u32, Vec<RecentCorrection>>,
    context_id: u32,
    erasure: bool,
    switch: bool,
) {
    let Some(list) = recent_corrections.get_mut(&context_id) else {
        return;
    };
    for r in list.iter_mut() {
        if erasure {
            r.erasure_observed = true;
        }
        if switch {
            r.mode_switch_observed = true;
        }
    }
}
