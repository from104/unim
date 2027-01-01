//! `UnimTextService` — TSF 메인 구조체

#![allow(clippy::ref_as_ptr, clippy::inline_always, reason = "windows-rs #[implement] 매크로가 만든 코드에서 나는 경고라 항목에 달 수 없다")]

use std::collections::HashSet;
use std::sync::atomic::{AtomicBool, AtomicIsize, AtomicU32, AtomicU8, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Instant, SystemTime};
use windows::core::{implement, Interface, IUnknownImpl, GUID, Ref, Result, BSTR, IUnknown};
use windows::Win32::Foundation::E_INVALIDARG;
use windows::Win32::UI::TextServices::{ITfThreadMgr, ITfContext, ITfLangBarItem, ITfLangBarItemButton, ITfDocumentMgr, ITfTextInputProcessorEx, ITfKeyEventSink, ITfCompositionSink, ITfThreadMgrEventSink, ITfTextEditSink, ITfDisplayAttributeProvider, ITfFunctionProvider, ITfSource, ITfTextInputProcessorEx_Impl, ITfKeystrokeMgr, ITfLangBarItemMgr, ITfTextInputProcessor_Impl, ITfFunctionProvider_Impl, ITfFnConfigure, ITfDisplayAttributeProvider_Impl, IEnumTfDisplayAttributeInfo, ITfDisplayAttributeInfo};
use unim::config::{Config, InputCategory};
use unim::input_engine::InputEngine;
use unim::notify::Lang;
use unim::snippet::{SnippetIndex, SnippetStore};
use crate::auto_typefix::AutoTypeFixState;
use crate::composition::CompositionManager;
use crate::lang_bar::LangBarState;
use crate::popup_ipc::PopupClient;
use crate::preedit_window::PreeditWindow;
use crate::toast_bridge::TsfNotify;
use crate::ui_element::UiElements;


mod voice_focus;
mod doc_kind;
mod service_state;
mod runtime;
mod key_sink;
mod composition_sink;
mod focus_sink;
mod rev_window;

use voice_focus::{dbg_log_voice, ime_switch_foreground};
pub(crate) use doc_kind::{DOC_CHROMIUM, classify_doc};
pub(crate) use rev_window::RevWindow;

