//! 숨은 메시지 창 — 역방향 채널과 지연 확정 타이머

use std::collections::HashSet;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use windows::core::{w, PCWSTR};
use windows::Win32::Foundation::{HWND, WPARAM, LPARAM, LRESULT};
use windows::Win32::UI::TextServices::{ITfThreadMgr, ITfContext, ITfDocumentMgr, ITfCompositionSink};
use unim::config::Config;
use unim::input_engine::InputEngine;
use crate::auto_typefix::AutoTypeFixState;
use crate::composition::CompositionManager;
use crate::key_handler;
use crate::popup_ipc::{PopupClient, RevChannel, RevEvent, WM_UNIM_REV};
use crate::preedit_window::PreeditWindow;
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, GetWindowLongPtrW, KillTimer, PostMessageW,
    RegisterClassExW, SetTimer, SetWindowLongPtrW, GWLP_USERDATA, HWND_MESSAGE, WINDOW_EX_STYLE,
    WINDOW_STYLE, WM_TIMER, WNDCLASSEXW,
};
use super::{DEFERRED_POLL_MS, DEFERRED_TIMER_ID, FLUSH_TIMER_ID, WM_UNIM_FLUSH, WM_UNIM_FLUSH2, WM_UNIM_TAIL};

// ════════════════════════════════════════════════════════════════════════════
// §11.G 역채널 message-only 창 — 렌더러 클릭 이벤트를 TSF(STA) 스레드로 마샬링.
//
// reader 서브스레드(popup_ipc)가 RevChannel 에 push + PostMessageW(WM_UNIM_REV).
// 본 창의 wndproc 은 TSF 스레드 메시지 펌프가 호출하므로, 엔진 락을 짧게 잡고
// edit session(insert_text)을 안전하게 수행할 수 있다. 어떤 실패도 panic 금지.
// ════════════════════════════════════════════════════════════════════════════

const REV_WND_CLASS_NAME: PCWSTR = w!("UNIM_PopupRevWnd");

static REV_WND_CLASS_ATOM: std::sync::OnceLock<u16> = std::sync::OnceLock::new();

/// 역채널 wndproc 이 보는 공유 상태 (Arc 클론 묶음). HWND userdata 로 포인터 보관.
pub(super) struct RevWndContext {
    pub(super) engine: Arc<Mutex<InputEngine>>,
    pub(super) config: Arc<Mutex<Config>>,
    pub(super) composition_mgr: Arc<Mutex<CompositionManager>>,
    pub(super) popup_ipc: Arc<Mutex<PopupClient>>,
    pub(super) last_context: Arc<Mutex<Option<ITfContext>>>,
    pub(super) rev: Arc<RevChannel>,
    /// composition sink — `insert_text` 경로에서 `comp_sink` 서명 일관성용.
    pub(super) comp_sink: ITfCompositionSink,
    pub(super) tid: u32,
    /// b1 Phase2 — 신규 조합 즉시-terminate 학습 억제 플래그(`text_service` 와 공유).
    pub(super) suppress_cuas_learn: Arc<AtomicBool>,
    /// 한자 단어 마우스 확정 교체(`apply_hanja_replacement`)용 — `text_service` 와 공유.
    pub(super) composition_unsupported: Arc<AtomicBool>,
    pub(super) preedit_window: Arc<Mutex<Option<PreeditWindow>>>,
    pub(super) fallback_pending: Arc<AtomicUsize>,
    pub(super) atf_state: Arc<Mutex<AutoTypeFixState>>,
    /// 음성(Windows) `commit_text` 처리용 — 포커스 문서 기록과 스레드 매니저(낡음 판정).
    pub(super) voice_doc: Arc<Mutex<Option<ITfDocumentMgr>>>,
    pub(super) thread_mgr: ITfThreadMgr,
}

/// 역채널 message-only 창 핸들 래퍼. Drop 시 창 파괴 + Box 회수.
pub(crate) struct RevWindow {
    pub(super) hwnd: HWND,
    /// userdata 가 가리키는 Box 의 소유권 (Drop 시 회수).
    pub(super) _ctx: Box<RevWndContext>,
    /// 큐 notify 해제용.
    pub(super) rev: Arc<RevChannel>,
}

