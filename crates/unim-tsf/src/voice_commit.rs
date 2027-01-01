//! 음성 입력(Windows) — TSF 쪽 받아 넣기와 엔진 후크.
//!
//! 허브(`unim-popup-win`)가 `commit_text` 를 보내면 포커스 문서에 받아쓴 글을 넣고 `commit_ack` 로 답한다.
//! Linux 데몬의 `CommitExternalText` 와 같은 규칙이다(`IME_BEHAVIOR` §3.13):
//! 문맥 없음 → 포커스가 옮겨 감 → 비밀번호 칸이면 거절, 통과하면 조합 중 글자를 먼저 확정하고
//! 커서 앞 글자를 보고 띄어쓰기(`unim::voice_text::voice_leading_space`)를 붙여 삽입한다.
//!
//! **음성이 설치돼 있지 않으면(`enabled()==false`) 이 모듈의 어떤 경로도 실행되지 않는다** — 종전과
//! 비트 단위로 같은 동작(파이프 트래픽 0)이다. 본 MSI 는 음성을 늘 함께 깔므로 보통은 켜져 있고, 모델이
//! 없으면 허브가 음성 프로세스를 띄우지 않아 포커스 신호만 오간다. 받아쓴 글은 로그에 남기지 않는다(길이만).

#![allow(clippy::ref_as_ptr, clippy::inline_always, reason = "windows-rs #[implement] 매크로가 만든 코드에서 나는 경고라 항목에 달 수 없다")]
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use windows::core::{implement, Interface, Result, HRESULT};
use windows::Win32::UI::TextServices::{ITfDocumentMgr, ITfThreadMgr, ITfCompositionSink, ITfContext, ITfEditSession, TF_ES_READWRITE, TF_ES_SYNC, TF_ES_ASYNC, TF_SELECTION, TF_DEFAULT_SELECTION, TF_ANCHOR_END, ITfContextComposition, ITfEditSession_Impl};

use unim::config::Config;
use unim::input_engine::InputEngine;

use crate::auto_typefix::AutoTypeFixState;
use crate::composition::{self, CompositionManager};
use crate::popup_ipc::PopupClient;
use crate::preedit_window::PreeditWindow;
use crate::register::dbg_log;
use crate::voice_gate::{commit_gate, CommitGate};

/// 허브가 알려 준 "음성이 듣는 중(listening·processing)인가". 스레드 공용(프로세스 안 TSF 스레드는 보통 1개).
/// 포커스가 바뀌면 거짓으로 되돌리고 허브가 `focus` 응답으로 현재 값을 다시 보낸다.
static VOICE_ACTIVE: AtomicBool = AtomicBool::new(false);

/// 음성이 설치돼 있는가(프로세스당 1회 레지스트리 조회, 캐시).
pub fn enabled() -> bool {
    crate::popup_ipc::voice_installed()
}

/// 음성 설치 + 듣는 중.
pub fn active() -> bool {
    enabled() && VOICE_ACTIVE.load(Ordering::SeqCst)
}

pub fn set_active(active: bool) {
    VOICE_ACTIVE.store(active, Ordering::SeqCst);
}

/// 엔진에 음성 후크를 켠다 — 엔진을 만들거나 다시 만들 때마다 부른다(설정 리로드 포함).
///
/// `set_voice_hotkeys` 는 `key_interrupt` 설정을 반영하고 토글 핫키를 파싱한다. Windows 의 토글은
/// `unim-voice` 의 전역 `RegisterHotKey` 가 맡으므로 파싱된 핫키는 곧바로 비운다 — 안 비우면 TSF 엔진이
/// 그 조합을 소비해(`take_voice_toggle` 은 아무도 안 부른다) 키만 먹고 아무 일도 안 일어난다.
pub fn setup_engine(engine: &mut InputEngine, config: &Config) {
    if !enabled() {
        return;
    }
    engine.set_voice_hotkeys(config);
    engine.clear_voice_hotkeys();
    engine.set_voice_active(VOICE_ACTIVE.load(Ordering::SeqCst));
}