#[implement(
    ITfTextInputProcessorEx,
    ITfKeyEventSink,
    ITfCompositionSink,
    ITfThreadMgrEventSink,
    ITfTextEditSink,
    ITfDisplayAttributeProvider,
    ITfFunctionProvider
)]
pub struct UnimTextService {
    pub(crate) thread_mgr: Mutex<Option<ITfThreadMgr>>,
    pub(crate) client_id: AtomicU32,
    /// Arc 로 보관해 `UnimLangBarButton` 과 공유 (갭2: langbar→엔진 토글).
    pub(crate) engine: Arc<Mutex<InputEngine>>,
    /// Arc 로 보관해 `UnimLangBarButton` 과 공유 (`set_input_category` 시 Config 필요).
    pub(crate) config: Arc<Mutex<Config>>,
    /// Arc 로 보관해 역채널 wndproc(RevWndContext)과 공유.
    pub(crate) composition_mgr: Arc<Mutex<CompositionManager>>,
    pub(crate) key_event_sink_installed: Mutex<bool>,
    pub(crate) thread_mgr_sink_cookie: Mutex<Option<u32>>,
    /// D3 — 활성 context 에 건 `ITfTextEditSink` advise cookie 와 그 context.
    /// (cookie, context) 를 보관해 context 변경/Deactivate 시 같은 context 의
    /// `ITfSource::UnadviseSink(cookie)` 로 정확히 해제한다. context 가 바뀌면
    /// 먼저 옛 것을 Unadvise 후 새 것을 Advise(누수·이중 advise 방지).
    pub(crate) text_edit_sink: Mutex<Option<(u32, ITfContext)>>,
    /// 마지막으로 로드한 config.json의 mtime. `OnSetFocus` 시 변경 감지에 사용.
    pub(crate) config_mtime: Mutex<Option<SystemTime>>,
    /// 한자/특수문자/이모지 팝업 IPC 클라이언트 (out-of-process 렌더러로 송신).
    /// 비차단 worker 스레드를 소유. 렌더러 부재 시에도 타이핑 무영향 (§6.2).
    /// Arc 로 보관해 역채널 wndproc(RevWndContext)과 공유 (§11.G 마우스 클릭 적용).
    pub(crate) popup_ipc: Arc<Mutex<PopupClient>>,
    /// 마지막 활성 `ITfContext` (`OnKeyDown` 진입 시 clone). 역채널 마우스 확정 시
    /// 이 컨텍스트로 비조합 문서 삽입한다 (§11.G). TSF STA 스레드 전용 접근.
    pub(crate) last_context: Arc<Mutex<Option<ITfContext>>>,
    /// 역채널 message-only 창 (HWND + 공유 컨텍스트). `ActivateEx` 에서 생성,
    /// Deactivate 에서 파괴. 생성 실패해도 IME 무영향 (역채널만 비활성).
    pub(crate) rev_window: Mutex<Option<RevWindow>>,
    /// client-side preedit 오버레이 창 (터미널·레거시 앱 폴백 전용, lazy 생성).
    /// composition 미지원 앱에서 조합 중 음절을 앱 버퍼 대신 이 창에 그린다.
    /// Arc 로 보관해 역채널 wndproc(RevWndContext)과 공유 (한자 단어 마우스 확정 교체).
    pub(crate) preedit_window: Arc<Mutex<Option<PreeditWindow>>>,
    /// `AutoTypeFix` 오케스트레이션 상태 (키스트로크 버퍼·undo·blacklist).
    /// Arc 로 보관해 역채널 wndproc(RevWndContext)과 공유 (교체 후 버퍼 폐기).
    pub(crate) atf_state: Arc<Mutex<AutoTypeFixState>>,
    /// 상황 알림(토스트) 게이트 + 포커스 문서 추적(`NOTIFY_SPEC` §3.4). 표시는 하지 않는다 —
    /// 통과분을 `popup_ipc` 로 렌더러에 보낸다(DLL UI 금지). 락 순서: config → notify(리프).
    pub(crate) notify: Arc<Mutex<TsfNotify>>,
    /// 랭귀지바 버튼 (`ActivateEx` 에서 `AddItem`, Deactivate 에서 `RemoveItem`).
    /// `ITfLangBarItem` 으로 보관해 `RemoveItem` 시 재사용.
    pub(crate) langbar_item: Mutex<Option<ITfLangBarItem>>,
    /// 랭귀지바 버튼 COM 참조 (Deactivate 시 None 처리용, 현재 미사용 직접 호출).
    pub(crate) langbar_btn: Mutex<Option<ITfLangBarItemButton>>,
    /// 갭1: 엔진→langbar 동기화용 공유 상태 (`is_korean` 캐시 + sink).
    /// `OnKeyDown` 후 엔진 모드 변화 시 `update()` 를 호출해 랭귀지바를 갱신한다.
    pub(crate) langbar_state: Mutex<Option<Arc<LangBarState>>>,
    /// composition 미지원 앱(wezterm 등 CUAS/IMM32 브리지) 감지 플래그.
    ///
    /// `OnCompositionTerminated` 가 키 입력 직후 즉시 발생하면(=앱이 composition
    /// 을 유지 못 함) set 된다. 이후 키 입력은 composition 없이 backspace+reinsert
    /// 폴백 경로(`key_handler`)를 탄다.
    ///
    /// Arc 로 보관해 역채널 wndproc(RevWndContext)과 공유 (한자 단어 마우스 확정 교체).
    pub(crate) composition_unsupported: Arc<AtomicBool>,
    /// 폴백 경로에서 문서에 떠있는 미확정(preedit) 글자 수. (`RevWndContext` 와 공유)
    pub(crate) fallback_pending: Arc<AtomicUsize>,
    /// 한자 재변환(`HANJA_WORD_SPEC` §2.4c)이 앱에 남긴 단어 선택의 원문. 팝업이 확정 없이
    /// 닫히면 이 글자를 그대로 다시 쳐 선택을 풀고(캐럿=단어 끝), 확정이면 선택이 대체된다.
    /// 다음 키 시작에 팝업이 이미 닫혀 있으면(마우스 확정·포커스 이동) 손대지 않고 비운다.
    reconv_live: Mutex<Option<String>>,
    /// 마지막 `OnKeyDown` 시각. `OnCompositionTerminated` 가 "키 직후 즉시 종료
    /// (wezterm)" 인지 "한참 뒤 종료(포커스 이탈)" 인지 구분하는 데 쓴다.
    pub(crate) last_key_instant: Mutex<Option<Instant>>,

