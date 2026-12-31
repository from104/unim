//! 키 이벤트 싱크

use std::sync::atomic::Ordering;
use windows::core::{IUnknownImpl, GUID, Ref, Result, BOOL};
use windows::Win32::Foundation::{WPARAM, E_INVALIDARG, LPARAM, TRUE, FALSE};
use windows::Win32::UI::TextServices::{ITfContext, ITfCompositionSink, ITfKeyEventSink_Impl};
use unim::config::{CommitUnit, Config, InputCategory};
use unim::input_engine::InputEngine;
use unim::notify::NotifyEvent;
use crate::compartment;
use crate::key_handler;
use crate::popup_ipc::PopupClient;
use crate::synth_input::{RequeuedKeyScope, UserKey};
use crate::ui_element::CandidateSnapshot;

use super::{SnippetAfterLocks, UnimTextService_Impl};
use super::doc_kind::{DOC_STANDARD, foreground_process_basename};
use super::voice_focus::dbg_log_voice;

/// `WM_KEYDOWN/WM_SYSKEYDOWN` lParam 의 bit30(이전 키 상태)이 1이면 OS 자동반복
/// (키가 이미 눌려 있던 상태에서 재발생). 접근성 옵션 `ignore_key_repeat` 가
/// 조합/토글 처리에서 이 이벤트를 식별·억제하는 데 쓴다.
#[inline]
pub(super) fn is_key_repeat(lparam: LPARAM) -> bool {
    (lparam.0 & 0x4000_0000) != 0
}

/// 자동 반복으로 온 이 키를 먹기만 하고 처리하지 않을까(접근성 옵션, ATF·상용구 단축키).
pub(super) fn repeat_suppressed(engine: &InputEngine, config: &Config, kc: unim::keycode::KeyCode) -> bool {
    let modifiers = key_handler::get_modifier_state();
    engine.is_atf_hotkey(kc, modifiers)
        || engine.is_snippet_register_key(kc, modifiers)
        || (config.engine.ignore_key_repeat
            && (engine.is_toggle_key(kc)
                || (engine.wants_keypad(kc, modifiers) && kc != unim::keycode::KeyCode::KpSubtract)
                || (kc.is_character_key() && engine.input_category() == InputCategory::Korean)))
}

/// 호스트가 입력을 받지 않는다고 표시한 컨텍스트라 이 키를 앱으로 넘겨야 하는가.
///
/// QQ 류처럼 `OnTestKeyDown` 없이 `OnKeyDown` 만 호출하는 호스트에서도 동일하게
/// 키를 통과시킨다. 여기서는 소비하지 않을 키에 대해서만 조기 반환(FALSE)하고,
/// 소비 대상(한/영 전환키·ATF 토글 핫키)은 그대로 아래 `KeyDown::handle` 으로
/// 내려보내 실제 토글이 수행되게 한다.
fn passes_to_disabled_context(engine: &InputEngine, context: &ITfContext, wparam: WPARAM) -> bool {
    if !compartment::context_keyboard_disabled(Some(context)) {
        return false;
    }
    let kc = unim::keycode::KeyCode::from_win32_vk(unim_num::loword(wparam.0));
    let gate_mods = key_handler::get_modifier_state();
    let allow = crate::key_gate::keyboard_disabled_allows(
        engine.is_toggle_key(kc),
        kc.is_modifier(),
        engine.is_atf_hotkey(kc, gate_mods),
        gate_mods,
    );
    if !allow {
        crate::register::dbg_log_ev!(
            "OnKeyDown: keyboard-disabled 컨텍스트 통과",
            "OnKeyDown: keyboard-disabled 컨텍스트 통과 vk=0x{:02X}",
            unim_num::loword(wparam.0)
        );
    }
    !allow
}