impl RevWindow {
    /// message-only 창을 생성하고 `RevChannel` 에 notify HWND 를 등록한다.
    /// 실패 시 None (역채널만 비활성, IME 무영향).
    pub(super) fn create(ctx: Box<RevWndContext>) -> Option<Self> {
        unsafe {
            REV_WND_CLASS_ATOM.get_or_init(|| {
                let wc = WNDCLASSEXW {
                    cbSize: unim_num::size_u32::<WNDCLASSEXW>(),
                    lpfnWndProc: Some(rev_wnd_proc),
                    hInstance: crate::dll_instance().into(),
                    lpszClassName: REV_WND_CLASS_NAME,
                    ..Default::default()
                };
                RegisterClassExW(&raw const wc)
            });

            let rev = Arc::clone(&ctx.rev);
            // Box → raw 포인터를 userdata 에 넣어 wndproc 에서 복구.
            let ctx_ptr: *mut RevWndContext = Box::into_raw(ctx);

            let hwnd = match CreateWindowExW(
                WINDOW_EX_STYLE(0),
                REV_WND_CLASS_NAME,
                w!("UNIM_PopupRev"),
                WINDOW_STYLE(0),
                0,
                0,
                0,
                0,
                Some(HWND_MESSAGE),
                None,
                Some(crate::dll_instance().into()),
                None,
            ) {
                Ok(h) => h,
                Err(e) => {
                    crate::register::dbg_log(&format!(
                        "popup_rev: CreateWindowExW(message-only) failed: {e:?}"
                    ));
                    // Box 회수 (창 생성 실패).
                    drop(Box::from_raw(ctx_ptr));
                    return None;
                }
            };

            SetWindowLongPtrW(hwnd, GWLP_USERDATA, ctx_ptr as _);
            rev.set_notify_hwnd(hwnd.0 as isize);
            crate::register::dbg_log(&format!(
                "popup_rev: message-only HWND created {:#x}",
                hwnd.0 as isize
            ));

            // Box 소유권 복구 (Drop 시 함께 해제). raw 포인터와 동일 메모리.
            let owned = Box::from_raw(ctx_ptr);
            Some(Self {
                hwnd,
                _ctx: owned,
                rev,
            })
        }
    }

    /// b1 Phase2 — one-shot `SetTimer` 를 건다(이 HWND 의 메시지 펌프 = TSF STA 스레드).
    /// 같은 `timer_id` 로 재호출하면 기존 타이머를 재설정한다(중복 발화 없음).
    pub(super) fn arm_flush_timer(&self, timer_id: usize, delay_ms: u32) {
        unsafe {
            // SetTimer 는 0 반환 시 실패. lpTimerFunc=None → WM_TIMER 가 wndproc 로 옴.
            let r = SetTimer(Some(self.hwnd), timer_id, delay_ms, None);
            if r == 0 {
                crate::register::dbg_log("b1: SetTimer FAILED (r=0)");
            }
        }
    }

    /// 미룬 교체 배치가 있으면 Ctrl 을 뗐는지 보는 타이머를 건다.
    pub(super) fn arm_deferred_poll(&self) {
        arm_deferred_timer(self.hwnd);
    }

    /// b1 Phase2 — 보류 중인 flush 타이머를 끈다(race-flush 선점·Drop·포커스 전환).
    pub(super) fn kill_flush_timer(&self) {
        unsafe {
            let _ = KillTimer(Some(self.hwnd), FLUSH_TIMER_ID);
        }
    }

    /// D3 — `OnEndEdit` read-back 검증 통과 시 wndproc 에 즉시 flush 를 위임한다.
    /// `OnEndEdit` ec(read-only)에서 RW 삽입을 못 하므로 `PostMessage` 로 STA 펌프에 던진다.
    pub(super) fn post_flush(&self) {
        unsafe {
            let _ = PostMessageW(Some(self.hwnd), WM_UNIM_FLUSH, WPARAM(0), LPARAM(0));
        }
    }

