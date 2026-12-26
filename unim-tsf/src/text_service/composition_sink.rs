//! 조합 종료 싱크

use std::sync::atomic::Ordering;
use unim::input_engine::InputEngine;
use windows::core::{Ref, Result};
use windows::Win32::UI::Input::KeyboardAndMouse::GetFocus;
use windows::Win32::UI::TextServices::{ITfCompositionSink_Impl, ITfComposition};

use super::UnimTextService_Impl;
use super::doc_kind::{DOC_CHROMIUM, classify_doc, is_auxiliary_window, mouse_button_down, process_basename_for_hwnd};
use super::rev_window::insert_live_hwnd;

// ── ITfCompositionSink ──

impl ITfCompositionSink_Impl for UnimTextService_Impl {
    fn OnCompositionTerminated(
        &self,
        ecwrite: u32,
        pcomposition: Ref<'_, ITfComposition>,
    ) -> Result<()> {
        // 앱이 조합을 끝냈다(포커스 이탈·Ctrl+A 등) — 글자는 이미 문서에 확정됐다. 우리가
        // 박은 조합 밑줄(GUID_PROP_ATTRIBUTE)이 확정 글자 밑에 남지 않게 ecWrite 로 지운다
        // (WPF 실측: 복귀 시 확정된 「하」 밑줄 잔존). 아래 모든 분기보다 먼저, best-effort.
        if let Some(r) = pcomposition
            .as_ref()
            .and_then(|c| unsafe { c.GetRange() }.ok())
            && let Ok(ctx) = unsafe { r.GetContext() } {
                unsafe { crate::composition::clear_composition_attribute(&ctx, ecwrite, &r) };
            }
        // OnCompositionTerminated 는 "우리 외의 주체(앱/CUAS)" 가 composition 을
        // 강제 종료할 때만 호출된다. 두 경우를 시간으로 구분한다:
        //
        //  (1) 키 입력 직후(<200ms) 즉시 종료 → wezterm 등 CUAS/IMM32 브리지 앱.
        //      composition 을 유지하지 못하므로 폴백(backspace+reinsert) 모드로
        //      전환하고 엔진 preedit 버퍼는 보존한다(문서에 남은 글자 = pending).
        //  (2) 한참 뒤 종료 → 포커스 이탈/Esc 등 정상 종료. 엔진을 reset 한다.
        // 포커스 창(HWND) — 즉시-terminate 학습/조회 키.
        let focus_win = unsafe { GetFocus() };
        let focus_hwnd = focus_win.0 as isize;

        // ── R6b 라이브 꼬리 terminate 가드 (M1 유사) ──
        // CUAS 가 synth 순방향 라이브 꼬리("다") 조합을 강제 종료하면 그 조합문을
        // result-string 으로 이미 확정(문서에 "다" 존재)했으므로 재삽입=중복이다. 엔진
        // preedit 만 비워 중복을 차단하고, 보류 꼬리·플래그를 폐기한 뒤 폴백 플립/CUAS
        // 학습을 건너뛰고 즉시 반환한다(머리는 synth 로 정상 확정됐으므로 컨텍스트 전체를
        // 오버레이로 떨구지 않는다 — 회귀 방지).
        if crate::synth_input::tail_live() {
            self.composition_mgr.lock().unwrap().clear();
            live_tail_committed(&mut self.engine.lock().unwrap());
            let _ = crate::synth_input::discard_pending_tail(); // 슬롯 폐기 + tail_live 해제
            crate::register::dbg_log(
                "OnCompositionTerminated: live-tail terminate → preedit 제거, 폴백/학습 skip",
            );
            return Ok(());
        }

        // 시간 기반 즉시-terminate 판정(<200ms). 이 200ms 는 느린 머신/원격 데스크톱
        // 에서 흔들리므로, 한 번이라도 즉시-terminate 로 학습된 창은 타이밍과 무관하게
        // 즉시로 확정한다(지연된 즉시-terminate 놓침 방지).
        let by_time = self
            .last_key_instant
            .lock()
            .unwrap()
            .map(|t| t.elapsed() < std::time::Duration::from_millis(200))
            .unwrap_or(false);
        // 종료된 조합의 문서로 직접 분류한다(공유 doc_kind 는 다른 문서 값일 수 있다).
        let doc_kind = pcomposition
            .as_ref()
            .and_then(|c| unsafe { c.GetRange() }.ok())
            .and_then(|r| unsafe { r.GetContext() }.ok()).map_or_else(|| self.doc_kind.load(Ordering::SeqCst), |ctx| classify_doc(&ctx));
        // 학습된 창만 — 미학습 CUAS 문서(doc_is_cuas)의 키와 떨어진 종료(탭·터치·앱 종료)는
        // 지연 분기로 보내 preedit 을 버린다(폴백이면 옮겨진 캐럿에서 BS·재삽입해 겹친다).
        let known_cuas = doc_kind != DOC_CHROMIUM
            && focus_hwnd != 0
            && self.cuas_windows.lock().unwrap().contains(&focus_hwnd);
        // 마우스 버튼이 눌려 있다 = 사용자가 입력란을 클릭해 앱이 조합을
        // 확정했다(Telegram 실측: 종료 시점 동기 상태는 아직 안 눌림, 비동기 상태는 눌림).
        // 학습된 CUAS 창이라도 폴백(백스페이스 재삽입)으로 보내면 엔진 preedit 이 옮겨진 캐럿에
        // 다시 쳐져 음절이 겹친다(「학」 클릭 「교」 → 「학학교」) — 아래 지연 종료 분기로 보내
        // preedit·최근 음절·ATF 를 비운다. 조합 텍스트는 앱이 이미 확정했다.
        // 키 직후(<200ms)라도 마찬가지다 — 마지막 키 뒤 곧바로 클릭하면 by_time 이 참이라 과거엔
        // 클릭 검사를 건너뛰어 폴백이 preedit 을 옮겨진 캐럿에 다시 확정했고(Chrome 「가나다교국가」),
        // 그 한 번으로 chrome.exe 가 영구 CUAS 로 학습돼 이후 조합 중 클릭마다 겹쳤다(2026-11-19 실측).
        // Chromium 문서라도 키 직후 종료는 폴백으로 둔다 — Blink 가 스스로 끊는 조합(b1 Phase2
        // 신규 조합, 값 재작성 입력란 등)은 preedit 을 보존해야 자모가 풀리지 않는다. 학습만 막는다.
        // 한계: 버튼을 이미 뗀 200ms 안 탭·터치 클릭은 여전히 1회 재확정될 수 있다(VM 에서는 가장
        // 짧은 클릭도 눌림으로 잡혔다).
        let by_click = mouse_button_down();
        let immediate = (by_time || known_cuas) && !by_click;

        // 학습(1-hit): by_time 즉시-종료가 관찰된 창을 즉시 CUAS 로 학습한다.
        //
        // 과거 2-hit 방식은 폴백 진입 후 composition 을 더는 만들지 않아 둘째 hit 가
        // 영영 오지 않았다(실측 known_cuas=0). 1-hit 로 학습해 두면, 같은 창을 다시
        // 포커스할 때 ITfThreadMgrEventSink::OnSetFocus 가 선제적으로 폴백을 켜서
        // 첫 키부터 composition 을 만들지 않는다 → 문서에 stray 글자 0.
        // 오탐 비용: 정상 앱이 잘못 학습돼도 client-side preedit(오버레이)로 동작하며
        // 확정 텍스트는 정상 삽입되므로 파괴적이지 않다.
        //
        // b1 회귀 차단: Phase2 가 시작한 신규 조합("기")의 즉시 terminate 는 학습에서
        // 제외한다. 안 하면 Blink 창이 cuas_windows 에 오염돼 이후 정상 한글 입력까지
        // 영구 오버레이 폴백으로 떨어진다(adversarial 검증 requiredRevision 2).
        let suppress_learn = self.suppress_cuas_learn.load(Ordering::SeqCst);
        // 클릭 종료·Chromium 자체 스토어 문서는 학습하지 않는다(CUAS 가 아니다).
        if by_time
            && !by_click
            && doc_kind != DOC_CHROMIUM
            && focus_hwnd != 0
            && !suppress_learn
        {
            insert_live_hwnd(&mut self.cuas_windows.lock().unwrap(), focus_hwnd);
            // 영속화: 이 창의 프로세스명을 CUAS 티어로 기록(2초 throttle 저장).
            // HWND 는 세션마다 바뀌므로 프로세스명 기준으로 남겨 재기동 후 선제 주입한다.
            // 단 말풍선·툴 창(Chrome 「페이지 복원」 풍선 등 비편집 보조 창)에서 난 즉시 종료는
            // 그 창 하나만 학습하고 프로세스 전체로 영속하지 않는다 — 안 그러면 한 번의 풍선
            // 타자로 chrome.exe 가 영구 CUAS 가 돼 모든 창이 폴백으로 떨어진다(VM 실측 2026-11-17).
            if is_auxiliary_window(focus_win) {
                crate::register::dbg_log(&format!(
                    "app_tiers: 보조 창(툴/소유 팝업) 즉시 종료 — 영속 학습 skip hwnd={focus_hwnd:#x}"
                ));
            } else if let Some(name) = process_basename_for_hwnd(focus_win) {
                self.app_tiers.lock().unwrap().record_cuas(&name);
            }
        }

        self.composition_mgr.lock().unwrap().clear();

        // b1[D] M1 가드: full 조합(Phase2a/native)이 Phase2b(commit_and_restart) 전에
        // terminate 되면 composition=None 이 되는데 PENDING_RESTART 가 남아있으면
        // commit_and_restart 의 else 분기(insert_text+start)가 **이미 문서에 있는** 조합
        // 텍스트 위에 다시 삽입해 이중삽입("우간다우간다")이 된다. terminate 시 보류
        // 재시작도 함께 폐기해 Phase2b 를 no-op 화한다(terminate 된 텍스트는 문서에 보존).
        let _ = crate::synth_input::discard_pending_restart();

        // 한자 팝업 대기 중 조합이 종료됨 (HANJA_WORD_SPEC §2.2.3·§2.7) — 즉시/비즉시 공통.
        // 조합 텍스트는 종료로 이미 문서에 평문으로 남았으므로 재커밋하지 않는다. 한자 모드를
        // 살려 두면 이후 확정이 죽은 조합을 기준으로 교체 범위를 잡아 캐럿 앞 음절을 잘못
        // 지우고, 팝업도 죽은 조합 위에 남는다. cancel_hanja 는 엔진 preedit 도 비우므로
        // (문서에 이미 있는 글자의 재진입 중복 차단) 아래 즉시 분기의 pending 은 0 이 된다.
        // 락 순서: engine 해제 후 popup_ipc(중첩 없음).
        let hanja_dropped = {
            let mut engine = self.engine.lock().unwrap();
            if engine.is_hanja_mode() {
                engine.cancel_hanja();
                true
            } else {
                false
            }
        };
        if hanja_dropped {
            self.popup_ipc.lock().unwrap().hide();
            self.end_ui_elements();
            crate::register::dbg_log(
                "OnCompositionTerminated: 한자 팝업 대기 중 종료 → 한자 모드 취소",
            );
        }

        // immediate(<200ms) 분기만 폴백 진입 처리. 엔진 preedit 버퍼는 보존해
        // 다음 키에서 누적 텍스트로 자연 재진입(start_composition)한다.
        // 정상 종료(포커스 이탈) 정리(engine.reset()/popup hide/atf reset)는
        // ITfThreadMgrEventSink::OnSetFocus(아래)로 이전했다 — CUAS의 정당한
        // 단발 종료를 "사용자 조합 취소"로 오인해 preedit 를 자폭시키지 않기 위함.
        //
        // b1: Phase2 신규 조합("기")의 즉시 terminate 면 폴백 플립도 억제한다. 안 하면
        // composition_unsupported=true 로 컨텍스트 전체가 오버레이로 떨어진다(회귀).
        // 글자 손실은 insert_pending 의 확정 폴백이 막으므로 폴백 플립이 불필요하다.
        if immediate && !suppress_learn {
            self.composition_unsupported.store(true, Ordering::SeqCst);
            // 문서에 이미 떠있는 미확정 글자 수 = 현재 엔진 preedit 길이.
            let pending = {
                let mut engine = self.engine.lock().unwrap();
                // 학습된 CUAS 창의 키와 떨어진 종료(클릭 등) — 캐럿이 옮겨졌을 수 있다. 조합-only
                // 문서는 대상① 접두를 대조하지 못하므로(HANJA_WORD_SPEC §2.2.3 CUAS 예외) 최근
                // 확정 음절 버퍼를 비운다(실패 방향 = 단음절). 키 직후 종료(by_time)는 정상 흐름.
                if !by_time {
                    engine.recent_clear();
                    engine.snippet_reset();
                    engine.forget_vowel_pull_run();
                }
                engine.preedit_str().chars().count()
            };
            self.fallback_pending.store(pending, Ordering::SeqCst);
            crate::register::dbg_log(&format!(
                "OnCompositionTerminated: IMMEDIATE -> fallback (pending={pending}, hwnd={focus_hwnd:#x}, by_time={by_time}, known_cuas={known_cuas}, click={by_click}, doc_kind={doc_kind})"
            ));
        } else if !immediate {
            // 키와 동떨어진 종료 — 같은 입력란 안 마우스 클릭 등으로 앱이 조합을 끝냈다
            // (Chrome·메모장·Word 실측 2026-11-17). 포커스는 그대로라 OnSetFocus 정리가
            // 오지 않으므로, 여기서 비우지 않으면 엔진 preedit 이 살아남아 다음 키가 옮겨진
            // 캐럿에 그 글자를 다시 조합한다(단어 모드 「학교」 조합 중 클릭 → 「국가」 →
            // 「학교학교국가」). 조합 텍스트는 종료로 이미 문서에 확정됐으므로 preedit 만
            // 버린다. 캐럿이 옮겨졌을 수 있어 최근 확정 음절(대상①)·ATF 버퍼도 비운다.
            let dropped = {
                let mut engine = self.engine.lock().unwrap();
                let n = engine.preedit_str().chars().count();
                engine.remove_preedit();
                engine.recent_clear();
                // 앱이 확정한 조합 글은 상용구 꼬리에 없다 — 꼬리가 문서와 어긋난다.
                engine.snippet_reset();
                n
            };
            self.atf_state.lock().unwrap().reset_on_focus();
            crate::register::dbg_log(&format!(
                "OnCompositionTerminated: 지연 종료(앱 확정) → preedit 폐기 dropped={dropped} hwnd={focus_hwnd:#x} click={by_click} known_cuas={known_cuas}"
            ));
        }
        Ok(())
    }
}

/// 앱이 라이브 꼬리 조합을 끝내 조합문이 문서에 확정됐다. 클릭으로 끝났으면 캐럿이 옮겨졌으니
/// 상용구 꼬리는 버린다.
fn live_tail_committed(engine: &mut InputEngine) {
    engine.preedit_committed_by_host();
    if mouse_button_down() {
        engine.snippet_reset();
    }
}
