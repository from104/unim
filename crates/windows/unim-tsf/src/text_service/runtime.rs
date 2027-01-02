//! 키·포커스 처리에서 함께 쓰는 COM 쪽 도우미

use std::sync::atomic::Ordering;
use std::sync::Arc;
use std::time::Instant;
use windows::core::{Interface, IUnknownImpl, GUID, Result};
use windows::Win32::Foundation::{HWND, WPARAM, LPARAM};
use windows::Win32::UI::Input::KeyboardAndMouse::GetFocus;
use windows::Win32::UI::TextServices::{ITfThreadMgr, ITfContext, ITfLangBarItem, ITfLangBarItemButton, ITfCompositionSink, ITfTextEditSink, ITfSource, ITfEditRecord, GUID_PROP_INPUTSCOPE, TF_GTP_NONE, ITfRange, ITfLangBarItemMgr};
use unim::config::{Config, InputCategory};
use unim::input_engine::{
    AtfToggleKind, InputEngine,
};
use unim::notify::NotifyEvent;
use crate::compartment;
use crate::composition::CompositionManager;
use crate::key_handler;
use crate::lang_bar::UnimLangBarButton;
use crate::popup_ipc::PopupClient;

use super::{FLUSH_DELAY_MS, FLUSH_TIMER_ID, UnimTextService_Impl};
use super::doc_kind::{DOC_CHROMIUM, classify_doc, process_basename_for_hwnd};
use super::key_sink::{HanjaLeftover, is_key_repeat, repeat_suppressed};
use super::rev_window::{RevWindow, RevWndContext, insert_live_hwnd};

// ── COM 콜백(ActivateEx·OnTestKeyDown·OnKeyDown·OnSetFocus)을 이루는 단계들 ──

impl UnimTextService_Impl {
    /// 랭귀지바 버튼을 만들어 등록한다.
    pub(super) fn add_langbar_button(&self, thread_mgr: &ITfThreadMgr, tid: u32) -> Result<()> {
        // ── 랭귀지바 버튼 등록 ──────────────────────────────────────────────
        unsafe {
            if let Ok(lbmgr) = thread_mgr.cast::<ITfLangBarItemMgr>() {
                // 공유 상태 Arc (이미 new() 에서 생성됨 — 불변식). None 은 논리상
                // 도달 불가하나, Activate 는 COM 콜백이라 panic=abort 하에서
                // .expect() 패닉이 host 를 abort 시킨다. expect 대신 로그 후
                // 랭귀지바 버튼 등록만 스킵한다(입력 기능 자체엔 무영향).
                let state_opt = self.langbar_state.lock().unwrap().clone();
                if let Some(state_arc) = state_opt {
                    // compartment 동기화용 thread_mgr + tid 주입. 이후 state.update()
                    // (OnKeyDown · 랭귀지바 클릭 양쪽)가 OS 입력 표시기를 갱신한다.
                    state_arc.set_tsf(thread_mgr.clone(), tid);
                    // 갭2: engine Arc · config Arc 를 버튼에 주입
                    let btn = UnimLangBarButton::new(
                        state_arc,
                        Arc::clone(&self.engine),
                        Arc::clone(&self.config),
                        Arc::clone(&self.notify),
                        Arc::clone(&self.popup_ipc),
                    );
                    // ITfLangBarItemButton → ITfLangBarItem (계층 관계) 으로 캐스팅
                    let btn_button: ITfLangBarItemButton = btn.into();
                    let btn_item: ITfLangBarItem = btn_button.cast()?;
                    let _ = lbmgr.AddItem(&btn_item);
                    // COM 참조 보관 (Deactivate 시 RemoveItem 용)
                    let btn_button2: ITfLangBarItemButton = btn_item.cast()?;
                    *self.langbar_btn.lock().unwrap() = Some(btn_button2);
                    *self.langbar_item.lock().unwrap() = Some(btn_item);
                } else {
                    crate::register::dbg_log(
                        "langbar_state 미초기화(불변식 위반) → 랭귀지바 버튼 등록 스킵",
                    );
                }
            }
        }
        Ok(())
    }

    /// 팝업 마우스 클릭을 받는 역채널 창을 만든다.
    pub(super) fn arm_reverse_channel(&self, thread_mgr: &ITfThreadMgr, tid: u32) {
        // ── §11.G 역채널 message-only 창 생성 (마우스 클릭 적용 경로) ──────────
        // 실패해도 IME 무영향 — 역채널(마우스)만 비활성, 키보드 입력은 정상.
        let rev = self.popup_ipc.lock().unwrap().rev_channel();
        let comp_sink: ITfCompositionSink = self.to_interface();
        let ctx = Box::new(RevWndContext {
            engine: Arc::clone(&self.engine),
            config: Arc::clone(&self.config),
            composition_mgr: Arc::clone(&self.composition_mgr),
            popup_ipc: Arc::clone(&self.popup_ipc),
            last_context: Arc::clone(&self.last_context),
            rev,
            comp_sink,
            tid,
            suppress_cuas_learn: Arc::clone(&self.suppress_cuas_learn),
            composition_unsupported: Arc::clone(&self.composition_unsupported),
            preedit_window: Arc::clone(&self.preedit_window),
            fallback_pending: Arc::clone(&self.fallback_pending),
            atf_state: Arc::clone(&self.atf_state),
            voice_doc: Arc::clone(&self.voice_doc),
            thread_mgr: thread_mgr.clone(),
        });
        match RevWindow::create(ctx) {
            Some(w) => {
                *self.rev_window.lock().unwrap() = Some(w);
                crate::register::dbg_log("popup_rev: reverse channel armed (message-only HWND)");
            }
            None => {
                crate::register::dbg_log(
                    "popup_rev: reverse channel NOT armed (window create failed) — mouse disabled",
                );
            }
        }
    }

