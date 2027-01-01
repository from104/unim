//! `UnimTextService` 상태 — 대기 확정·설정 다시 읽기·단어 게이트

use std::collections::HashSet;
use std::sync::atomic::{AtomicBool, AtomicIsize, AtomicU32, AtomicU8, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Instant;
use windows::core::Interface;
use windows::Win32::Foundation::{HWND, WPARAM};
use windows::Win32::UI::Input::KeyboardAndMouse::GetFocus;
use windows::Win32::UI::TextServices::{ITfContext, ITfDocumentMgr, ITfCompositionSink, ITfUIElementMgr};
use unim::config::{Config, ContentPurpose, InputCategory};
use unim::input_engine::{
    InputEngine, SURROUNDING_CAP_REPLACE, SURROUNDING_CAP_SELECTION_RELIABLE,
};
use unim::snippet::SnippetStore;
use crate::auto_typefix::AutoTypeFixState;
use crate::composition::CompositionManager;
use crate::key_handler;
use crate::lang_bar::LangBarState;
use crate::popup_ipc::PopupClient;
use crate::toast_bridge::{ToastOut, TsfNotify};
use crate::ui_element::{CandidateSnapshot, UiElements};

use super::{SnippetShared, UnimTextService, detect_notify_lang, finalize_composition};
use super::doc_kind::{DOC_CHROMIUM, DOC_CUAS, DOC_UNKNOWN, process_basename_for_hwnd, setup_snippet_engine};
use super::key_sink::wants_word_mode;
use super::voice_focus::{dbg_log_voice, voice_doc_id, voice_focus_hwnd};

impl UnimTextService {
    #[allow(clippy::arc_with_non_send_sync, reason = "TSF 객체는 STA 한 스레드에서만 산다. Arc 는 스레드 공유가 아니라 COM 콜백 사이 공유용이다")]
    pub fn new() -> Self {
        // UWP(AppContainer) 경로 리다이렉트 우회: config 로드 전에 실제
        // %APPDATA% 경로를 환경변수로 공개한다 (프로세스 1회, idempotent).
        crate::sandbox_paths::init();
        let config = Config::load_from_default_path();
        // 현재 config 파일의 mtime 초기화
        let config_mtime = Config::default_config_path()
            .and_then(|p| std::fs::metadata(p).ok())
            .and_then(|m| m.modified().ok())
            // 읽지 못해 기본값으로 떴으면 비워 둬, 다음 키에서 다시 읽게 한다.
            .filter(|_| !config.load_failed);
        let mut engine = InputEngine::new(&config);
        // 상용구 — 목록을 읽어 색인을 만들고 엔진에 능력을 알린다(재생성 때마다 반복).
        let snippet_store = SnippetStore::load_from_default_path();
        let snippet_index = Arc::new(snippet_store.index());
        let snippets_available = !snippet_index.is_empty();
        setup_snippet_engine(&mut engine, &config, &snippet_index);
        // 한자 단어 교체 페이로드를 드레인하는 호스트(key_handler::apply_hanja_replacement) —
        // 엔진 생성 직후마다 켠다(재생성 시 false 로 돌아간다, HANJA_WORD_SPEC §2.2.2-4).
        engine.set_hanja_word_replace_capable(true);
        // 대상③(커서가 걸친 단어) 능력 — 문서 범위 교체(R)와 App-pull 선택(S, GetSelection).
        // 재생성 시 0 으로 돌아가므로 생성 지점마다 켠다(HANJA_WORD_SPEC §4.4·§4.6).
        engine.set_surrounding_word_caps(SURROUNDING_CAP_REPLACE | SURROUNDING_CAP_SELECTION_RELIABLE);
        // 대상③ 판정 로그 `client=` 꼬리표(동작 무관) — 재생성 지점마다 다시 넣는다.
        engine.set_client_tag("tsf");
        // 음성(Windows): 설치된 경우에만 키 후크(Esc 멈춤·키 입력 멈춤)를 켠다. 토글 핫키는 비운다.
        crate::voice_commit::setup_engine(&mut engine, &config);
        // `mode_sharing: Global` — 새 프로세스는 다른 앱에서 마지막으로 바꾼 한/영으로 시작한다
        // (게시된 값이 없거나 공유 불가 호스트면 `default_category` 그대로).
        let mut mode_seq_seen = 0u64;
        if config.engine.mode_sharing == unim::config::ModeSharingMode::Global
            && let Some(snap) = crate::mode_sync::read() {
                mode_seq_seen = snap.seq;
                if let Some(cat) = snap.category {
                    let _ = engine.sync_input_category(cat);
                    crate::register::dbg_log(&format!(
                        "mode_share: 시작 시 공유 상태 채택 category={cat:?} seq={}",
                        snap.seq
                    ));
                }
            }
        // 초기 한/영 모드 (기본 카테고리 기준)
        let is_korean = engine.input_category() == InputCategory::Korean;
        Self {
            thread_mgr: Mutex::new(None),
            client_id: AtomicU32::new(0),
            engine: Arc::new(Mutex::new(engine)),
            config: Arc::new(Mutex::new(config)),
            composition_mgr: Arc::new(Mutex::new(CompositionManager::new())),
            key_event_sink_installed: Mutex::new(false),
            thread_mgr_sink_cookie: Mutex::new(None),
            text_edit_sink: Mutex::new(None),
            config_mtime: Mutex::new(config_mtime),
            popup_ipc: Arc::new(Mutex::new(PopupClient::new())),
            last_context: Arc::new(Mutex::new(None)),
            rev_window: Mutex::new(None),
            preedit_window: Arc::new(Mutex::new(None)),
            atf_state: Arc::new(Mutex::new(AutoTypeFixState::new())),
            notify: Arc::new(Mutex::new(TsfNotify::new(detect_notify_lang()))),
            langbar_item: Mutex::new(None),
            langbar_btn: Mutex::new(None),
            langbar_state: Mutex::new(Some(LangBarState::new(is_korean))),
            composition_unsupported: Arc::new(AtomicBool::new(false)),
            fallback_pending: Arc::new(AtomicUsize::new(0)),
            reconv_live: Mutex::new(None),
            last_key_instant: Mutex::new(None),
            last_reload_check: Mutex::new(None),
            mode_seq_seen: std::sync::atomic::AtomicU64::new(mode_seq_seen),
            app_rule_done: AtomicBool::new(false),
            app_rule_seq: std::sync::atomic::AtomicU64::new(u64::MAX),
            layouts_fingerprint: Mutex::new(unim::keystroke::profile::user_dir_fingerprint()),
            last_layouts_check: Mutex::new(None),
            cuas_windows: Mutex::new(HashSet::new()),
            doc_kind: AtomicU8::new(DOC_UNKNOWN),
            atf_fallback_notified: Mutex::new(HashSet::new()),
            suppress_cuas_learn: Arc::new(AtomicBool::new(false)),
            last_fg_hwnd: AtomicIsize::new(0),
            last_fg_word: AtomicBool::new(false),
            last_key_proc: Mutex::new(None),
            ui_elements: Mutex::new(UiElements::new()),
            app_tiers: Mutex::new(crate::app_tiers::AppTierCache::load()),
            voice_doc: Arc::new(Mutex::new(None)),
            voice_focus_sent: Mutex::new((0, 0)),
            snippets: Mutex::new(SnippetShared {
                store: snippet_store,
                index: snippet_index,
            }),
            snippets_available: AtomicBool::new(snippets_available),
            snippet_gate_cache: Mutex::new((0, None)),
        }
    }

    /// 포커스 문서가 바뀐 직후 비밀번호 진입/이탈 토스트를 처리한다(`new=None` 은 포커스 소실).
    /// 엔진 락을 쥔 채 호출하지 않는다(config → notify 순으로 짧게 잡는다).
    pub(super) fn notify_focus_change(&self, new: Option<(u32, ContentPurpose)>) {
        let (cfg, atf_on) = {
            let c = self.config.lock().unwrap();
            (c.engine.notify.clone(), c.engine.auto_typefix.enabled)
        };
        let outs = self
            .notify
            .lock()
            .unwrap()
            .on_focus(new, atf_on, &cfg, Instant::now());
        self.send_toasts(&outs);
    }

    /// 재포커스 없이 목적이 바뀐 경우(OnEndEdit `InputScope` 변경)의 토스트.
    pub(super) fn notify_purpose_change(&self, new: ContentPurpose) {
        let (cfg, atf_on) = {
            let c = self.config.lock().unwrap();
            (c.engine.notify.clone(), c.engine.auto_typefix.enabled)
        };
        let outs = self
            .notify
            .lock()
            .unwrap()
            .on_purpose_change(new, atf_on, &cfg, Instant::now());
        self.send_toasts(&outs);
    }

    /// 통과한 토스트를 렌더러로 보낸다 — `try_send` 뿐이라 키/포커스 경로를 막지 않는다.
    fn send_toasts(&self, outs: &[ToastOut]) {
        if outs.is_empty() {
            return;
        }
        let mut popup = self.popup_ipc.lock().unwrap();
        for o in outs {
            popup.send_toast(o);
        }
    }

    /// 음성(Windows) — 포커스 변경을 허브에 알린다. 문서가 있으면 `focus{hwnd,password}`, 없으면 `blur`.
    /// 포커스가 옮겨 가면 듣는 중 표시는 일단 끄고 허브가 `focus` 응답(`voice_active`)으로 다시 준다.
    pub(super) fn voice_on_focus(&self, doc: Option<&ITfDocumentMgr>, focus_win: HWND, is_password: bool) {
        if !crate::voice_commit::enabled() {
            return;
        }
        crate::voice_commit::set_active(false);
        self.engine.lock().unwrap().set_voice_active(false);
        *self.voice_doc.lock().unwrap() = doc.cloned();
        let mut popup = self.popup_ipc.lock().unwrap();
        if doc.is_some() {
            let hwnd = voice_focus_hwnd(focus_win);
            let doc_id = doc.map_or(0, |d| voice_doc_id(d, focus_win));
            *self.voice_focus_sent.lock().unwrap() = (hwnd, doc_id);
            popup.send_focus(hwnd, is_password, doc_id);
        } else {
            popup.send_blur();
        }
    }

    /// 음성(Windows) — 엔진이 먹지 않고 앱으로 넘어가는 키가 "멈춤" 키면 `voice_interrupt` 를 보낸다.
    /// 분류는 엔진 `press_key` 와 같고(`voice_gate::interrupt_hint` + 코어 `surrounding_hint`),
    /// `key_interrupt = continue` 면 엔진이 신호를 세우지 않는다.
    pub(super) fn voice_passthrough_key_hint(&self, wparam: WPARAM) {
        let kc = unim::keycode::KeyCode::from_win32_vk(unim_num::loword(wparam.0));
        let mods = key_handler::get_modifier_state();
        let Some((keyval, state)) = crate::voice_gate::interrupt_hint(kc, mods) else {
            return;
        };
        let mut engine = self.engine.lock().unwrap();
        engine.set_voice_active(true);
        engine.surrounding_hint(unim::input_engine::SURROUNDING_HINT_KEY, keyval, state);
        if engine.take_voice_interrupt() {
            drop(engine);
            dbg_log_voice("앱으로 넘어간 키 → voice_interrupt");
            self.popup_ipc.lock().unwrap().send_voice_interrupt();
            crate::voice_commit::set_active(false);
        }
    }

    pub fn client_id(&self) -> u32 {
        self.client_id.load(Ordering::SeqCst)
    }

    /// I8 — `ThreadMgr` 에서 `ITfUIElementMgr` 취득(UILess UI element 구동용). 실패 시 None.
    fn ui_element_mgr(&self) -> Option<ITfUIElementMgr> {
        let guard = self.thread_mgr.lock().ok()?;
        let tm = guard.as_ref()?;
        tm.cast::<ITfUIElementMgr>().ok()
    }

    /// I8 — 조합/후보 접근성 UI element 를 현재 상태로 동기화한다(show/update/hide).
    /// 소유 스냅샷만 넘겨받아 엔진 락과 독립적으로 COM 을 호출한다. 실패는 모두
    /// 무시(입력 기능 무영향).
    pub(super) fn sync_ui_elements(
        &self,
        reading: Option<&String>,
        candidate: Option<&CandidateSnapshot>,
        ctx: Option<&ITfContext>,
    ) {
        let Some(mgr) = self.ui_element_mgr() else { return };
        let Ok(mut ui) = self.ui_elements.lock() else { return };
        ui.sync_reading(&mgr, reading.map(std::string::String::as_str), ctx);
        ui.sync_candidate(&mgr, candidate);
    }

    /// I8 — 모든 접근성 UI element 종료(비활성화·포커스 이탈·설정 리로드 시). 멱등.
    pub(super) fn end_ui_elements(&self) {
        let Some(mgr) = self.ui_element_mgr() else { return };
        if let Ok(mut ui) = self.ui_elements.lock() {
            ui.end_all(&mgr);
        }
    }

    /// 조합 중 패스쓰루 키(네비게이션/수정자 조합)를 만났을 때 현재 조합을
    /// 확정하고 정리한다. `OnTestKeyDown` 의 두 패스쓰루 블록(navkey·modifier-combo)
    /// 공통 로직 — 호출자가 이미 engine 락을 보유하므로 가드를 인자로 받는다.
    ///
    /// `comp_mgr` 가 활성이면 preedit 으로 확정 종료, 비활성이지만 preedit 이 남아
    /// 있으면(오버레이 폴백 모드) 문서에 직접 insert 한다. 이후 오버레이 창 숨김 +
    /// 엔진 preedit 제거.
    pub(super) fn commit_for_passthrough(&self, engine: &mut InputEngine, context: &ITfContext) {
        finalize_composition(
            engine,
            &self.composition_mgr,
            &self.preedit_window,
            &self.atf_state,
            self.client_id(),
            context,
        );
    }

    /// 한자 재변환 프로브(`HANJA_WORD_SPEC` §2.4c) — CUAS 학습 창에서 조합 없이 한자키를 누를
    /// 때, TSF 문서가 커서 앞 텍스트를 못 주면 앱에 `IMR_RECONVERTSTRING` 을 묻는다.
    ///
    /// 조건: 한자키 · 엔진 idle(조합·한자·특수문자 팝업 없음) · 비밀번호 아님 · TSF 읽기가
    /// 빈 값. 앱이 답하면 그 단어가 **앱에서 선택된 상태**가 된다(Qt 부작용) — 호출부가
    /// 선택 변환으로 이어 쓰고, 확정 없이 끝나면 다시 쳐서 푼다(`reconv_live`).
    /// 엔진·조합 락을 잡기 전에 호출해야 한다(앱 재진입). 평문은 로그에 남기지 않는다.
    pub(super) fn hanja_reconvert_probe(
        &self,
        context: &ITfContext,
        wparam: WPARAM,
    ) -> Option<crate::reconvert::ReconvWord> {
        let keycode = unim::keycode::KeyCode::from_win32_vk(unim_num::loword(wparam.0));
        // 수정자 조합(Ctrl/Alt/Shift+한자키)은 재변환 대상이 아니다 — 앱에 물으면 단어가 선택되고
        // 다시 치기로 캐럿이 단어 끝으로 옮겨진다.
        {
            use windows::Win32::UI::Input::KeyboardAndMouse::{
                GetKeyState, VIRTUAL_KEY, VK_CONTROL, VK_LCONTROL, VK_LMENU, VK_LSHIFT, VK_MENU,
                VK_RCONTROL, VK_RMENU, VK_RSHIFT, VK_SHIFT,
            };
            // 한자키 자체가 수정자(RightCtrl·RightAlt 등)면 그 계열은 검사에서 뺀다.
            let pressed = VIRTUAL_KEY(unim_num::loword(wparam.0));
            let families: [(VIRTUAL_KEY, [VIRTUAL_KEY; 3]); 3] = [
                (VK_CONTROL, [VK_CONTROL, VK_LCONTROL, VK_RCONTROL]),
                (VK_MENU, [VK_MENU, VK_LMENU, VK_RMENU]),
                (VK_SHIFT, [VK_SHIFT, VK_LSHIFT, VK_RSHIFT]),
            ];
            if families.iter().any(|(vk, fam)| {
                !fam.contains(&pressed) && unsafe { GetKeyState(i32::from(vk.0)) } < 0
            }) {
                return None;
            }
        }
        {
            let engine = self.engine.lock().unwrap();
            if !engine.is_hanja_press(keycode, crate::key_handler::get_modifier_state())
                || engine.is_composing()
                || engine.is_hanja_mode()
                || engine.is_special_char_mode()
                || engine.content_purpose().should_block_hangul()
            {
                return None;
            }
        }
        let tid = self.client_id();
        if let Some(s) = crate::composition::read_hanja_surrounding(context, tid, false)
            && !s.surrounding_text.is_empty() {
                return None; // TSF 가 텍스트를 준다 — 종전 경로
            }
        let hwnd = unsafe { GetFocus() };
        // 선택 부작용(답하면서 단어를 선택)은 Qt 에서만 실측했다 — 다른 앱은 답하더라도 선택을
        // 안 바꿀 수 있어 "선택 풀기" 다시 치기가 단어를 두 번 쓴다. Qt 창(`Qt…QWindow…`)만.
        if !crate::reconvert::is_qt_window(hwnd) {
            return None;
        }
        let r = crate::reconvert::query(hwnd);
        crate::register::dbg_log(&match &r {
            Some(w) => format!(
                "hanja reconvert: text_len={} word=[{},{})",
                w.text.chars().count(),
                w.start,
                w.end
            ),
            None => "hanja reconvert: 앱 무응답 → 종전 경로".to_string(),
        });
        r
    }

    /// b1 Phase2 — 보류 삽입(PendingInsert)을 TSF 로 삽입한다.
    ///
    /// 타이머 발화(WM_TIMER)·race-flush(다음 키)·degrade(타이머 호스트 부재) 공용
    /// 진입점. 어떤 락도 보유하지 않은 상태에서 호출해야 한다(내부에서 engine→
    /// composition 락을 `OnKeyDown` 과 동일 순서로 짧게 취득). `SendInput` 미사용이라
    /// edit session 안전. 보류 삽입이 없으면 즉시 false(중복 호출 무해, 1회성).
    ///
    /// Phase2 가 시작하는 신규 조합의 즉시-terminate 가 `cuas_windows` 를 오염시키지
    /// 않도록 insert 동안 `suppress_cuas_learn` 을 set 한다.
    ///
    /// `comp_sink` 는 호출자(_Impl 블록)가 `to_interface()` 로 만들어 전달한다
    /// (`to_interface` 는 `_Impl` 타입에만 존재).
    pub(crate) fn flush_pending_insert(&self, comp_sink: &ITfCompositionSink) -> bool {
        if !crate::synth_input::has_pending_insert() {
            return false;
        }
        let ctx_guard = self.last_context.lock().unwrap();
        let Some(context) = ctx_guard.as_ref() else {
            // 컨텍스트 부재(포커스 이탈 등) → stale 삽입 방지: 폐기.
            let _ = crate::synth_input::discard_pending_insert();
            crate::register::dbg_log("b1: flush no context → pending 폐기");
            return false;
        };
        let context = context.clone();
        drop(ctx_guard);

        let tid = self.client_id();
        // 락 순서: engine → composition (다른 경로와 동일 접두).
        let mut engine = self.engine.lock().unwrap();
        let mut comp_mgr = self.composition_mgr.lock().unwrap();
        // Phase2 신규 조합의 단발 terminate 를 학습에서 제외.
        self.suppress_cuas_learn.store(true, Ordering::SeqCst);
        let did = key_handler::flush_pending_insert(
            &mut engine,
            &mut comp_mgr,
            &context,
            tid,
            comp_sink,
        );
        // b1[D] Phase2b: race-flush(다음 키 선점)·degrade(rev_window 부재) 경로는 메시지
        // 펌프를 끼울 수 없으므로 세션B 를 동기로(같은 틱) 실행한다 — 펌프-분할 효능은 못
        // 받지만 현행과 동등(회귀 아님). 주(主) 경로(WM_UNIM_FLUSH→WM_UNIM_FLUSH2)는
        // rev_wnd_proc 가 PostMessage 로 펌프를 끼워 정상 분할한다.
        if crate::synth_input::has_pending_restart() {
            key_handler::flush_restart_phase_b(&mut engine, &mut comp_mgr, &context, tid, comp_sink);
        }
        self.suppress_cuas_learn.store(false, Ordering::SeqCst);
        did
    }

    /// b1[D] Phase2b — 보류 재시작(`PENDING_RESTART`)을 동기로 확정한다.
    ///
    /// race-flush 가 Phase2b 펌프(`WM_UNIM_FLUSH2`) 대기 중에 다음 키를 받았을 때, 새 키
    /// 처리 **전에** 세션B 를 선행해 stale 세션A 조합 오염·`PENDING_RESTART` 덮어쓰기를
    /// 막는다. 보류 재시작이 없으면 즉시 false(1회성, 중복 무해). 어떤 락도 보유하지
    /// 않은 상태에서 호출(내부에서 engine→composition 락 짧게). `SendInput` 미사용.
    pub(crate) fn flush_restart_phase_b(&self, comp_sink: &ITfCompositionSink) -> bool {
        if !crate::synth_input::has_pending_restart() {
            return false;
        }
        let ctx_guard = self.last_context.lock().unwrap();
        let Some(context) = ctx_guard.as_ref() else {
            let _ = crate::synth_input::discard_pending_restart();
            crate::register::dbg_log("b1[D]: Phase2b flush no context → restart 폐기");
            return false;
        };
        let context = context.clone();
        drop(ctx_guard);

        let tid = self.client_id();
        // 락 순서: engine → composition (다른 경로와 동일 접두).
        let mut engine = self.engine.lock().unwrap();
        let mut comp_mgr = self.composition_mgr.lock().unwrap();
        self.suppress_cuas_learn.store(true, Ordering::SeqCst);
        let did = key_handler::flush_restart_phase_b(
            &mut engine,
            &mut comp_mgr,
            &context,
            tid,
            comp_sink,
        );
        self.suppress_cuas_learn.store(false, Ordering::SeqCst);
        did
    }

    /// R6b — 보류 꼬리를 동기 처리한다(race-flush·rev_window 부재 degrade 공용). 어떤 락도
    /// 보유하지 않은 상태에서 호출(내부에서 engine→composition 락 짧게). SendInput(degrade)은
    /// edit session 밖. 반환: degrade(확정)했으면 true, 라이브 유지면 false.
    pub(crate) fn flush_pending_tail(&self, comp_sink: &ITfCompositionSink) -> bool {
        if !crate::synth_input::has_pending_tail() {
            return false;
        }
        let ctx_guard = self.last_context.lock().unwrap();
        let Some(context) = ctx_guard.as_ref() else {
            // 컨텍스트 부재(포커스 이탈) = 허용된 유일 손실 케이스 → 꼬리 폐기.
            let _ = crate::synth_input::discard_pending_tail();
            crate::register::dbg_log("synth tail: flush no context → 꼬리 폐기(포커스 이탈)");
            return false;
        };
        let context = context.clone();
        drop(ctx_guard);
        let tid = self.client_id();
        // 락 순서: engine → composition (다른 경로와 동일 접두).
        let mut engine = self.engine.lock().unwrap();
        let mut comp_mgr = self.composition_mgr.lock().unwrap();
        // 라이브 꼬리 단발 terminate 를 학습에서 제외.
        self.suppress_cuas_learn.store(true, Ordering::SeqCst);
        let did =
            key_handler::flush_pending_tail(&mut engine, &mut comp_mgr, &context, tid, comp_sink);
        self.suppress_cuas_learn.store(false, Ordering::SeqCst);
        did
    }

    /// 앱별 기본 모드(`app_rules`) — 이 텍스트 서비스 인스턴스가 처음 포커스를 받을 때 한 번 적용한다.
    ///
    /// 리눅스 `handle_focus_in` 과 같은 순서(Global 채택 뒤, 처음 본 앱에만)다. TSF 는 스레드마다
    /// 인스턴스가 따로 생기므로 판정 단위도 인스턴스다(같은 앱의 다른 UI 스레드도 규칙으로 시작).
    /// 조합 중·비밀번호 칸이면 건너뛰고 플래그도 남겨 다음 포커스에서 다시 본다. 공유 칸에는
    /// 게시하지 않고(리눅스도 전역 상태를 바꾸지 않는다), 그 순간의 공유 순번을 `app_rule_seq` 에
    /// 남겨 같은 앱 안의 포커스 이동이 규칙을 되돌리지 않게 한다. 락 순서 engine → config, engine → composition.
    pub(crate) fn apply_app_rule_once(&self) {
        if self.app_rule_done.load(Ordering::Relaxed) {
            return;
        }
        let Some(exe) = unim_windows_common::host::exe_basename() else {
            self.app_rule_done.store(true, Ordering::Relaxed);
            return;
        };
        let mut engine = self.engine.lock().unwrap();
        let (rule, sharing) = {
            let cfg = self.config.lock().unwrap();
            (
                unim::mode_share::app_rule_category(&cfg.engine.app_rules, exe),
                cfg.engine.mode_sharing,
            )
        };
        let Some(cat) = rule else {
            self.app_rule_done.store(true, Ordering::Relaxed);
            return;
        };
        let composing = engine.is_composing()
            || engine.is_hanja_mode()
            || self.fallback_pending.load(Ordering::SeqCst) != 0
            || {
                let comp = self.composition_mgr.lock().unwrap();
                comp.is_active() || comp.english_hold_active()
            };
        if composing || engine.content_purpose().should_block_hangul() {
            return;
        }
        self.app_rule_done.store(true, Ordering::Relaxed);
        let before = engine.input_category();
        if before != cat {
            let _ = engine.sync_input_category(cat);
        }
        let after = engine.input_category();
        drop(engine);
        if sharing == unim::config::ModeSharingMode::Global {
            // 방금 포커스 채택이 맞춘 순번 — 이 순번이 오르기 전까지 규칙을 유지한다.
            self.app_rule_seq
                .store(self.mode_seq_seen.load(Ordering::Relaxed), Ordering::Relaxed);
        }
        crate::register::dbg_log(&format!(
            "app_rules: 규칙 적용 exe={exe} rule={cat:?} before={before:?} after={after:?}"
        ));
        if after != before
            && let Some(ref state) = *self.langbar_state.lock().unwrap() {
                state.update(after == InputCategory::Korean, false);
            }
    }

    /// `mode_sharing: Global` — 다른 프로세스가 게시한 한/영을 이 엔진에 채택한다.
    ///
    /// 호출: 포커스 진입(`focus_in = true`, 순번이 같아도 확인)과 키 검사 직전
    /// (`OnTestKeyDown`·`OnKeyDown`, 순번이 바뀐 경우만 — 원자 로드 한 번이라 싸다).
    /// 조합 중(엔진·앱 조합·보유 영문)·비밀번호 칸이면 채택하지 않고 순번도 갱신하지 않아 나중에 다시 본다.
    /// 바뀌었으면 랭귀지바·OS 입력 표시기를 로컬 토글과 같은 경로(`LangBarState::update`)로 맞춘다.
    /// 락 순서 engine → config → composition. 호출부는 이 락들을 쥐고 있으면 안 된다.
    pub(crate) fn adopt_shared_mode(&self, focus_in: bool) {
        let mut engine = self.engine.lock().unwrap();
        let sharing = self.config.lock().unwrap().engine.mode_sharing;
        if sharing != unim::config::ModeSharingMode::Global {
            return;
        }
        let Some(snap) = crate::mode_sync::read() else {
            return;
        };
        let seen = self.mode_seq_seen.load(Ordering::Relaxed);
        // 앱 규칙이 잡아 둔 순번 그대로면 포커스 진입도 키 경로처럼 본다(규칙 유지).
        let focus_in = focus_in && self.app_rule_seq.load(Ordering::Relaxed) != snap.seq;
        if !focus_in && snap.seq == seen {
            return; // 가장 흔한 경로 — 락 하나 더 잡지 않고 끝낸다.
        }
        let composing = engine.is_composing()
            || engine.is_hanja_mode()
            || self.fallback_pending.load(Ordering::SeqCst) != 0
            || {
            let comp = self.composition_mgr.lock().unwrap();
            comp.is_active() || comp.english_hold_active()
        };
        let decision = unim::mode_share::decide_adopt(&unim::mode_share::AdoptInput {
            sharing,
            shared: snap.category,
            shared_seq: snap.seq,
            seen_seq: seen,
            current: engine.input_category(),
            composing,
            blocked: engine.content_purpose().should_block_hangul(),
            focus_in,
        });
        match decision {
            unim::mode_share::AdoptDecision::Skip => {}
            unim::mode_share::AdoptDecision::MarkSeen => {
                self.mode_seq_seen.store(snap.seq, Ordering::Relaxed);
            }
            unim::mode_share::AdoptDecision::Adopt(cat) => {
                let _ = engine.sync_input_category(cat);
                self.mode_seq_seen.store(snap.seq, Ordering::Relaxed);
                drop(engine);
                crate::register::dbg_log(&format!(
                    "mode_share: 채택 category={cat:?} seq={} focus_in={focus_in}",
                    snap.seq
                ));
                if let Some(ref state) = *self.langbar_state.lock().unwrap() {
                    state.update(cat == InputCategory::Korean, false);
                }
            }
        }
    }

    /// `mode_sharing: Global` — 이 프로세스에서 한/영이 바뀌었으니 공유 칸에 게시한다.
    /// 순번은 내 것으로 기록해 다음 검사에서 내 게시를 "남이 바꿨다"로 오인하지 않게 한다.
    pub(crate) fn publish_shared_mode(
        &self,
        sharing: unim::config::ModeSharingMode,
        before: InputCategory,
        after: InputCategory,
    ) {
        if !unim::mode_share::should_publish(sharing, before, after) {
            return;
        }
        if let Some(seq) = crate::mode_sync::publish(after) {
            self.mode_seq_seen.store(seq, Ordering::Relaxed);
        }
    }

    /// config.json mtime 을 확인해 변경됐으면 엔진·설정을 조용히 reload 한다.
    /// 설정 GUI 가 저장하면 포커스 전환 없이도 다음 키 입력 시 즉시 반영된다.
    ///
    /// - `throttle=true`(키 입력 경로): 최근 검사 후 300ms 이내면 디스크 접근 없이 건너뜀.
    /// - 조합 중이거나 폴백(pending) 버퍼가 있으면 글자 깨짐 방지를 위해 reload 를 미룸
    ///   (mtime 을 갱신하지 않으므로 다음 기회에 재시도).
    ///
    /// 어떤 락도 보유하지 않은 상태에서 호출해야 한다(내부에서 engine/config/
    /// composition/popup/atf 락을 OnSetFocus·OnKeyDown 과 동일 순서로 취득).
    pub(crate) fn maybe_reload_config(&self, throttle: bool) {
        if throttle {
            let mut last = self.last_reload_check.lock().unwrap();
            if let Some(prev) = *last
                && prev.elapsed() < std::time::Duration::from_millis(300) {
                    return;
                }
            *last = Some(Instant::now());
        }

        // 상용구 파일 변경 확인 — 설정(config.json)과 별개 파일이라 아래 설정 변경 판정에 앞서 본다.
        self.maybe_reload_snippets();

        let Some(path) = Config::default_config_path() else {
            return;
        };
        let read_mtime = || std::fs::metadata(&path).and_then(|m| m.modified()).ok();
        let new_mtime = read_mtime();
        // 파일이 없으면 볼 것이 없다. 단, 옛 config.yaml 을 읽지 못해 기본값으로 도는 중이면
        // 아직 config.json 이 없는 것이 정상이므로 다시 읽어 옮기게 한다.
        if new_mtime.is_none() && !self.config.lock().unwrap().load_failed {
            return;
        }

        // mtime 변화 여부만 먼저 싸게 확인.
        let config_changed = {
            let stored = self.config_mtime.lock().unwrap();
            stored.is_none() || *stored != new_mtime
        };

        // 사용자 자판 폴더 변화 — 최대 1초에 한 번만 stat/read_dir 한다.
        let mut new_fingerprint: Option<Option<String>> = None;
        {
            let mut last = self.last_layouts_check.lock().unwrap();
            let due = last.is_none_or(|t| t.elapsed() >= std::time::Duration::from_secs(1));
            if due {
                *last = Some(Instant::now());
                let fp = unim::keystroke::profile::user_dir_fingerprint();
                if fp != *self.layouts_fingerprint.lock().unwrap() {
                    new_fingerprint = Some(fp);
                }
            }
        }
        if !config_changed && new_fingerprint.is_none() {
            return;
        }

        // 조합/폴백 진행 중이면 미룬다 (확정 후 다음 키에서 반영).
        if self.composition_mgr.lock().unwrap().is_active()
            || self.fallback_pending.load(Ordering::SeqCst) != 0
        {
            return;
        }

        if let Ok(new_config) = Config::load_from_path(&path) {
            let mut new_engine = InputEngine::new(&new_config);
            // 초기 생성과 동일 — 빠지면 리로드 뒤 단어 변환이 조용히 꺼진다(PLAN §1 #28).
            new_engine.set_hanja_word_replace_capable(true);
            // 대상③ 능력도 같은 이유로 다시 켠다(빠지면 리로드 뒤 커서 단어 변환이 조용히 꺼진다).
            new_engine.set_surrounding_word_caps(
                SURROUNDING_CAP_REPLACE | SURROUNDING_CAP_SELECTION_RELIABLE,
            );
            new_engine.set_client_tag("tsf");
            // 상용구 능력·색인·단축키도 같은 이유로 다시 넣는다(엔진 재생성 시 꺼진 채 돌아온다).
            {
                let idx = self.snippets.lock().unwrap().index.clone();
                setup_snippet_engine(&mut new_engine, &new_config, &idx);
            }
            // 음성 후크도 같은 이유로 다시 켠다(리로드로 key_interrupt 설정이 바뀔 수 있다).
            crate::voice_commit::setup_engine(&mut new_engine, &new_config);
            // engine → config → composition → popup → atf 순(다른 경로와 동일).
            let mut engine_guard = self.engine.lock().unwrap();
            let mut config_guard = self.config.lock().unwrap();
            let mut comp_guard = self.composition_mgr.lock().unwrap();
            comp_guard.clear();
            // 필드 목적 이관 — 새 엔진은 Normal 로 시작하고 OnEndEdit 는 선택이 바뀌어야
            // 재판정하므로, 빠지면 비밀번호 칸에서 리로드 직후 ATF·한영 차단이 풀린다.
            new_engine.set_content_purpose(engine_guard.content_purpose());
            // 한/영 상태 이관 — 새 엔진은 default_category 로 시작하므로, 빠지면 설정·자판 파일이
            // 바뀔 때마다(자판 폴더 감시 포함) 쓰던 한글 모드가 영문으로 떨어진다.
            let _ = new_engine.sync_input_category(engine_guard.input_category());
            // Global: 설정에서 기본 한/영(default_category)을 바꿨으면 그 값이 곧 새 공유 상태다(Linux 의
            // 포커스 진입 시 default_category 적용과 같은 결과). 비밀번호 칸이면 임시 영문을 깨지 않는다.
            // 단, 이 인스턴스가 공유 칸 최신 순번을 본 상태일 때만 — 프로세스마다 리로드 시점이 달라
            // (다음 키·포커스에서야 리로드) 늦게 리로드한 앱이 그 사이 사용자가 바꾼 한/영을 옛 기본값으로
            // 되덮어 게시하면 안 된다. 순번이 앞서 있으면 먼저 리로드한 앱의 게시(또는 그 뒤 전환)를 채택이 맞춘다.
            let before_cat = new_engine.input_category();
            let default_changed = new_config.engine.mode_sharing
                == unim::config::ModeSharingMode::Global
                && new_config.engine.default_category != config_guard.engine.default_category
                && !new_engine.content_purpose().should_block_hangul()
                && crate::mode_sync::read()
                    .is_some_and(|s| s.seq == self.mode_seq_seen.load(Ordering::Relaxed));
            if default_changed {
                let _ = new_engine.sync_input_category(new_config.engine.default_category);
            }
            let after_cat = new_engine.input_category();
            let sharing_now = new_config.engine.mode_sharing;
            *engine_guard = new_engine;
            *config_guard = new_config;
            if default_changed {
                self.publish_shared_mode(sharing_now, before_cat, after_cat);
                if before_cat != after_cat
                    && let Some(ref state) = *self.langbar_state.lock().unwrap() {
                        state.update(after_cat == InputCategory::Korean, false);
                    }
            }
            *self.config_mtime.lock().unwrap() = new_mtime.or_else(read_mtime);
            if let Some(fp) = new_fingerprint {
                *self.layouts_fingerprint.lock().unwrap() = fp;
            }
            self.popup_ipc.lock().unwrap().hide();
            // I8 — 엔진 재생성(조합 초기화) → 접근성 UI element 종료(stale 노출 방지).
            self.end_ui_elements();
            if let Some(ref mut win) = *self.preedit_window.lock().unwrap() {
                win.hide();
            }
            let mut atf = self.atf_state.lock().unwrap();
            atf.reset_on_focus();
            atf.reload_external_data(&config_guard.engine.auto_typefix);
            drop((atf, comp_guard, config_guard, engine_guard));
            // 영문 자판이 바뀌었으면 비밀번호 칸의 글자 바꾸기도 맞춘다.
            let thread_mgr = self.thread_mgr.lock().unwrap().clone();
            if let Some(tm) = thread_mgr {
                crate::char_hook::sync(&tm, &self.engine, &self.config);
            }
        }
    }

    /// 상용구 파일(`snippets.toml`) 변경 확인 — 바뀌었으면 색인을 다시 만들어 엔진에 넣는다.
    ///
    /// 설정·사용자 사전과 달리 파일 하나가 설정 변경과 무관하게 바뀐다(설정 앱·CLI·등록 창이
    /// 저장). 저장소 쪽에 2초 간격 제한이 있어 키마다 불러도 디스크 접근은 늘지 않는다.
    /// 어떤 락도 보유하지 않은 상태에서 호출한다(엔진 락을 잡는다). 항목 수만 로그에 남긴다.
    pub(crate) fn maybe_reload_snippets(&self) {
        let (new_index, unreadable) = {
            let mut sh = self.snippets.lock().unwrap();
            if !sh.store.reload_if_changed() {
                return;
            }
            let idx = Arc::new(sh.store.index());
            sh.index = idx.clone();
            (idx, sh.store.is_unreadable())
        };
        self.snippets_available
            .store(!new_index.is_empty(), Ordering::Relaxed);
        self.engine
            .lock()
            .unwrap()
            .set_snippet_index(new_index.clone());
        crate::register::dbg_log(&format!(
            "snippets: 파일 변경 → 색인 재구성 entries={} unreadable={unreadable}",
            new_index.len(),
        ));
    }

    /// 상용구 켜기·끄기 게이트 — `enabled` 설정 && 색인에 항목이 있음 && 포그라운드 앱이 제외 목록에
    /// 없음. 설정 리로드로 엔진이 새로 만들어져도 다음 키에서 복구된다.
    ///
    /// 영문 모드에서는 키가 소비되지 않으면 `OnKeyDown` 이 오지 않으므로 `OnTestKeyDown` 에서도
    /// 부른다(소비 판정이 이 값을 본다). 프로세스명은 포그라운드 HWND 로 메모이즈한다. 락을 잡지
    /// 않은 상태에서 호출한다(Win32 호출은 락 밖).
    pub(super) fn reapply_snippet_gate(&self) {
        use windows::Win32::UI::WindowsAndMessaging::GetForegroundWindow;

        let hwnd = unsafe { GetForegroundWindow() };
        let h = hwnd.0 as isize;
        let stale = self.snippet_gate_cache.lock().unwrap().0 != h;
        if stale {
            let name = process_basename_for_hwnd(hwnd);
            *self.snippet_gate_cache.lock().unwrap() = (h, name);
        }
        let cuas = self.focus_is_cuas();
        // 락 순서: engine → config → (리프) cache.
        let mut engine = self.engine.lock().unwrap();
        let desired = {
            let config = self.config.lock().unwrap();
            let cache = self.snippet_gate_cache.lock().unwrap();
            config.engine.snippet.enabled
                && self.snippets_available.load(Ordering::Relaxed)
                && !config
                    .engine
                    .snippet
                    .is_app_excluded(cache.1.as_deref().unwrap_or(""))
        };
        if engine.snippet_enabled() != desired {
            engine.set_snippet_enabled(desired);
            crate::register::dbg_log(&format!("snippet-gate: enabled={desired}"));
        }
        // 글을 읽을 수 없는 문서는 교체 전에 대조하지 못하므로, 캐럿이 옮겨졌을 수 있으면 기억을
        // 여기서 버린다. 읽을 수 있는 문서는 교체 때 대조하므로 그대로 둔다.
        // 모음 끌어오기도 터미널에서는 대조 없이 앞 글자를 지우므로 같은 때 키열을 버린다.
        if cuas && crate::caret_guard::take_moved() {
            engine.forget_vowel_pull_run();
            // 최근 확정 음절(한자 단어)도 대조 없이 지우는 근거다. 조합 중 클릭은 앱이 조합을 끝내며
            // 알려 주므로(`OnCompositionTerminated`), 포인터만 움직인 낱말의 변환은 살려 둔다.
            if !engine.is_composing() {
                engine.recent_clear();
            }
            if desired {
                engine.snippet_reset();
            }
        }
    }

    /// 단어별 preedit Phase 3a — 매-키 Word 전용 게이트 재적용.
    ///
    /// `OnKeyDown` 에서 `maybe_reload_config` 직후·엔진 키처리 직전에 호출한다.
    /// `ThreadMgr` `OnSetFocus` 게이트가 "이미 포커스된 채 TIP 활성 → `OnSetFocus` 미발화"
    /// 또는 config hot-reload 의 엔진 재생성(word 모드 리셋)으로 무력화돼도, 매 키 직전
    /// word 모드를 재보장한다.
    ///
    /// 비용 회피: 포그라운드 HWND 로 메모이즈한다. 직전 키와 같은 HWND 면 `OpenProcess` 를
    /// 생략하고 캐시된 word 판정을 재사용한다(단어 중엔 같은 앱이므로 재호출 0). HWND 가
    /// 바뀐 키(앱 전환)에서만 `process_basename_for_hwnd` 로 프로세스명을 재취득한다.
    ///
    /// 단어모드 desired 는 **config `commit_unit`** 이 결정한다(설정 존중):
    ///   - `Syllable` → 항상 false(단어모드 기능 비활성, 모든 앱 음절).
    ///   - `Word` → true. 단 composition 미지원(CUAS/즉시-terminate 학습) 앱은 false
    ///     강제(영문보유 B2·조합 미지원 회귀 차단) — 비협조앱은 Word 값이어도 syllable.
    ///   - `Smart` → config `word_mode_apps` 화이트리스트(기본 winword.exe 만, 정확일치)만
    ///     true + `!comp_unsupported`, 그 외 false. wmux(xterm.js/Blink)는 역방향 음절모드
    ///     synth 라우팅(`sink_asymmetric`)으로 동작 확인돼 제외됨 → 이제 syllable. 목록은
    ///     config.json/CLI 로 확장 가능(코드 릴리스와 분리).
    ///
    /// 무회귀: 화이트리스트는 정확일치라 wezterm/chrome/notepad 등 비대상 앱은 syllable 유지.
    /// winword 는 보통 `comp_unsupported=false` 라 `&& !comp_unsupported` 추가에도 바이트 동일.
    /// `set_word_mode` 는 desired 가 현재와 다를 때만 호출(불필요 토글·flush 회피).
    ///
    /// 동시성: Win32 호출(GetForegroundWindow/OpenProcess 등)과 CUAS 판정(`cuas_windows`
    /// 락)은 **엔진 락 밖**에서 먼저 수행하고, 짧게 엔진 락을 잡아 `commit_unit` 을 읽고
    /// `set_word_mode` 만 호출한다(OnKeyDown 의 엔진 락 취득 전에 위치).
    /// 포커스 창이 CUAS 로 학습됐는지 — 단 현재 문서가 Chromium 자체 스토어면 거짓(Chrome 은
    /// 창이 하나라 기동 직후 0x4 문서에서 들어간 HWND 가 입력란 문서까지 오염시킨다).
    pub(super) fn known_cuas_for(&self, hwnd: isize) -> bool {
        hwnd != 0
            && self.doc_kind.load(Ordering::SeqCst) != DOC_CHROMIUM
            && self.cuas_windows.lock().unwrap().contains(&hwnd)
    }

    /// 현재 문서가 CUAS 문서(IMM32 앱)로 확정됐는지.
    pub(super) fn doc_is_cuas(&self) -> bool {
        self.doc_kind.load(Ordering::SeqCst) == DOC_CUAS
    }

    /// 포커스 창이나 문서가 CUAS 로 알려졌는가.
    pub(super) fn focus_is_cuas(&self) -> bool {
        let focus_hwnd = unsafe { windows::Win32::UI::Input::KeyboardAndMouse::GetFocus() }.0 as isize;
        self.known_cuas_for(focus_hwnd) || self.doc_is_cuas()
    }

    pub(super) fn reapply_word_gate(&self) {
        use windows::Win32::UI::WindowsAndMessaging::GetForegroundWindow;

        // 1) Win32: 포그라운드 HWND 취득(엔진 락 밖).
        let hwnd = unsafe { GetForegroundWindow() };
        let hwnd_isize = hwnd.0 as isize;
        let prev_hwnd = self.last_fg_hwnd.load(Ordering::Relaxed);

        // 2) word앱 판정: HWND 동일 → 캐시 재사용(OpenProcess 생략), 변경 → 재취득+로그.
        //    화이트리스트 = winword.exe(Word)만(기본). wmux 는 역방향 음절모드 synth 라우팅
        //    동작 확인 후 제외 — 이제 syllable.
        let is_word_app = if hwnd_isize == prev_hwnd {
            self.last_fg_word.load(Ordering::Relaxed)
        } else {
            let name = process_basename_for_hwnd(hwnd);
            // config `word_mode_apps` 정확일치 조회(기본 winword.exe). 비대상 앱
            // (wezterm-gui.exe/chrome.exe/notepad.exe 등)은 불일치 → syllable 유지.
            // Win32 syscall(process_basename)은 락 밖에서 이미 수행 — 여기선 짧게 엔진 락을
            // 잡아 캐시된 목록만 조회한다(멤버십 판정, 시스템콜 아님). step 4 엔진 락과 순차.
            let w = name
                .as_deref()
                .is_some_and(|n| self.engine.lock().unwrap().is_word_mode_app(n));
            self.last_fg_hwnd.store(hwnd_isize, Ordering::Relaxed);
            self.last_fg_word.store(w, Ordering::Relaxed);
            crate::register::dbg_log(&format!(
                "word-gate: proc='{}' hwnd=0x{:x} → word_app={} (HWND 변경 → 캐시 갱신)",
                name.as_deref().unwrap_or("<취득실패>"),
                hwnd_isize,
                w
            ));
            // Excel 셀 첫타 ATF 게이트용: 직전 키의 포그라운드 프로세스명을 HWND 메모이즈와
            // 동기로 기록한다(취득 실패 시 None → same_proc=false 로 보수적 폴백, 무회귀).
            *self.last_key_proc.lock().unwrap() = name;
            w
        };

        // 3) composition 미지원(CUAS/즉시-terminate 학습) 판정 — 엔진 락 밖에서 먼저.
        //    Word 설정이어도 비협조앱이면 syllable 로 강제한다. 현재 컨텍스트 폴백
        //    플래그가 true 면 즉시 단정(cuas 락 생략), 아니면 학습 집합을 조회한다.
        //    CUAS 문서(IMM32 앱, `classify_doc`)로 확정된 문서도 첫 키부터 syllable 이다 — word
        //    모드의 끝-caret selection 은 CUAS 가 첫 조합을 즉시 종료시켜(Telegram 「ㅎㅎㅏ」·설정
        //    창 첫 단어 유실, 2026-11-19 VM 실측) 학습 순간 글자를 깨뜨린다.
        let comp_unsupported = self.composition_unsupported.load(Ordering::SeqCst)
            || self.known_cuas_for(hwnd_isize)
            || self.doc_is_cuas();

        // 4) 엔진 락(짧게): commit_unit 설정에 따라 desired 판정 → 다를 때만 토글.
        let mut engine = self.engine.lock().unwrap();
        let commit_unit = engine.commit_unit();
        // 비협조앱(CUAS/즉시-terminate 학습)은 syllable 강제 — xterm.js 그리드 desync(synth 깨짐) 안전망.
        let desired_word = wants_word_mode(commit_unit, is_word_app, comp_unsupported);
        let was = engine.is_word_mode();
        if was != desired_word {
            crate::register::dbg_log(&format!(
                "word-gate: set_word_mode({desired_word}) (commit_unit={commit_unit:?} word_app={is_word_app} comp_unsupported={comp_unsupported} was={was})"
            ));
            engine.set_word_mode(desired_word);
        }
    }

    /// Excel 셀 첫타 ATF 유실 대응 — 스퓨리어스 `OnSetFocus` 의 ATF 버퍼 reset 을 스킵할지
    /// 판정한다(+ 진단 로그). **확신 낮음(가설)** — 로그로 실측 확정하기 위함.
    ///
    /// 가설: Excel 은 셀 Ready→Enter(편집 진입) 전이 때 직전 키 직후 같은 프로세스로
    /// 스퓨리어스 TSF `OnSetFocus` 를 발화한다. 그 `reset_on_focus` 가 ATF 키스트로크
    /// 버퍼를 비우면 `forward.rs` 의 `len() < 2` 게이트가 미충족돼 첫 타 순방향(영→한)
    /// 교정이 유실되거나 첫 글자가 빠진 오교정이 된다.
    ///
    /// 3중 AND 게이트(셋 다 충족 시에만 skip=true → ATF 버퍼 clear 만 보류):
    ///   (a) `same_proc`: 현재 포커스 프로세스 == 직전 키의 포그라운드 프로세스
    ///       (앱 전환이 아님). 기준값은 키 경로에서만 기록되므로 두 `OnSetFocus` 가
    ///       서로를 덮어쓰는 회귀가 없다.
    ///   (b) `dt_since_key_ms < 250`: 직전 키 직후 발생한 스퓨리어스 포커스.
    ///   (c) `buf_len > 0`: 보존할 키스트로크가 실제로 있음.
    ///
    /// 셋 중 하나라도 어긋나면(다른 프로세스·오래된 키·빈 버퍼) false → 호출부가
    /// 기존대로 reset 한다(정상 앱 전환·포커스 이탈 무회귀). 반환과 무관하게 항상
    /// `dbg_log` 로 세 값과 판정을 남긴다(가설 검증용).
    ///
    /// 주의: skip 해도 `engine.reset()` 등 다른 정리는 호출부에서 그대로 수행된다.
    /// 순방향(영문 모드)은 키가 조합 없이 즉시 commit 되어 엔진에 보존할 조합 상태가
    /// 없으므로(문서에 이미 N 자 존재) ATF 버퍼만 살리면 정합한다.
    pub(super) fn atf_reset_should_skip(&self, cur_proc: Option<&str>) -> bool {
        let same_proc = {
            let last = self.last_key_proc.lock().unwrap();
            match (last.as_deref(), cur_proc) {
                (Some(prev), Some(cur)) if !prev.is_empty() => prev == cur,
                _ => false,
            }
        };
        let dt_since_key_ms = self
            .last_key_instant
            .lock()
            .unwrap()
            .map(|t| t.elapsed().as_millis())
            .unwrap_or(u128::MAX);
        let buf_len = self.atf_state.lock().unwrap().buf_len();
        let skip = same_proc && dt_since_key_ms < 250 && buf_len > 0;
        crate::register::dbg_log(&format!(
            "atf reset_on_focus: same_proc={same_proc} dt_since_key_ms={dt_since_key_ms} buf_len={buf_len} → skip={skip}"
        ));
        skip
    }
}
