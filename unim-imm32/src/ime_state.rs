//! `ime_state.rs` — per-HIMC engine state (owner: core)
//!
//! Model (DESIGN.md §4): a process-global map keyed by the raw `HIMC` pointer
//! value, each entry holding one [`ImeContext`] (which owns an [`InputEngine`]).
//! The whole registry sits behind a single `Mutex`, which makes it `Send + Sync`
//! without any `unsafe impl`. IMM32 callbacks for a given HIMC arrive on that
//! HIMC's owning UI thread, but different HIMCs (windows/threads) can interleave,
//! so the map authority lives here — NOT in the per-context private data block
//! (which has no stable pointer across re-locks).

use std::collections::HashMap;
use std::sync::{Mutex, OnceLock};

use windows::Win32::UI::Input::Ime::HIMC;

use unim::config::{Config, ContentPurpose};
use unim::input_engine::InputEngine;

use crate::content_purpose;

/// One IMM32 input context's engine state.
///
/// The [`InputEngine`] is the single source of truth for preedit/commit; future
/// candidate/UI bookkeeping can be added here without touching the engine.
pub struct ImeContext {
    pub engine: InputEngine,
    /// Authoritative HOST composition lifecycle flag: `true` once we have emitted
    /// `WM_IME_STARTCOMPOSITION` to the app and not yet balanced it with
    /// `WM_IME_ENDCOMPOSITION`. This is DISTINCT from `engine.is_composing()`
    /// (which tracks the engine's own preedit). The host flag must drive
    /// START/END so the pair stays balanced even after a dropped/zero-message
    /// keystroke (DESIGN.md §5.5).
    pub comp_open: bool,
    /// `mode_sharing: Global` — 마지막으로 맞춰 본 공유 칸 순번(`input::adopt_shared_mode`).
    pub mode_seq_seen: u64,
    /// 앱별 기본 모드(`app_rules`)를 이 HIMC 에서 이미 판정했는지(`input::apply_app_rule_once`).
    pub app_rule_done: bool,
    /// 앱 규칙을 적용했을 때의 공유 칸 순번. 그대로인 동안 포커스 진입 채택이 규칙을 되돌리지 않는다.
    pub app_rule_seq: Option<u64>,
    /// 설정 파일을 읽지 못한 채(`Config::load_failed`) 만든 엔진인지.
    pub built_on_fallback: bool,
}

impl ImeContext {
    fn new(config: &Config) -> Self {
        let mut engine = InputEngine::new(config);
        // 상용구는 이번 단계에서 IMM32 를 제외하기로 결정했다 — 엔진 기본값(비활성, 교체·등록 능력
        // 없음)을 그대로 둔다. 그 상태에서 등록(Ctrl+Shift+F8)·되돌리기(Shift+Backspace) 단축키 는 엔진이 소비 대상으로 보지
        // 않으므로 앱으로 그대로 통과한다. 나중에 켜려면 한영 오타 교정의 BS 합성 교체를 재사용한다.
        // Global: 새 컨텍스트는 다른 앱에서 마지막으로 바꾼 한/영으로 시작한다(미게시·공유 불가면 default_category).
        let mut mode_seq_seen = 0;
        if config.engine.mode_sharing == unim::config::ModeSharingMode::Global
            && let Some(snap) = crate::input::shared_snapshot() {
                mode_seq_seen = snap.seq;
                if let Some(cat) = snap.category {
                    let _ = engine.sync_input_category(cat);
                }
            }
        ImeContext {
            engine,
            comp_open: false,
            mode_seq_seen,
            app_rule_done: false,
            app_rule_seq: None,
            built_on_fallback: config.load_failed,
        }
    }

