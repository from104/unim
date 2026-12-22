//! `UnimTextService` — TSF 메인 구조체

#![allow(clippy::ref_as_ptr, clippy::inline_always, reason = "windows-rs #[implement] 매크로가 만든 코드에서 나는 경고라 항목에 달 수 없다")]
use std::collections::HashSet;
use std::sync::atomic::{AtomicBool, AtomicIsize, AtomicU32, AtomicU8, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Instant, SystemTime};

use windows::core::{implement, w, Interface, IUnknownImpl, GUID, Ref, Result, BOOL, PWSTR, BSTR, IUnknown, PCWSTR};
use windows::Win32::Foundation::{HWND, WPARAM, E_INVALIDARG, LPARAM, TRUE, FALSE, CloseHandle, LRESULT};
use windows::Win32::UI::Input::KeyboardAndMouse::GetFocus;
use windows::Win32::UI::TextServices::{ITfThreadMgr, ITfContext, ITfLangBarItem, ITfLangBarItemButton, ITfDocumentMgr, ITfTextInputProcessorEx, ITfKeyEventSink, ITfCompositionSink, ITfThreadMgrEventSink, ITfTextEditSink, ITfDisplayAttributeProvider, ITfFunctionProvider, ITfUIElementMgr, ITfSource, ITfEditRecord, GUID_PROP_INPUTSCOPE, TF_GTP_NONE, ITfRange, ITfTextInputProcessorEx_Impl, ITfKeystrokeMgr, ITfLangBarItemMgr, ITfTextInputProcessor_Impl, ITfKeyEventSink_Impl, ITfCompositionSink_Impl, ITfComposition, ITfThreadMgrEventSink_Impl, ITfTextEditSink_Impl, ITfFunctionProvider_Impl, ITfFnConfigure, ITfDisplayAttributeProvider_Impl, IEnumTfDisplayAttributeInfo, ITfDisplayAttributeInfo};

use unim::config::{CommitUnit, Config, ContentPurpose, InputCategory};
use unim::input_engine::{
    AtfToggleKind, InputEngine, SURROUNDING_CAP_REPLACE, SURROUNDING_CAP_SELECTION_RELIABLE,
};
use unim::notify::{Lang, NotifyEvent};
use unim::snippet::{SnippetIndex, SnippetStore};

use crate::auto_typefix::AutoTypeFixState;
use crate::compartment;
use crate::composition::CompositionManager;
use crate::key_handler;
use crate::lang_bar::{LangBarState, UnimLangBarButton};
use crate::popup_ipc::{PopupClient, RevChannel, RevEvent, WM_UNIM_REV};
use crate::preedit_window::PreeditWindow;
use crate::toast_bridge::{doc_id_from_ptr, ToastOut, TsfNotify};
use crate::ui_element::{CandidateSnapshot, UiElements};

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

fn dbg_log_voice(msg: &str) {
    crate::register::dbg_log(&format!("voice: {msg}"));
}

/// 음성 `focus.hwnd` — 포커스 창의 최상위 창(허브가 `GetForegroundWindow()` 와 비교한다).
/// 포커스 창을 못 얻으면 전경 창을 쓰되, 허브(`voice_hub::foreground_owner_ok`)와 같은 기준으로
/// 이 TSF 연결의 창일 때만이다 — 같은 스레드, 같은 프로세스, 또는 UWP 프레임 호스트
/// (`ApplicationFrameHost.exe`)가 소유한 전경 창. 남의 창이면 엉뚱한 창을 알리게 되므로 0(모름)을
/// 보낸다. 허브는 0 을 "포커스 모름"으로 보고 커밋하지 않는다.
fn voice_focus_hwnd(focus_win: HWND) -> u64 {
    use windows::Win32::UI::WindowsAndMessaging::{GetAncestor, GA_ROOT};
    unsafe {
        let root = if focus_win.0.is_null() { HWND::default() } else { GetAncestor(focus_win, GA_ROOT) };
        if !root.0.is_null() {
            return root.0 as u64;
        }
        foreground_if_ours().map_or(0, |fg| fg.0 as u64)
    }
}

/// 전경 창이 이 TSF 연결(스레드·프로세스·UWP 프레임 호스트)의 것이면 그 창.
#[allow(clippy::similar_names, reason = "fg_tid·fg_pid 는 Win32 의 스레드 ID·프로세스 ID 관례 이름이다")]
fn foreground_if_ours() -> Option<HWND> {
    use windows::Win32::System::Threading::{GetCurrentProcessId, GetCurrentThreadId};
    use windows::Win32::UI::WindowsAndMessaging::{GetForegroundWindow, GetWindowThreadProcessId};
    unsafe {
        let fg = GetForegroundWindow();
        if fg.0.is_null() {
            return None;
        }
        let mut fg_pid = 0u32;
        let fg_tid = GetWindowThreadProcessId(fg, Some(&raw mut fg_pid));
        let same_thread = fg_tid == GetCurrentThreadId();
        let same_process = fg_pid != 0 && fg_pid == GetCurrentProcessId();
        // 프로세스 이름 조회(OpenProcess)는 앞의 두 조건이 모두 아닐 때만 한다.
        let base = if same_thread || same_process { None } else { process_basename_for_hwnd(fg) };
        voice_fg_owner_ok(same_thread, same_process, base.as_deref()).then_some(fg)
    }
}