    /// 활성화 시점에 이미 포커스된 문서의 상태(비밀번호·앱 규칙·음성)를 맞춘다.
    pub(super) fn sync_focused_doc(&self, thread_mgr: &ITfThreadMgr, tid: u32) {
        // ── 음성(Windows): 활성화 시점에 이미 포커스된 문서 ─────────────────────
        // CUAS(일반 Win32·WinForms) 앱은 첫 칸에 포커스가 간 뒤에야 입력기가 활성화되기도 해서 그 칸의
        // OnSetFocus 가 오지 않는다 → 허브가 포커스 주인을 모른 채 다른 칸 클릭을 "첫 주인"으로 받아
        // 칸 이동 멈춤이 빠지고 첫 칸 받아쓰기는 no_focus 로 거절됐다(VM 실측 2026-12-12).
        // SampleIME `_InitFocus` 처럼 지금 포커스 문서를 한 번 알린다(음성 미설치면 no-op).
        // 비밀번호 칸에서 활성화된 경우도 같은 이유로 OnSetFocus 가 오지 않는다 — 여기서 목적을
        // 반영하지 않으면 그 칸에서 한글 조합·ATF 버퍼·팝업이 비밀번호를 다룬다.
        if let Ok(doc) = unsafe { thread_mgr.GetFocus() } {
            let is_password = crate::input_scope::focus_is_password(Some(&doc), tid);
            // 무조건 반영한다 — 같은 인스턴스가 Deactivate→ActivateEx 로 재사용되면 앞서
            // 비밀번호 칸에서 걸린 Password 가 남아 일반 칸에서 한글이 막힌다(OnSetFocus 와 같은 규칙).
            let purpose = if is_password {
                unim::config::ContentPurpose::Password
            } else {
                unim::config::ContentPurpose::Normal
            };
            self.engine.lock().unwrap().set_content_purpose(purpose);
            // 앱별 기본 모드도 같은 이유로 여기서 본다 — 새로 켠 앱의 첫 칸은 OnSetFocus 없이
            // 활성화되므로 그 칸에서 규칙이 빠지고 다른 창에 갔다 와야 적용됐다(VM 실측 2026-12-16,
            // unim-settings.exe 영문 규칙). OnSetFocus 와 같은 순서: 밀린 설정 리로드 → Global 채택 →
            // 규칙(채택이 맞춘 순번을 규칙이 기억해야 다음 포커스의 채택이 규칙을 덮지 않는다).
            self.maybe_reload_config(true);
            self.adopt_shared_mode(true);
            self.apply_app_rule_once();
            let is_korean =
                self.engine.lock().unwrap().input_category() == InputCategory::Korean;
            // 목적 전환·채택·규칙이 한/영을 바꿨을 수 있다(비밀번호 칸 → 영문 강제) — 표시기를 다시 맞춘다.
            crate::compartment::sync_keyboard_mode(thread_mgr, tid, is_korean);
            if crate::voice_commit::enabled() {
                self.voice_on_focus(Some(&doc), unsafe { GetFocus() }, is_password);
            }
        }
    }

    /// 앱으로 넘기는 키 앞에서 조합(보유 영문 포함)을 확정한다. 조합이 떠 있고 팝업이 없을 때만 부른다.
    ///
    /// 반환: 키의 처리를 여기서 정했으면 소비 여부, 아니면 `None`.
    fn commit_before_passthrough(
        &self,
        engine: &mut InputEngine,
        pic: Option<&ITfContext>,
        kc: unim::keycode::KeyCode,
        wparam: WPARAM,
    ) -> Option<bool> {
        // ── 버그③: 조합 중 수정자 단축키(Ctrl+J, Shift+Del 등) 패스쓰루 ──
        //
        // is_commit_passthrough_key 목록(Enter/Tab/Esc/방향/Home/End/PgUp/PgDn)에
        // 없는 수정자 조합은 OnTestKeyDown 커밋 블록을 못 타 조합이 잔류했다.
        // modifier 우선으로 먼저 검사한다(아래 navkey 블록보다 앞).
        //
        // 조건(get_modifier_state 인라인 호출):
        //   - Ctrl/Alt/Super + 비수정자  → 커밋+패스쓰루.
        //   - Shift + !is_character_key()(Del/Insert/F-keys/방향 등) → 커밋+패스쓰루.
        //   - Shift + is_character_key()(Shift+A 대문자, Shift+1=! 등) → 제외
        //     (엔진이 Korean 모드에서 이미 소비·처리하는 조합/기호 입력).
        //   - is_modifier() 단독(Ctrl/Shift/Alt/Win 누름 자체) → 제외.
        //
        // ⚠ 핵심 불변식: **수정자 키 자체의 키다운(Shift/Ctrl/Alt/Win down)에서는
        // 절대 커밋하지 않는다.** Windows 는 키다운에서 좌/우 구분 없는 제네릭
        // VK_SHIFT(0x10)/VK_CONTROL(0x11)/VK_MENU(0x12) 를 보내는데, 이를 KeyCode
        // 로 매핑하지 않으면 Unknown 이 되어 is_modifier()=false → 아래 is_combo 가
        // (m.shift && !Unknown.is_character_key()) 로 true 가 되어 조합 중 한글이
        // 커밋됐다(세벌식 시프트-자모 분리: '가'+Shift+ㅌ → '가ㅌ'). from_win32_vk
        // 에서 0x10/0x11/0x12 를 수정자로 매핑(conversion.rs)해 kc.is_modifier()=
        // true 가 되므로 is_combo=false 가 되어 조합이 보존된다. 그래도 안전망으로
        // 제네릭 VK 도 명시 차단한다(매핑 회귀 방어).
        let m = key_handler::get_modifier_state();
        let raw_vk = unim_num::loword(wparam.0);
        // 한/영 토글키(우Alt 등 — 그 자체가 수정자인 키도 toggle_keys 에 지정 가능)는
        // 수정자 단독 패스쓰루보다 먼저 판정해, 토글 동작이 죽지 않도록 한다.
        // (선례: '오른쪽 Alt 한영 토글' 결함 — toggle 검사를 가드 앞으로.)
        let is_toggle = engine.is_toggle_key(kc);
        // 수정자 키 자체의 키다운(제네릭 0x10/0x11/0x12 포함)은 조합 경계가 아니다.
        let is_bare_modifier =
            (kc.is_modifier() || matches!(raw_vk, 0x10..=0x12)) && !is_toggle;
        let is_combo = !is_bare_modifier
            && !is_toggle
            && (m.control || m.alt || m.super_key || (m.shift && !kc.is_character_key()));
        if is_bare_modifier {
            // 조합 중 수정자 단독 키다운: 조합을 깨지 않고 투명 통과(시프트-자모가
            // 같은 음절에 결합되도록 보존). 보유 영문(Phase 4)도 동일 — Shift 단독 키다운
            // (대문자 입력 등)에서 보유를 깨지 않는다. 토글키(우Alt 등)는 is_toggle 로 제외돼
            // 아래 test_key_down 의 is_toggle 분기가 소비/토글을 처리한다.
            crate::register::dbg_log_ev!(
                "OnTestKeyDown: modifier keydown 조합 보존(투과)",
                "OnTestKeyDown: modifier keydown 조합 보존(투과) vk=0x{:02X}",
                raw_vk
            );
            return Some(false);
        }
        if is_combo
            && let Some(context) = pic {
                // D-1: 이 분기는 test_key_down(key_handler.rs) 보다 먼저 반환하므로
                // (조합 중 수정자 조합은 여기서 커밋+패스쓰루로 끝남) 거기 심어둔
                // try_auto_english_combo 호출이 이 케이스엔 도달하지 않는다. 조합
                // 중(정확히 CHANGELOG 결함이 지목한 시나리오) Ctrl+B 같은 자동 영문
                // 전환 조합이 무시되지 않도록 여기서도 같은 멱등 헬퍼를 불러 입력
                // 카테고리만 미리 전환해 둔다 — commit_for_passthrough 의 preedit
                // flush 와는 독립적(헬퍼는 카테고리 필드만 건드림)이라 순서 무관.
                engine.try_auto_english_combo(kc, m);
                // 상용구 등록 단축키는 조합을 확정한 뒤 소비한다(OnKeyDown 이 불려 등록 창을 띄운다).
                // 나머지 수정자 조합은 종전대로 확정 후 앱으로 통과. 되돌리기(Shift+Backspace)는
                // 조합·보유 중에는 엔진이 받지 않으므로 이 분기에서 통과시킨다.
                let snippet_register = engine.is_snippet_register_key(kc, m);
                self.commit_for_passthrough(engine, context);
                // 홀로 쌍초성 풀어쓰기 표시: Shift 만 붙은 Enter·Tab·Esc(Shift+Enter 줄바꿈 등)는
                // 코어·비조합 경로(test_key_down)와 같이 낱말 경계다. 투기적 2차 호출(조합이 이미
                // 비어 test_key_down 으로 감)과도 결과가 같다. 그 밖의 조합 키는 확정된 낱말 안 글자다.
                if matches!(kc, unim::keycode::KeyCode::Enter | unim::keycode::KeyCode::Tab | unim::keycode::KeyCode::Escape)
                    && !(m.control || m.alt || m.super_key)
                {
                    engine.note_word_boundary();
                } else {
                    engine.note_text_committed();
                }
                crate::register::dbg_log_ev!(
                    "OnTestKeyDown: commit+passthrough modifier-combo",
                    "OnTestKeyDown: commit+passthrough modifier-combo vk=0x{:02X} snippet_register={}",
                    unim_num::loword(wparam.0),
                    snippet_register
                );
                return Some(snippet_register);
            }

        // NavilIME 패턴: 조합 중 Enter/화살표/Tab/Esc 등 네비게이션 키는 여기서
        // 현재 조합을 확정하고 pIsEaten=FALSE 로 통과시킨다. 그래야 OnKeyDown 이
        // 호출되지 않아(키가 IME 에 안 먹힘) 앱이 개행·커서이동 등을 직접 처리한다.
        // (commit 을 OnKeyDown 에서 한 뒤 false 반환하면 CUAS 가 이미 claim 된 키를
        // 앱으로 안 흘려보낸다 — Enter/화살표가 동작하지 않던 원인.)
        // 팝업 활성 시에는 이 키들이 후보 내비게이션이므로 제외한다.
        if key_handler::is_commit_passthrough_key(kc)
            && let Some(context) = pic {
                self.commit_for_passthrough(engine, context);
                // 이 분기는 수정자 없는 키만 온다(수정자 조합은 위 is_combo 분기). Enter·Tab·Esc 는
                // 낱말 경계이고, 화살표 등은 확정된 조합 글이 낱말 안 글자로 남는다. 이 경로는
                // `press_key` 를 거치지 않으므로 엔진에 직접 알린다(홀로 쌍초성 풀어쓰기 판정).
                if matches!(
                    kc,
                    unim::keycode::KeyCode::Enter
                        | unim::keycode::KeyCode::Tab
                        | unim::keycode::KeyCode::Escape
                ) {
                    engine.note_word_boundary();
                } else {
                    engine.note_text_committed();
                }
                crate::register::dbg_log_ev!(
                    "OnTestKeyDown: commit+passthrough navkey",
                    "OnTestKeyDown: commit+passthrough navkey vk=0x{:02X}",
                    unim_num::loword(wparam.0)
                );
                return Some(false);
            }

        // ── 버그①: 조합 중 넘패드(NumLock ON) 숫자/기호 패스쓰루 ──
        //
        // VK_NUMPAD0..9·MULTIPLY·ADD·SEPARATOR·SUBTRACT·DECIMAL·DIVIDE(0x60-0x6F)는
        // is_character_key()=false 라,
        // 위 문자/네비/커밋 패스쓰루 게이트를 전부 통과하지 못한다. 그러면 OnKeyDown 이
        // 호출되지 않아 조합이 확정되지 않은 채 넘패드 문자가 앱에 먼저 들어가 순서가
        // 역전된다(한글 잔류 + 숫자/기호 선입력). navkey 와 동일하게 현재 조합을 먼저
        // 확정하고 pIsEaten=FALSE 로 통과시켜 "한글 확정 → 넘패드 문자" 순서를 맞춘다.
        // (Ctrl/Alt/Shift+넘패드 등 수정자 조합은 위 is_combo 분기가 이미 동일하게
        //  커밋+패스쓰루하므로 여기엔 수정자 없는 순수 넘패드만 도달한다. NumLock OFF
        //  면 VK 가 0x60-0x6F 가 아니라 VK_HOME/VK_LEFT 등이라 위 navkey 가 처리한다.)
        if key_handler::is_numpad_vk(raw_vk)
            && !engine.wants_keypad(kc, m)
            && let Some(context) = pic {
                self.commit_for_passthrough(engine, context);
                engine.note_text_committed();
                crate::register::dbg_log_ev!(
                    "OnTestKeyDown: commit+passthrough numpad",
                    "OnTestKeyDown: commit+passthrough numpad vk=0x{:02X}",
                    raw_vk
                );
                return Some(false);
            }
        None
    }