/// 엔진이 세운 음성 멈춤 신호를 허브에 보낸다.
fn drain_voice_signals(engine: &mut InputEngine, popup_ipc: &mut PopupClient) {
    // 음성(Windows) 신호 드레인 — Linux engine_worker 와 같은 규칙. Esc 멈춤(`take_voice_stop`,
    // 키는 엔진이 소비)·키 입력 멈춤(`take_voice_interrupt`, 키는 평소대로 처리 — 설정이 continue 면 안 선다).
    // 보낸 직후 듣는 중 표시를 내려(Linux `note_stop_requested`) 반복 Esc 가 앱에 새지 않게 하고,
    // 같은 키의 중복 신호를 막는다. 허브가 다음 `voice_active` 로 확정한다.
    if engine.take_voice_stop() {
        dbg_log_voice("Esc → voice_stop");
        popup_ipc.send_voice_stop();
        crate::voice_commit::set_active(false);
        engine.set_voice_active(false);
    }
    if engine.take_voice_interrupt() {
        dbg_log_voice("키 입력 → voice_interrupt");
        popup_ipc.send_voice_interrupt();
        crate::voice_commit::set_active(false);
        engine.set_voice_active(false);
    }
}

/// 접근성 UI element 에 보일 (조합 글, 후보)의 복사본을 뜬다.
fn ui_snapshots(engine: &InputEngine, popup_ipc: &PopupClient) -> (Option<String>, Option<CandidateSnapshot>) {
    let reading = if engine.is_composing() {
        let p = engine.preedit_str();
        if p.is_empty() {
            None
        } else {
            Some(p.to_string())
        }
    } else {
        None
    };
    let candidate = if popup_ipc.is_active() {
        let home = engine.home_row_labels().to_string();
        engine.popup_state().map(|st| {
            crate::ui_element::candidate_snapshot_from_view_model(&st.view_model(&home))
        })
    } else {
        None
    };
    (reading, candidate)
}

/// 확정 단위 설정·앱·문서 종류로 단어 모드를 켤지 정한다. `uncooperative` 는 조합을 유지하지 못하는 CUAS 앱·문서다.
pub(super) fn wants_word_mode(commit_unit: CommitUnit, is_word_app: bool, uncooperative: bool) -> bool {
    match commit_unit {
        CommitUnit::Syllable => false,
        // CUAS 문서(doc_kind)도 첫 키부터 syllable.
        CommitUnit::Word => !uncooperative,
        // Smart: 화이트리스트(winword/wmux)만 word, 비협조앱은 syllable 강제.
        CommitUnit::Smart => is_word_app && !uncooperative,
    }
}

/// 한자 팝업 중 포커스가 떠난 문서에 남겨야 할 것.
pub(super) enum HanjaLeftover {
    /// 오버레이에만 있던 글 — 옛 컨텍스트에 넣는다.
    Recommit(String),
    /// 문서에 떠 있는 조합 — 그대로 글로 확정한다.
    KeepLive,
}

/// 포커스가 옮겨질 때 열려 있던 한자 팝업을 닫고, 떠난 문서에 남겨야 할 것을 돌려준다.
pub(super) fn drop_hanja_popup(
    engine: &mut InputEngine,
    preserve_live_compose: bool,
    prev_comp_unsupported: bool,
) -> Option<HanjaLeftover> {
    // ── 한자 팝업 중 포커스 이탈 (HANJA_WORD_SPEC §2.7) — 아래 두 분기 공통 ──
    //   종전엔 bare engine.reset() 이 한자 상태를 버렸고, 스킵 분기는 한자 모드가
    //   남아 (popup_ipc.hide() 는 실행되므로) 다음 키가 팝업 dispatch 로 샜다.
    //   - 정상 앱: 조합 텍스트는 앱이 OnCompositionTerminated 로 문서에 남기므로
    //     재커밋하지 않는다(중복 삽입 방지). 단 cancel_hanja 는 엔진 preedit 까지
    //     비우므로, 조합이 아직 살아 있으면(전이 포커스) 문서 텍스트를 keep 으로
    //     확정해 둔다 — 안 하면 다음 키의 update_composition 이 "국" 을 덮어쓴다.
    //   - 오버레이 앱(떠나는 컨텍스트가 composition 미지원): preedit 이 창에만
    //     있으므로 스킵 분기가 아니면 옛 컨텍스트에 삽입을 시도한다.
    if !engine.is_hanja_mode() {
        return None;
    }
    let t = engine.hanja_cancel_text();
    engine.cancel_hanja();
    if !preserve_live_compose && prev_comp_unsupported && !t.is_empty() {
        return Some(HanjaLeftover::Recommit(t));
    }
    crate::register::dbg_log("hanja popup dropped on focus change");
    (!prev_comp_unsupported).then_some(HanjaLeftover::KeepLive)
}