    /// 설정을 읽지 못한 동안 만든 엔진은 자판·전환키가 기본값이다. 설정이 돌아왔으면
    /// 조합 중이 아닐 때 한 번 다시 만든다(입력 목적과 한/영 상태는 잇는다).
    pub fn rebuild_after_recovery(&mut self, config: &Config) {
        if !self.built_on_fallback || config.load_failed || self.comp_open {
            return;
        }
        let mut engine = InputEngine::new(config);
        engine.set_content_purpose(self.engine.content_purpose());
        let _ = engine.sync_input_category(self.engine.input_category());
        self.engine = engine;
        self.built_on_fallback = false;
    }
}

/// Process-global registry. Key = `HIMC.0 as usize` (HIMC is a typed pointer handle).
pub struct ImeRegistry {
    contexts: HashMap<usize, ImeContext>,
}

impl ImeRegistry {
    fn new() -> Self {
        ImeRegistry {
            contexts: HashMap::new(),
        }
    }
}

/// `Send`/`Sync` wrapper around the registry `Mutex`.
///
/// DEVIATION FROM DESIGN.md §4: the spec asserted that `Mutex<ImeRegistry>`
/// alone makes the registry `Send + Sync` with "no `unsafe impl` needed". That
/// is FALSE for this engine — [`InputEngine`] embeds `Box<dyn HangulComposer>`
/// (no `+ Send`), so `InputEngine: !Send`, hence `Mutex<ImeRegistry>: !Sync`,
/// hence it cannot be a `static`. A documented, minimal `unsafe impl Sync` is
/// required.
///
/// SAFETY: this is sound under the IMM32 threading contract. IMM32 callbacks for
/// a given HIMC always arrive on that HIMC's owning UI thread, and every access
/// goes through [`with_context`]/`on_*`, which take the registry `Mutex` and
/// hold it for the whole (non-reentrant, non-blocking) closure. No `ImeContext`
/// is ever borrowed across threads or across a lock release; the `Mutex`
/// serialises all map access. The engine therefore never actually crosses a
/// thread boundary while in use — we only need to convince the type system the
/// container may live in a `static`.
struct SyncRegistry(Mutex<ImeRegistry>);
// `OnceLock<T>: Sync` requires `T: Send + Sync`; provide both (same safety
// argument as above — the engine never crosses a thread boundary while in use).
unsafe impl Sync for SyncRegistry {}
unsafe impl Send for SyncRegistry {}

static REGISTRY: OnceLock<SyncRegistry> = OnceLock::new();
/// Process-wide config behind a `Mutex` for interior mutability. Reads (layout,
/// 자동 한영, ATF 게이트) dominate, but the ATF 토글 핫키(Shift+F9 등) 드레인이
/// `auto_typefix.{enabled,forward,reverse}` 를 **제자리 반전**해야 하므로 불변
/// `OnceLock<Config>` 로는 부족하다. 접근은 [`with_config`] 를 통해서만 하고,
/// 락 순서는 항상 **registry → config** 로 통일해 교착을 배제한다(자세히는
/// [`with_config`] 문서).
static CONFIG: OnceLock<Mutex<Config>> = OnceLock::new();
/// `DllMain` stores the module handle here.
static HINST: OnceLock<isize> = OnceLock::new();

#[inline]
fn registry() -> &'static Mutex<ImeRegistry> {
    &REGISTRY
        .get_or_init(|| SyncRegistry(Mutex::new(ImeRegistry::new())))
        .0
}

/// Turn a typed HIMC handle into the map key.
#[inline]
fn key(himc: HIMC) -> usize {
    himc.0 as usize
}

// ---------------------------------------------------------------------------
// public API used by lib.rs
// ---------------------------------------------------------------------------

/// Lazily-loaded, process-wide [`Config`] cell. Loaded from the default path on
/// first access. Layout (두벌식/세벌식) and 자동 한영 전환 live inside this Config
/// and are consumed entirely by the engine — IMM32 needs zero layout code.
#[inline]
fn config_cell() -> &'static Mutex<Config> {
    CONFIG.get_or_init(|| Mutex::new(Config::load_from_default_path()))
}