    /// 마지막으로 config.json 변경을 확인한 시각. 키 입력 경로(OnKeyDown)에서
    /// 매 키마다 `fs::metadata` 를 때리지 않도록 스로틀링하는 데 쓴다.
    pub(crate) last_reload_check: Mutex<Option<Instant>>,
    /// `mode_sharing: Global` — 이 인스턴스가 마지막으로 맞춰 본 공유 칸 순번(`mode_sync`).
    /// 내가 게시한 순번이나 채택한 순번으로 갱신한다. `PerApp` 이면 쓰이지 않는다.
    pub(crate) mode_seq_seen: std::sync::atomic::AtomicU64,
    /// 앱별 기본 모드(`app_rules`)를 이 인스턴스에서 이미 판정했는지. 엔진 밖에 두어 설정
    /// 리로드로 엔진을 다시 만들어도 다시 적용하지 않는다.
    pub(crate) app_rule_done: AtomicBool,
    /// 앱 규칙을 적용했을 때의 공유 칸 순번(`u64::MAX` = 없음). 이 순번이 그대로인 동안에는
    /// 포커스 진입 채택이 규칙을 되돌리지 않는다 — 다른 앱에서 한/영을 바꿔 순번이 오르면 따른다.
    pub(crate) app_rule_seq: std::sync::atomic::AtomicU64,
    /// 사용자 자판 폴더(`~/.config/unim/layouts/`)의 마지막 반영 지문 — 키맵 스튜디오 저장 등
    /// 폴더 변화를 config.json 변경 없이도 엔진 재생성으로 반영하기 위한 것.
    pub(crate) layouts_fingerprint: Mutex<Option<String>>,
    /// 지문을 마지막으로 확인한 시각(1초에 한 번만 본다).
    pub(crate) last_layouts_check: Mutex<Option<Instant>>,

    /// 즉시-terminate(CUAS 브리지)로 판명된 포커스 창(HWND) 집합.
    ///
    /// `OnCompositionTerminated` 가 키 직후(<200ms) 발생하는 창을 같은 HWND 로 **2회**
    /// 관찰하면 학습해 저장한다. 이후 같은 창에서는 200ms 매직넘버에 의존하지 않고도
    /// "이 앱은 composition 유지 불가"로 확정 판정한다 — 느린 머신/원격 데스크톱에서
    /// 지연된 즉시-terminate(>200ms)를 놓쳐 조합이 다시 깨지는 것을 줄인다(지식베이스 P1).
    pub(crate) cuas_windows: Mutex<HashSet<isize>>,

    /// 현재 포커스 문서의 종류(`TS_STATUS` 정적 플래그 실측 판정, `classify_doc`).
    /// `DOC_CUAS`(IMM32 앱을 CUAS 가 감싼 문서) / `DOC_CHROMIUM`(Chromium 자체 TSF 스토어) /
    /// `DOC_UNKNOWN`(그 밖·조회 실패 → 종전 동작). HWND 가 아니라 **문서** 기준이다 — Chrome 은
    /// 창이 하나인데 기동 직후 문서(0x4)와 입력란 문서(0xC)가 다르다. OnSetFocus·OnKeyDown 에서 갱신.
    pub(crate) doc_kind: AtomicU8,

    /// 오버레이 폴백(자동교정 제한) 고지를 이미 낸 포커스 창(HWND) 집합.
    ///
    /// 폴백 경로에서 ATF 가 조용히 꺼질 때 사용자에게 "이 앱은 자동교정 제한"을
    /// 앱당 **1회**만 로그로 남기기 위한 기억. 랭바 툴팁/스크린리더 통지는 값 전이
    /// 시에만 발사되므로(`LangBarState::set_atf_limited`), 이 집합은 로그 스팸 방지용.
    pub(crate) atf_fallback_notified: Mutex<HashSet<isize>>,

    /// b1 Phase2 — 신규 조합 즉시-terminate 학습 억제 플래그.
    ///
    /// b1 Phase2 가 시작한 신규 TSF 조합("기")을 Blink 가 즉시 terminate 할 수 있다.
    /// 그 단발 terminate 를 `OnCompositionTerminated` 의 `by_time`(<200ms) 학습이 `cuas_windows`
    /// 에 등록하면, 이후 같은 Blink 창에서 정상 한글 입력까지 영구 폴백(오버레이)으로
    /// 오염된다(회귀). `insert_pending` 직전에 set, 직후 clear 해 그 사이의 terminate 만
    /// 학습 대상에서 제외한다(`by_time` 자체는 폴백 진입에 그대로 사용). Arc 로 보관해
    /// 타이머 wndproc(RevWndContext)과 공유한다.
    pub(crate) suppress_cuas_learn: Arc<AtomicBool>,