    /// Ctrl 을 뗄 때까지 미룬 되돌리기가 있을 때 온 키를 가린다. 먹기만 할 키면 `true`.
    ///
    /// 반복된 Ctrl+Z 를 앱에 넘기면 앱의 실행 취소와 되돌리기가 겹친다. 다른 키는 문서를 바꾸므로 미룬
    /// 것을 버리고 평소대로 처리한다.
    pub(super) fn swallow_while_deferred(wparam: WPARAM) -> bool {
        if !crate::synth_input::has_deferred_batch() {
            return false;
        }
        let vk = unim_num::loword(wparam.0);
        let kc = unim::keycode::KeyCode::from_win32_vk(vk);
        if kc.is_modifier() || matches!(vk, 0x10..=0x12) {
            return false;
        }
        if crate::auto_typefix::is_undo_key(kc, key_handler::get_modifier_state()) {
            return true;
        }
        crate::synth_input::discard_deferred_batch();
        false
    }

    /// 미룬 되돌리기가 있으면 Ctrl 을 뗐는지 보는 타이머를 건다.
    pub(super) fn arm_deferred_poll(&self) {
        match self.rev_window.lock().unwrap().as_ref() {
            Some(w) => w.arm_deferred_poll(),
            None => crate::synth_input::discard_deferred_batch(),
        }
    }

    /// 이 키가 자동 교정을 되돌릴 Ctrl+Z 나 Backspace 인가. 문서를 읽기만 하고 고치지 않는다.
    fn typefix_undo_ready(
        &self,
        engine: &InputEngine,
        pic: Option<&ITfContext>,
        kc: unim::keycode::KeyCode,
    ) -> bool {
        let stamp = crate::caret_guard::key_stamp();
        let Some(key) = crate::auto_typefix::UndoKey::of(kc, key_handler::get_modifier_state(), stamp) else {
            return false;
        };
        if engine.content_purpose().should_block_hangul()
            || self.composition_unsupported.load(Ordering::SeqCst)
        {
            return false;
        }
        let Some(context) = pic else { return false };
        let Some(corrected) = self.atf_state.lock().unwrap().undo_target(key, &key_handler::live_text(engine)) else {
            return false;
        };
        let comp_mgr = self.composition_mgr.lock().unwrap();
        key_handler::undo_delete_span(context, self.client_id(), &comp_mgr, &corrected).is_ok()
    }