    /// R6b — PENDING==0 게이트 통과 시 wndproc 에 라이브 꼬리 조합을 위임한다
    /// (`OnTestKeyDown` 은 RW edit session 불가).
    pub(super) fn post_tail(&self) {
        unsafe {
            let _ = PostMessageW(Some(self.hwnd), WM_UNIM_TAIL, WPARAM(0), LPARAM(0));
        }
    }
}

impl Drop for RevWindow {
    fn drop(&mut self) {
        unsafe {
            // b1: 보류 중인 flush 타이머를 먼저 끈다(파괴 후 WM_TIMER 도착 방지).
            let _ = KillTimer(Some(self.hwnd), FLUSH_TIMER_ID);
            let _ = KillTimer(Some(self.hwnd), DEFERRED_TIMER_ID);
            // notify 차단 먼저 (이후 도착 push 는 PostMessage 안 함).
            self.rev.set_notify_hwnd(0);
            // userdata 초기화 후 창 파괴 (wndproc 재진입 방지).
            SetWindowLongPtrW(self.hwnd, GWLP_USERDATA, 0);
            let _ = DestroyWindow(self.hwnd);
            crate::register::dbg_log("popup_rev: message-only HWND destroyed");
        }
        // _ctx Box 는 자동 Drop. b1 보류 삽입도 폐기(stale 방지).
        let _ = crate::synth_input::discard_pending_insert();
        // R6b 보류 꼬리도 폐기(tail_live 도 false).
        let _ = crate::synth_input::discard_pending_tail();
    }
}

/// 미룬 교체 배치가 있으면 폴링 타이머를 건다. 걸지 못하면 보낼 길이 없으므로 버린다.
fn arm_deferred_timer(hwnd: HWND) {
    if crate::synth_input::has_deferred_batch()
        && unsafe { SetTimer(Some(hwnd), DEFERRED_TIMER_ID, DEFERRED_POLL_MS, None) } == 0
    {
        crate::synth_input::discard_deferred_batch();
    }
}

