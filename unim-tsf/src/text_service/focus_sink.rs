//! 문서 포커스·편집 싱크

use std::sync::atomic::Ordering;
use windows::core::{Interface, Ref, Result};
use windows::Win32::UI::Input::KeyboardAndMouse::GetFocus;
use windows::Win32::UI::TextServices::{ITfContext, ITfDocumentMgr, ITfEditRecord, ITfThreadMgrEventSink_Impl, ITfTextEditSink_Impl};
use unim::input_engine::InputEngine;
use crate::toast_bridge::doc_id_from_ptr;

use super::UnimTextService_Impl;
use super::doc_kind::{DOC_CUAS, DOC_UNKNOWN, classify_doc, foreground_process_basename};
use super::key_sink::{drop_hanja_popup, wants_word_mode};

// ── ITfThreadMgrEventSink ──

impl ITfThreadMgrEventSink_Impl for UnimTextService_Impl {
    fn OnInitDocumentMgr(&self, _pdim: Ref<'_, ITfDocumentMgr>) -> Result<()> {
        Ok(())
    }
    fn OnUninitDocumentMgr(&self, pdim: Ref<'_, ITfDocumentMgr>) -> Result<()> {
        // 상황 알림: 소멸한 문서의 게이트 상태(컨텍스트당 1회·비밀번호 진입 기록)를 지운다.
        if let Some(d) = pdim.as_ref() {
            self.notify
                .lock()
                .unwrap()
                .on_destroy(doc_id_from_ptr(d.as_raw() as usize));
        }
        Ok(())
    }
    fn OnSetFocus(
        &self,
        pdimfocus: Ref<'_, ITfDocumentMgr>,
        _pdimprevfocus: Ref<'_, ITfDocumentMgr>,
    ) -> Result<()> {
        // (Phase 0) 포커스가 새 문서 컨텍스트로 이동 → 폴백 상태 리셋.
        //   단, 이전에 즉시-terminate 로 학습된(cuas_windows) 창으로 포커스가
        //   가는 경우엔 선제적으로 폴백을 켠다 → 첫 키부터 composition 을 만들지
        //   않아 문서에 stray 글자가 남지 않는다(client-side preedit 오버레이 사용).
        //   학습 안 된 창이면 false 로 두고, 즉시-terminate 발생 시 자동 재감지한다.
        let focus_win = unsafe { GetFocus() };
        let focus_hwnd = focus_win.0 as isize;
        // 문서 종류(CUAS/Chromium/모름) — 아래 선제 주입·known_cuas 판정 전에 갱신한다.
        let doc_kind = pdimfocus
            .as_ref()
            .and_then(|dim| unsafe { dim.GetTop() }.ok())
            .map_or(DOC_UNKNOWN, |ctx| classify_doc(&ctx));
        self.doc_kind.store(doc_kind, Ordering::SeqCst);
        crate::register::dbg_log(&format!(
            "OnSetFocus: doc_kind={doc_kind} hwnd={focus_hwnd:#x}"
        ));
        self.preload_cuas_window(focus_win, doc_kind);
        let known_cuas = self.known_cuas_for(focus_hwnd);
        // 한자 팝업 정리(아래)는 **떠나는** 컨텍스트가 오버레이였는지로 판정한다 — 새 포커스
        // 값으로 덮어쓰기 전에 캡처.
        let prev_comp_unsupported = self.composition_unsupported.load(Ordering::SeqCst);
        self.composition_unsupported.store(known_cuas, Ordering::SeqCst);
        self.fallback_pending.store(0, Ordering::SeqCst);
        // sink 비대칭 카운터도 포커스 전환마다 리셋(앱마다 OnTestKeyDown 발화 여부 재감지).
        crate::synth_input::reset_sink_counters();
        // ATF 폴백 고지 동기화: 학습된 CUAS 앱이면 랭바 툴팁에 "자동교정 제한"을 미리
        // 켜고, 정상(composition 지원) 앱이면 해제한다. set_atf_limited 는 값 전이 시에만
        // 통지하므로 반복 포커스에도 무해. (첫 폴백 감지는 OnKeyDown 에서 켠다.)
        if let Some(ref state) = *self.langbar_state.lock().unwrap() {
            state.set_atf_limited(known_cuas);
        }
        self.discard_pending_synth();
        // (Phase 1) OnCompositionTerminated 의 "정상 종료" 정리를 이리로 이전.
        //   포커스 이탈 = 사용자가 조합을 떠남 → 엔진 preedit 를 비우고 팝업/ATF 정리.
        //
        // (단어별 preedit Phase 5) CommitUnit 존중 게이트.
        //   desired 는 config commit_unit 이 결정한다(reapply_word_gate 와 동일 정책):
        //   Syllable→off / Word→on(단 known_cuas 비협조앱은 off 강제) / Smart→화이트리스트(winword/wmux)만.
        //   프로세스명 취득 실패 시 word_app=false(안전 폴백). 매 포커스 재호출되므로
        //   config hot-reload(maybe_reload_config)가 엔진을 재생성해도 다음 포커스에서
        //   복구된다. known_cuas 는 위에서 이미 산출됨(focus_hwnd 기준).
        //   주의: 이 게이트는 set_word_mode 만 호출 — ATF/펌프-분할/synth 미접촉.
        //   Win32 호출은 엔진 락 밖에서 먼저 수행(락 보유 중 시스템콜 금지).
        let fg_name = foreground_process_basename();
        // word 모드 화이트리스트: config `word_mode_apps` 정확일치(기본 winword.exe).
        // 취득 실패 시 false 안전 폴백. 짧게 엔진 락을 잡아 캐시 목록만 조회(아래 엔진 블록과 순차).
        let is_word_app = fg_name
            .as_deref()
            .is_some_and(|name| self.engine.lock().unwrap().is_word_mode_app(name));
        // 비밀번호 필드 임시 영문(버그2): 포커스 문서의 InputScope 를 조회해
        // IS_PASSWORD(또는 PIN 계열)면 content_purpose=Password, 아니면 Normal 로 둔다.
        // 코어 set_content_purpose 상태머신이 진입 시 직전 한/영 저장+영문 강제,
        // 벗어남 시 직전 상태 복구를 수행한다. COM 조회(edit session)는 시스템콜이므로
        // 엔진 락을 잡기 전에 먼저 수행한다(락 보유 중 시스템콜 금지). 실패 시 normal.
        //
        // Windows 동등성 체크리스트(리눅스 프런트엔드 기준) 커버리지:
        // - 초기 감지: 이 블록(매 OnSetFocus 마다 재판정).
        // - focus_out Normal 복귀: `pdimfocus` 가 None(포커스 완전 소실)이면
        //   `focus_is_password` 가 false 를 반환해 아래 계산이 자연히 Normal 이
        //   되고, 그 값이 바로 아래에서 무조건 `set_content_purpose` 되므로
        //   별도 분기 없이 이 한 경로로 충족된다(GTK/Qt 의 "focus_out 시 명시
        //   Normal 송신"과 동일 효과).
        // - dedupe/force 재전송: 아래 `engine.set_content_purpose(content_purpose)`
        //   호출은 이전 값과 무관하게 매 OnSetFocus 마다 무조건 실행된다(=focus_in
        //   force 재전송과 동급). 코어가 자체 멱등이라 값이 같으면 조용히 no-op.
        // - reset 불변: `engine.reset()`(바로 아래/여러 호출부)은 core 계약상
        //   `content_purpose`/`saved_category` 를 건드리지 않는다(surrounding.rs
        //   문서화) — 필드 내 Escape 로 이 차단이 풀리지 않는다.
        // - mid-focus 변경 추적: `OnEndEdit` → `track_content_purpose_mid_focus`
        //   (재포커스 없는 InputScope 변경, 예: 비밀번호 표시/숨김 토글 반영).
        let is_password =
            crate::input_scope::focus_is_password(pdimfocus.as_ref(), self.client_id());
        let content_purpose = if is_password {
            unim::config::ContentPurpose::Password
        } else {
            unim::config::ContentPurpose::Normal
        };
        // 한자 팝업 중 포커스 이탈 정리 결과 — 엔진 락 밖에서 문서에 적용한다.
        let hanja_left;
        {
            let mut engine = self.engine.lock().unwrap();
            // commit_unit 설정 존중: Syllable→off / Word→on(known_cuas 비협조앱은 off) / Smart→화이트리스트(winword/wmux).
            let commit_unit = engine.commit_unit();
            let word_mode = wants_word_mode(commit_unit, is_word_app, known_cuas || doc_kind == DOC_CUAS);
            // 진단: ThreadMgr OnSetFocus 게이트 발화 여부 + 판정 확인용(매-키 게이트와 동일 포맷).
            //
            // Excel 첫 키 유실 조사(H1 확정 / H3 배제용) 스모킹건 필드 확장.
            //   바로 아래 engine.reset()(preedit clear)이 실행되기 '직전' 상태를 캡처한다:
            //     - is_composing / preedit_len / check_ready: 이 스퓨리어스 포커스 시점에
            //       엔진 조합(첫 자모)이 실제 살아 있었는가 = reset 이 첫 타를 파괴하는가.
            //     - same_proc / dt_since_key_ms: 직전 키와 같은 프로세스에서 그 직후(<250ms)
            //       발생한 전이적 포커스인가 = Excel 셀 Ready→편집 전이 스퓨리어스 여부.
            //   두 시간·프로세스 필드는 atf_reset_should_skip(595-616)과 동일한
            //   last_key_instant/last_key_proc 를 fg_name 기준으로 읽는다(판정 일관).
            //   순수 진단 문자열 — 입력 경로 바이트 불변(엔진 락만 잡은 read, 부작용 0).
            //   'OnKeyDown ENTER'(1050)와 함께 보면 첫 키 OnKeyDown 발화(H3 배제) 직후
            //   same_proc=true·dt<250·is_composing=true 스퓨리어스 포커스(H1 확정) 시퀀스가 드러난다.
            let (diag_same_proc, diag_dt_since_key_ms) = self.since_last_key(fg_name.as_deref());
            crate::register::dbg_log(&format!(
                "word-gate: ThreadMgr::OnSetFocus proc='{}' focus_hwnd=0x{:x} commit_unit={:?} word_app={} known_cuas={} → word_mode={} (was={}) is_password={} | is_composing={} preedit_len={} check_ready={} same_proc={} dt_since_key_ms={}",
                fg_name.as_deref().unwrap_or("<취득실패>"),
                focus_hwnd,
                commit_unit,
                is_word_app,
                known_cuas,
                word_mode,
                engine.is_word_mode(),
                is_password,
                engine.is_composing(),
                engine.preedit_str().chars().count(),
                engine.check_ready(),
                diag_same_proc,
                diag_dt_since_key_ms
            ));
            // H1 수정 — 스퓨리어스 전이 포커스에서 라이브 조합(첫 자모) 보존.
            //   Excel 은 셀 Ready→편집 전이 때 직전 키 직후(<250ms) 같은 프로세스로
            //   스퓨리어스 OnSetFocus 를 발화한다(실측 PID752: is_composing=true preedit_len=1).
            //   여기서 무조건 engine.reset() 하면 그 첫 자모가 파괴돼(다음 자모가 결합 못 함)
            //   첫 글자가 유실된다. → atf_reset_should_skip(595-616)과 '동일 기준'
            //   (same_proc && dt<250ms; 바로 위 diag 값 재사용)으로 전이 스퓨리어스 포커스를
            //   판정하고, 그때 조합이 살아있으면(engine.is_composing()) engine.reset() 을
            //   건너뛴다 — ATF 버퍼 가드(buf_len>0)의 preedit 판 = '반쪽 방어' 보완.
            //   무회귀(불변식): 다른 프로세스·오래된 키(진짜 포커스 이탈)이거나 조합이 없으면
            //   기존대로 engine.reset()(non-sticky 리셋 불변식). 정상앱(메모장/워드/크롬/터미널)
            //   및 실제 포커스 이탈 시 조합 리셋 바이트 동일 — 좁은 전이 스퓨리어스 케이스만 스킵.
            //   주의: set_word_mode 는 flush_preedit(press_key.rs:789 — is_composing 시 commit)
            //   을 무조건 부르므로 보존 케이스에선 desired 가 현재와 다를 때만 호출한다
            //   (reapply_word_gate 동일 정책). 스퓨리어스 포커스는 통상 desired==current →
            //   호출 안 됨 → 첫 자모 온전 보존. content_purpose 는 멱등(동일 목적 early return)
            //   이라 조합 살아있는(=비밀번호 아님, Normal→Normal) 케이스에서 flush 없음.
            let preserve_live_compose =
                diag_same_proc && diag_dt_since_key_ms < 250 && engine.is_composing();
            hanja_left = drop_hanja_popup(&mut engine, preserve_live_compose, prev_comp_unsupported);

            if preserve_live_compose {
                keep_live_compose(&mut engine, word_mode, known_cuas || doc_kind == DOC_CUAS);
            } else {
                engine.reset();
                engine.set_word_mode(word_mode);
            }
            // 비밀번호 진입→임시 영문 / 벗어남→직전 한/영 복구 (코어 상태머신, 멱등).
            engine.set_content_purpose(content_purpose);
        }
        // Global 한/영 공유 — 새 포커스 진입마다 다른 프로세스가 마지막으로 바꾼 한/영을 채택한다
        // (set_content_purpose 뒤 — 비밀번호 칸이면 임시 영문을 깨지 않고, 칸을 벗어났으면 옛 저장값 대신 공유값).
        // 밀린 설정 리로드를 채택보다 먼저 한다 — 채택이 순번을 최신으로 맞춘 뒤 첫 키에서 리로드하면
        // 리로드의 "기본 한/영 변경" 순번 가드를 통과해 그 사이 다른 앱의 전환을 옛 기본값으로 덮는다.
        // (PerApp 은 예전처럼 키 경로에서만 리로드. 락 밖, 300ms 스로틀 공유.)
        if self.config.lock().unwrap().engine.mode_sharing
            == unim::config::ModeSharingMode::Global
        {
            self.maybe_reload_config(true);
        }
        self.adopt_shared_mode(true);
        // 앱별 기본 모드 — Global 채택 뒤, 이 앱(프로세스)을 처음 볼 때만(리눅스와 같은 순서).
        if pdimfocus.is_some() {
            self.apply_app_rule_once();
        }
        // 상황 알림: 비밀번호 칸 진입/이탈 토스트(문서 단위 — NOTIFY_SPEC §2.2-4·§3.4). 엔진 락 밖.
        // 포커스가 문서 밖으로 나가면(`pdimfocus` None) 비차단 상태로 본다.
        self.notify_focus_change(
            pdimfocus
                .as_ref()
                .map(|d| (doc_id_from_ptr(d.as_raw() as usize), content_purpose)),
        );
        if let Some(left) = hanja_left {
            self.settle_hanja_text(&left);
        }
        // Phase 4 — 포커스 전환 시 보유 영문 누적 폐기(이전 문서 보유분이 새 컨텍스트로 새지
        // 않게). 조합 객체는 보통 OnCompositionTerminated 가 이미 정리하므로 누적만 비운다.
        self.composition_mgr.lock().unwrap().clear_english_hold();
        // 포커스 전환 → 팝업 Hide 송신 (렌더러 owner 규칙으로 stale hide 무시 처리).
        self.popup_ipc.lock().unwrap().hide();
        // I8 — 포커스 전환 → 접근성 UI element 종료(조합·후보 stale 노출 방지).
        self.end_ui_elements();
        // 포커스 이동 → 보관 컨텍스트 무효화 (역채널 마우스 확정이 옛 창에 안 가도록).
        *self.last_context.lock().unwrap() = None;
        if let Some(ref mut win) = *self.preedit_window.lock().unwrap() {
            win.hide();
        }
        // Excel 셀 첫타 ATF 유실 대응(가설·확신낮음): 직전 키 직후 같은 프로세스로 발생한
        // 스퓨리어스 포커스(3중 게이트)면 ATF 버퍼 reset 을 스킵(첫 타 보존). 위에서 이미
        // 구한 fg_name 을 재사용한다. 게이트 밖(정상 앱 전환·포커스 이탈)은 기존대로
        // reset(무회귀). 주의: engine.reset()/word·content_purpose/comp clear 등 다른 정리는
        // 위에서 이미 수행됐고, 순방향(영문)은 보존할 엔진 조합 상태가 없어 정합.
        if is_password {
            // 비밀번호/PIN 진입 → ATF 잔류(키스트로크 버퍼·undo 원문·최근교정)를 무조건
            // 클리어한다. atf_reset_should_skip(전이 스퓨리어스 포커스 첫타 보존 최적화)보다
            // 우선한다 — 비번 보안이 Excel 첫타 보존을 앞선다(fail-closed). 비번 필드 직전에
            // 친 키스트로크(예: 아이디)까지 제거해 어떤 버퍼에도 잔류하지 않게 한다.
            self.atf_state.lock().unwrap().clear_sensitive();
        } else if !self.atf_reset_should_skip(fg_name.as_deref()) {
            self.atf_state.lock().unwrap().reset_on_focus();
        }
        // 음성(Windows): 포커스 주인 알림. 설치돼 있지 않으면 아무것도 하지 않는다(파이프 트래픽 0).
        self.voice_on_focus(pdimfocus.as_ref(), focus_win, is_password);
        Ok(())
    }
    fn OnPushContext(&self, _pic: Ref<'_, ITfContext>) -> Result<()> {
        Ok(())
    }
    fn OnPopContext(&self, _pic: Ref<'_, ITfContext>) -> Result<()> {
        Ok(())
    }
}