    /// 단어별 preedit Phase 3a — 매-키 Word 게이트 메모이즈 캐시(포그라운드 HWND).
    ///
    /// `OnKeyDown` 의 매-키 게이트 재적용(`reapply_word_gate`)에서, 직전 키와 같은
    /// 포그라운드 창이면 `OpenProcess` 를 생략하고 캐시된 word 판정을 재사용한다(매 키
    /// 시스템콜 비용 회피). HWND 가 바뀌면 프로세스명을 재취득해 갱신한다. 초기값 0.
    pub(crate) last_fg_hwnd: AtomicIsize,
    /// 위 `last_fg_hwnd` 에 대응하는 캐시된 word 모드 판정(=프로세스명이 config
    /// `word_mode_apps` 목록에 정확일치, 기본 winword.exe).
    pub(crate) last_fg_word: AtomicBool,

    /// 직전 키 입력 시점의 포그라운드 프로세스 basename(소문자). Excel 셀 첫타 ATF
    /// 유실 게이트(`atf_reset_should_skip`)의 `same_proc` 판정에 쓴다.
    ///
    /// `reapply_word_gate` 의 HWND 메모이즈와 동기로(=HWND 변경 시에만) 갱신한다. 키
    /// 경로에서만 기록되고 `OnSetFocus` 두 곳은 읽기만 하므로, 두 `OnSetFocus` 가 서로의
    /// 값을 덮어써 정상 앱 전환을 `same_proc=true` 로 오판하는 회귀가 원천 차단된다.
    pub(crate) last_key_proc: Mutex<Option<String>>,

    /// I8 — `UILess` Mode 접근성 UI element(조합 reading + 후보 candidate) 구동 매니저.
    /// `OnKeyDown` 후 조합/후보 상태를 미러링해 `ITfUIElementMgr` 로 show/update/hide 를
    /// 통지한다. NVDA/Narrator 가 이를 낭독한다. TSF STA 스레드 전용.
    pub(crate) ui_elements: Mutex<UiElements>,

    /// 앱 능력 티어(현재 CUAS/composition 미지원) 영속 캐시. `cuas_windows`(HWND
    /// 인메모리 학습)를 **프로세스명 기준**으로 `%APPDATA%\unim\app_tiers.json` 에
    /// 영속화한다. 기동 시 로드, `OnCompositionTerminated` 학습 시 기록(2초 throttle),
    /// `OnSetFocus` 에서 학습된 프로세스면 `cuas_windows` 를 선제 주입 → 재기동 후
    /// 첫 단어가 실험 대상이 되지 않는다. 힌트일 뿐이라 오학습해도 비파괴적.
    pub(crate) app_tiers: Mutex<crate::app_tiers::AppTierCache>,

    /// 음성(Windows) — 마지막 `OnSetFocus` 의 포커스 문서. 허브가 보낸 `commit_text` 의 대상 문맥·
    /// 낡음 판정에 쓴다. 음성 미설치면 항상 None(채우지 않는다). 역채널 wndproc 과 공유.
    pub(crate) voice_doc: Arc<Mutex<Option<ITfDocumentMgr>>>,
    /// 음성 — 마지막으로 허브에 보낸 `focus` 의 `(hwnd, doc)`. 재포커스 없는 비밀번호 갱신 때 그대로 다시 쓴다.
    voice_focus_sent: Mutex<(u64, u64)>,

    /// 상용구 목록(`%APPDATA%\unim\snippets.toml`)과 그 색인. 리프 락 — 잡은 채 다른 락을 잡지 않는다.
    /// 파일이 바뀌면 `maybe_reload_snippets` 가 색인을 다시 만들어 엔진에 넣고, 엔진을 새로 만드는 두
    /// 지점(생성·설정 리로드)이 이 색인을 이어받는다.
    snippets: Mutex<SnippetShared>,
    /// 색인에 쓸 수 있는 항목이 있는가. 비어 있으면 상용구를 꺼 둔다 — 영문 글자 키를 소비하는 등
    /// 키 처리가 달라지므로, 등록한 상용구가 없는 사용자는 종전 동작 그대로여야 한다.
    snippets_available: AtomicBool,
    /// 상용구 앱 게이트의 포그라운드 창 메모이즈 `(hwnd, 프로세스 basename)`. 매 키 `OpenProcess` 를 피한다.
    snippet_gate_cache: Mutex<(isize, Option<String>)>,
}