/// 역채널 message-only 창 프로시저 — `WM_UNIM_REV` 에서 큐를 drain 해 엔진 적용.
extern "system" fn rev_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    if msg == WM_UNIM_REV {
        // 착시 주의(I9): panic=abort 하에서 이 catch_unwind 는 no-op(패닉 격리 효과 없음).
        // 조기 return 제어 흐름용으로만 유지. 실제 크래시는 crate::crash panic hook 이 캡처.
        let _ = std::panic::catch_unwind(|| unsafe {
            let ptr = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *const RevWndContext;
            if ptr.is_null() {
                return;
            }
            let ctx = &*ptr;
            // 음성·팝업 확정이 문서를 바꾸면 미뤄 둔 되돌리기의 글자 수가 어긋난다 — 먼저 버린다.
            crate::synth_input::discard_deferred_batch();
            rev_drain_and_apply(ctx);
            // Ctrl 을 누른 채 후보를 클릭하면 교체가 새로 미뤄진다.
            arm_deferred_timer(hwnd);
        });
        return LRESULT(0);
    }
    if msg == WM_UNIM_FLUSH {
        // D3 — OnEndEdit read-back 검증 통과 → 즉시 Phase2 삽입(주 경로). WM_TIMER 분기와
        // 동일 처리(catch_unwind + KillTimer + timer_flush_pending_insert). take 1회성이라
        // 타이머/race-flush 와 다중 발화해도 1회만 삽입(중복 무해).
        let _ = std::panic::catch_unwind(|| unsafe {
            let _ = KillTimer(Some(hwnd), FLUSH_TIMER_ID);
            let ptr = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *const RevWndContext;
            if ptr.is_null() {
                let _ = crate::synth_input::discard_pending_insert();
                return;
            }
            let ctx = &*ptr;
            crate::register::dbg_log("D3: WM_UNIM_FLUSH → Phase2 insert (read-back path)");
            timer_flush_pending_insert(ctx);
            // b1[D]: Phase2a 가 세션A 조합을 만들고 PENDING_RESTART 를 적재했으면, 펌프를
            // 한 번 돌린 뒤 세션B(commit_and_restart)가 돌도록 WM_UNIM_FLUSH2 를 던진다.
            if crate::synth_input::has_pending_restart() {
                let _ = PostMessageW(Some(hwnd), WM_UNIM_FLUSH2, WPARAM(0), LPARAM(0));
            }
        });
        return LRESULT(0);
    }
    if msg == WM_UNIM_FLUSH2 {
        // b1[D] Phase2b — 펌프 경과 후 세션B(commit_and_restart) 실행(별도 RW edit session).
        let _ = std::panic::catch_unwind(|| unsafe {
            let ptr = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *const RevWndContext;
            if ptr.is_null() {
                let _ = crate::synth_input::discard_pending_restart();
                return;
            }
            let ctx = &*ptr;
            crate::register::dbg_log("b1[D]: WM_UNIM_FLUSH2 → Phase2b (commit_and_restart)");
            timer_flush_restart_phase_b(ctx);
        });
        return LRESULT(0);
    }
    if msg == WM_UNIM_TAIL {
        // R6b — PENDING==0 게이트 통과 → 라이브 꼬리 조합(또는 PENDING>0 시 FIFO degrade).
        let _ = std::panic::catch_unwind(|| unsafe {
            let ptr = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *const RevWndContext;
            if ptr.is_null() {
                let _ = crate::synth_input::discard_pending_tail();
                return;
            }
            let ctx = &*ptr;
            crate::register::dbg_log("synth: WM_UNIM_TAIL → 라이브 꼬리 조합");
            tail_flush_pending(ctx);
        });
        return LRESULT(0);
    }
    if msg == WM_TIMER && wparam.0 == FLUSH_TIMER_ID {
        // b1 Phase2 — BS×N 이 Blink 문서에 적용될 시간(FLUSH_DELAY_MS)이 지났다.
        // 보류 삽입을 TSF 로 삽입한다. 착시 주의(I9): 아래 catch_unwind 는 panic=abort
        // 하에서 no-op(패닉 격리 효과 없음) — 조기 return 제어 흐름용으로만 유지한다.
        // 실제 크래시 캡처는 crate::crash 의 panic hook(abort 직전 마커) 담당이다.
        let _ = std::panic::catch_unwind(|| unsafe {
            // 1회성 보장: 즉시 KillTimer (재진입·중복 WM_TIMER 무해).
            let _ = KillTimer(Some(hwnd), FLUSH_TIMER_ID);
            let ptr = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *const RevWndContext;
            if ptr.is_null() {
                // 창 파괴 중(userdata=0) — 보류 삽입 폐기(stale 방지).
                let _ = crate::synth_input::discard_pending_insert();
                return;
            }
            let ctx = &*ptr;
            crate::register::dbg_log("b1: WM_TIMER fired → Phase2 insert");
            timer_flush_pending_insert(ctx);
            // b1[D]: Phase2a 가 PENDING_RESTART 를 적재했으면 펌프 후 세션B 실행.
            if crate::synth_input::has_pending_restart() {
                let _ = PostMessageW(Some(hwnd), WM_UNIM_FLUSH2, WPARAM(0), LPARAM(0));
            }
            // R6b: synth 라이브 꼬리 안전망 — 게이트(WM_UNIM_TAIL)가 60ms 내 못 떴거나
            // echo 미복귀일 때. 정상 케이스는 게이트가 선행 take 해 has_pending_tail=false
            // → no-op. 내부 PENDING 판정: ==0 라이브, >0 FIFO degrade.
            if crate::synth_input::has_pending_tail() {
                tail_flush_pending(ctx);
            }
        });
        return LRESULT(0);
    }
    if msg == WM_TIMER && wparam.0 == DEFERRED_TIMER_ID {
        // Ctrl 을 뗄 때까지 미룬 되돌리기. 락을 잡지 않고 SendInput 만 하므로 여기서 바로 보낸다.
        if !crate::synth_input::poll_deferred_batch() {
            let _ = unsafe { KillTimer(Some(hwnd), DEFERRED_TIMER_ID) };
        }
        return LRESULT(0);
    }
    unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
}