// ── ITfTextEditSink ──

impl ITfTextEditSink_Impl for UnimTextService_Impl {
    fn OnEndEdit(
        &self,
        pic: Ref<'_, ITfContext>,
        ecreadonly: u32,
        peditrecord: Ref<'_, ITfEditRecord>,
    ) -> Result<()> {
        // D3 — BS×N 삭제가 Blink 문서에 실제 적용됐는지 read-back 으로 검증해, 적용
        // 확인 즉시 Phase2 삽입을 트리거한다(40~60ms 고정 대기 대신 이벤트 기반).
        //
        // 착시 주의(I9): 이 catch_unwind 는 panic=abort 하에서 **아무것도 잡지 못하는
        // no-op** 이다(패닉이 랜딩 패드 도달 전에 abort). 남겨 둔 이유는 오직 조기
        // `return` 으로 나머지 로직을 건너뛰는 제어 흐름 편의뿐이며, 패닉 격리 효과는
        // 없다. 실제 크래시는 crate::crash 의 panic hook 이 abort 직전 마커로 캡처한다.
        // 정상 실패(게이트 안 열림)는 60ms 안전망 타이머가 read-back 없이 폴백(현행 b1).
        let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            // 이중 가드(설계 §회귀): 무관한 편집·BS 미주입 상태는 atomic load 2회로 즉시 무시.
            if !crate::synth_input::has_pending_insert() {
                return;
            }
            if !crate::synth_input::readback_gate_armed() {
                return;
            }
            let Some(context) = pic.as_ref() else {
                return;
            };
            // OnEndEdit 의 ec 는 read-only — read-back 만 수행(삽입 RW 금지). 보유한 ec
            // 를 그대로 써 중첩 edit session 을 열지 않는다.
            let Some(cur_len) =
                crate::composition::read_text_before_cursor_len(context, ecreadonly)
            else {
                // read-back 실패 → 게이트 안 열림, 타이머 안전망에 위임(악화 없음).
                return;
            };
            // 설계 약점 1 방어: 신호만 믿지 않고 cur_len<=expected 를 반드시 검증.
            // 부분 삭제(BS 적용 전 조기 OnEndEdit)면 통과 못 하고 다음 OnEndEdit/타이머 대기.
            if !crate::synth_input::readback_delete_applied(cur_len) {
                return;
            }
            // 적용 확인.
            if let Some(w) = self.rev_window.lock().unwrap().as_ref() {
                // 게이트 해제 + 안전망 타이머 kill + flush 를 wndproc 에 위임(async post).
                crate::synth_input::disarm_readback_gate();
                w.kill_flush_timer();
                w.post_flush();
                crate::register::dbg_log(&format!(
                    "D3: OnEndEdit read-back OK (cur_len={cur_len}) → WM_UNIM_FLUSH"
                ));
            } else {
                // rev_window 부재(비활성/창생성 실패). OnEndEdit 의 ec 는 read-only 이고 이
                // 콜백은 문서 lock 보유 중이라, 여기서 flush_pending_insert(동기 RW
                // RequestEditSession)를 호출하면 TF_E_NOLOCK 으로 거부될 수 있고 그 경우
                // 이미 take 된 보류삽입이 유실된다(shouldFix #1). 따라서 OnEndEdit 안에서는
                // 절대 새 세션을 열지 않는다 — 게이트/슬롯을 그대로 보존해, schedule 시점의
                // degrade 동기 flush(rev_window 부재 경로) 또는 다음 키 race-flush 에 위임한다
                // (race-flush 는 게이트가 아니라 has_pending_insert 로 동작하므로 자가복구됨).
                crate::register::dbg_log(
                    "D3: OnEndEdit read-back OK but no rev_window → race-flush 위임(세션 미개설)",
                );
            }
        }));

        // 비밀번호/PIN 필드 mid-focus 목적 변경 추적. 위 D3 read-back 게이트와
        // 독립 관심사라 별도 catch_unwind 로 둔다 — D3 가 조기 return 하는
        // 경로(has_pending_insert 없음 등, 즉 대다수 평범한 편집)에서도 이
        // 추적은 건너뛰지 않아야 한다.
        // 주의: 워크스페이스가 panic = "abort" 라 unwinding 자체가 없어 이
        // catch_unwind 는 현재 no-op 이다(위 D3 블록과 동일) — 실제 보호가 아니라
        // D3 와의 구조 대칭 + 프로파일 변경 대비용. abort 프로파일에선 뮤텍스
        // poison 도 생기지 않으므로 내부 lock().unwrap() 은 안전하다.
        let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            if let (Some(context), Some(edit_record)) = (pic.as_ref(), peditrecord.as_ref()) {
                self.track_content_purpose_mid_focus(context, ecreadonly, edit_record);
            }
        }));
        Ok(())
    }
}

/// 전이 포커스에서 라이브 조합을 남긴 채 단어 모드와 상용구 꼬리만 맞춘다.
///
/// 글을 숨기는 문서(`hides_text`)는 칸이 바뀌었는지 대조할 수 없으므로 상용구 꼬리와 끌어오기 키열을 버린다. 읽을 수
/// 있는 문서(Excel 셀)는 교체 때 대조하므로 첫 약어를 위해 남긴다.
fn keep_live_compose(engine: &mut InputEngine, word_mode: bool, hides_text: bool) {
    crate::register::dbg_log("word-gate: 전이 포커스 engine.reset() 스킵(조합 보존)");
    if hides_text {
        engine.snippet_reset();
        engine.forget_vowel_pull_run();
    }
    // 값이 실제로 바뀔 때만 — set_word_mode 의 무조건 flush_preedit 이 보존한
    // 첫 자모를 commit 해버리지 않도록(전이 스퓨리어스는 통상 동일값).
    if engine.is_word_mode() != word_mode {
        engine.set_word_mode(word_mode);
    }
}
