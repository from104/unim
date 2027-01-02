//! `AutoTypeFix` 감지와 적용

use std::time::{Duration, Instant};
use crate::service::EngineResponse;
use unim::auto_typefix::{self, FixUndo, KeystrokeBuffer, UndoneWord};
use unim::input_engine::{AtfToggleKind, InputEngine};
use unim::keycode::{KeyCode, ModifierState};
use unim::notify::NotifyEvent;
use unim::typefix_blacklist::Direction;
use unim::unim_log;
use super::snippet_host::is_wayland_context;
use super::WorkerState;
use super::atf_undo::{RecentCorrection, effective_reverse_delete, find_retrigger_layouts, rollback_threshold_met};
use super::key_path::{KeyFollowup, KeyInput, KeyStep};
use super::word_gate::context_desired_word_mode;

impl WorkerState {
    /// ATF 토글 단축키 처리: `enabled` 는 마스터 게이트,
    /// `forward`/`reverse` 는 독립 플래그(현행 시멘틱 유지). 반전 결과를 응답에 실어
    /// service.rs 가 `config_changed` 시그널로 GUI/확장에 통지한다.
    pub(super) fn toggle_atf(
        &mut self,
        context_id: u32,
        kind: AtfToggleKind,
        resp: &mut EngineResponse,
        notify_events: &mut Vec<NotifyEvent>,
    ) {
        // ⚠️ persist 는 워커가 들고 있는 config 를 **통째로** 파일에 덮어쓴다.
        // 마지막 리로드 이후(스로틀 때문에 최대 2초) GUI/CLI 의 SetConfig 가
        // 파일을 고쳤다면 그 변경이 통째로 되돌아간다(lost update — 실측:
        // `SetConfig korean_layout=ko_3bul390` 직후 2초 내 Shift+F8 → 파일이
        // ko_2bulstd 로 복귀). 그래서 스로틀을 우회해 디스크 최신 상태를 먼저
        // 읽고, 그 위에 토글 필드만 얹어 저장한다. 읽기와 쓰기 사이에 다른 프로그램이 저장하지
        // 못하게 잠근다. 글쇠 처리 중이라 오래 기다리지 않고, 못 잡으면 잠금 없이 저장한다.
        let lock = unim::config::Config::lock_default_file(Duration::from_millis(200));
        if self.config.reload_now() {
            unim_log!(
                "ENGINE_WORKER",
                "[Engine Worker] ATF 토글 persist 직전 최신 설정 재로드 (덮어쓰기 유실 방지)"
            );
        }
        let new_value = match kind {
            AtfToggleKind::Enabled => {
                self.config.engine.auto_typefix.enabled = !self.config.engine.auto_typefix.enabled;
                self.config.engine.auto_typefix.enabled
            }
            AtfToggleKind::Forward => {
                self.config.engine.auto_typefix.forward = !self.config.engine.auto_typefix.forward;
                self.config.engine.auto_typefix.forward
            }
            AtfToggleKind::Reverse => {
                self.config.engine.auto_typefix.reverse = !self.config.engine.auto_typefix.reverse;
                self.config.engine.auto_typefix.reverse
            }
            AtfToggleKind::Keypad => self.config.engine.toggle_keypad(),
        };
        // persist.
        if let Err(e) = self.config.save_to_default_path() {
            unim_log!(
                "ENGINE_WORKER",
                "[Engine Worker] ATF 토글 config 저장 실패: {:?}",
                e
            );
        }
        drop(lock);
        // mtime 스냅샷을 **무효화**해 다음 리로드가 반드시 파일을 다시 읽게 한다.
        //
        // 종전에는 여기서 `sync_last_modified()` 로 스냅샷을 방금 쓴 파일
        // 시간에 맞춰 '자기 메아리 리로드' 를 없앴다. 그런데 그러면 위
        // `reload_now()` 로 방금 주워 온 남의 변경(예: korean_layout)이
        // 엔진에 적용되지 않은 채 스냅샷만 앞으로 밀려 **영영 반영되지 않는다**.
        // 지금은 지문 게이트가 있어 자기 메아리는 무해하다 — ATF 필드만
        // 달라졌으면 `korean_context_fingerprint` 가 그대로라 재구성이 돌지
        // 않고(조합도 안 끊기고), 남의 변경이 섞여 있으면 정규 리로드 경로가
        // 지연 재구성까지 포함해 제대로 처리한다. 저장 실패 시에도 스냅샷을
        // 비워 두는 편이 안전하다(메모리와 파일이 어긋난 채 굳지 않는다).
        self.config.last_modified = None;
        // 숫자패드 자판은 엔진 안에 들어 있어 다시 만들어야 듣는다. 다음 글쇠에서 바로 하게 한다.
        if kind == AtfToggleKind::Keypad {
            super::note_config_saved();
        }
        unim_log!(
            "ENGINE_WORKER",
            "[Engine Worker] ATF 토글 단축키: {:?} → {}",
            kind,
            new_value
        );
        resp.atf_toggled = Some((kind, new_value));
        notify_events.push(NotifyEvent::feature_toggled(context_id, kind, new_value));
        // 전체 config JSON 동반 — service 가 config_changed_json 으로 방출해
        // GNOME 확장(ConfigChangedJson 구독)까지 토글 피드백을 전달한다.
        // 여기서 소유·persist 한 config 를 직렬화하므로 stale 위험이 없다.
        resp.atf_config_json = serde_json::to_string(&self.config).ok();

        // [ATF 토글 비프] 켜짐(높은 음 2번)/꺼짐(낮은 음 1번)을 청각으로 통지한다(접근성).
        if self.config.engine.toggle_announce_beep {
            crate::beep::announce_atf_toggle(new_value);
        }
    }