/// `OnKeyDown` 의 자동 반복 억제. 우리가 다시 보낸 키는 사용자가 아직 누르고 있으면 반복으로 표시돼
/// 오지만 처음 친 키라 억제하지 않는다.
fn swallow_repeat(
    user_key: UserKey,
    lparam: LPARAM,
    engine: &InputEngine,
    config: &Config,
    wparam: WPARAM,
) -> bool {
    let vk = unim_num::loword(wparam.0);
    if user_key == UserKey::Requeued
        || !is_key_repeat(lparam)
        || !repeat_suppressed(engine, config, unim::keycode::KeyCode::from_win32_vk(vk))
    {
        return false;
    }
    crate::register::dbg_log_ev!(
        "OnKeyDown: 자동반복 억제(ignore_key_repeat)",
        "OnKeyDown: 자동반복 억제 vk=0x{:02X}",
        vk
    );
    true
}

impl UnimTextService_Impl {
    /// 떠 있는 화면 키보드·숫자패드 팝업에 실제로 누른 글쇠를 알린다. 비밀번호 칸과 입력기를 끈 칸
    /// (Chromium 의 비밀번호 칸이 그렇다)의 글쇠는 넘기지 않는다. 락을 쥐지 않고 부른다.
    fn echo_key(&self, context: Option<&ITfContext>, wparam: WPARAM, lparam: LPARAM, up: bool) {
        if up {
            crate::caret_guard::note_key_up();
        } else {
            crate::caret_guard::note_key_down(is_key_repeat(lparam));
        }
        if !unim_windows_common::key_echo::watched()
            || context.is_none()
            || compartment::context_keyboard_disabled(context)
            || self.engine.lock().unwrap().content_purpose().should_block_hangul()
        {
            return;
        }
        unim_windows_common::key_echo::send(wparam.0, lparam.0, up);
    }

    /// 합성 삭제가 끝나기 전에 온 사용자 키를 큐 뒤로 보낸다(`synth_input::requeue_user_key`).
    /// 엔진·설정 락을 쥐지 않고 부른다.
    fn requeue_ahead_of_deletes(&self, wparam: WPARAM, lparam: LPARAM) -> UserKey {
        const VK_INSERT: u16 = 0x2D;
        let vk = unim_num::loword(wparam.0);
        let kc = unim::keycode::KeyCode::from_win32_vk(vk);
        let m = key_handler::get_modifier_state();
        let inert = key_handler::leaves_text_alone(vk);
        let plain = !(m.shift || m.control || m.alt || m.super_key);
        if (inert || vk == VK_INSERT)
            && plain
            && !kc.is_modifier()
            && !matches!(vk, 0x10..=0x12)
            && crate::synth_input::replacement_in_flight()
        {
            // 평소 경로로 보내면 보류 꼬리(마지막 음절)를 미룬 키보다 뒤에 확정한다.
            let engine = self.engine.lock().unwrap();
            if !(engine.is_toggle_key(kc)
                || engine.is_hanja_press(kc, m)
                || engine.is_atf_hotkey(kc, m)
                || engine.is_snippet_register_key(kc, m))
            {
                return UserKey::Aside;
            }
        }
        if inert {
            return UserKey::Fresh;
        }
        // 켬/끔 키(Insert)는 다시 보내면 도로 바뀌고, 단축키와 앱이 처리할 Shift+키는 그때의 수정자를
        // 되살릴 수 없다.
        let movable = vk != VK_INSERT
            && !(m.control || m.alt || m.super_key)
            && (!m.shift || kc.is_character_key());
        let ignored_repeat = is_key_repeat(lparam)
            && repeat_suppressed(&self.engine.lock().unwrap(), &self.config.lock().unwrap(), kc);
        crate::synth_input::requeue_user_key(vk, m, movable, ignored_repeat)
    }
}