/// `commit_text` 처리에 필요한 공유 상태(역채널 wndproc 컨텍스트에서 만든다).
pub struct CommitEnv<'a> {
    pub engine: &'a Arc<Mutex<InputEngine>>,
    pub composition_mgr: &'a Arc<Mutex<CompositionManager>>,
    pub preedit_window: &'a Arc<Mutex<Option<PreeditWindow>>>,
    pub atf_state: &'a Arc<Mutex<AutoTypeFixState>>,
    pub popup_ipc: &'a Arc<Mutex<PopupClient>>,
    /// 마지막 `OnSetFocus` 의 포커스 문서(없으면 문맥 없음).
    pub voice_doc: &'a Arc<Mutex<Option<ITfDocumentMgr>>>,
    pub thread_mgr: &'a ITfThreadMgr,
    pub comp_sink: &'a ITfCompositionSink,
    pub tid: u32,
}

fn ack(env: &CommitEnv<'_>, id: u64, committed: bool, reason: &str) {
    dbg_log(&format!(
        "voice: commit_ack id={id} committed={committed} reason='{reason}'"
    ));
    env.popup_ipc
        .lock()
        .unwrap()
        .send_commit_ack(id, committed, reason);
}

/// `commit_text{id,text}` 처리 — 게이트 → 조합 확정 → (세션 안에서) 띄어쓰기 + 삽입 → `commit_ack`.
///
/// TSF 스레드(wndproc)에서만, **어떤 락도 쥐지 않고** 부른다.
pub fn handle_commit(env: &CommitEnv<'_>, id: u64, text: &str) {
    dbg_log(&format!(
        "voice: commit_text id={id} len={}",
        text.chars().count()
    ));
    if text.is_empty() {
        ack(env, id, false, "edit_failed");
        return;
    }

    // 게이트 1·2: 문맥 없음 → 포커스가 옮겨 감.
    let doc = env.voice_doc.lock().unwrap().clone();
    let context: Option<ITfContext> = doc
        .as_ref()
        .and_then(|d| unsafe { d.GetTop().ok().or_else(|| d.GetBase().ok()) });
    let focus_moved = match (&doc, unsafe { env.thread_mgr.GetFocus() }) {
        (Some(d), Ok(f)) => f.as_raw() != d.as_raw(),
        // 지금 포커스 문서를 못 얻으면(문서 없음) 낡은 것으로 본다 — 닫는 쪽으로 틀린다.
        _ => true,
    };

    // 게이트 3: 비밀번호 칸 — 캐시(엔진 목적)와 READ 세션 재검사를 둘 다 본다. 앞 게이트에서 걸리면 건너뛴다.
    let is_password = if context.is_some() && !focus_moved {
        let cached = env
            .engine
            .lock()
            .unwrap()
            .content_purpose()
            .should_block_hangul();
        // Chromium 계열은 비밀번호 칸에 IS_PASSWORD 입력 범위를 주지 않고 컨텍스트를
        // keyboard-disabled 로 표시한다(VM 실측). 키를 통과시키는 칸이면 음성 글도 넣지 않는다.
        cached
            || crate::input_scope::focus_is_password(doc.as_ref(), env.tid)
            || crate::compartment::context_keyboard_disabled(context.as_ref())
    } else {
        false
    };
    let gate = commit_gate(context.is_some(), focus_moved, is_password);
    if gate != CommitGate::Pass {
        dbg_log(&format!(
            "voice: commit refused id={id} reason={}",
            gate.reason()
        ));
        ack(env, id, false, gate.reason());
        return;
    }
    let Some(context) = context else {
        // 위 게이트가 Pass 면 항상 Some — 방어.
        ack(env, id, false, "no_context");
        return;
    };

    // 조합 중 글자 먼저 확정(Linux CommitExternalText 의 flush). 엔진 락은 이 블록 안에서만.
    {
        let mut engine = env.engine.lock().unwrap();
        let comp_busy = {
            let cm = env.composition_mgr.lock().unwrap();
            cm.is_active() || cm.english_hold_active()
        };
        let busy = engine.is_composing() || !engine.preedit_str().is_empty() || comp_busy;
        if busy {
            crate::text_service::finalize_composition(
                &mut engine,
                env.composition_mgr,
                env.preedit_window,
                env.atf_state,
                env.tid,
                &context,
            );
            dbg_log("voice: 조합 중 글자 확정 후 삽입");
        }
        // 받아쓴 글이 문서에 들어간다 — 엔진이 기억한 커서 앞 글이 낡는다(그 뒤에 글이 끼어든다).
        engine.forget_text_before_caret();
    }

    // 받아쓴 글(위에서 비어 있지 않음을 확인)이 낱말 안 앞 글자가 된다(홀로 쌍초성 풀어쓰기 판정).
    env.engine.lock().unwrap().note_text_committed();
    insert_with_retry(env, id, &context, text);
}