    /// 키스트로크 버퍼로 오타 교정을 감지하고, 교정이면 교체할 내용을 돌려준다.
    pub(super) fn detect_typefix(
        &mut self,
        engine: &mut InputEngine,
        input: KeyInput,
        step: &mut KeyStep,
        follow: &mut KeyFollowup,
    ) -> Option<(u32, String, String)> {
        // 버퍼를 잠시 꺼내 쓰고 되돌린다(판정 중 다른 상태도 함께 고치므로).
        let mut buf = self.keystroke_buffers.remove(&input.context_id).unwrap_or_default();
        let fixed = self.detect_in_buffer(engine, input, &mut buf, step, follow);
        self.keystroke_buffers.insert(input.context_id, buf);
        fixed
    }

    /// [`Self::detect_typefix`] 의 본체.
    fn detect_in_buffer(
        &mut self,
        engine: &mut InputEngine,
        input: KeyInput,
        buf: &mut KeystrokeBuffer,
        step: &mut KeyStep,
        follow: &mut KeyFollowup,
    ) -> Option<(u32, String, String)> {
        let KeyInput { context_id, key, modifier, .. } = input;
        // 알파벳 키면 버퍼에 추가
        let pushed = auto_typefix::takes_key(&self.config, modifier) && buf.push(key, modifier);
        // 단어 경계(Space) — 버퍼에 들어가지 않아 글자 키 판정이 못 본 마지막 기회라 영어 단어 앞부분
        // 대기 없이 한 번 더 판정한다(thro=소개·antl=무시·rheo=고대).
        let at_boundary = !pushed
            && step.consumed
            && auto_typefix::is_boundary_key(
                &self.config,
                key,
                modifier,
                step.current_mode,
                step.commit.as_deref(),
            );
        if !pushed && !at_boundary {
            auto_typefix::note_other_key(
                buf,
                &self.config,
                key,
                modifier,
                step.current_mode,
                engine.preedit_str(),
            );
            return None;
        }

        track_typed(buf, step, pushed);
        // 라이브 조합(word 모드) 반영 — 코어가 이 값으로
        // replace_composition(조합 SetText 치환) 여부를 판정한다.
        buf.word_mode = engine.is_word_mode();

        // 상용구 우선: 커서 앞 낱말이 등록 약어의 앞부분이면 이 키에서는
        // 교정하지 않는다. 키는 버퍼에 이미 쌓였으므로 낱말이 약어에서
        // 벗어나는 키부터 평소처럼 전체 낱말로 판정한다.
        if step.snippet_blocks_atf {
            if at_boundary {
                buf.end_word();
            }
            return None;
        }
        let direction = match step.current_mode {
            unim::config::InputCategory::English => Direction::Forward,
            unim::config::InputCategory::Korean => Direction::Reverse,
        };
        let outcome = auto_typefix::check(
            buf,
            &self.config,
            step.current_mode,
            at_boundary,
            &self.blacklist,
            &self.user_dict,
        );
        // 억제 사유가 있으면 알림 이벤트로 남긴다(블랙리스트 적중). 단어는
        // `show_text=true` 일 때만 문구에 쓰이고, 비밀번호 칸은 ATF 자체가
        // 꺼져 여기 도달하지 않는다(이중 방어는 게이트 §2.3).
        if outcome.suppressed().is_some() {
            follow.notify_events.push(NotifyEvent::atf_suppressed(
                context_id,
                &buf.to_ascii_string(&self.config.engine.english.layout),
            ));
        }
        let fix = outcome
            .into_fix()
            .filter(|fix| !self.suppress_retrigger(context_id, fix, direction, buf, follow));
        let Some(fix) = fix else {
            // 경계 키는 단어를 끝낸 것이므로 버퍼도 비운다(비알파벳 키와 동일).
            if at_boundary {
                buf.clear();
            }
            return None;
        };
        Some(self.apply_fix(engine, context_id, &fix, direction, buf, step, follow))
    }