/// 앱이 `OnTestKeyDown` 을 부르는지 가리기 위해 실제 사용자 키다운을 센다.
fn count_user_key() {
    // sink 비대칭 감지: 여기 도달 = 합성 echo 가 아닌 **실제 사용자 키다운**.
    // OnTestKeyDown 발화 카운터(note_test_key_down)와 대비해, test==0 && kd>=2 면
    // 이 앱(wmux/Blink)은 committed TSF 편집이 화면에 렌더 안 되므로 삭제를 synth 로 보낸다.
    crate::synth_input::note_user_key_down();
    // [진단] 앱의 OnTestKeyDown 발화 여부 판별용(device-QA). test>0 = Case A(네이티브
    // 유지, 안전) / test==0 = Case B(committed 삭제 synth 라우팅). Chrome/Electron 이
    // 어느 쪽인지 이 로그로 확정한다. UNIM_DEBUG_LOG 미설정 시 비용 0.
    let (t, k) = crate::synth_input::sink_counters();
    crate::register::dbg_log(&format!("sink: test={t} kd={k}"));
}

// ── ITfKeyEventSink ──
// v0.58: 출력 파라미터(pfEaten)가 반환값으로 변경되지 않고 raw pointer로 유지

/// 앱이 처리할 키(화살표 등) 뒤에는 캐럿이 옮겨졌을 수 있어 앞 글자를 끌어오지 않는다. 터미널처럼
/// `OnTestKeyDown` 을 부르지 않는 앱은 `OnKeyDown` 에서만 알 수 있다. 수정자만 누른 것은 뺀다.
fn forget_pull_after_passthrough(engine: &mut InputEngine, eaten: bool, vk: u16) {
    let modifier = unim::keycode::KeyCode::from_win32_vk(vk).is_modifier() || matches!(vk, 0x10..=0x12);
    if !eaten && !modifier {
        engine.forget_vowel_pull_run();
    }
}

impl ITfKeyEventSink_Impl for UnimTextService_Impl {
    fn OnSetFocus(&self, _fforeground: BOOL) -> Result<()> {
        // 포커스 전환(입력 비활성 시점)에 config 변경을 즉시 확인해 reload.
        self.maybe_reload_config(false);
        // 포커스 이동 시마다 AutoTypeFix 버퍼 초기화 (engine_worker handle_focus_in 대응).
        // reload 시 maybe_reload_config 가 이미 reset 했더라도 idempotent 하므로 안전.
        //
        // Excel 셀 첫타 ATF 유실 대응(가설·확신낮음): 직전 키 직후 같은 프로세스로 발생한
        // 스퓨리어스 포커스(3중 게이트)면 ATF 버퍼 reset 을 스킵해 첫 타를 보존한다.
        // 게이트 밖(정상 앱 전환·포커스 이탈)은 기존대로 reset(무회귀).
        let cur_proc = foreground_process_basename();
        if !self.atf_reset_should_skip(cur_proc.as_deref()) {
            self.atf_state.lock().unwrap().reset_on_focus();
        }
        Ok(())
    }