    /// `OnTestKeyDown` 의 소비 판정. 판정에 쓰는 락은 여기서 잡고 여기서 푼다.
    pub(super) fn test_key_eaten(&self, pic: Option<&ITfContext>, wparam: WPARAM, lparam: LPARAM) -> bool {
        let mut engine = self.engine.lock().unwrap();
        let config = self.config.lock().unwrap();
        let popup_active = self.popup_ipc.lock().unwrap().is_active();
        // Phase 4 — 보유 영문 라이브 조합이 떠 있으면(영문은 engine.is_composing()=false 이므로)
        // 경계/네비게이션/조합단축 패스쓰루 게이트가 이를 조합처럼 취급해 먼저 영문 확정하게 한다.
        // (lock 순서 engine→composition 준수 — OnKeyDown 과 동일 접두.)
        let has_english_hold = self.composition_mgr.lock().unwrap().english_hold_active();

        let kc = unim::keycode::KeyCode::from_win32_vk(unim_num::loword(wparam.0));

        // ── TSF keyboard-disabled 컨텍스트 게이트 ──────────────────────────────
        //
        // 호스트가 `GUID_COMPARTMENT_KEYBOARD_DISABLED` / `GUID_COMPARTMENT_EMPTYCONTEXT`
        // 로 "이 문서는 입력을 받지 않는다"고 표시한 컨텍스트에서는 키를 소비하지
        // 않는다. Chromium 은 편집 요소 미포커스(TEXT_INPUT_TYPE_NONE)·비밀번호 칸에서
        // 이 두 값을 세팅하므로, 소비하면 스페이스 스크롤·`/` 검색·j/k 이동 등
        // 브라우저 단축키가 전부 죽는다.
        //
        // 위치: 자동반복 억제 블록보다 **앞**. 그 블록은 반복 이벤트에서 토글키/한글
        // 문자키를 소비(TRUE)하므로, 비활성 컨텍스트에서 키를 홀드하면 반복분이 먹혀
        // 스크롤이 끊긴다. 게이트를 먼저 통과시켜야 홀드 스크롤이 살아난다.
        //
        // 조합 중·보유 영문·팝업 활성일 때는 적용하지 않는다 — 그 상태는 컨텍스트가
        // 직전까지 활성이었다는 뜻이므로, 아래의 기존 커밋/패스쓰루 경로가 조합을
        // 정리하도록 둔다(조합 잔류 방지).
        if !popup_active
            && !engine.is_composing()
            && !has_english_hold
            && compartment::context_keyboard_disabled(pic)
        {
            let gate_mods = key_handler::get_modifier_state();
            let allow = crate::key_gate::keyboard_disabled_allows(
                engine.is_toggle_key(kc),
                kc.is_modifier(),
                engine.is_atf_hotkey(kc, gate_mods),
                gate_mods,
            );
            crate::register::dbg_log_ev!(
                "OnTestKeyDown: keyboard-disabled 컨텍스트 통과",
                "OnTestKeyDown: keyboard-disabled 컨텍스트 vk=0x{:02X} eaten={}",
                unim_num::loword(wparam.0),
                allow
            );
            return allow;
        }

        // ── 접근성: 조합키 자동반복 억제 (ignore_key_repeat, 지체장애) ──
        //
        // 옵션이 켜졌고 이 이벤트가 OS 자동반복(lParam bit30)이며, 대상 키가
        // 한/영 토글키이거나 한글 모드의 문자키면 소비(eaten=TRUE)만 하고 조합/
        // 토글 처리를 건너뛴다. 키 홀드 시 자모 연타·한/영 토글 진동을 막아 한 번의
        // 눌림만 처리하게 한다. OnKeyDown 도 동일 가드로 실제 엔진 처리를 차단한다.
        // 편집키(백스페이스/방향)와 영문 직접입력의 자동반복은 조건에서 제외되어
        // 통과(정상 반복 유지). 기본 OFF → 무회귀.
        //
        // 단 ATF 토글 핫키의 자동반복은 ignore_key_repeat 설정과 무관하게 항상
        // 억제한다 — 홀드 시 ATF 전체/순방향/역방향이 수십 번 뒤집히는 것을 KF_REPEAT
        // 비트로 차단한다(코어 디바운스와 이중 방어). 소비는 유지해 키가 앱으로 새지 않는다.
        //
        // 상용구 등록 단축키도 같다 — 홀드하면 등록 창이 여러 개 뜬다.
        if is_key_repeat(lparam) && repeat_suppressed(&engine, &config, kc) {
            crate::register::dbg_log_ev!(
                "OnTestKeyDown: 자동반복 억제(ignore_key_repeat)",
                "OnTestKeyDown: 자동반복 억제 vk=0x{:02X}",
                unim_num::loword(wparam.0)
            );
            return true;
        }

        // 자동 교정을 되돌리는 Ctrl+Z·Backspace — 여기서 먹어야 OnKeyDown 이 불려 원문을 되살린다. 먹지 않으면 아래
        // 수정자 조합 분기가 조합을 확정하고 앱에 넘기고, 앱의 실행 취소는 우리가 고쳐 쓴 단계를 되짚어
        // 글이 사라진다. 커서 앞이 교정문이 아니면 먹지 않는다(앱의 실행 취소 그대로).
        if !popup_active && !has_english_hold && self.typefix_undo_ready(&engine, pic, kc) {
            crate::register::dbg_log("OnTestKeyDown: 자동 교정 되돌리기 소비");
            return true;
        }

        // 조합(또는 보유 영문) 중 앱으로 넘겨야 하는 키면 먼저 확정한다.
        if !popup_active && (engine.is_composing() || has_english_hold)
            && let Some(eaten) = self.commit_before_passthrough(&mut engine, pic, kc, wparam) {
                return eaten;
            }

        // ── Phase 4(S1): 보유 영문 라이브 조합 중 Backspace 소비 ──
        //
        // 보유 영문(committed=0 라이브 조합) 편집용 Backspace 는 위 패스쓰루 게이트(수정자/
        // 조합/commit-passthrough)에 모두 해당하지 않아 아래 test_key_down 으로 떨어지는데,
        // 영문은 engine.is_composing()=false 라 거기서도 미소비(eaten=FALSE)→앱 직행→OnKeyDown
        // 미호출이 된다. 그러면 english_hold 가 불변이라 백스페이스가 무효화되고 desync 가 난다.
        // 여기서 소비(eaten=TRUE)해 OnKeyDown(KeyDown::handle)이 호출되도록 보장한다(거기서
        // english_hold pop + ATF 버퍼 동기 축소). Shift+Backspace 등 수정자 조합은 위 is_combo
        // 분기가 이미 처리(영문 확정 + 패스쓰루)하므로 여기엔 순수 Backspace 만 도달한다.
        if !popup_active && has_english_hold && kc == unim::keycode::KeyCode::Backspace {
            crate::register::dbg_log(
                "OnTestKeyDown: 보유 영문 Backspace 소비(eaten=TRUE → OnKeyDown 보장)",
            );
            return true;
        }

        key_handler::test_key_down(&mut engine, &config, wparam, pic, popup_active)
    }