/// 삽입 세션의 공유 결과. 비동기로 미뤄졌을 때는 세션이 도는 시점에 스스로 ack 한다.
struct SessionState {
    id: u64,
    outcome: Mutex<Option<(bool, &'static str)>>,
    /// 비동기 재시도 중이면 참 — `DoEditSession` 끝에서 ack 까지 낸다.
    deferred: AtomicBool,
    acked: AtomicBool,
    popup: Arc<Mutex<PopupClient>>,
}

impl SessionState {
    /// ack 를 한 번만 보낸다.
    fn finish(&self) {
        if self.acked.swap(true, Ordering::SeqCst) {
            return;
        }
        let (ok, reason) = self
            .outcome
            .lock()
            .unwrap()
            .unwrap_or((false, "edit_failed"));
        dbg_log(&format!(
            "voice: commit_ack id={} committed={ok} reason='{reason}'",
            self.id
        ));
        self.popup
            .lock()
            .unwrap()
            .send_commit_ack(self.id, ok, reason);
    }

    fn fail(&self) {
        *self.outcome.lock().unwrap() = Some((false, "edit_failed"));
        self.finish();
    }
}

/// 동기(`TF_ES_SYNC`) 요청이 세션을 못 돌렸으면(호스트가 동기 편집을 거부 — `TS_E_SYNCHRONOUS` 등)
/// `TF_ES_ASYNC` 로 한 번 더 요청한다(계획 R2). 세션이 돌았다면 결과가 어떻든 재시도하지 않는다
/// (중복 입력 방지). 어느 쪽도 못 하면 `edit_failed`.
fn insert_with_retry(env: &CommitEnv<'_>, id: u64, context: &ITfContext, text: &str) {
    let wrap = crate::text_service::classify_doc(context) == crate::text_service::DOC_CHROMIUM;
    let state = Arc::new(SessionState {
        id,
        outcome: Mutex::new(None),
        deferred: AtomicBool::new(false),
        acked: AtomicBool::new(false),
        popup: Arc::clone(env.popup_ipc),
    });
    let session: ITfEditSession = VoiceInsertSession {
        context: context.clone(),
        text: text.to_string(),
        wrap,
        comp_sink: env.comp_sink.clone(),
        state: Arc::clone(&state),
    }
    .into();

    let r = unsafe { context.RequestEditSession(env.tid, &session, TF_ES_READWRITE | TF_ES_SYNC) };
    if state.outcome.lock().unwrap().is_some() {
        state.finish();
        return;
    }
    dbg_log(&format!(
        "voice: 동기 edit session 이 돌지 않음({}) → TF_ES_ASYNC 재요청",
        describe(&r)
    ));
    state.deferred.store(true, Ordering::SeqCst);
    let r2 =
        unsafe { context.RequestEditSession(env.tid, &session, TF_ES_READWRITE | TF_ES_ASYNC) };
    if state.outcome.lock().unwrap().is_some() {
        // 요청 안에서 곧바로 돌았다 — deferred 라 세션이 이미 ack 했다(finish 는 멱등).
        state.finish();
        return;
    }
    match r2 {
        // TS_S_ASYNC: 대기열에 들어갔다 — 세션이 돌 때 ack. 허브의 1.5초 timeout 이 안전망.
        Ok(hr) if !hr.is_err() => dbg_log("voice: 비동기 edit session 대기열 등록"),
        other => {
            dbg_log(&format!(
                "voice: 비동기 edit session 거부({})",
                describe(&other)
            ));
            state.fail();
        }
    }
}

fn describe(r: &Result<HRESULT>) -> String {
    match r {
        Ok(hr) => format!("session hr=0x{:08X}", hr.0.cast_unsigned()),
        Err(e) => format!("request hr=0x{:08X}", (e.code().0).cast_unsigned()),
    }
}

/// 커서 바로 앞 글자 1개(없거나 못 읽으면 None). 서로게이트 쌍이 잘렸으면 None.
unsafe fn char_before_cursor(context: &ITfContext, ec: u32) -> Option<char> { unsafe {
    let mut sel = TF_SELECTION::default();
    let mut fetched: u32 = 0;
    if context
        .GetSelection(
            ec,
            TF_DEFAULT_SELECTION,
            std::slice::from_mut(&mut sel),
            &raw mut fetched,
        )
        .is_err()
        || fetched == 0
    {
        return None;
    }
    // ManuallyDrop 에서 소유권을 가져온다(clone 은 참조 누수).
    let sel_range = std::mem::ManuallyDrop::take(&mut sel.range)?;
    let r = sel_range.Clone().ok()?;
    r.Collapse(ec, TF_ANCHOR_END).ok()?;
    let mut shifted: i32 = 0;
    // 서로게이트 쌍까지 담도록 2유닛. 문서 맨 앞이면 shifted 가 0 이라 GetText 가 빈 문자열이다.
    r.ShiftStart(ec, -2, &raw mut shifted, std::ptr::null()).ok()?;
    let mut buf = [0u16; 2];
    let mut got: u32 = 0;
    r.GetText(ec, 0, &mut buf, &raw mut got).ok()?;
    let n = (got as usize).min(buf.len());
    let c = String::from_utf16_lossy(&buf[..n]).chars().last()?;
    (c != '\u{FFFD}').then_some(c)
}}

/// 삽입 edit session — 같은 세션 안에서 비밀번호 재검사 → 커서 앞 글자 읽기 → 띄어쓰기 → `SetText`.
#[implement(ITfEditSession)]
struct VoiceInsertSession {
    context: ITfContext,
    text: String,
    /// Chromium 문서는 조합으로 감싸 넣는다(원시 `SetText` 는 selection 밖 편집으로 무시될 수 있다 — b1 Phase2 선례).
    wrap: bool,
    comp_sink: ITfCompositionSink,
    state: Arc<SessionState>,
}

impl VoiceInsertSession_Impl {
    unsafe fn run(&self, ec: u32) -> (bool, &'static str) { unsafe {
        // 게이트 재검사(READ 세션 이후 InputScope 가 바뀌었을 수 있다).
        if crate::input_scope::context_is_password(&self.context, ec)
            || crate::compartment::context_keyboard_disabled(Some(&self.context))
        {
            return (false, "password");
        }
        let before = char_before_cursor(&self.context, ec);
        let text = unim::voice_text::voice_leading_space("voice", &self.text, before);
        let wide: Vec<u16> = text.encode_utf16().collect();
        let range = match composition::acquire_insert_range(&self.context, ec) {
            Ok(r) => r,
            Err(e) => {
                dbg_log(&format!("voice: acquire_insert_range 실패 {e:?}"));
                return (false, "edit_failed");
            }
        };
        if self.wrap {
            if let Ok(ctx_comp) = self.context.cast::<ITfContextComposition>()
                && let Ok(composition) = ctx_comp.StartComposition(ec, &range, &self.comp_sink) {
                    let _ = composition::select_replacement_range(&self.context, ec, &range);
                    let set = range.SetText(ec, 0, &wide);
                    let _ = range.Collapse(ec, TF_ANCHOR_END);
                    let _ = composition::move_caret_to_end(&self.context, ec, &range);
                    let _ = composition.EndComposition(ec);
                    return if set.is_ok() {
                        (true, "")
                    } else {
                        (false, "edit_failed")
                    };
                }
            dbg_log("voice: StartComposition 거부 → 원시 SetText 폴백");
            let _ = composition::select_replacement_range(&self.context, ec, &range);
        }
        if range.SetText(ec, 0, &wide).is_err() {
            return (false, "edit_failed");
        }
        let _ = composition::move_caret_to_end(&self.context, ec, &range);
        (true, "")
    }}
}

impl ITfEditSession_Impl for VoiceInsertSession_Impl {
    fn DoEditSession(&self, ec: u32) -> Result<()> {
        let outcome = unsafe { self.run(ec) };
        *self.state.outcome.lock().unwrap() = Some(outcome);
        if self.state.deferred.load(Ordering::SeqCst) {
            self.state.finish();
        }
        Ok(())
    }
}