    fn OnTestKeyDown(
        &self,
        pic: Ref<'_, ITfContext>,
        wparam: WPARAM,
        lparam: LPARAM,
    ) -> Result<BOOL> {
        // sink 비대칭 감지: 이 앱이 OnTestKeyDown 을 발화함을 기록(합성/사용자 무관).
        // wmux/Blink 는 이 경로를 아예 안 타므로 test==0 로 남아 committed 삭제가 synth 로
        // 라우팅된다(composition.rs ReplaceSurrounding sink_asymmetric 게이트).
        crate::synth_input::note_test_key_down();
        // ATF SendInput 폴백(synth_input)이 주입한 합성 키는 엔진을 거치지 않고
        // 식별: BS/유니코드는 통과(앱이 직접 처리), 센티널은 소비(OnKeyDown 에서
        // replay preedit composition 시작). 어떤 락 취득보다 먼저 검사해야 한다.
        if let Some(eaten) = crate::synth_input::observe_test_key_down(unim_num::loword(wparam.0)) {
            // R6b 게이트: 머리 배치 echo 전량 복귀(PENDING==0) + 보류 꼬리 존재 → 라이브 꼬리
            // 트리거. OnTestKeyDown 은 edit session 불가 → wndproc(WM_UNIM_TAIL)에 위임
            // (1회성 take 로 중복 무해).
            if crate::synth_input::tail_gate_ready()
                && let Some(w) = self.rev_window.lock().unwrap().as_ref() {
                    w.post_tail();
                }
            return Ok(BOOL::from(eaten));
        }
        self.echo_key(pic.as_ref(), wparam, lparam, false);
        if Self::swallow_while_deferred(wparam) {
            return Ok(TRUE);
        }
        // R6b: 합성 echo 가 아닌 실제 사용자 키 관찰 시점 → fragile 라이브 꼬리 가드
        // 해제(M-3). 연장(update_composition)·passthrough-commit(navkey)·무관키 전부 공통 통과.
        crate::synth_input::clear_tail_live();
        // 설정·자판 파일 변경 확인 — 영문 모드에서는 키가 소비되지 않아 OnKeyDown 이 안 오므로
        // (예: ATF 를 막 켠 뒤 첫 영문 단어) 키 검사마다 점검한다. 300ms 스로틀은 OnKeyDown 과
        // 공유하므로 디스크 접근은 늘지 않는다. 락을 잡기 전에 호출해야 한다.
        self.maybe_reload_config(true);
        // Global 한/영 공유 — 다른 프로세스가 바꿨다면 키 소비 판정 전에 맞춘다(영문 모드는 키가 소비되지
        // 않아 OnKeyDown 이 오지 않으므로 여기서도 해야 한다). 락 밖에서 호출.
        self.adopt_shared_mode(false);
        // 상용구 켜기 게이트 — 영문 글자 키 소비 판정(`test_key_down`)이 이 값을 본다. 락 밖.
        self.reapply_snippet_gate();
        // 판정을 메서드로 떼어 모든 반환 경로를 한 곳에서 본다 — 음성 듣는 중에 앱으로 넘어가는(미소비) 키를
        // "키 입력 멈춤"으로 센다(엔진 press_key 는 소비된 키만 본다). 락은 메서드가 끝나며 풀린다.
        let eaten = self.test_key_eaten(pic.as_ref(), wparam, lparam);
        // 소비하지 않은 키는 엔진이 보지 못한 채 앱이 처리한다(캐럿 이동·편집·단축키 등) — 상용구
        // 꼬리와 최근 확정 음절(한자 단어)이 문서와 어긋나므로 비운다. 글을 숨기는 CUAS 문서는 지우기
        // 전에 대조할 수 없어, 남겨 두면 옮겨진 캐럿 앞의 엉뚱한 글자를 지운다. 수정자 키 자체의 눌림은 글을 바꾸지
        // 않으므로(Shift+글자의 앞 단계) 제외한다. 꼬리가 비면 다음 글자 키에서 문서의 커서 앞
        // 글자로 새 글의 경계를 다시 알아낸다(`KeyDown::handle`).
        if !eaten {
            let raw_vk = unim_num::loword(wparam.0);
            if !key_handler::leaves_text_alone(raw_vk) {
                self.engine.lock().unwrap().forget_text_before_caret();
                // 자동 교정도 같다 — 앱이 처리한 키 뒤에는 커서 앞이 교정문도, 방금 친 글도 아닐 수 있다.
                self.atf_state
                    .lock()
                    .unwrap()
                    .note_passthrough(
                        unim::keycode::KeyCode::from_win32_vk(raw_vk),
                        key_handler::get_modifier_state(),
                        crate::caret_guard::key_stamp(),
                    );
            }
        }
        if crate::voice_commit::active() && !eaten {
            self.voice_passthrough_key_hint(wparam);
        }
        Ok(BOOL::from(eaten))
    }