    /// 앞 키가 예약해 둔 보류 삽입·재시작·꼬리를 이 키보다 먼저 끝낸다.
    pub(super) fn flush_pending_before_key(&self, wparam: WPARAM) {
        // ── b1 race-flush 가드 ──────────────────────────────────────────────
        // Phase2 타이머(FLUSH_DELAY_MS) 발화 전에 사용자가 다음 키를 누르면, 보류
        // 삽입을 **먼저** 완료하고 타이머를 끈다 → 다음 글자가 "기" 앞에 삽입되는
        // 순서 역전을 막는다. 1회성(take)이라 중복 무해. 이 키는 이 합성키가 아닌
        // 사용자 키이므로(observe_key_down 통과) 정상 처리를 이어간다.
        //
        // ⚠ 수정자 단독 키다운(Shift/Ctrl/Alt/Win down)에서는 flush 하지 않는다
        //   (v0.3.31 조합보존 불변식 보호 — 아래 is_bare_modifier 판정과 일관).
        //   따라서 이 가드는 maybe_reload_config·락 취득보다는 뒤, 그러나 실제
        //   엔진 처리(KeyDown::handle) 앞에 둔다. 여기서는 우선 수정자 판정만 하고
        //   비수정자일 때 flush 한다.
        // has_pending_insert(Phase2a 미완) 또는 has_pending_restart(Phase2b 펌프 대기)
        // 어느 쪽이든, 다음 키 처리 전에 보류분을 완료한다. restart 만 남은 상태
        // (Phase2a 는 끝났고 WM_UNIM_FLUSH2 대기 중)에서 새 키가 stale 세션A 조합 위로
        // 떨어지거나 PENDING_RESTART 가 덮어써지는 fast-typing 레이스를 막는다.
        if crate::synth_input::has_pending_insert()
            || crate::synth_input::has_pending_restart()
            || crate::synth_input::has_pending_tail()
        {
            let raw_vk = unim_num::loword(wparam.0);
            let kc = unim::keycode::KeyCode::from_win32_vk(raw_vk);
            let is_bare_modifier = kc.is_modifier() || matches!(raw_vk, 0x10..=0x12);
            if !is_bare_modifier {
                // 타이머 선점: 먼저 끄고(없으면 무해) 보류 삽입·재시작·꼬리를 완료한다.
                if let Some(w) = self.rev_window.lock().unwrap().as_ref() {
                    w.kill_flush_timer();
                }
                let comp_sink: ITfCompositionSink = self.to_interface();
                // Phase2a 보류분(있으면 A+동기 B) → 이어서 Phase2b 보류분(펌프 대기 중이던
                // 세션B). 둘 다 1회성(take)이라 중복·이중 호출 무해.
                self.flush_pending_insert(&comp_sink);
                self.flush_restart_phase_b(&comp_sink);
                // R6b: 보류 꼬리 선점 — BS 삭제 완료(PENDING<=head_residual)면 라이브 조합
                // 성립(이어지는 KeyDown::handle 이 같은 키로 "다"→"단" 연장),
                // BS 미복귀(PENDING>residual)면 FIFO degrade.
                self.flush_pending_tail(&comp_sink);
                crate::register::dbg_log_ev!(
                    "b1: race-flush (다음 키 선점)",
                    "b1: race-flush (다음 키 선점) vk=0x{:02X}",
                    raw_vk
                );
            }
        }
    }

    /// ATF 토글 단축키를 적용·저장하고 알린다. 상황 알림에 넣을 이벤트를 돌려준다.
    pub(super) fn drain_atf_toggle(&self, engine: &mut InputEngine, config: &mut Config) -> Option<NotifyEvent> {
        // ── ATF 토글 핫키 드레인 (press_key 매칭분 소비) ──
        // press_key 가 매칭한 ATF 토글을 여기서 소비해 config 반전·persist·비프한다.
        // InputResult(repr(C) ABI)를 건드리지 않는 out-of-band 채널(take_atf_toggle).
        // enabled/forward/reverse 플래그는 key_handler 가 매 키 config 에서 직접 읽으므로
        // (엔진 캐시 아님) in-memory 반전만으로 즉시 효력이 난다. 저장은 영속화 + 타 앱
        // (maybe_reload_config mtime 폴링) 자동 전파용이며, 저장 직후 config_mtime 스냅샷을
        // 갱신해 다음 키에서 '자기 저장'이 스퓨리어스 엔진 재생성(조합 flush + 6.76MB
        // 한자사전 재파싱)을 유발하지 않게 한다(리스크 2 대응).
        //
        // 이 앱의 config 는 다른 프로그램이 그사이 저장한 값을 아직 모를 수 있다. 통째로 쓰지 않고
        // 잠근 채 디스크의 최신 값에서 이 플래그만 뒤집는다. 글쇠를 오래 붙들지 않게 잠깐만 기다리고,
        // 못 잡으면 잠그지 않고 저장한다.
        let kind = engine.take_atf_toggle()?;
        let flag_of = |c: &mut Config, flip: Option<bool>| {
            let atf = &mut c.engine.auto_typefix;
            let flag = match kind {
                AtfToggleKind::Enabled => &mut atf.enabled,
                AtfToggleKind::Forward => &mut atf.forward,
                AtfToggleKind::Reverse => &mut atf.reverse,
                AtfToggleKind::Keypad => return None,
            };
            *flag = flip.unwrap_or(!*flag);
            Some(*flag)
        };
        let lock = Config::lock_default_file(std::time::Duration::from_millis(200));
        if let Err(e) = &lock {
            crate::register::dbg_log(&format!("설정 잠금 실패, 잠그지 않고 저장: {e:?}"));
        }
        let file_time = || {
            Config::default_config_path()
                .and_then(|p| std::fs::metadata(p).and_then(|m| m.modified()).ok())
        };
        let time_before = file_time();
        let mut disk = Config::load_from_default_path();
        // 이 앱이 아직 읽지 않은 변경 위에서 뒤집는다. 파일을 읽지 못했으면 이 앱의 값을 뒤집는다.
        let flipped = if disk.load_failed { flag_of(config, None) } else { flag_of(&mut disk, None) };
        let (now_on, saved) = if let Some(on) = flipped {
            flag_of(&mut disk, Some(on));
            flag_of(config, Some(on));
            // 아직 읽지 않은 변경이 디스크에 있었으면 시각을 맞추지 않아, 다음 글쇠에서 다시 읽게 한다.
            let known = time_before.is_some() && *self.config_mtime.lock().unwrap() == time_before;
            (on, disk.save_to_default_path().map(|()| known))
        } else {
            // 키패드 자판은 엔진 안에 들어 있어 다시 만들어야 듣는다. 파일 시각은 맞춰 두지 않아,
            // 다음 글쇠에서 설정과 엔진을 다시 읽게 한다.
            let on = disk.engine.toggle_keypad();
            let saved = disk.save_to_default_path().map(|()| false);
            // 이 글쇠가 방금 쓴 0.3초 간격 제한을 풀어, 바로 이어 친 글쇠부터 새 상태로 받는다.
            *self.last_reload_check.lock().unwrap() = None;
            (on, saved)
        };
        match saved {
            Ok(false) => {}
            Ok(true) => {
                // 자기 저장 mtime 재감지 차단 → 다음 키 spurious rebuild 방지.
                if let Some(mtime) = file_time() {
                    *self.config_mtime.lock().unwrap() = Some(mtime);
                }
            }
            Err(e) => {
                crate::register::dbg_log(&format!("ATF 토글 config 저장 실패: {e:?}"));
            }
        }
        drop(lock);
        // 차등 비프 + 스크린리더 능동 통지 (toggle_announce_beep 설정 존중).
        if self.langbar_state.lock().unwrap().is_some() {
            crate::lang_bar::LangBarState::announce_atf_toggle(
                now_on,
                config.engine.toggle_announce_beep,
            );
        }
        // 상황 알림: 토글 결과(feature_toggled) — 비프·랭바 통지와 별개의 시각 안내.
        let ev = NotifyEvent::feature_toggled(
            self.notify.lock().unwrap().focus_id(),
            kind,
            now_on,
        );
        crate::register::dbg_log_ev!(
            "OnKeyDown: ATF 토글 핫키",
            "OnKeyDown: ATF 토글 핫키 {:?} → on={}",
            kind,
            now_on
        );
        Some(ev)
    }