/// b1 Phase2 — `WM_TIMER` 발화 시 보류 삽입을 TSF 로 삽입 (TSF STA 스레드, 락 짧게).
///
/// `SendInput` 미사용이라 edit session 안전. 어떤 실패도 패닉 금지. `PendingInsert` 가
/// 이미 race-flush 로 소비됐으면 take 가 None → no-op.
fn timer_flush_pending_insert(ctx: &RevWndContext) {
    if !crate::synth_input::has_pending_insert() {
        return;
    }
    // 컨텍스트(문서) 부재면 stale 삽입 방지: 폐기.
    let context = {
        let g = ctx.last_context.lock().unwrap();
        if let Some(c) = g.as_ref() { c.clone() } else {
            let _ = crate::synth_input::discard_pending_insert();
            crate::register::dbg_log("b1: WM_TIMER no context → pending 폐기");
            return;
        }
    };
    // 락 순서: engine → composition (다른 경로와 동일 접두).
    let mut engine = ctx.engine.lock().unwrap();
    let mut comp_mgr = ctx.composition_mgr.lock().unwrap();
    // Phase2 신규 조합의 단발 terminate 를 학습에서 제외.
    ctx.suppress_cuas_learn.store(true, Ordering::SeqCst);
    key_handler::flush_pending_insert(
        &mut engine,
        &mut comp_mgr,
        &context,
        ctx.tid,
        &ctx.comp_sink,
    );
    ctx.suppress_cuas_learn.store(false, Ordering::SeqCst);
}

/// b1[D] Phase2b — `WM_UNIM_FLUSH2` 발화 시 보류 재시작을 `commit_and_restart` 로 확정한다
/// (TSF STA 스레드, 락 짧게). 펌프 경과 후라 세션A 조합이 문서에 등록돼 있어 세션B
/// commit 이 정착한다. `SendInput` 미사용 → edit session 안전. 패닉 금지. 보류 재시작이
/// 이미 소비/폐기됐으면 take 가 None → no-op.
fn timer_flush_restart_phase_b(ctx: &RevWndContext) {
    if !crate::synth_input::has_pending_restart() {
        return;
    }
    let context = {
        let g = ctx.last_context.lock().unwrap();
        if let Some(c) = g.as_ref() { c.clone() } else {
            let _ = crate::synth_input::discard_pending_restart();
            crate::register::dbg_log("b1[D]: Phase2b no context → restart 폐기");
            return;
        }
    };
    // 락 순서: engine → composition (다른 경로와 동일 접두).
    let mut engine = ctx.engine.lock().unwrap();
    let mut comp_mgr = ctx.composition_mgr.lock().unwrap();
    // 세션B 신규 tail 조합의 단발 terminate 를 학습에서 제외.
    ctx.suppress_cuas_learn.store(true, Ordering::SeqCst);
    key_handler::flush_restart_phase_b(
        &mut engine,
        &mut comp_mgr,
        &context,
        ctx.tid,
        &ctx.comp_sink,
    );
    ctx.suppress_cuas_learn.store(false, Ordering::SeqCst);
}

/// R6b — `WM_UNIM_TAIL/WM_TIMER` 발화 시 보류 꼬리를 라이브/degrade 처리한다(TSF STA, 락
/// 짧게). 라이브 조합의 단발 terminate 가 `cuas_windows` 를 오염시키지 않도록
/// `suppress_cuas_learn` 으로 감싼다. SendInput(degrade)은 edit session 밖. 패닉 금지.
fn tail_flush_pending(ctx: &RevWndContext) {
    if !crate::synth_input::has_pending_tail() {
        return;
    }
    let context = {
        let g = ctx.last_context.lock().unwrap();
        if let Some(c) = g.as_ref() { c.clone() } else {
            let _ = crate::synth_input::discard_pending_tail();
            crate::register::dbg_log("synth tail: wndproc no context → 폐기");
            return;
        }
    };
    // 락 순서: engine → composition (다른 경로와 동일 접두).
    let mut engine = ctx.engine.lock().unwrap();
    let mut comp_mgr = ctx.composition_mgr.lock().unwrap();
    ctx.suppress_cuas_learn.store(true, Ordering::SeqCst);
    key_handler::flush_pending_tail(
        &mut engine,
        &mut comp_mgr,
        &context,
        ctx.tid,
        &ctx.comp_sink,
    );
    ctx.suppress_cuas_learn.store(false, Ordering::SeqCst);
}