    /// 재트리거 감지: 관찰창 내에서 동일 ASCII의 `AutoTypeFix가`
    /// 이미 rollback 관찰(BS/모드전환) 된 적 있으면, 이번 트리거를
    /// 억제하고 blacklist에 tentative로 등록한다.
    fn suppress_retrigger(
        &mut self,
        context_id: u32,
        fix: &auto_typefix::AutoTypeFixResult,
        direction: Direction,
        buf: &mut KeystrokeBuffer,
        follow: &mut KeyFollowup,
    ) -> bool {
        let key = fix.typed_keys().to_string();
        // 매칭되는 RecentCorrection 항목의 레이아웃을 캡처
        // (등록 시 사용 — 사용자가 실제로 타이핑한 당시 레이아웃을 반영).
        let retrigger_layouts = if self.config.engine.auto_typefix.suppress.rollback {
            self.recent_corrections.get(&context_id).and_then(|list| {
                find_retrigger_layouts(list, &key, direction)
            })
        } else {
            None
        };
        let Some((kl, el)) = retrigger_layouts else {
            return false;
        };
        // 재트리거 분기는 `fix` 를 None 으로 바꾸므로 같은 키에서
        // `atf_corrected_*` 와 상호 배타다(§2.1).
        let word = UndoneWord { ascii: key.clone(), direction, korean_layout: kl, english_layout: el };
        self.start_learning(context_id, word, fix.at_boundary, follow);
        if let Some(list) = self.recent_corrections.get_mut(&context_id) {
            list.retain(|r| {
                !(r.direction == direction
                    && r.ascii == key
                    && rollback_threshold_met(r))
            });
            if list.is_empty() {
                self.recent_corrections.remove(&context_id);
            }
        }
        unim_log!(
            "ENGINE_WORKER",
            "[Engine Worker] 재트리거 감지({:?}) → 억제 + blacklist tentative 추가: {}자",
            direction,
            key.chars().count()
        );
        // 버퍼는 초기화하여 같은 키스트로크가 또 감지되지 않도록 한다.
        if fix.at_boundary {
            buf.note_fix_dropped();
        } else {
            buf.leave_as_typed();
        }
        true
    }