    /// 이 키로 한/영이 바뀌었으면 랭귀지바·다른 프로세스에 알린다. 상황 알림에 넣을 이벤트를 돌려준다.
    pub(super) fn sync_mode_change(
        &self,
        engine: &InputEngine,
        config: &Config,
        prev_category: InputCategory,
    ) -> Option<NotifyEvent> {
        // 갭1: 엔진→랭귀지바 동기화.
        // 키 처리로 모드가 바뀌었으면 langbar_state 를 갱신 → OnUpdate 발사.
        let current_category = engine.input_category();
        if prev_category == current_category {
            return None;
        }
        let is_korean = current_category == InputCategory::Korean;
        // state.update() 가 랭귀지바 OnUpdate + OS compartment 동기화 +
        // I7 스크린리더 능동 통지/비프를 함께 처리.
        if let Some(ref state) = *self.langbar_state.lock().unwrap() {
            state.update(is_korean, config.engine.toggle_announce_beep);
        }
        // Global 한/영 공유 — 한/영 키·자동 영문·ATF 등 이 키로 생긴 최종 변경을 다른 프로세스에 게시.
        self.publish_shared_mode(config.engine.mode_sharing, prev_category, current_category);
        // 상황 알림: 모드 변경(기본 꺼짐 이벤트). ATF 가 유발한 전환이면 같은 묶음의 교정
        // 알림이 통과할 때 게이트가 이 이벤트를 제거한다(규칙 6).
        Some(NotifyEvent::mode_changed(
            self.notify.lock().unwrap().focus_id(),
            is_korean,
        ))
    }

    /// 오버레이 폴백이라 자동교정이 꺼진 앱임을 앱당 한 번 알린다.
    pub(super) fn note_atf_fallback(&self) {
        // ── 오버레이 폴백 ATF 무고지 해소 ──
        // 폴백 경로에서 ATF(자동교정)가 조용히 꺼졌으면(outcome.atf_fallback), 포커스
        // 앱(HWND)당 1회 로그 + 랭바 툴팁/스크린리더로 "이 앱은 자동교정 제한"을 고지한다.
        // 랭바 통지(set_atf_limited)는 값 전이 시에만 발사돼 과도 알림이 없고, 로그는
        // HWND 집합(atf_fallback_notified)으로 앱당 1회로 조인다.
        let hwnd = unsafe { GetFocus() }.0 as isize;
        if hwnd != 0 {
            if let Some(ref state) = *self.langbar_state.lock().unwrap() {
                state.set_atf_limited(true);
            }
            if insert_live_hwnd(&mut self.atf_fallback_notified.lock().unwrap(), hwnd) {
                crate::register::dbg_log(&format!(
                    "ATF 폴백 고지: 이 앱(hwnd={hwnd:#x})은 오버레이 폴백이라 자동교정 제한 — 앱당 1회 통지"
                ));
            }
        }
    }

    /// 2단계 삽입을 타이머로 예약한다. 타이머 창이 없으면 그 자리에서 넣는다. 락을 모두 푼 뒤 부른다.
    pub(super) fn schedule_flush(&self, comp_sink: &ITfCompositionSink) {
        let armed = {
            let rev = self.rev_window.lock().unwrap();
            match rev.as_ref() {
                Some(w) => {
                    w.arm_flush_timer(FLUSH_TIMER_ID, FLUSH_DELAY_MS);
                    true
                }
                None => false,
            }
        };
        if armed {
            crate::register::dbg_log(&format!(
                "b1: SetTimer armed ({FLUSH_DELAY_MS}ms) for Phase2 insert"
            ));
        } else {
            // 타이머 호스트(message-only HWND) 부재 → degrade: 동기 즉시 삽입.
            // 분리-플러시의 시간 지연은 못 벌지만 삽입 누락 0 을 보장한다. synth 보류분
            // (flush_pending_insert)과 네이티브 full-조합 보류분(flush_restart_phase_b)을
            // 모두 동기 처리한다(펌프 불가라 commit 정착은 보장 못 함 — degrade 한정).
            crate::register::dbg_log(
                "b1: rev_window 부재 → degrade 동기 flush (no delay)",
            );
            self.flush_pending_insert(comp_sink);
            self.flush_restart_phase_b(comp_sink);
            // R6b: 같은 틱 동기 flush — BS echo 미복귀(PENDING>head_residual)면 FIFO
            // degrade(append), 드레인 완료면 라이브 시도. 라이브 게이트가 못 뜨는
            // 케이스라도 꼬리를 동기 확정해 유실 0.
            self.flush_pending_tail(comp_sink);
        }
    }

    /// 이전 세션에서 CUAS 로 학습된 앱이면 이 창을 미리 CUAS 로 표시한다.
    pub(super) fn preload_cuas_window(&self, focus_win: HWND, doc_kind: u8) {
        let focus_hwnd = focus_win.0 as isize;
        // 영속 티어 캐시(선제 주입): 이전 세션에서 CUAS 로 학습된 프로세스면 이 세션의
        // focus HWND 를 cuas_windows 에 미리 넣어 첫 키부터 known_cuas=true 로 만든다
        // → 재기동 후 첫 단어가 실험 대상(composition 시도→즉시-terminate)이 되지 않는다.
        // 프로세스명 취득은 포커스 전환당 1회 시스템콜(저빈도). 지연된 저장도 함께 flush.
        if focus_hwnd != 0
            && let Some(name) = process_basename_for_hwnd(focus_win) {
                let mut tiers = self.app_tiers.lock().unwrap();
                // Chromium 자체 스토어 문서는 CUAS 가 아니다 — 예전 판이 오학습한 chrome.exe·
                // Electron 항목이 파일에 남아 있어도 주입하지 않는다(파일 수정 없이 무해화).
                if tiers.is_cuas(&name) && doc_kind != DOC_CHROMIUM {
                    insert_live_hwnd(&mut self.cuas_windows.lock().unwrap(), focus_hwnd);
                }
                tiers.maybe_flush();
            }
    }