/// 입력기 전환 판정 — 전경 창이 이 스레드 것이거나, 이 스레드의 포커스 창이 전경 창 아래에 있다
/// (UWP: `ApplicationFrameHost` 의 틀 창 아래 `CoreWindow`). 같은 프로세스의 다른 UI 스레드·배경 앱의
/// 비활성화는 여기 걸리지 않는다 — 그 스레드의 `GetFocus()` 는 비어 있다.
fn ime_switch_foreground() -> bool {
    use windows::Win32::System::Threading::GetCurrentThreadId;
    use windows::core::{w, PCWSTR};
    use windows::Win32::UI::WindowsAndMessaging::{
        FindWindowExW, GetAncestor, GetForegroundWindow, GetWindowThreadProcessId, GA_ROOT,
    };
    unsafe {
        let fg = GetForegroundWindow();
        if fg.0.is_null() {
            return false;
        }
        if GetWindowThreadProcessId(fg, None) == GetCurrentThreadId() {
            return true;
        }
        let focus = GetFocus();
        if !focus.0.is_null() && GetAncestor(focus, GA_ROOT) == fg {
            return true;
        }
        // UWP: 전경은 ApplicationFrameHost 의 틀 창이고 이 스레드의 CoreWindow 가 그 자식이다. 문서 없는 화면이나
        // 틀의 입력 받는 창이 Win32 포커스를 쥔 동안에는 GetFocus() 가 비어 있어 자식을 직접 찾는다.
        let me = GetCurrentThreadId();
        let mut after: Option<HWND> = None;
        while let Ok(core) =
            FindWindowExW(Some(fg), after, w!("Windows.UI.Core.CoreWindow"), PCWSTR::null())
        {
            if core.0.is_null() {
                break;
            }
            if GetWindowThreadProcessId(core, None) == me {
                return true;
            }
            after = Some(core);
        }
        false
    }
}

/// 전경 창을 음성 `focus.hwnd` 로 받아들일지의 순수 판정 — 같은 스레드·같은 프로세스·UWP 프레임
/// 호스트(소문자 basename) 중 하나면 true.
fn voice_fg_owner_ok(same_thread: bool, same_process: bool, owner_basename: Option<&str>) -> bool {
    same_thread
        || same_process
        || owner_basename.is_some_and(|n| n.eq_ignore_ascii_case("applicationframehost.exe"))
}

#[cfg(test)]
mod voice_fg_owner_tests {
    use super::voice_fg_owner_ok;

    #[test]
    fn accepts_same_thread_process_or_uwp_frame_host() {
        assert!(voice_fg_owner_ok(true, false, None));
        assert!(voice_fg_owner_ok(false, true, None));
        assert!(voice_fg_owner_ok(false, false, Some("applicationframehost.exe")));
        assert!(!voice_fg_owner_ok(false, false, Some("notepad.exe")));
        assert!(!voice_fg_owner_ok(false, false, None));
    }
}

/// 음성 `focus.doc` — 문서(칸) 식별값. `ITfDocumentMgr` 포인터에 포커스 자식 창을 섞는다: CUAS(일반
/// Win32 컨트롤)는 스레드의 문서 하나를 여러 EDIT 이 같이 쓰므로 포인터만으로는 칸 이동을 못 가린다.
fn voice_doc_id(doc: &ITfDocumentMgr, focus_win: HWND) -> u64 {
    let ptr = doc.as_raw() as usize as u64;
    let win = focus_win.0 as usize as u64;
    ptr ^ win.rotate_left(32)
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
    // 키 버퍼만 — undo 는 남겨 교정 직후 Ctrl+Z(이 분기를 탄다)가 되돌릴 수 있게 한다.
    // 락 순서: engine(호출자 보유) → atf_state, OnKeyDown 과 같다.
    atf_state.lock().unwrap().clear_keystrokes();
    // 상용구 꼬리도 같은 이유로 비운다 — 이 확정은 엔진 press_key 를 거치지 않는 글(조합 확정)과
    // 앱이 처리하는 키(캐럿 이동·편집)를 동반하므로 엔진의 확정 글 꼬리가 문서와 어긋난다.
    engine.snippet_reset();
}