/// `OnKeyDown` 이 락을 모두 푼 뒤에 할 상용구 동작. 해제(drop) 때 실행한다.
#[derive(Default)]
struct SnippetAfterLocks {
    /// 등록 창에 넘길 선택 글(`Some("")` = 선택 없음).
    register: Option<String>,
    /// 거부된 되돌리기로 먹은 Backspace 를 앱에 다시 보낸다.
    backspace: bool,
}

impl SnippetAfterLocks {
    /// 키 처리가 남긴 상용구 동작을 예약한다.
    fn reserve(&mut self, followup: crate::key_handler::SnippetFollowup) {
        match followup {
            crate::key_handler::SnippetFollowup::None => {}
            crate::key_handler::SnippetFollowup::Register(selection) => {
                self.register = Some(selection);
            }
            crate::key_handler::SnippetFollowup::Backspace => self.backspace = true,
        }
    }
}

impl Drop for SnippetAfterLocks {
    fn drop(&mut self) {
        // 선택 글은 표준 입력으로 넘긴다(명령줄 인자는 프로세스 목록에 노출된다). 실행은 별도
        // 스레드가 맡아 키 경로를 막지 않는다.
        if let Some(selection) = self.register.take() {
            crate::register::launch_snippet_register(selection);
        }
        if self.backspace {
            crate::synth_input::send_key_tap(windows::Win32::UI::Input::KeyboardAndMouse::VK_BACK.0);
        }
    }
}

/// `snippets.toml` 의 적재본과 색인.
struct SnippetShared {
    store: SnippetStore,
    index: Arc<SnippetIndex>,
}

/// 조합 중 글자를 확정하고 정리한다(`commit_for_passthrough` 본체 — 음성 커밋과 공유하는 자유 함수).
///
/// `comp_mgr` 가 활성이면 preedit 으로 확정 종료, 비활성이지만 preedit 이 남아 있으면(오버레이 폴백
/// 모드) 문서에 직접 insert 한다. 이후 오버레이 창 숨김 + 엔진 preedit 제거 + ATF 키 버퍼 비움.
/// 락은 comp → preedit → atf 순으로 **차례로** 짧게 잡는다(호출자가 engine 을 보유).
pub(crate) fn finalize_composition(
    engine: &mut InputEngine,
    composition_mgr: &Mutex<CompositionManager>,
    preedit_window: &Mutex<Option<PreeditWindow>>,
    atf_state: &Mutex<AutoTypeFixState>,
    tid: u32,
    context: &ITfContext,
) {
    let preedit = engine.preedit_str().to_string();
    {
        let mut comp_mgr = composition_mgr.lock().unwrap();
        if comp_mgr.english_hold_active() {
            // Phase 4 — 보유 영문 라이브 조합(영문은 engine preedit 없음)을 영문 그대로 확정.
            // end_composition(None)으로 종료하면 range 텍스트가 비워져 보유 영문이 사라지므로,
            // 반드시 보유 문자열로 확정한다.
            comp_mgr.confirm_english_hold(context, tid);
        } else if comp_mgr.is_active() {
            if preedit.is_empty() {
                comp_mgr.end_composition(context, tid);
            } else {
                comp_mgr.end_composition_with_text(context, tid, &preedit);
            }
        } else if !preedit.is_empty() {
            // 오버레이 폴백 모드: 조합 글자를 문서에 직접 확정.
            comp_mgr.insert_text(context, tid, &preedit);
        }
    }
    if let Some(w) = preedit_window.lock().unwrap().as_mut() {
        w.hide();
    }
    engine.remove_preedit();
    // 패스쓰루 키(Ctrl+A·화살표 등)는 앱이 캐럿·선택을 옮긴다 — ATF 키 버퍼에 남은 직전 단어가
    // 다음 단어 판정에 섞이지 않게 비운다(Word 「x」 Ctrl+A Delete 「mfxk4」 미교정, VM 실측).
    // 키 버퍼만 비운다. 교정 직후 Ctrl+Z 는 이 분기에 오기 전에 OnTestKeyDown 이 먹는다.
    // 락 순서: engine(호출자 보유) → atf_state, OnKeyDown 과 같다.
    atf_state.lock().unwrap().clear_keystrokes();
    // 상용구 꼬리와 최근 확정 음절(한자 단어)도 같은 이유로 비운다 — 이 확정은 엔진 press_key 를 거치지 않는 글(조합 확정)과
    // 앱이 처리하는 키(캐럿 이동·편집)를 동반하므로 엔진의 확정 글 꼬리가 문서와 어긋난다.
    engine.forget_text_before_caret();
}