    /// 포커스가 옮겨졌다 — 이전 문서에 넣으려던 보류 삽입·꼬리를 버린다.
    pub(super) fn discard_pending_synth(&self) {
        // b1: 포커스 전환 → 보류 삽입 폐기(이전 문서에 stale "서기" 삽입 방지) + 타이머 끄기.
        if let Some(w) = self.rev_window.lock().unwrap().as_ref() {
            w.kill_flush_timer();
        }
        if crate::synth_input::discard_pending_insert() {
            crate::register::dbg_log("b1: OnSetFocus → 보류 삽입 폐기(포커스 전환)");
        }
        // R6b: 허용된 유일 손실(머리↔게이트 사이 포커스 전환) → 보류 꼬리 폐기.
        if crate::synth_input::discard_pending_tail() {
            crate::register::dbg_log("synth tail: OnSetFocus → 보류 꼬리 폐기(포커스 전환)");
        }
        // 방어적(라이브 중 포커스 전환; terminate 가드 미발화 대비 — discard 가 이미
        // false 로 만들었으면 idempotent).
        crate::synth_input::clear_tail_live();
    }

    /// 한자 팝업 중 포커스가 떠난 문서에 조합 글을 남긴다.
    pub(super) fn settle_hanja_text(&self, left: &HanjaLeftover) {
        // 한자 팝업 정리의 문서 반영 — 락 순서 composition → last_context(다른 경로와 동일),
        // 보관 컨텍스트(아래에서 무효화되기 전의 옛 컨텍스트)로 시도한다. 평문은 로그 금지.
        let recommit = match left {
            HanjaLeftover::Recommit(t) => Some(t.as_str()),
            HanjaLeftover::KeepLive => None,
        };
        let tid = self.client_id();
        let mut comp_mgr = self.composition_mgr.lock().unwrap();
        let ctx_guard = self.last_context.lock().unwrap();
        match (ctx_guard.as_ref(), recommit) {
            (Some(ctx), Some(t)) => {
                comp_mgr.insert_text(ctx, tid, t);
                crate::register::dbg_log(&format!(
                    "hanja popup: focus change → overlay recommit len={}",
                    t.chars().count()
                ));
            }
            (Some(ctx), None) if comp_mgr.is_active() => {
                comp_mgr.end_composition_keep_text(ctx, tid);
                crate::register::dbg_log(
                    "hanja popup: focus change → live composition kept as text",
                );
            }
            (Some(_) | None, None) => {}
            (None, Some(t)) => crate::register::dbg_log(&format!(
                "hanja popup: focus change → no context, recommit dropped len={}",
                t.chars().count()
            )),
        }
    }

    /// 직전 키와 같은 프로세스인가, 그 키로부터 몇 ms 지났는가.
    pub(super) fn since_last_key(&self, cur_proc: Option<&str>) -> (bool, u128) {
        let dt_ms = self
            .last_key_instant
            .lock()
            .unwrap()
            .map(|t| t.elapsed().as_millis())
            .unwrap_or(u128::MAX);
        let same_proc = {
            let last = self.last_key_proc.lock().unwrap();
            match (last.as_deref(), cur_proc) {
                (Some(prev), Some(cur)) if !prev.is_empty() => prev == cur,
                _ => false,
            }
        };
        (same_proc, dt_ms)
    }

    /// 이 키를 처리하기 전에 설정·한/영 공유·문서 종류·단어 모드·상용구 상태를 최신으로 맞춘다.
    ///
    /// 안에서 엔진·설정 락을 잡으므로 `OnKeyDown` 이 락을 잡기 전에 부른다.
    pub(super) fn refresh_before_key(&self, context: &ITfContext) {
        // OnCompositionTerminated 의 "즉시 종료" 판별용 타임스탬프.
        *self.last_key_instant.lock().unwrap() = Some(Instant::now());
        // 설정 GUI 가 config.json 을 저장하면 포커스 전환 없이도 다음 키 입력 시
        // 즉시 반영. 스로틀(300ms) + 조합 중 미룸으로 글자 깨짐·디스크 부담 방지.
        // 반드시 아래 락 취득 전에 호출(내부에서 동일 락을 잡으므로 재진입 데드락 방지).
        self.maybe_reload_config(true);
        // Global 한/영 공유 — 이 키를 처리하기 전에 다른 프로세스의 변경을 채택한다(락 밖, prev_category 캡처 전이라
        // 채택이 로컬 토글로 오인·재게시되지 않는다).
        self.adopt_shared_mode(false);
        // 문서 종류 갱신 — 아래 word 게이트보다 먼저(첫 포커스에 OnSetFocus 가 오지 않는 앱이
        // 있다: UNIM 설정 창 실측). 늦으면 첫 키가 word 모드로 들어가 CUAS 가 조합을 끊는다.
        self.doc_kind.store(classify_doc(context), Ordering::SeqCst);
        // 단어별 preedit Phase 3a — 매-키 Word 게이트 재적용. maybe_reload_config(엔진
        // 재생성으로 word 모드 리셋 가능) 직후·엔진 키처리 직전에 word 모드를 재보장한다.
        // 내부에서 엔진 락을 짧게 잡으므로 아래 락 취득보다 반드시 앞에 둔다(재진입 방지).
        self.reapply_word_gate();
        // 상용구 켜기 게이트(앱 제외·색인 유무) — Chrome 처럼 OnTestKeyDown 이 없는 호스트도 있다.
        self.reapply_snippet_gate();
    }

    /// 이 키에서 생긴 상황 알림을 심사해 렌더러로 보낸다.
    pub(super) fn dispatch_notify(
        &self,
        evs: Vec<NotifyEvent>,
        engine: &InputEngine,
        config: &Config,
        popup_ipc: &mut PopupClient,
    ) {
        // ── 상황 알림(NOTIFY_SPEC §3.4) ──
        // ATF 쪽 이벤트와 이 키의 이벤트를 **한 묶음**으로 게이트에 넘기고(규칙 6), 통과분을 렌더러로
        // 보낸다. `send_toast` 는 try_send 만 하므로 키 경로를 막지 않는다. `notify.*` 설정은
        // `config`(maybe_reload_config 가 리로드)에서 매번 읽는다. 목적은 현재 포커스 문서의 것 —
        // 비밀번호 칸이면 텍스트 이벤트는 게이트가 폐기한다(§2.3).
        if evs.is_empty() {
            return;
        }
        let purpose = engine.content_purpose();
        let outs = self.notify.lock().unwrap().dispatch(
            evs,
            purpose,
            &config.engine.notify,
            Instant::now(),
        );
        for o in &outs {
            popup_ipc.send_toast(o);
        }
    }