/// b1 Phase2 — `SetTimer` one-shot 식별자.
const FLUSH_TIMER_ID: usize = 0xB1;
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
            .and_then(|m| m.modified().ok());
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
        if config.engine.mode_sharing == unim::config::ModeSharingMode::Global {
            if let Some(snap) = crate::mode_sync::read() {
                mode_seq_seen = snap.seq;
                if let Some(cat) = snap.category {
                    let _ = engine.sync_input_category(cat);
                    crate::register::dbg_log(&format!(
                        "mode_share: 시작 시 공유 상태 채택 category={cat:?} seq={}",
                        snap.seq
                    ));
                }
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
    fn notify_focus_change(&self, new: Option<(u32, ContentPurpose)>) {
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
    fn notify_purpose_change(&self, new: ContentPurpose) {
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
    fn voice_on_focus(&self, doc: Option<&ITfDocumentMgr>, focus_win: HWND, is_password: bool) {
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
    fn voice_passthrough_key_hint(&self, wparam: WPARAM) {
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
    fn sync_ui_elements(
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
    fn end_ui_elements(&self) {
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
    fn commit_for_passthrough(&self, engine: &mut InputEngine, context: &ITfContext) {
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
    fn hanja_reconvert_probe(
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
            if !engine.is_hanja_key(keycode)
                || engine.is_composing()
                || engine.is_hanja_mode()
                || engine.is_special_char_mode()
                || engine.content_purpose().should_block_hangul()
            {
                return None;
            }
        }
        let tid = self.client_id();
        if let Some(s) = crate::composition::read_hanja_surrounding(context, tid, false) {
            if !s.surrounding_text.is_empty() {
                return None; // TSF 가 텍스트를 준다 — 종전 경로
            }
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
        if after != before {
            if let Some(ref state) = *self.langbar_state.lock().unwrap() {
                state.update(after == InputCategory::Korean, false);
            }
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
            if let Some(prev) = *last {
                if prev.elapsed() < std::time::Duration::from_millis(300) {
                    return;
                }
            }
            *last = Some(Instant::now());
        }

        // 상용구 파일 변경 확인 — 설정(config.json)과 별개 파일이라 아래 설정 변경 판정에 앞서 본다.
        self.maybe_reload_snippets();

        let Some(path) = Config::default_config_path() else {
            return;
        };
        let Ok(meta) = std::fs::metadata(&path) else {
            return;
        };
        let Ok(new_mtime) = meta.modified() else {
            return;
        };

        // mtime 변화 여부만 먼저 싸게 확인.
        let config_changed = {
            let stored = self.config_mtime.lock().unwrap();
            match *stored {
                Some(prev) => new_mtime != prev,
                None => true,
            }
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
                if before_cat != after_cat {
                    if let Some(ref state) = *self.langbar_state.lock().unwrap() {
                        state.update(after_cat == InputCategory::Korean, false);
                    }
                }
            }
            *self.config_mtime.lock().unwrap() = Some(new_mtime);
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
    fn reapply_snippet_gate(&self) {
        use windows::Win32::UI::WindowsAndMessaging::GetForegroundWindow;

        let hwnd = unsafe { GetForegroundWindow() };
        let h = hwnd.0 as isize;
        let stale = self.snippet_gate_cache.lock().unwrap().0 != h;
        if stale {
            let name = process_basename_for_hwnd(hwnd);
            *self.snippet_gate_cache.lock().unwrap() = (h, name);
        }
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
    fn known_cuas_for(&self, hwnd: isize) -> bool {
        hwnd != 0
            && self.doc_kind.load(Ordering::SeqCst) != DOC_CHROMIUM
            && self.cuas_windows.lock().unwrap().contains(&hwnd)
    }

    /// 현재 문서가 CUAS 문서(IMM32 앱)로 확정됐는지.
    fn doc_is_cuas(&self) -> bool {
        self.doc_kind.load(Ordering::SeqCst) == DOC_CUAS
    }

    fn reapply_word_gate(&self) {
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
    fn atf_reset_should_skip(&self, cur_proc: Option<&str>) -> bool {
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

// ── COM 콜백(ActivateEx·OnTestKeyDown·OnKeyDown·OnSetFocus)을 이루는 단계들 ──

impl UnimTextService_Impl {
    /// 랭귀지바 버튼을 만들어 등록한다.
    fn add_langbar_button(&self, thread_mgr: &ITfThreadMgr, tid: u32) -> Result<()> {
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
    fn arm_reverse_channel(&self, thread_mgr: &ITfThreadMgr, tid: u32) {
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
    fn sync_focused_doc(&self, thread_mgr: &ITfThreadMgr, tid: u32) {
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
            if self.config.lock().unwrap().engine.mode_sharing
                == unim::config::ModeSharingMode::Global
            {
                self.maybe_reload_config(true);
            }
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
        if is_combo {
            if let Some(context) = pic {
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
        }

        // NavilIME 패턴: 조합 중 Enter/화살표/Tab/Esc 등 네비게이션 키는 여기서
        // 현재 조합을 확정하고 pIsEaten=FALSE 로 통과시킨다. 그래야 OnKeyDown 이
        // 호출되지 않아(키가 IME 에 안 먹힘) 앱이 개행·커서이동 등을 직접 처리한다.
        // (commit 을 OnKeyDown 에서 한 뒤 false 반환하면 CUAS 가 이미 claim 된 키를
        // 앱으로 안 흘려보낸다 — Enter/화살표가 동작하지 않던 원인.)
        // 팝업 활성 시에는 이 키들이 후보 내비게이션이므로 제외한다.
        if key_handler::is_commit_passthrough_key(kc) {
            if let Some(context) = pic {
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
        }

        // ── 버그①: 조합 중 넘패드(NumLock ON) 숫자/기호 패스쓰루 ──
        //
        // VK_NUMPAD0..9·MULTIPLY·ADD·SEPARATOR·SUBTRACT·DECIMAL·DIVIDE(0x60-0x6F)는
        // from_win32_vk 가 미매핑 → KeyCode::Unknown → is_character_key()=false 라,
        // 위 문자/네비/커밋 패스쓰루 게이트를 전부 통과하지 못한다. 그러면 OnKeyDown 이
        // 호출되지 않아 조합이 확정되지 않은 채 넘패드 문자가 앱에 먼저 들어가 순서가
        // 역전된다(한글 잔류 + 숫자/기호 선입력). navkey 와 동일하게 현재 조합을 먼저
        // 확정하고 pIsEaten=FALSE 로 통과시켜 "한글 확정 → 넘패드 문자" 순서를 맞춘다.
        // (Ctrl/Alt/Shift+넘패드 등 수정자 조합은 위 is_combo 분기가 이미 동일하게
        //  커밋+패스쓰루하므로 여기엔 수정자 없는 순수 넘패드만 도달한다. NumLock OFF
        //  면 VK 가 0x60-0x6F 가 아니라 VK_HOME/VK_LEFT 등이라 위 navkey 가 처리한다.)
        if key_handler::is_numpad_vk(raw_vk) {
            if let Some(context) = pic {
                self.commit_for_passthrough(engine, context);
                engine.note_text_committed();
                crate::register::dbg_log_ev!(
                    "OnTestKeyDown: commit+passthrough numpad",
                    "OnTestKeyDown: commit+passthrough numpad vk=0x{:02X}",
                    raw_vk
                );
                return Some(false);
            }
        }
        None
    }

    /// `OnTestKeyDown` 의 소비 판정. 판정에 쓰는 락은 여기서 잡고 여기서 푼다.
    fn test_key_eaten(&self, pic: Option<&ITfContext>, wparam: WPARAM, lparam: LPARAM) -> bool {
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

        // 조합(또는 보유 영문) 중 앱으로 넘겨야 하는 키면 먼저 확정한다.
        if !popup_active && (engine.is_composing() || has_english_hold) {
            if let Some(eaten) = self.commit_before_passthrough(&mut engine, pic, kc, wparam) {
                return eaten;
            }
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
    fn flush_pending_before_key(&self, wparam: WPARAM) {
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
    fn drain_atf_toggle(&self, engine: &mut InputEngine, config: &mut Config) -> Option<NotifyEvent> {
        // ── ATF 토글 핫키 드레인 (press_key 매칭분 소비) ──
        // press_key 가 매칭한 ATF 토글을 여기서 소비해 config 반전·persist·비프한다.
        // InputResult(repr(C) ABI)를 건드리지 않는 out-of-band 채널(take_atf_toggle).
        // enabled/forward/reverse 플래그는 key_handler 가 매 키 config 에서 직접 읽으므로
        // (엔진 캐시 아님) in-memory 반전만으로 즉시 효력이 난다. save_to_default_path 는
        // 영속화 + 타 앱(maybe_reload_config mtime 폴링) 자동 전파용이며, 저장 직후
        // config_mtime 스냅샷을 갱신해 다음 키에서 '자기 저장'이 스퓨리어스 엔진 재생성
        // (조합 flush + 6.76MB 한자사전 재파싱)을 유발하지 않게 한다(리스크 2 대응).
        let kind = engine.take_atf_toggle()?;
        let now_on = {
            let atf = &mut config.engine.auto_typefix;
            let flag = match kind {
                AtfToggleKind::Enabled => &mut atf.enabled,
                AtfToggleKind::Forward => &mut atf.forward,
                AtfToggleKind::Reverse => &mut atf.reverse,
            };
            *flag = !*flag;
            *flag
        };
        match config.save_to_default_path() {
            Ok(()) => {
                // 자기 저장 mtime 재감지 차단 → 다음 키 spurious rebuild 방지.
                if let Some(path) = Config::default_config_path() {
                    if let Ok(mtime) = std::fs::metadata(&path).and_then(|m| m.modified()) {
                        *self.config_mtime.lock().unwrap() = Some(mtime);
                    }
                }
            }
            Err(e) => {
                crate::register::dbg_log(&format!("ATF 토글 config 저장 실패: {e:?}"));
            }
        }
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
    fn sync_mode_change(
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
    fn note_atf_fallback(&self) {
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
    fn schedule_flush(&self, comp_sink: &ITfCompositionSink) {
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
    fn preload_cuas_window(&self, focus_win: HWND, doc_kind: u8) {
        let focus_hwnd = focus_win.0 as isize;
        // 영속 티어 캐시(선제 주입): 이전 세션에서 CUAS 로 학습된 프로세스면 이 세션의
        // focus HWND 를 cuas_windows 에 미리 넣어 첫 키부터 known_cuas=true 로 만든다
        // → 재기동 후 첫 단어가 실험 대상(composition 시도→즉시-terminate)이 되지 않는다.
        // 프로세스명 취득은 포커스 전환당 1회 시스템콜(저빈도). 지연된 저장도 함께 flush.
        if focus_hwnd != 0 {
            if let Some(name) = process_basename_for_hwnd(focus_win) {
                let mut tiers = self.app_tiers.lock().unwrap();
                // Chromium 자체 스토어 문서는 CUAS 가 아니다 — 예전 판이 오학습한 chrome.exe·
                // Electron 항목이 파일에 남아 있어도 주입하지 않는다(파일 수정 없이 무해화).
                if tiers.is_cuas(&name) && doc_kind != DOC_CHROMIUM {
                    insert_live_hwnd(&mut self.cuas_windows.lock().unwrap(), focus_hwnd);
                }
                tiers.maybe_flush();
            }
        }
    }

    /// 포커스가 옮겨졌다 — 이전 문서에 넣으려던 보류 삽입·꼬리를 버린다.
    fn discard_pending_synth(&self) {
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
    fn settle_hanja_text(&self, left: &HanjaLeftover) {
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
    fn since_last_key(&self, cur_proc: Option<&str>) -> (bool, u128) {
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
    fn refresh_before_key(&self, context: &ITfContext) {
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
    fn dispatch_notify(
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
    fn retry_composition_at_boundary(&self, engine: &InputEngine, comp_mgr: &CompositionManager) {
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

    /// 포커스 창이나 문서가 CUAS 로 알려졌는가.
    fn focus_is_cuas(&self) -> bool {
        let focus_hwnd = unsafe { GetFocus() }.0 as isize;
        self.known_cuas_for(focus_hwnd) || self.doc_is_cuas()
    }
}

// ── D3: ITfTextEditSink advise 헬퍼 (to_interface 가 _Impl 타입에만 존재) ──

impl UnimTextService_Impl {
    /// D3 — 주어진 context 에 `ITfTextEditSink` 를 advise 한다(이미 같은 context 면 무시).
    ///
    /// context 가 바뀌었으면 옛 것을 먼저 Unadvise 한 뒤 새 것을 Advise 해 이중 advise·
    /// 누수를 막는다. 실패해도 IME 무영향(D3 게이트만 비활성 = 타이머 단독 폴백).
    /// `OnKeyDown` 진입(매 키)에서 호출 — context 동일 시 atomic 비교 후 즉시 반환하므로 싸다.
    fn advise_text_edit_sink(&self, context: &ITfContext) {
        {
            // 이미 같은 context 에 advise 돼 있으면 재advise 불필요.
            let cur = self.text_edit_sink.lock().unwrap();
            if let Some((_, ref c)) = *cur {
                if c == context {
                    return;
                }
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
    fn unadvise_text_edit_sink(&self) {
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
    fn track_content_purpose_mid_focus(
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

/// `WM_KEYDOWN/WM_SYSKEYDOWN` lParam 의 bit30(이전 키 상태)이 1이면 OS 자동반복
/// (키가 이미 눌려 있던 상태에서 재발생). 접근성 옵션 `ignore_key_repeat` 가
/// 조합/토글 처리에서 이 이벤트를 식별·억제하는 데 쓴다.
#[inline]
fn is_key_repeat(lparam: LPARAM) -> bool {
    (lparam.0 & 0x4000_0000) != 0
}

/// 자동 반복으로 온 이 키를 먹기만 하고 처리하지 않을까(접근성 옵션, ATF·상용구 단축키).
fn repeat_suppressed(engine: &InputEngine, config: &Config, kc: unim::keycode::KeyCode) -> bool {
    let modifiers = key_handler::get_modifier_state();
    engine.is_atf_hotkey(kc, modifiers)
        || engine.is_snippet_register_key(kc, modifiers)
        || (config.engine.ignore_key_repeat
            && (engine.is_toggle_key(kc)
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
fn wants_word_mode(commit_unit: CommitUnit, is_word_app: bool, uncooperative: bool) -> bool {
    match commit_unit {
        CommitUnit::Syllable => false,
        // CUAS 문서(doc_kind)도 첫 키부터 syllable.
        CommitUnit::Word => !uncooperative,
        // Smart: 화이트리스트(winword/wmux)만 word, 비협조앱은 syllable 강제.
        CommitUnit::Smart => is_word_app && !uncooperative,
    }
}

/// 한자 팝업 중 포커스가 떠난 문서에 남겨야 할 것.
enum HanjaLeftover {
    /// 오버레이에만 있던 글 — 옛 컨텍스트에 넣는다.
    Recommit(String),
    /// 문서에 떠 있는 조합 — 그대로 글로 확정한다.
    KeepLive,
}

/// 포커스가 옮겨질 때 열려 있던 한자 팝업을 닫고, 떠난 문서에 남겨야 할 것을 돌려준다.
fn drop_hanja_popup(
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
            if crate::synth_input::tail_gate_ready() {
                if let Some(w) = self.rev_window.lock().unwrap().as_ref() {
                    w.post_tail();
                }
            }
            return Ok(BOOL::from(eaten));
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
        // 상용구: 소비하지 않은 키는 엔진이 보지 못한 채 앱이 처리한다(캐럿 이동·편집·단축키 등)
        // — 엔진의 확정 글 꼬리가 문서와 어긋나므로 비운다. 수정자 키 자체의 눌림은 글을 바꾸지
        // 않으므로(Shift+글자의 앞 단계) 제외한다. 꼬리가 비면 다음 글자 키에서 문서의 커서 앞
        // 글자로 새 글의 경계를 다시 알아낸다(`KeyDown::handle`).
        if !eaten {
            let raw_vk = unim_num::loword(wparam.0);
            let kc = unim::keycode::KeyCode::from_win32_vk(raw_vk);
            if !(kc.is_modifier() || matches!(raw_vk, 0x10..=0x12)) {
                self.engine.lock().unwrap().snippet_reset();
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
        count_user_key();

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
        let kc = unim::keycode::KeyCode::from_win32_vk(unim_num::loword(wparam.0));
        if is_key_repeat(lparam) && repeat_suppressed(&engine, &config, kc) {
            crate::register::dbg_log_ev!(
                "OnKeyDown: 자동반복 억제(ignore_key_repeat)",
                "OnKeyDown: 자동반복 억제 vk=0x{:02X}",
                unim_num::loword(wparam.0)
            );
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
        let ui_ctx: ITfContext = context.clone();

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

        // ── I8 접근성 UI element 통지 ──────────────────────────────────────
        // 위에서 뜬 소유 스냅샷으로 조합/후보 UI element 를 show/update/hide 한다.
        // (schedule_flush=true 경로에서는 엔진 락이 이미 해제됐고, false 경로에서도
        //  소유 복사본만 쓰므로 재진입/데드락이 없다.)
        self.sync_ui_elements(ui_reading.as_ref(), ui_candidate.as_ref(), Some(&ui_ctx));

        Ok(BOOL::from(outcome.eaten))
    }

    fn OnTestKeyUp(
        &self,
        _pic: Ref<'_, ITfContext>,
        _wparam: WPARAM,
        _lparam: LPARAM,
    ) -> Result<BOOL> {
        Ok(FALSE)
    }

    fn OnKeyUp(&self, _pic: Ref<'_, ITfContext>, _wparam: WPARAM, _lparam: LPARAM) -> Result<BOOL> {
        Ok(FALSE)
    }

    fn OnPreservedKey(&self, _pic: Ref<'_, ITfContext>, _rguid: *const GUID) -> Result<BOOL> {
        // 현재 PreserveKey 로 등록하는 키가 없으므로 호출되지 않는다.
        // 한/영·한자는 OnKeyDown 경로에서 처리한다.
        Ok(FALSE)
    }
}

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
        {
            if let Ok(ctx) = unsafe { r.GetContext() } {
                unsafe { crate::composition::clear_composition_attribute(&ctx, ecwrite, &r) };
            }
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
            self.engine.lock().unwrap().remove_preedit();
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

// ── 단어별 preedit Phase 3a: Word 전용 게이트 헬퍼 ──

/// 포그라운드 창의 프로세스 실행파일 basename(소문자)을 반환한다.
///
/// `GetForegroundWindow → GetWindowThreadProcessId → OpenProcess(QUERY_LIMITED)
/// → QueryFullProcessImageNameW` 경로. 어느 단계든 실패하면 `None` 을 반환하고
/// 호출부는 syllable 모드로 안전 폴백한다(무회귀). 핸들은 read-only 조회 직후
/// `CloseHandle` 로 즉시 반납한다.
fn foreground_process_basename() -> Option<String> {
    use windows::Win32::UI::WindowsAndMessaging::GetForegroundWindow;
    let hwnd = unsafe { GetForegroundWindow() };
    process_basename_for_hwnd(hwnd)
}

pub(crate) const DOC_UNKNOWN: u8 = 0;
pub(crate) const DOC_CUAS: u8 = 1;
pub(crate) const DOC_CHROMIUM: u8 = 2;
/// 정식 TSF 문서(메모장·Word): REGISTERED 있고 TRANSITORY 없음. 조합 selection 을 끝-caret 으로
/// 둬도 안전하다고 **양성 확인**된 경우만이다(그 밖은 `DOC_UNKNOWN` → 전체 range 유지).
pub(crate) const DOC_STANDARD: u8 = 3;

/// 문서 정적 플래그로 문서 종류를 가른다(2026-11-19 VM 실측, `TS_STATUS.dwStaticFlags`).
///
/// | 문서 | static |
/// |---|---|
/// | Telegram(Qt)·UNIM 설정(Slint/winit)·Win32 Edit — IMM32 앱의 CUAS 문서 | 0x4 |
/// | Chrome 입력란·주소창(Chromium 자체 TSF 스토어) | 0xC |
/// | Word | 0x2 · 메모장 0x12 (→ `DOC_STANDARD`: REGISTERED 있고 TRANSITORY 없음) |
///
/// TRANSITORY(0x4)만 있고 NOHIDDENTEXT(0x8)가 없으면 CUAS, 둘 다 있으면 Chromium(자체 스토어가
/// 두 비트를 함께 켠다). 그 밖·조회 실패는 모름 — 호출부는 종전 동작을 유지한다(hwp·카톡 미실측).
/// dynamic 상위 비트는 문서화되지 않은 값이라 쓰지 않는다.
pub(crate) fn classify_doc(context: &ITfContext) -> u8 {
    match unsafe { context.GetStatus() } {
        Ok(st) => doc_kind_from_static(st.dwStaticFlags),
        Err(_) => DOC_UNKNOWN,
    }
}

/// `classify_doc` 의 순수 판정부.
pub(crate) fn doc_kind_from_static(flags: u32) -> u8 {
    use windows::Win32::UI::TextServices::{TS_SS_NOHIDDENTEXT, TS_SS_TRANSITORY};
    // TS_SS_REGISTERED(0x2) — windows crate 에 상수가 없어 값으로 둔다(MS 문서: TS_SS_REGISTERED = 0x2).
    const TS_SS_REGISTERED: u32 = 0x2;
    match (flags & TS_SS_TRANSITORY != 0, flags & TS_SS_NOHIDDENTEXT != 0) {
        (true, false) => DOC_CUAS,
        (true, true) => DOC_CHROMIUM,
        (false, _) if flags & TS_SS_REGISTERED != 0 => DOC_STANDARD,
        _ => DOC_UNKNOWN,
    }
}

#[cfg(test)]
mod doc_kind_tests {
    use super::*;

    #[test]
    fn classifies_measured_static_flags() {
        assert_eq!(doc_kind_from_static(0x4), DOC_CUAS); // Telegram·Slint·Win32 Edit
        assert_eq!(doc_kind_from_static(0xC), DOC_CHROMIUM); // Chrome 입력란
        assert_eq!(doc_kind_from_static(0x2), DOC_STANDARD); // Word
        assert_eq!(doc_kind_from_static(0x12), DOC_STANDARD); // 메모장
        assert_eq!(doc_kind_from_static(0x10), DOC_UNKNOWN); // REGISTERED 없음 → 모름
        assert_eq!(doc_kind_from_static(0x0), DOC_UNKNOWN);
    }
}

/// 마우스 버튼(왼쪽·오른쪽·가운데)이 눌려 있는지 — 이 스레드의 동기 상태 또는 물리(비동기)
/// 상태. 앱이 클릭으로 조합을 확정할 때 `OnCompositionTerminated` 는 버튼-다운 메시지를 꺼내기
/// 전에 불릴 수 있어(Telegram 실측: 동기 0, 비동기 0x8001) 둘 다 본다.
fn mouse_button_down() -> bool {
    use windows::Win32::UI::Input::KeyboardAndMouse::{
        GetAsyncKeyState, GetKeyState, VK_LBUTTON, VK_MBUTTON, VK_RBUTTON,
    };
    [VK_LBUTTON, VK_RBUTTON, VK_MBUTTON].iter().any(|vk| unsafe {
        GetKeyState(i32::from(vk.0)) < 0 || (GetAsyncKeyState(i32::from(vk.0))).cast_unsigned() & 0x8000 != 0
    })
}

/// 포커스 창의 최상위 창이 비편집 보조 창(말풍선·툴 창)인지 판정한다.
///
/// `WS_EX_TOOLWINDOW` 이거나, 소유 창이 있는 캡션 없는 팝업이면 보조 창이다. Chrome 의
/// 말풍선(복원·번역·비밀번호 저장 등)은 소유 팝업 + 툴 창(실측 style 0x96000000,
/// ex 0x00200080)이고, Telegram 주 창은 `WS_POPUP` 이라도 소유 창이 없고 캡션이 있어
/// (0x96cf0000) 보조 창이 아니다. 조회 실패는 false(종전 동작 유지).
fn is_auxiliary_window(hwnd: HWND) -> bool {
    use windows::Win32::UI::WindowsAndMessaging::{
        GetAncestor, GetWindow, GetWindowLongW, GA_ROOT, GWL_EXSTYLE, GWL_STYLE, GW_OWNER,
        WS_CAPTION, WS_EX_TOOLWINDOW, WS_POPUP,
    };
    unsafe {
        if hwnd.0 as isize == 0 {
            return false;
        }
        let root = GetAncestor(hwnd, GA_ROOT);
        let top = if root.0 as isize == 0 { hwnd } else { root };
        let style = (GetWindowLongW(top, GWL_STYLE)).cast_unsigned();
        let ex = (GetWindowLongW(top, GWL_EXSTYLE)).cast_unsigned();
        if ex & WS_EX_TOOLWINDOW.0 != 0 {
            return true;
        }
        let owned = GetWindow(top, GW_OWNER).is_ok_and(|h| h.0 as isize != 0);
        owned && style & WS_POPUP.0 != 0 && style & WS_CAPTION.0 != WS_CAPTION.0
    }
}

/// 엔진을 새로 만들 때마다 부르는 상용구 설정 — 트리거·단축키(`set_snippet_config`), 색인, 교체·
/// 등록 능력. 켜기(`set_snippet_enabled`)는 앱 제외·색인 유무를 보는 `reapply_snippet_gate` 가 정한다.
/// 능력 둘은 TSF 가 항상 갖는다: 교체는 `replace_surrounding` 경로, 등록은 설정 앱 실행이다.
fn setup_snippet_engine(engine: &mut InputEngine, config: &Config, index: &Arc<SnippetIndex>) {
    engine.set_snippet_config(config);
    engine.set_snippet_index(index.clone());
    engine.set_snippet_replace_capable(true);
    engine.set_snippet_register_capable(true);
}

/// 주어진 창(HWND)의 프로세스 실행파일 basename(소문자)을 반환한다.
///
/// `foreground_process_basename` 의 본체. 매-키 Word 게이트가 미리 얻어둔 포그라운드
/// HWND 를 그대로 넘겨 `GetForegroundWindow` 재호출을 피한다(메모이즈 일관성). HWND 가
/// 0 이거나 어느 단계든 실패하면 `None` 을 반환해 호출부가 syllable 로 안전 폴백한다
/// (무회귀). 핸들은 read-only 조회 직후 `CloseHandle` 로 즉시 반납한다.
fn process_basename_for_hwnd(hwnd: HWND) -> Option<String> {
    use windows::Win32::System::Threading::{
        OpenProcess, QueryFullProcessImageNameW, PROCESS_NAME_WIN32,
        PROCESS_QUERY_LIMITED_INFORMATION,
    };
    use windows::Win32::UI::WindowsAndMessaging::GetWindowThreadProcessId;

    unsafe {
        if hwnd.0 as isize == 0 {
            return None;
        }
        let mut pid: u32 = 0;
        GetWindowThreadProcessId(hwnd, Some(&raw mut pid));
        if pid == 0 {
            return None;
        }
        let handle = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid).ok()?;
        let mut buf = [0u16; 512];
        let mut len = u32::try_from(buf.len()).unwrap_or(u32::MAX);
        let res =
            QueryFullProcessImageNameW(handle, PROCESS_NAME_WIN32, PWSTR(buf.as_mut_ptr()), &raw mut len);
        // read-only 조회 끝 — 핸들 즉시 반납(이후 분기와 무관하게).
        let _ = CloseHandle(handle);
        res.ok()?;
        let path = String::from_utf16_lossy(&buf[..len as usize]);
        let base = path
            .rsplit(['\\', '/'])
            .next()
            .unwrap_or(path.as_str())
            .to_ascii_lowercase();
        if base.is_empty() {
            None
        } else {
            Some(base)
        }
    }
}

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
                crate::register::dbg_log(
                    "word-gate: 전이 포커스 engine.reset() 스킵(조합 보존)",
                );
                // 값이 실제로 바뀔 때만 — set_word_mode 의 무조건 flush_preedit 이 보존한
                // 첫 자모를 commit 해버리지 않도록(전이 스퓨리어스는 통상 동일값).
                if engine.is_word_mode() != word_mode {
                    engine.set_word_mode(word_mode);
                }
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

// ════════════════════════════════════════════════════════════════════════════
// §11.G 역채널 message-only 창 — 렌더러 클릭 이벤트를 TSF(STA) 스레드로 마샬링.
//
// reader 서브스레드(popup_ipc)가 RevChannel 에 push + PostMessageW(WM_UNIM_REV).
// 본 창의 wndproc 은 TSF 스레드 메시지 펌프가 호출하므로, 엔진 락을 짧게 잡고
// edit session(insert_text)을 안전하게 수행할 수 있다. 어떤 실패도 panic 금지.
// ════════════════════════════════════════════════════════════════════════════

use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, GetWindowLongPtrW, KillTimer, PostMessageW,
    RegisterClassExW, SetTimer, SetWindowLongPtrW, GWLP_USERDATA, HWND_MESSAGE, WINDOW_EX_STYLE,
    WINDOW_STYLE, WM_TIMER, WNDCLASSEXW,
};

const REV_WND_CLASS_NAME: PCWSTR = w!("UNIM_PopupRevWnd");
static REV_WND_CLASS_ATOM: std::sync::OnceLock<u16> = std::sync::OnceLock::new();

/// 역채널 wndproc 이 보는 공유 상태 (Arc 클론 묶음). HWND userdata 로 포인터 보관.
struct RevWndContext {
    engine: Arc<Mutex<InputEngine>>,
    config: Arc<Mutex<Config>>,
    composition_mgr: Arc<Mutex<CompositionManager>>,
    popup_ipc: Arc<Mutex<PopupClient>>,
    last_context: Arc<Mutex<Option<ITfContext>>>,
    rev: Arc<RevChannel>,
    /// composition sink — `insert_text` 경로에서 `comp_sink` 서명 일관성용.
    comp_sink: ITfCompositionSink,
    tid: u32,
    /// b1 Phase2 — 신규 조합 즉시-terminate 학습 억제 플래그(`text_service` 와 공유).
    suppress_cuas_learn: Arc<AtomicBool>,
    /// 한자 단어 마우스 확정 교체(`apply_hanja_replacement`)용 — `text_service` 와 공유.
    composition_unsupported: Arc<AtomicBool>,
    preedit_window: Arc<Mutex<Option<PreeditWindow>>>,
    fallback_pending: Arc<AtomicUsize>,
    atf_state: Arc<Mutex<AutoTypeFixState>>,
    /// 음성(Windows) `commit_text` 처리용 — 포커스 문서 기록과 스레드 매니저(낡음 판정).
    voice_doc: Arc<Mutex<Option<ITfDocumentMgr>>>,
    thread_mgr: ITfThreadMgr,
}

/// 역채널 message-only 창 핸들 래퍼. Drop 시 창 파괴 + Box 회수.
pub(crate) struct RevWindow {
    hwnd: HWND,
    /// userdata 가 가리키는 Box 의 소유권 (Drop 시 회수).
    _ctx: Box<RevWndContext>,
    /// 큐 notify 해제용.
    rev: Arc<RevChannel>,
}

impl RevWindow {
    /// message-only 창을 생성하고 `RevChannel` 에 notify HWND 를 등록한다.
    /// 실패 시 None (역채널만 비활성, IME 무영향).
    fn create(ctx: Box<RevWndContext>) -> Option<Self> {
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
    fn arm_flush_timer(&self, timer_id: usize, delay_ms: u32) {
        unsafe {
            // SetTimer 는 0 반환 시 실패. lpTimerFunc=None → WM_TIMER 가 wndproc 로 옴.
            let r = SetTimer(Some(self.hwnd), timer_id, delay_ms, None);
            if r == 0 {
                crate::register::dbg_log("b1: SetTimer FAILED (r=0)");
            }
        }
    }

    /// b1 Phase2 — 보류 중인 flush 타이머를 끈다(race-flush 선점·Drop·포커스 전환).
    fn kill_flush_timer(&self) {
        unsafe {
            let _ = KillTimer(Some(self.hwnd), FLUSH_TIMER_ID);
        }
    }

    /// D3 — `OnEndEdit` read-back 검증 통과 시 wndproc 에 즉시 flush 를 위임한다.
    /// `OnEndEdit` ec(read-only)에서 RW 삽입을 못 하므로 `PostMessage` 로 STA 펌프에 던진다.
    fn post_flush(&self) {
        unsafe {
            let _ = PostMessageW(Some(self.hwnd), WM_UNIM_FLUSH, WPARAM(0), LPARAM(0));
        }
    }

    /// R6b — PENDING==0 게이트 통과 시 wndproc 에 라이브 꼬리 조합을 위임한다
    /// (`OnTestKeyDown` 은 RW edit session 불가).
    fn post_tail(&self) {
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
            rev_drain_and_apply(ctx);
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
fn insert_live_hwnd(set: &mut HashSet<isize>, hwnd: isize) -> bool {
    use windows::Win32::UI::WindowsAndMessaging::IsWindow;
    if set.len() >= 16 {
        set.retain(|&h| unsafe { IsWindow(Some(HWND(h as *mut _))) }.as_bool());
    }
    set.insert(hwnd)
}