/// b1 Phase2 — `SetTimer` one-shot 식별자.
const FLUSH_TIMER_ID: usize = 0xB1;

/// 미룬 되돌리기를 보낼지 보는 반복 타이머와 그 간격(ms). Ctrl 을 떼면 보낸다.
const DEFERRED_TIMER_ID: usize = 0xB2;
const DEFERRED_POLL_MS: u32 = 10;

/// b1 Phase2 — BS×N 이 Blink 문서에 적용될 시간을 보수적으로 기다린다(ms).
///
/// BS 는 sink 로 echo 되지 않고 Blink 문서로 직행하므로 "적용 완료"를 직접 관찰할
/// 수단이 없다(센티널 sink 왕복은 적용 전 도착 — v0.3.29 실패). 따라서 시간 하한으로
/// 기다린다.
///
/// D3: 주 경로가 `OnEndEdit` + read-back 검증(이벤트 기반)으로 바뀌었으므로 이 타이머는
/// **안전망**(`OnEndEdit` 미advise/미발사·read-back stale 시 폴백)으로 역할이 바뀐다.
/// 주 경로가 즉시 발화하므로 값을 키워도 체감 지연이 없어, 느린 머신/RDP 안전을 위해
/// 40 → 60ms 로 키운다(안전망 폴백 시점만 늦춰지고 정상 경로는 `OnEndEdit` 가 선행).
const FLUSH_DELAY_MS: u32 = 60;

/// D3 — `OnEndEdit` read-back 검증 통과 시 wndproc 에 보내는 "즉시 flush" 메시지.
/// `OnEndEdit` ec 는 read-only 이므로 삽입(RW)을 직접 못 한다 → `PostMessage` 로 wndproc
/// (별도 RW edit session)에 위임한다. `WM_APP(0x8000)+0x22` — `WM_UNIM_REV(+0x21)` 와 구분.
const WM_UNIM_FLUSH: u32 = 0x8000 + 0x22;

/// b1[D] Phase2b — 방식 D 펌프-분할 2단계 메시지. `WM_UNIM_FLUSH`(Phase2a)가 세션A 조합을
/// 만든 뒤, 이 메시지를 `PostMessage` 해 **메시지 펌프를 한 번 돌린 뒤** 세션B
/// (`commit_and_restart`)를 별도 RW edit session 으로 실행한다. 펌프가 세션A 조합의 문서
/// 등록 경계를 만들어 세션B commit 이 크롬에서 정착하게 한다. `WM_APP(0x8000)+0x23`.
const WM_UNIM_FLUSH2: u32 = 0x8000 + 0x23;

/// R6b — PENDING==0 게이트 → 라이브 꼬리 조합. OnTestKeyDown(edit session 불가)이 `PostMessage` 로
/// wndproc 에 위임한다(`WM_UNIM_FLUSH` 동일 패턴). `WM_APP(0x8000)+0x24`
/// (REV=+0x21, FLUSH=+0x22, FLUSH2=+0x23).
const WM_UNIM_TAIL: u32 = 0x8000 + 0x24;

/// `notify.language=auto` 일 때 쓸 문구 언어 — OS UI 언어(`GetUserDefaultUILanguage`)가 한국어면 ko,
/// 아니면 en. 설정앱·랭귀지바의 도움말 언어와 같은 판정(`unim_windows_common::help`)을 재사용한다.
fn detect_notify_lang() -> Lang {
    if unim_windows_common::help::ui_language_is_korean() {
        Lang::Ko
    } else {
        Lang::En
    }
}

// ── ITfTextInputProcessorEx ──