/// 역채널 큐를 drain 해 각 이벤트를 엔진에 적용 (TSF 스레드, 엔진 락 짧게).
fn rev_drain_and_apply(ctx: &RevWndContext) {
    let events = ctx.rev.drain();
    if events.is_empty() {
        return;
    }
    // stale 판정용 식별자 (마지막 send_render).
    let (last_owner, last_seq) = {
        let p = ctx.popup_ipc.lock().unwrap();
        p.last_render_ident()
    };

    for env in events {
        // 음성(Windows): 팝업 stale 판정(owner/seq)을 타지 않게 apply 앞에서 따로 처리한다.
        // 락을 하나도 쥐지 않은 상태에서 부른다(내부에서 필요한 락을 차례로 잡는다).
        match &env.event {
            RevEvent::VoiceCommit { id, text } => {
                let voice_env = crate::voice_commit::CommitEnv {
                    engine: &ctx.engine,
                    composition_mgr: &ctx.composition_mgr,
                    preedit_window: &ctx.preedit_window,
                    atf_state: &ctx.atf_state,
                    popup_ipc: &ctx.popup_ipc,
                    voice_doc: &ctx.voice_doc,
                    thread_mgr: &ctx.thread_mgr,
                    comp_sink: &ctx.comp_sink,
                    tid: ctx.tid,
                };
                crate::voice_commit::handle_commit(&voice_env, *id, &text.0);
                continue;
            }
            RevEvent::VoiceActive { active } => {
                crate::voice_commit::set_active(*active);
                ctx.engine.lock().unwrap().set_voice_active(*active);
                crate::register::dbg_log(&format!("voice: voice_active={active}"));
                continue;
            }
            _ => {}
        }
        // 락 순서: engine → config → composition → popup_ipc (다른 경로와 동일).
        let mut engine = ctx.engine.lock().unwrap();
        let config = ctx.config.lock().unwrap();
        let mut comp_mgr = ctx.composition_mgr.lock().unwrap();
        let mut popup = ctx.popup_ipc.lock().unwrap();
        // last_context 는 별도 락(컨텍스트만) — 위 락 이후 취득.
        let ctx_guard = ctx.last_context.lock().unwrap();
        let context_ref = ctx_guard.as_ref();
        // 한자 단어 교체용 오버레이·ATF 상태 — 기존 락 순서 **뒤**에 취득(OnKeyDown 도
        // composition → popup → preedit_window → atf_state 순이라 역순 경로 없음).
        let composition_unsupported = ctx.composition_unsupported.load(Ordering::SeqCst);
        let mut preedit_win = ctx.preedit_window.lock().unwrap();
        let mut atf_state = ctx.atf_state.lock().unwrap();

        key_handler::apply_reverse_event(
            &mut engine,
            &config,
            &mut comp_mgr,
            &mut popup,
            context_ref,
            ctx.tid,
            &ctx.comp_sink,
            &env,
            last_owner,
            last_seq,
            composition_unsupported,
            &mut preedit_win,
            &ctx.fallback_pending,
            &mut atf_state,
        );
        // 락은 루프 끝에서 자동 해제 (다음 이벤트 위해 재취득 — 엔진 락 짧게 유지).
    }
}

/// HWND 집합에 넣기 전에 이미 사라진 창을 걸러낸다. 넣기만 하면 오래 사는 호스트(탐색기·
/// 브라우저)에서 집합이 자라고, OS 가 그 HWND 값을 새 창에 다시 주면 엉뚱한 창이 CUAS·폴백
/// 판정을 물려받는다. 새로 넣었으면 `true`.
pub(super) fn insert_live_hwnd(set: &mut HashSet<isize>, hwnd: isize) -> bool {
    use windows::Win32::UI::WindowsAndMessaging::IsWindow;
    if set.len() >= 16 {
        set.retain(|&h| unsafe { IsWindow(Some(HWND(h as *mut _))) }.as_bool());
    }
    set.insert(hwnd)
}