    /// 재트리거 감지에 쓸 교정 기록을 남긴다.
    fn record_fix(
        &mut self,
        context_id: u32,
        word: UndoneWord,
    ) {
        // 재트리거 감지용 최근 교정 기록. blacklist 매칭 키는 판정이 `is_suppressed` 에 넘기는
        // `buffer.to_ascii_string()` 과 일치해야 한다.
        self.recent_corrections
            .entry(context_id)
            .or_default()
            .push(RecentCorrection {
                ascii: word.ascii,
                direction: word.direction,
                korean_layout: word.korean_layout,
                english_layout: word.english_layout,
                corrected_at: Instant::now(),
                erasure_observed: false,
                mode_switch_observed: false,
            },
        );
    }

    /// 교정을 적용한다: 기록·모드 전환·알림을 남기고 엔진을 교정 뒤 상태로 맞춘 뒤 교체할 내용을 돌려준다.
    #[allow(clippy::too_many_arguments, reason = "키 하나의 처리 상태를 단계별로 나눠 받는다")]
    fn apply_fix(
        &mut self,
        engine: &mut InputEngine,
        context_id: u32,
        fix: &auto_typefix::AutoTypeFixResult,
        direction: Direction,
        buf: &mut KeystrokeBuffer,
        step: &mut KeyStep,
        follow: &mut KeyFollowup,
    ) -> (u32, String, String) {
        step.has_replay = !fix.replay_keys.is_empty();
        // 경계 키가 만든 빈칸. 한글 상태면 확정문에 조합하던 글자도 있는데, 그 글자는 교정문이 대신한다.
        let boundary_tail = if fix.at_boundary { " " } else { "" };
        let word = UndoneWord {
            ascii: fix.typed_keys().to_string(),
            direction,
            korean_layout: self.config.engine.korean.layout.clone(),
            english_layout: self.config.engine.english.layout.clone(),
        };
        self.record_fix(context_id, word.clone());

        unim_log!(
            "ENGINE_WORKER",
            "[Engine Worker] AutoTypeFix: delete={}, corrected={}자, clear_preedit={}",
            fix.delete_chars,
            fix.corrected.chars().count(),
            fix.clear_preedit
        );

        let new_mode = fix.mode_after;
        engine.set_input_category(new_mode);
        self.config.engine.default_category = new_mode;
        // Global 동기화는 contexts borrow 해제 후 별도 처리
        step.mode_changed = (new_mode != step.current_mode)
            .then_some(new_mode == unim::config::InputCategory::Korean);

        unim_log!(
            "ENGINE_WORKER",
            "[Engine Worker] AutoTypeFix 모드 전환: {:?}",
            new_mode
        );

        // 버퍼 초기화 전에 ascii 미리 캡처
        // (역방향의 delete_chars 계산에 사용)
        let buf_ascii = buf.to_ascii_string(&self.config.engine.english.layout);

        // 교정 전 화면 글자(알림·Ctrl+Z 되돌리기). 역방향은 `fix.original` 이 비어 있어
        // 버퍼 ASCII 의 한글 환산으로 만든다.
        let before_fix = match direction {
            Direction::Forward => fix.original.clone(),
            Direction::Reverse => {
                unim::typefix::KoreanSimulator::cached(&self.config)
                    .convert(&buf_ascii)
            }
        };
        follow.notify_events.push(NotifyEvent::atf_corrected(
            direction,
            context_id,
            &before_fix,
            &fix.corrected,
        ));

        // Phase A2(순방향 word 라이브 조합 유지): word 모드일 때 전체 단어를
        // 하나의 라이브 조합으로 재구성하려면 전체 키스트로크가 필요하다
        // (fix.replay_keys 는 마지막 음절만 담는다). buf.clear() 전에 전체
        // 시퀀스를 포착해 둔다. 비-word/역방향에선 사용하지 않으므로 무해.
        // (Windows 미러: unim-tsf/src/auto_typefix.rs:376-381)
        let all_keys: Vec<(KeyCode, ModifierState)> = buf
            .entries_vec()
            .iter()
            .map(|e| (e.keycode, e.modifier))
            .collect();

        let committed_before = u32::try_from(buf.committed_before_last_key()).unwrap_or(u32::MAX);
        let preedit_before = buf.preedit_chars_before_key();
        // 교정 후 버퍼 초기화
        buf.clear();

        // 교체는 시그널 경유로 프런트가 처리한다 — 응답의 preedit 은 비운다 (타이밍 문제 방지).
        let applied = if fix.at_boundary {
            // 단어 경계 교정: 앱에는 입력한 글 N자가 그대로 있고(경계 키의
            // 공백과 그때 확정된 한글 끝 글자는 억제돼 아직 없다) 조합은 남기지 않는다. N자를 지우고
            // 교정 단어 + 경계 키(공백)를 한 번에 확정한다 — 공백이 교정
            // 앞서 앱에 닿아 삭제에 휘말리지 않는다. 엔진은 영문 조합이
            // 없으므로 reset 후 카테고리·word 게이트만 재동기한다.
            self.reset_engine_for_fix(engine, context_id);
            step.preedit = Some(String::new());
            (fix.delete_chars, format!("{}{}", fix.commit_text, boundary_tail), String::new())
        } else if fix.replay_keys.is_empty() {
            self.finish_reverse_fix(engine, context_id, fix, &buf_ascii, committed_before, preedit_before)
        } else {
            step.preedit = Some(String::new());
            self.replay_forward_fix(engine, context_id, fix, &all_keys)
        };
        if is_wayland_context(&self.context_frontends, &self.context_windows, context_id) {
            // 순방향은 이번 키의 글자를 내보내지 않아 한 글자 덜 지운다(`build_response`).
            let chars = applied.0.saturating_sub(u32::from(step.has_replay)) as usize;
            let erased = before_fix.chars().take(chars).map(char::len_utf8).sum::<usize>();
            step.fix_bytes = u32::try_from(erased).ok();
        }
        // 되돌리기는 화면에 실제로 만든 글을 지운다. 재생이 시뮬레이터와 다르게 조합할 수 있다
        // (순아래 모음 끌어오기 등).
        self.undo_states.insert(
            context_id,
            FixUndo::new(before_fix, &applied.1, &applied.2, fix.at_boundary, word, step.current_mode),
        );
        applied
    }