impl ITfTextInputProcessorEx_Impl for UnimTextService_Impl {
    fn ActivateEx(&self, ptim: Ref<'_, ITfThreadMgr>, tid: u32, _dwflags: u32) -> Result<()> {
        // D-3: 프로세스당 1회 진단 배너(버전·빌드 타임스탬프·로드된 DLL 경로+mtime).
        // UNIM_DEBUG_LOG 미설정이면 무음(기존 게이트 그대로) — register::dbg_log 참조.
        crate::register::log_startup_banner();
        let thread_mgr = ptim.as_ref().ok_or(E_INVALIDARG)?;
        self.client_id.store(tid, Ordering::SeqCst);
        *self.thread_mgr.lock().unwrap() = Some(thread_mgr.clone());

        unsafe {
            let keystroke_mgr: ITfKeystrokeMgr = thread_mgr.cast()?;
            let this_sink: ITfKeyEventSink = self.to_interface();
            keystroke_mgr.AdviseKeyEventSink(tid, &this_sink, true)?;
            *self.key_event_sink_installed.lock().unwrap() = true;
        }

        unsafe {
            let source: ITfSource = thread_mgr.cast()?;
            let this_sink: ITfThreadMgrEventSink = self.to_interface();
            let cookie = source.AdviseSink(&ITfThreadMgrEventSink::IID, &this_sink)?;
            *self.thread_mgr_sink_cookie.lock().unwrap() = Some(cookie);
        }

        self.add_langbar_button(thread_mgr, tid)?;

        // 한/영(VK_HANGUL)·한자(VK_HANJA) 키는 PreserveKey 로 등록하지 않는다.
        // 등록하면 입력이 OnPreservedKey 로 라우팅되는데, 그 경로는 별도 핸들링이
        // 필요하고 rguid 로 키를 구별해야 한다. 대신 일반 OnTestKeyDown/OnKeyDown
        // 경로에서 KeyCode::Korean / KeyCode::Hanja 로 받아 공유 InputEngine 이
        // 처리하도록 둔다. (key_handler::test_key_down 이 해당 키를 소비 처리)

        // ── compartment 초기 동기화 ──────────────────────────────────────
        // 현재 엔진의 한/영 상태를 thread-manager compartment 2개에 1회 set 해
        // OS 입력 표시기를 UNIM 상태와 일치시킨다 (이전 IME 표시기 잔상 제거).
        // OPENCLOSE 는 thread-mgr 공유 상태이지만 SampleIME 도 활성화 시
        // 초기값을 set 하므로 1회 set 은 안전. 실패해도 입력 기능엔 무관.
        {
            let is_korean =
                self.engine.lock().unwrap().input_category() == InputCategory::Korean;
            crate::compartment::sync_keyboard_mode(thread_mgr, tid, is_korean);
        }

        crate::char_hook::sync(thread_mgr, &self.engine, &self.config);
        self.arm_reverse_channel(thread_mgr, tid);

        self.sync_focused_doc(thread_mgr, tid);

        // 음성(Windows): 문서 없는 전경 창에서 UNIM 으로 돌아왔다 — 입력기 전환으로 숨긴 막대를 되살린다
        // (문서가 있으면 위 `focus` 가 같은 일을 한다).
        if crate::voice_commit::enabled()
            && unsafe { thread_mgr.GetFocus() }.is_err()
            && ime_switch_foreground()
        {
            dbg_log_voice("ActivateEx(문서 없음) → blur ime_on");
            self.popup_ipc.lock().unwrap().send_ime_switch(false);
        }

        crate::dll_add_ref();
        Ok(())
    }
}

impl ITfTextInputProcessor_Impl for UnimTextService_Impl {
    fn Activate(&self, ptim: Ref<'_, ITfThreadMgr>, tid: u32) -> Result<()> {
        self.ActivateEx(ptim, tid, 0)
    }