/// Run a closure with exclusive access to the process-wide [`Config`].
///
/// Config is interior-mutable so the ATF 토글 핫키 드레인(`input::feed_key`)이
/// 플래그를 제자리 반전·persist 할 수 있다. `press_key`/`should_consume` 은 매 키
/// config 에서 플래그를 직접 읽으므로 in-memory 반전만으로 다음 키부터 즉시 효력이
/// 난다.
///
/// **락 순서 규약 — registry → config.** 두 락을 모두 잡는 경로(`on_select`,
/// `ImeProcessKey`, `ImeToAsciiEx`)는 반드시 [`with_context`]/`registry().lock()`
/// 을 **바깥에**, `with_config` 를 **안에** 둔다. config 락 구간은 엔진 키 처리와
/// 플래그 반전으로만 한정하고, IMM32 메시지 방출(`composition::build_and_emit`)에는
/// 절대 걸치지 않는다 — 그래서 재진입 교착이 성립하지 않는다. registry-only 경로는
/// config 를 잡지 않으므로 역순도 없다.
pub fn with_config<R>(f: impl FnOnce(&mut Config) -> R) -> R {
    let mut guard = match config_cell().lock() {
        Ok(g) => g,
        Err(p) => p.into_inner(),
    };
    // 첫 로드 때 파일을 읽지 못했으면 다시 읽어 본다(2초 간격). IMM32 에는 mtime 폴링이 없다.
    if guard.load_failed {
        guard.reload_if_changed();
    }
    f(&mut guard)
}

/// Store the module handle (called from `DllMain` on `DLL_PROCESS_ATTACH`).
pub fn set_hinst(h: isize) {
    // First writer wins; later loads of the same DLL keep the original handle.
    let _ = HINST.set(h);
}

/// Module handle captured at `DLL_PROCESS_ATTACH` (0 if not yet set).
pub fn hinst() -> isize {
    HINST.get().copied().unwrap_or(0)
}

/// `ImeSelect(TRUE)`: create + bind a fresh [`ImeContext`] for this HIMC.
///
/// Idempotent: if the HIMC is already bound, the existing engine is reset so the
/// context starts clean (mirrors a re-select). Binding happens ONLY here.
///
/// `content_purpose` 초기 감지(Linux 체크리스트의 "초기 감지"): 이 HIMC 가 처음
/// 선택되는 시점의 포커스 필드를 최선노력으로 판정해 엔진에 반영한다
/// (`content_purpose.rs` 참고 — Password/Pin 은 IMM32 상 사실상 Password 휴리스틱
/// 하나뿐이다). Win32 포커스 조회는 레지스트리 락 **밖**에서 먼저 수행한다(락 보유
/// 중 시스템콜 금지 관례 — `unim-tsf/src/text_service/focus_sink.rs::OnSetFocus` 와 동일 원칙).
pub fn on_select(himc: HIMC) {
    if himc.is_invalid() {
        return;
    }
    let purpose = content_purpose::detect_focus_purpose();
    let mut reg = match registry().lock() {
        Ok(g) => g,
        Err(p) => p.into_inner(),
    };
    if let Some(ctx) = reg.contexts.get_mut(&key(himc)) {
        ctx.engine.reset();
        ctx.comp_open = false;
    } else {
        // 락 순서 registry → config: 새 엔진 생성에 필요한 config 를 registry
        // 락 안에서 잠깐만 잡는다(`with_config` 는 `&mut Config` 를 주지만 생성은
        // 읽기만 하므로 그대로 `&Config` 로 코어스된다).
        let ctx = with_config(|cfg| ImeContext::new(cfg));
        reg.contexts.insert(key(himc), ctx);
    }
    if let Some(ctx) = reg.contexts.get_mut(&key(himc)) {
        ctx.engine.set_content_purpose(purpose);
    }
}

/// `ImeSelect(FALSE)` / `ImeDestroy`: reset the engine then drop the binding.
pub fn on_unselect(himc: HIMC) {
    let mut reg = match registry().lock() {
        Ok(g) => g,
        Err(p) => p.into_inner(),
    };
    if let Some(mut ctx) = reg.contexts.remove(&key(himc)) {
        ctx.engine.reset();
        ctx.comp_open = false;
    }
}