    /// 교정 뒤 엔진의 조합 상태를 비운다.
    ///
    /// `InputEngine::new` 재생성(≈6.45MB 한자사전 재파싱) 대신 `reset()` + 카테고리·word 재동기.
    /// `reset` 은 `accumulate_word` 를 보존하므로(`engine.rs`) word 게이트 desired 로 명시 재동기가 필수다.
    pub(super) fn reset_engine_for_fix(&self, engine: &mut InputEngine, context_id: u32) {
        let current_category = engine.input_category();
        engine.reset();
        engine.set_input_category(current_category);
        let desired = context_desired_word_mode(
            &self.config,
            &self.context_windows,
            context_id,
        );
        engine.set_word_mode(desired);
    }

    /// 순방향: 엔진에 replay하여 preedit 상태를 만든다.
    fn replay_forward_fix(
        &self,
        engine: &mut InputEngine,
        context_id: u32,
        fix: &auto_typefix::AutoTypeFixResult,
        all_keys: &[(KeyCode, ModifierState)],
    ) -> (u32, String, String) {
        self.reset_engine_for_fix(engine, context_id);

        // Phase A2(순방향 word 라이브 조합 유지): word 모드
        // (fix.replace_composition==true)면 전체 단어를 하나의 라이브
        // 조합으로 재구성한다. fix.replay_keys 는 마지막 음절만 담으므로,
        // buf.clear() 전에 포착해 둔 all_keys(전체 키스트로크)를 재생하면
        // preedit_str()(=word_buffer+현재 음절)이 전체 한글 단어가 되어,
        // 프런트가 보유 영문 라이브 조합을 그 단어로 치환(조합 SetText)하고
        // committed=0 라이브 조합으로 계속 보유한다(이어치기). commit_text
        // 는 ""(전체가 단일 라이브 조합). 비-word 는 종전대로 마지막 음절만
        // replay 하여 바이트 동일. (Windows 미러: auto_typefix.rs:448-463)
        let (replay_commit, replay_preedit) = if fix.replace_composition
        {
            engine.set_word_mode(true);
            for (key, modifier) in all_keys {
                engine.press_key(*key, *modifier, &self.config);
            }
            // replay 결과: preedit이 전체 한글 단어
            let full_word = engine.preedit_str().to_string();
            // replay에서 발생한 commit은 무시 (전체가 라이브 조합 preedit)
            engine.clear_commit();
            (String::new(), full_word)
        } else {
            // reset 이 지운 "낱말 안 앞 글자 있음" 표시를 되살린다: 이미 문서에
            // 확정된 앞 음절(fix.commit_text)이 있으면 재생한 마지막 음절은
            // 낱말 첫 글자가 아니다(홀로 쌍초성 풀어쓰기 판정).
            if !fix.commit_text.is_empty() {
                engine.note_text_committed();
            }
            // replay 키(마지막 음절)를 엔진에 밀어넣기
            for (key, modifier) in &fix.replay_keys {
                engine.press_key(*key, *modifier, &self.config);
            }
            // replay 결과: preedit이 마지막 음절
            let last_syllable = engine.preedit_str().to_string();
            // replay에서 발생한 commit은 무시 (시그널의 commit_text에 이미 포함)
            engine.clear_commit();
            // 한자 단어 버퍼 시드(HANJA_WORD_SPEC §4.1): reset 으로 비워진
            // 최근 확정 음절 버퍼를 교정된 접두("대한민")로 채워, 곧바로
            // 한자키를 누르면 target 이 "대한민"+preedit"국" 이 되게 한다.
            // 반드시 replay·clear_commit **뒤** — replay 중 commit 델타가
            // 래퍼로 시드 위에 추가 push 되면 검증 없는 과다 삭제가 된다.
            engine.recent_clear();
            for c in fix.commit_text.chars() {
                engine.recent_push_char(c);
            }
            (fix.commit_text.clone(), last_syllable)
        };

        unim_log!(
            "ENGINE_WORKER",
            "[Engine Worker] AutoTypeFix replay(word={}): preedit={}자, commit_text={}자",
            fix.replace_composition,
            replay_preedit.chars().count(),
            replay_commit.chars().count()
        );

        // delete_chars 는 그대로 fix.delete_chars(=입력한 영문 전체 길이).
        // 하류(:1146-1149)에서 순방향 공통으로 -1 되어 최종 시그널은
        // (delete_chars-1, commit, preedit)이 된다 — 트리거 키 commit 이
        // 억제되어 앱에 N-1 자만 확정되어 있기 때문. word/비-word 동일.
        (fix.delete_chars, replay_commit, replay_preedit)
    }