    fn OnKeyDown(&self, pic: Ref<'_, ITfContext>, wparam: WPARAM, lparam: LPARAM) -> Result<BOOL> {
        // [imm32 진입 진단] OnKeyDown 무조건 진입 로그. OnTestKeyDown 은 찍히는데
        // OnKeyDown 이 안 찍히면(=test 만 FALSE 반환) 키 라우팅 단절 지점 식별 가능.
        crate::register::dbg_log_ev!(
            "OnKeyDown ENTER",
            "OnKeyDown ENTER vk=0x{:02X}",
            unim_num::loword(wparam.0)
        );
        let context = pic.as_ref().ok_or(E_INVALIDARG)?;
        // §11.G 역채널 마우스 확정용으로 최신 컨텍스트 보관 (clone, TSF STA 스레드).
        *self.last_context.lock().unwrap() = Some(context.clone());
        // D3: 활성 context 에 ITfTextEditSink 를 advise(OnEndEdit read-back 게이트용).
        // context 동일 시 즉시 반환하므로 매 키 호출 비용은 미미하다.
        self.advise_text_edit_sink(context);
        // ATF SendInput 폴백의 합성 BS 키 처리(b1 Phase1 BS×N 복귀분).
        match crate::synth_input::observe_key_down(unim_num::loword(wparam.0)) {
            Some(crate::synth_input::SynthKeyAction::PassThrough) => return Ok(FALSE),
            None => {}
        }
        // `OnTestKeyDown` 을 부르지 않는 앱도 있다. 두 번 알려도 비추는 것은 같다.
        self.echo_key(Some(context), wparam, lparam, false);
        // 교정이 보낸 Backspace 보다 먼저 온 키는 순서를 맞추려고 큐 뒤로 다시 보낸다.
        let _scope = RequeuedKeyScope;
        let user_key = self.requeue_ahead_of_deletes(wparam, lparam);
        if matches!(user_key, UserKey::Later | UserKey::Aside) {
            return Ok(BOOL::from(user_key == UserKey::Later));
        }
        count_user_key();
        if Self::swallow_while_deferred(wparam) { return Ok(TRUE); }
        self.flush_pending_before_key(wparam);
        self.refresh_before_key(context);
        // Phase 4 — 포커스 창이 학습된 CUAS(즉시-terminate 브리지)인지 판정(영문 라이브 보유
        // 게이트). cuas_windows 는 GetFocus().0 로 키잉되므로 동일 기준 사용. 시스템콜이라
        // 엔진 락 밖에서 먼저 구한다(락 보유 중 시스템콜 금지). Word 는 미등록 불변식 → false.
        // CUAS 문서로 확정된 문서도 포함한다 — C2 수정 뒤에는 Telegram 이 더는 즉시 종료로
        // 학습되지 않으므로, 학습에만 걸면 대상① 대조 생략·재변환(§2.2.3·§2.4c)이 꺼진다.
        let known_cuas = self.focus_is_cuas();
        // 한자 재변환(HANJA_WORD_SPEC §2.4c) — CUAS 조합-only 문서에서 idle 한자키면 앱에
        // IMR_RECONVERTSTRING 을 묻는다. 앱 코드로 곧장 들어가므로 아래 락보다 앞에서.
        let reconv = if known_cuas {
            self.hanja_reconvert_probe(context, wparam)
        } else {
            None
        };
        // 상용구 부수 동작(등록 창·Backspace 돌려주기)은 아래 락이 모두 풀린 뒤에 한다.
        // 지역 변수는 선언 역순으로 해제되므로, 락보다 먼저 선언한 이 값이 락보다 늦게 실행된다.
        let mut snippet_after = SnippetAfterLocks::default();
        let mut engine = self.engine.lock().unwrap();
        // ATF 토글 핫키 드레인 시 config.engine.auto_typefix 플래그를 반전하므로 mut.
        let mut config = self.config.lock().unwrap();

        // ── 접근성: 조합키 자동반복 억제 (ignore_key_repeat, 지체장애) ──
        // OnTestKeyDown 가드와 동일 조건. OnTestKeyDown 이 미발화하는 앱
        // (wmux/xterm.js 등)에서도 여기서 반복을 차단하도록 이중 가드.
        // 반복 이벤트(lParam bit30)이고 옵션이 켜졌으며 토글키 또는 한글모드 문자키면
        // 소비만 하고 엔진 처리를 건너뛴다 → 자모 연타·토글 진동 억제.
        // ATF 토글 핫키의 반복은 ignore_key_repeat 무관하게 항상 억제(OnTestKeyDown 동일).
        if swallow_repeat(user_key, lparam, &engine, &config, wparam) {
            return Ok(TRUE);
        }

        let mut comp_mgr = self.composition_mgr.lock().unwrap();
        let mut popup_ipc = self.popup_ipc.lock().unwrap();
        let mut preedit_win = self.preedit_window.lock().unwrap();
        let mut atf_state = self.atf_state.lock().unwrap();
        let tid = self.client_id();
        let comp_sink: ITfCompositionSink = self.to_interface();

        self.retry_composition_at_boundary(&engine, &comp_mgr);

        // ── TSF keyboard-disabled 컨텍스트 게이트 (OnTestKeyDown 과 대칭) ──────
        // 조합 중·보유 영문·팝업 활성일 때는 적용하지 않는다(조합 잔류 방지 — 기존
        // 커밋/리셋 경로가 정리하도록 둔다).
        if !popup_ipc.is_active()
            && !engine.is_composing()
            && !comp_mgr.english_hold_active()
            && passes_to_disabled_context(&engine, context, wparam)
        {
            return Ok(FALSE);
        }

        // 갭1: 키 처리 전후 모드 비교를 위해 이전 카테고리 저장.
        let prev_category = engine.input_category();

        // 상황 알림: 이 키에서 생기는 이벤트(ATF 교정·억제·학습, 한/영 전환 차단)의 문서 id 를
        // 키 처리 전에 알려 둔다. notify 락은 리프(다른 락을 안 잡는다)라 중첩 취득해도 안전하다.
        atf_state.set_notify_context(self.notify.lock().unwrap().focus_id());
        // 이 키의 나머지 알림 이벤트(기능 토글·모드 변경) — 끝에서 ATF 쪽 이벤트와 한 묶음으로 심사한다.
        let mut notify_evs: Vec<NotifyEvent> = Vec::new();

        // 음성(Windows): 듣는 중 여부를 엔진에 알린다(리로드로 엔진이 새로 만들어졌어도 정확).
        let voice_on = crate::voice_commit::enabled();
        if voice_on {
            engine.set_voice_active(crate::voice_commit::active());
        }
        let outcome = key_handler::KeyDown {
            engine: &mut engine,
            config: &config,
            comp_mgr: &mut comp_mgr,
            popup: &mut popup_ipc,
            preedit_win: &mut preedit_win,
            atf_state: &mut atf_state,
            context,
            tid,
            wparam,
            comp_sink: &comp_sink,
            composition_unsupported: self.composition_unsupported.load(Ordering::SeqCst),
            fallback_pending: &self.fallback_pending,
            known_cuas,
            standard_doc: self.doc_kind.load(Ordering::SeqCst) == DOC_STANDARD,
            reconv: reconv.as_ref(),
            reconv_live: &mut self.reconv_live.lock().unwrap(),
        }
        .handle();

        forget_pull_after_passthrough(&mut engine, outcome.eaten, unim_num::loword(wparam.0));

        // 상용구 등록 단축키(설정 앱의 등록 창)·거부된 되돌리기(먹은 Backspace 를 앱에 돌려준다).
        // 실행은 함수를 나갈 때 락이 모두 풀린 뒤(`SnippetAfterLocks`).
        snippet_after.reserve(outcome.snippet);

        if voice_on {
            drain_voice_signals(&mut engine, &mut popup_ipc);
        }

        notify_evs.extend(self.drain_atf_toggle(&mut engine, &mut config));

        notify_evs.extend(self.sync_mode_change(&engine, &config, prev_category));

        // ATF 쪽 이벤트와 이 키의 이벤트를 한 묶음으로 심사한다(규칙 6).
        let mut evs = atf_state.take_notify_events();
        evs.append(&mut notify_evs);
        self.dispatch_notify(evs, &engine, &config, &mut popup_ipc);

        if outcome.atf_fallback {
            self.note_atf_fallback();
        }

        // ── I8 접근성 UI element 스냅샷 수집 ────────────────────────────────
        // 키 처리 직후 엔진/팝업 상태(소유 복사본)를 뜬다. 실제 COM 통지는 아래에서
        // 락을 정리한 뒤 수행(재진입 최소화). 조합 중이면 preedit 을 reading 으로,
        // 팝업 활성이면 현재 페이지 후보를 candidate 로 노출한다.
        let (ui_reading, ui_candidate) = ui_snapshots(&engine, &popup_ipc);

        // ── b1 Phase2 예약 ──────────────────────────────────────────────────
        // synth 폴백이 Phase1(BS×N)만 했고 삽입은 보류 중이다. 락을 모두 해제한 뒤
        // SetTimer 로 Phase2(삽입)를 예약한다. SendInput·BS 가 Blink 문서에 적용될
        // 시간(FLUSH_DELAY_MS)을 벌어 삭제↔삽입이 같은 배치에 안 섞이게 한다.
        if outcome.schedule_flush {
            // engine/comp/popup/preedit/atf 락 해제(SetTimer·degrade 시 flush 가
            // 동일 락을 재취득하므로 데드락 방지).
            drop(atf_state);
            drop(preedit_win);
            drop(popup_ipc);
            drop(comp_mgr);
            drop(config);
            drop(engine);

            self.schedule_flush(&comp_sink);
        }

        self.arm_deferred_poll();
        // ── I8 접근성 UI element 통지 ──────────────────────────────────────
        // 위에서 뜬 소유 스냅샷으로 조합/후보 UI element 를 show/update/hide 한다.
        // (schedule_flush=true 경로에서는 엔진 락이 이미 해제됐고, false 경로에서도
        //  소유 복사본만 쓰므로 재진입/데드락이 없다.)
        self.sync_ui_elements(ui_reading.as_ref(), ui_candidate.as_ref(), Some(context));

        Ok(BOOL::from(outcome.eaten))
    }

    fn OnTestKeyUp(
        &self,
        pic: Ref<'_, ITfContext>,
        wparam: WPARAM,
        lparam: LPARAM,
    ) -> Result<BOOL> {
        self.echo_key(pic.as_ref(), wparam, lparam, true);
        Ok(FALSE)
    }

    fn OnKeyUp(&self, pic: Ref<'_, ITfContext>, wparam: WPARAM, lparam: LPARAM) -> Result<BOOL> {
        self.echo_key(pic.as_ref(), wparam, lparam, true);
        Ok(FALSE)
    }

    fn OnPreservedKey(&self, _pic: Ref<'_, ITfContext>, _rguid: *const GUID) -> Result<BOOL> {
        // 현재 PreserveKey 로 등록하는 키가 없으므로 호출되지 않는다.
        // 한/영·한자는 OnKeyDown 경로에서 처리한다.
        Ok(FALSE)
    }
}