/// `ImeSetActiveContext(TRUE)`: 포커스 복귀 — `content_purpose` 를 재판정한다.
///
/// 같은 HIMC 를 공유하는 다른 컨트롤로 포커스가 옮겨가도(레거시 Win32 다이얼로그의
/// 형제 Edit 컨트롤 등) IMM32 는 컨트롤 단위 포커스 전환마다 이 콜백을 호출하므로,
/// 여기서 매번 재감지하는 것이 IMM32 에서 가능한 "mid-focus 변경 추적"의 최선노력
/// 근사다(포커스 전환 없이 같은 컨트롤이 런타임에 목적을 바꾸는 GTK
/// `notify::input-purpose` 류는 IMM32 에 대응 알림이 없어 감지 불가 — 문서화된
/// 한계). `set_content_purpose` 자체가 멱등이라 매번 호출해도 무해(dedupe 는
/// 엔진이 내부에서 수행 — Linux 프런트엔드의 캐시 dedupe 는 dbus IPC 비용을 피하기
/// 위한 것으로, in-process 인 IMM32 엔 해당 비용이 없어 불필요).
pub fn on_activate(himc: HIMC) {
    let purpose = content_purpose::detect_focus_purpose();
    let mut reg = match registry().lock() {
        Ok(g) => g,
        Err(p) => p.into_inner(),
    };
    if let Some(ctx) = reg.contexts.get_mut(&key(himc)) {
        ctx.engine.set_content_purpose(purpose);
        // Global 한/영 공유: 포커스 진입마다 다른 프로세스가 마지막으로 바꾼 한/영을 채택한다
        // (락 순서 registry → config. purpose 반영 뒤라 비밀번호 칸이면 건너뛴다).
        with_config(|cfg| {
            ctx.rebuild_after_recovery(cfg);
            crate::input::adopt_shared_mode(ctx, cfg, true);
            // 앱별 기본 모드 — Global 채택 뒤, 이 앱(프로세스)을 처음 볼 때만(리눅스·TSF 와 같은 순서).
            crate::input::apply_app_rule_once(ctx, cfg);
        });
    }
}

/// `ImeSetActiveContext(FALSE)`: flush/hide UI but keep the binding so the
/// composition can resume on re-focus. We conservatively reset the engine's
/// transient composition so no stale preedit lingers across focus loss.
///
/// `content_purpose` 를 먼저 `Normal` 로 명시 복귀시킨다(Linux 체크리스트의
/// "`focus_out` 시 Normal 명시 복귀(sticky 차단)") — 그래야 비밀번호 필드 진입 전
/// 저장해 둔 한/영 상태(`saved_category`)가 이 시점에 복구된다. 이후 `reset()`은
/// `content_purpose/saved_category` 를 건드리지 않으므로 순서가 안전하다.
pub fn on_deactivate(himc: HIMC) {
    let mut reg = match registry().lock() {
        Ok(g) => g,
        Err(p) => p.into_inner(),
    };
    if let Some(ctx) = reg.contexts.get_mut(&key(himc)) {
        ctx.engine.set_content_purpose(ContentPurpose::Normal);
        ctx.engine.reset();
        ctx.comp_open = false;
    }
}

/// Run a closure with exclusive access to this HIMC's engine.
///
/// Returns `None` if the HIMC isn't bound (the caller should then return
/// `FALSE`/`0`). The registry `Mutex` is held for the whole closure, so `f` must
/// stay non-blocking and must NOT re-enter [`with_context`].
pub fn with_context<R>(himc: HIMC, f: impl FnOnce(&mut ImeContext) -> R) -> Option<R> {
    let mut reg = match registry().lock() {
        Ok(g) => g,
        Err(p) => p.into_inner(),
    };
    reg.contexts.get_mut(&key(himc)).map(f)
}