    /// 역방향: 한글 조합 상태를 비우고 지울 글자 수를 센다.
    fn finish_reverse_fix(
        &self,
        engine: &mut InputEngine,
        context_id: u32,
        fix: &auto_typefix::AutoTypeFixResult,
        buf_ascii: &str,
        committed_before: u32,
        preedit_before: usize,
    ) -> (u32, String, String) {
        self.reset_engine_for_fix(engine, context_id);
        // reset 이 지운 "낱말 안 앞 글자 있음" 표시를 되살린다: 교정한 영문
        // 단어(fix.commit_text)가 공백 없이 문서에 확정된다.
        if !fix.commit_text.is_empty() {
            engine.note_text_committed();
        }

        // delete_chars = trigger 키 제외한 키스트로크의 eng_to_kor 글자 수.
        // trigger 키의 commit은 억제(final_commit=None)되고
        // preedit은 cleared(final_preedit=Some(""))되므로,
        // trigger 키가 만든 글자는 화면에 없다.
        // 따라서 trigger 전까지의 키스트로크만 시뮬하여 글자 수 산출.
        // 사용자 영문 자판은 ASCII 가 아닌 글자도 낼 수 있어 글자 단위로 자른다.
        let mut ascii_before_trigger = buf_ascii.chars();
        ascii_before_trigger.next_back();
        let kor_sim = unim::typefix::KoreanSimulator::cached(&self.config)
            .convert(ascii_before_trigger.as_str());
        // trigger 키 제외 시뮬 결과의 끝은 preedit(조합 중)이고, trigger 키의 응답이 그것을 비운다.
        // 조합은 보통 한 글자지만 두 글자로 보일 때도 있다(`process` 의 `ㄷㄴ`).
        let simulated = kor_sim.chars().count().saturating_sub(preedit_before.max(1));
        let simulated = u32::try_from(simulated).unwrap_or(u32::MAX);
        // 엔진이 확정한 글자보다 많이 지우면 그 앞의 글이 사라진다. 모델 판정은 확정한 글자 수를 그대로 쓴다.
        let real_delete = fix
            .committed_before_key
            .unwrap_or_else(|| simulated.min(committed_before));

        // P0 가드: word(라이브 조합) 모드면 확정문이 없으므로
        // 삭제를 0으로 강제한다. 그렇지 않으면 조합 이전의
        // 무관한 문서 텍스트가 삭제되어 데이터가 유실된다.
        // (fix.replace_composition == false 이면 real_delete 그대로)
        let effective_delete = effective_reverse_delete(
            fix.replace_composition,
            real_delete,
        );

        unim_log!(
            "ENGINE_WORKER",
            "[Engine Worker] 역방향 real_delete: ascii={}자, kor_sim={}자, real_delete={}, word_guard={}, effective_delete={}, layout={:?}",
            buf_ascii.chars().count(),
            kor_sim.chars().count(),
            real_delete,
            fix.replace_composition,
            effective_delete,
            self.config.engine.korean.layout
        );

        (effective_delete, fix.commit_text.clone(), String::new())
    }
}