    /// 새 조합이 시작될 자리(단어 경계)면 조합 미지원 표시를 풀어 다시 시도하게 한다.
    pub(super) fn retry_composition_at_boundary(&self, engine: &InputEngine, comp_mgr: &CompositionManager) {
        // 연속 조합 복구(non-sticky 폴백): 새 조합이 시작되는 시점(엔진 미조합 &
        // 활성 composition 없음 = 단어 경계)마다 폴백 플래그를 리셋해 composition 을
        // 다시 시도한다. fInterimChar=TRUE 적용 후 wezterm 에서 composition 이 대부분
        // 성공하므로, CUAS 가 간헐적으로 한 단어의 조합을 종료시켜도 그 단어만
        // 오버레이로 처리되고 다음 단어부터 inline 조합이 복구된다(과거엔 1회 종료
        // 시 composition_unsupported 가 영구 true 로 고착돼 이후 전부 오버레이였음).
        if !engine.is_composing() && !comp_mgr.is_active() {
            self.composition_unsupported.store(false, Ordering::SeqCst);
            self.fallback_pending.store(0, Ordering::SeqCst);
        }
    }
}

// ── D3: ITfTextEditSink advise 헬퍼 (to_interface 가 _Impl 타입에만 존재) ──

impl UnimTextService_Impl {
    /// D3 — 주어진 context 에 `ITfTextEditSink` 를 advise 한다(이미 같은 context 면 무시).
    ///
    /// context 가 바뀌었으면 옛 것을 먼저 Unadvise 한 뒤 새 것을 Advise 해 이중 advise·
    /// 누수를 막는다. 실패해도 IME 무영향(D3 게이트만 비활성 = 타이머 단독 폴백).
    /// `OnKeyDown` 진입(매 키)에서 호출 — context 동일 시 atomic 비교 후 즉시 반환하므로 싸다.
    pub(super) fn advise_text_edit_sink(&self, context: &ITfContext) {
        {
            // 이미 같은 context 에 advise 돼 있으면 재advise 불필요.
            let cur = self.text_edit_sink.lock().unwrap();
            if let Some((_, ref c)) = *cur
                && c == context {
                    return;
                }
        }
        // 옛 advise 해제(context 변경).
        self.unadvise_text_edit_sink();
        unsafe {
            let Ok(source) = context.cast::<ITfSource>() else {
                return;
            };
            let sink: ITfTextEditSink = self.to_interface();
            match source.AdviseSink(&ITfTextEditSink::IID, &sink) {
                Ok(cookie) => {
                    *self.text_edit_sink.lock().unwrap() = Some((cookie, context.clone()));
                    crate::register::dbg_log("D3: ITfTextEditSink advised on active context");
                }
                Err(e) => {
                    crate::register::dbg_log(&format!(
                        "D3: AdviseSink(ITfTextEditSink) failed: {e:?}"
                    ));
                }
            }
        }
    }

    /// D3 — advise 된 `ITfTextEditSink` 를 (저장된 context 의 source 로) 해제한다.
    pub(super) fn unadvise_text_edit_sink(&self) {
        if let Some((cookie, context)) = self.text_edit_sink.lock().unwrap().take() {
            unsafe {
                if let Ok(source) = context.cast::<ITfSource>() {
                    let _ = source.UnadviseSink(cookie);
                }
            }
            crate::register::dbg_log("D3: ITfTextEditSink unadvised");
        }
    }

    /// 비밀번호/PIN 필드 mid-focus 목적 변경 추적(Windows 동등성 체크리스트 —
    /// 리눅스 프런트엔드의 `notify::input-purpose`(GTK)/`update(Qt::ImHints)`(Qt)
    /// mid-focus 갱신에 대응).
    ///
    /// TSF 에는 프로퍼티 변경 시그널이 없으므로, `ITfEditRecord::
    /// GetTextAndPropertyUpdates(TF_GTP_NONE, [GUID_PROP_INPUTSCOPE])` 로 "이번
    /// 편집에서 `InputScope` 프로퍼티가 실제로 바뀐 범위가 있는가"를 먼저 저비용
    /// 확인한다 — 순수 타이핑 등 이 프로퍼티를 건드리지 않는 대다수 편집은
    /// 열거자가 즉시 비어 반환되어, 매 키 `InputScope` 재조회(GetSelection·
    /// GetProperty·GetValue 등 수 차례 COM 호출) 비용이 사실상 0이 된다
    /// (GTK notify 시그널과 동급 — change-driven 이지 폴링이 아님).
    ///
    /// 변경이 실제 감지된 edit 에서만 `input_scope::context_is_password`(새
    /// edit session 을 열지 않고 이미 유효한 `ecreadonly` 재사용 — 방금 끝난
    /// 편집의 컨텍스트에 또 세션을 요청하면 `TF_E_NOLOCK` 위험도 있다)로 재판정해
    /// `engine.set_content_purpose` 를 호출한다. 코어가 멱등(동일 목적 재호출은
    /// early return)이라 별도의 프런트엔드측 dedupe 캐시가 불필요하다 — GTK/Qt
    /// 는 `DBus` 왕복 비용 때문에 캐시가 필요했지만, TSF 는 in-process 직접 호출
    /// 이라 코어 자체 dedupe 만으로 충분하다(포커스 진입 시 매번 무조건 재전송하는
    /// `OnSetFocus` 의 force 정책과도 동일한 결).
    pub(super) fn track_content_purpose_mid_focus(
        &self,
        context: &ITfContext,
        ecreadonly: u32,
        edit_record: &ITfEditRecord,
    ) {
        let prop_guid: *const GUID = &GUID_PROP_INPUTSCOPE;
        let changed = unsafe {
            match edit_record.GetTextAndPropertyUpdates(TF_GTP_NONE, &[prop_guid]) {
                Ok(enum_ranges) => {
                    let mut buf: [Option<ITfRange>; 1] = [None];
                    let mut fetched: u32 = 0;
                    enum_ranges.Next(&mut buf, &raw mut fetched).is_ok() && fetched > 0
                }
                // 열거자 취득 실패(비표준 컨텍스트 등) → 변경 없음 취급(graceful, normal 유지).
                Err(_) => false,
            }
        };
        if !changed {
            return;
        }

        let is_password = crate::input_scope::context_is_password(context, ecreadonly);
        let purpose = if is_password {
            // 미뤄 둔 되돌리기가 비밀번호 칸에 들어가지 않게 한다.
            crate::synth_input::discard_deferred_batch();
            unim::config::ContentPurpose::Password
        } else {
            unim::config::ContentPurpose::Normal
        };
        {
            let mut engine = self.engine.lock().unwrap();
            engine.set_content_purpose(purpose);
        }
        crate::register::dbg_log(&format!(
            "content_purpose mid-focus 갱신(OnEndEdit): is_password={is_password}"
        ));
        // 상황 알림: 비밀번호 칸 진입/이탈 전이(엔진 락은 위에서 이미 놓았다).
        self.notify_purpose_change(purpose);
        // 음성(Windows): 비밀번호 여부가 재포커스 없이 바뀌었으니 허브의 빠른 거절 캐시를 갱신한다.
        // 마지막으로 보낸 `(hwnd, doc)` 를 그대로 실어 허브가 칸 이동으로 오인하지 않게 한다.
        if crate::voice_commit::enabled() && self.voice_doc.lock().unwrap().is_some() {
            let (hwnd, doc_id) = *self.voice_focus_sent.lock().unwrap();
            self.popup_ipc.lock().unwrap().send_focus(hwnd, is_password, doc_id);
        }
    }
}