    fn Deactivate(&self) -> Result<()> {
        crate::char_hook::uninstall(&self.engine);
        // 종료/IME 전환 경로 — 화면 중앙 팝업 잔존 방지 (설계서 §6.6).
        // ITfThreadMgrEventSink::OnSetFocus 는 TIP 전환 시 보장되지 않으므로
        // Deactivate 진입부에서 명시적으로 Hide 를 송신한다.
        self.popup_ipc.lock().unwrap().hide();
        // 음성(Windows): 이 스레드는 더 이상 포커스 주인이 아니다.
        // 전경 창이 이 스레드(프로세스) 것인 채로 비활성화되면 사용자가 입력기를 바꾼 것이다
        // (Win+Space — VM 실측 2026-12-15. 작업 표시줄 입력 표시기 클릭은 전경이 셸이라 못 잡을 수 있다, 미실측)
        // — 허브가 듣기를 멈추고 작은 막대를 숨긴다.
        // 앱 종료·배경 스레드의 늦은 비활성화는 전경이 이미 남의 창이라 blur 로만 간다(VM 실측 2026-12-15:
        // WinForms 창 닫기 → ime_off=false).
        if crate::voice_commit::enabled() {
            *self.voice_doc.lock().unwrap() = None;
            crate::voice_commit::set_active(false);
            let ime_off = ime_switch_foreground();
            dbg_log_voice(&format!("Deactivate → blur ime_off={ime_off}"));
            let mut popup = self.popup_ipc.lock().unwrap();
            if ime_off {
                popup.send_ime_switch(true);
            } else {
                popup.send_blur();
            }
        }
        // I8 — 접근성 UI element 도 함께 종료(thread_mgr 아직 유효한 이 시점에).
        self.end_ui_elements();

        // §11.G 역채널 창 파괴 (notify 해제 + DestroyWindow + 컨텍스트 회수).
        // 반드시 해제 — 훅/창 누수 시 다음 활성화에서 stale wndproc 위험.
        *self.rev_window.lock().unwrap() = None;
        *self.last_context.lock().unwrap() = None;
        // D3: ITfTextEditSink advise 해제(누수·stale sink 방지).
        self.unadvise_text_edit_sink();
        crate::synth_input::disarm_readback_gate();

        let thread_mgr_guard = self.thread_mgr.lock().unwrap();
        if let Some(ref thread_mgr) = *thread_mgr_guard {
            let tid = self.client_id();

            if *self.key_event_sink_installed.lock().unwrap() {
                unsafe {
                    if let Ok(keystroke_mgr) = thread_mgr.cast::<ITfKeystrokeMgr>() {
                        let _ = keystroke_mgr.UnadviseKeyEventSink(tid);
                    }
                }
                *self.key_event_sink_installed.lock().unwrap() = false;
            }

            if let Some(cookie) = self.thread_mgr_sink_cookie.lock().unwrap().take() {
                unsafe {
                    if let Ok(source) = thread_mgr.cast::<ITfSource>() {
                        let _ = source.UnadviseSink(cookie);
                    }
                }
            }

            // ── 랭귀지바 버튼 제거 ──────────────────────────────────────────
            if let Some(ref item) = self.langbar_item.lock().unwrap().take() {
                unsafe {
                    if let Ok(lbmgr) = thread_mgr.cast::<ITfLangBarItemMgr>() {
                        let _ = lbmgr.RemoveItem(item);
                    }
                }
            }
            *self.langbar_btn.lock().unwrap() = None;
        }
        drop(thread_mgr_guard);
        *self.thread_mgr.lock().unwrap() = None;
        crate::dll_release();
        Ok(())
    }
}

// ── ITfFunctionProvider ──
//
// TSF 가 TIP CLSID 의 ITfFunctionProvider 를 요청할 때 UnimTextService 자체가 응답.
// GetFunction(*, IID_ITfFnConfigure) → fn_configure::UnimFnConfigure 반환.

impl ITfFunctionProvider_Impl for UnimTextService_Impl {
    fn GetType(&self) -> Result<GUID> {
        Ok(crate::globals::UNIM_CLSID)
    }

    fn GetDescription(&self) -> Result<BSTR> {
        Ok(BSTR::from("UNIM Korean IME Function Provider"))
    }

    fn GetFunction(
        &self,
        _rguid: *const GUID,
        riid: *const GUID,
    ) -> Result<IUnknown> {
        unsafe {
            if riid.is_null() {
                return Err(E_INVALIDARG.into());
            }
            if *riid == ITfFnConfigure::IID {
                let obj = crate::fn_configure::UnimFnConfigure::new();
                let fn_cfg: ITfFnConfigure = obj.into();
                let unk: IUnknown = fn_cfg.cast()?;
                Ok(unk)
            } else {
                Err(windows_core::HRESULT(0x8000_4002_u32.cast_signed()).into())
            }
        }
    }
}

// ── ITfDisplayAttributeProvider ──

impl ITfDisplayAttributeProvider_Impl for UnimTextService_Impl {
    fn EnumDisplayAttributeInfo(&self) -> Result<IEnumTfDisplayAttributeInfo> {
        let enumerator = crate::display_attr::DisplayAttributeEnum::new();
        Ok(enumerator.into())
    }

    fn GetDisplayAttributeInfo(&self, guid: *const GUID) -> Result<ITfDisplayAttributeInfo> {
        unsafe {
            if guid.is_null() {
                return Err(E_INVALIDARG.into());
            }
            let guid = &*guid;
            if *guid == crate::globals::UNIM_DISPLAY_ATTR_INPUT {
                Ok(crate::display_attr::InputDisplayAttribute::new().into())
            } else if *guid == crate::globals::UNIM_DISPLAY_ATTR_CONVERTED {
                Ok(crate::display_attr::ConvertedDisplayAttribute::new().into())
            } else {
                Err(E_INVALIDARG.into())
            }
        }
    }
}