/// 이번 키가 만든 확정문·preedit 을 버퍼에 반영한다(역방향용).
fn track_typed(buf: &mut KeystrokeBuffer, step: &KeyStep, pushed: bool) {
    // ⚠️ 리로드 flush 와의 상호작용: 설정 리로드가 조합 중에
    // 끼어들면 `rebuild_korean_context()` 가 조합 글자를
    // commit_buffer 로 밀어내고, 그 확정 텍스트가 바로 이
    // 줄에서 ATF 추적기로 들어간다. 즉 "사용자가 그 키로 확정한
    // 것" 이 아닌 글자가 역방향 후보 문자열에 섞일 수 있다.
    //
    // 지금은 **의도적으로 건너뛰지 않는다**:
    //  1) 근본 수정(`pending_korean_rebuild` 지연)으로 조합 중
    //     flush 자체가 거의 일어나지 않게 됐다.
    //  2) 남는 경우(외부 편집 등)에도 flush 된 글자는 사용자가
    //     실제로 친 자모의 확정형이라 추적기에 넣는 편이 맞다 —
    //     건너뛰면 오히려 buf 의 한글 문자열과 키스트로크 열이
    //     어긋나 역방향 교정이 엉뚱한 결과를 낸다.
    // 리로드 직후 한 번 ATF 갱신을 건너뛰는 플래그는 이 어긋남
    // 위험 때문에 채택하지 않았다.
    if pushed {
        if let Some(ref c) = step.commit {
            buf.update_on_commit(c);
        }
        if let Some(ref p) = step.preedit {
            buf.update_on_preedit(p);
        }
        // commit은 있지만 preedit 변경 없음
        // (preedit이 이전 값 유지 — 변경 없으므로 건드리지 않음)
    }
}
