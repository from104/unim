//! input.rs — VK + key-state → KeyCode/ModifierState bridge (owner: core)
//!
//! Two responsibilities (DESIGN.md §5.1):
//!  1. [`get_modifier_state`] — lifted from `unim-tsf/src/key_handler.rs:20`, but
//!     reading the **caller-supplied `lpbKeyState` array** (256 bytes) that IMM32
//!     hands to `ImeProcessKey`/`ImeToAsciiEx` instead of live `GetKeyState`. The
//!     IMM32 contract guarantees this snapshot is the keyboard state for the key
//!     being processed, which is exactly what we want (and is thread/order-safe).
//!  2. [`should_consume`] — a PURE should-consume probe mirroring
//!     `key_handler::test_key_down`, WITHOUT mutating engine state. `ImeProcessKey`
//!     returns this; `press_key` is NEVER called here.

use unim::config::{Config, InputCategory};
use unim::input_engine::AtfToggleKind;
use unim::keycode::{KeyCode, ModifierState};

use crate::ime_state::ImeContext;

static SHARE_LOG_ONCE: std::sync::Once = std::sync::Once::new();

fn share_unavailable(why: &str) {
    SHARE_LOG_ONCE.call_once(|| {
        crate::register::dbg_log(&format!(
            "mode_share: 공유 불가 → 프로세스별 한/영으로 동작 ({why})"
        ));
    });
}

/// `mode_sharing: Global` — 공유 칸을 읽는다(못 열면 로그 1회 후 `None`).
pub fn shared_snapshot() -> Option<unim_windows_common::mode_share::Snapshot> {
    match unim_windows_common::mode_share::read() {
        Ok(s) => Some(s),
        Err(why) => {
            share_unavailable(why);
            None
        }
    }
}

/// `mode_sharing: Global` — 다른 프로세스가 게시한 한/영을 이 HIMC 의 엔진에 채택한다.
///
/// 포커스 진입(`focus_in`, `on_activate`)과 키 검사 직전(순번이 바뀐 경우만)에 부른다. 조합 중
/// (엔진·호스트 조합)·비밀번호 칸이면 채택하지 않고 순번도 갱신하지 않아 나중에 다시 본다.
/// 락 순서 registry → config 는 호출부가 지킨다(`cfg` 는 이미 잡은 config).
pub fn adopt_shared_mode(ctx: &mut ImeContext, cfg: &Config, focus_in: bool) {
    let sharing = cfg.engine.mode_sharing;
    if sharing != unim::config::ModeSharingMode::Global {
        return;
    }
    let Some(snap) = shared_snapshot() else {
        return;
    };
    let decision = unim::mode_share::decide_adopt(&unim::mode_share::AdoptInput {
        sharing,
        shared: snap.category,
        shared_seq: snap.seq,
        seen_seq: ctx.mode_seq_seen,
        current: ctx.engine.input_category(),
        composing: ctx.engine.is_composing() || ctx.engine.is_hanja_mode() || ctx.comp_open,
        blocked: ctx.engine.content_purpose().should_block_hangul(),
        // 앱 규칙이 잡아 둔 순번 그대로면 포커스 진입도 키 경로처럼 본다(규칙 유지).
        focus_in: focus_in && ctx.app_rule_seq != Some(snap.seq),
    });
    match decision {
        unim::mode_share::AdoptDecision::Skip => {}
        unim::mode_share::AdoptDecision::MarkSeen => ctx.mode_seq_seen = snap.seq,
        unim::mode_share::AdoptDecision::Adopt(cat) => {
            let _ = ctx.engine.sync_input_category(cat);
            ctx.mode_seq_seen = snap.seq;
            crate::register::dbg_log(&format!(
                "mode_share: 채택 category={cat:?} seq={} focus_in={focus_in}",
                snap.seq
            ));
        }
    }
}

/// 앱별 기본 모드(`app_rules`) — 이 HIMC 가 처음 활성화될 때 한 번 적용한다.
///
/// TSF `apply_app_rule_once` 와 같은 규칙: 조합 중·비밀번호 칸이면 건너뛰고 플래그도 남겨 다음
/// 활성화에서 다시 본다. 공유 칸에는 게시하지 않고, 그 순간의 공유 순번을 `app_rule_seq` 에 남겨
/// 포커스 진입 채택이 규칙을 되돌리지 않게 한다(다른 앱에서 바꿔 순번이 오르면 따른다).
pub fn apply_app_rule_once(ctx: &mut ImeContext, cfg: &Config) {
    if ctx.app_rule_done {
        return;
    }
    let Some(exe) = unim_windows_common::host::exe_basename() else {
        ctx.app_rule_done = true;
        return;
    };
    let Some(cat) = unim::mode_share::app_rule_category(&cfg.engine.app_rules, exe) else {
        ctx.app_rule_done = true;
        return;
    };
    if ctx.engine.is_composing()
        || ctx.engine.is_hanja_mode()
        || ctx.comp_open
        || ctx.engine.content_purpose().should_block_hangul()
    {
        return;
    }
    ctx.app_rule_done = true;
    let before = ctx.engine.input_category();
    if before != cat {
        let _ = ctx.engine.sync_input_category(cat);
    }
    let after = ctx.engine.input_category();
    if cfg.engine.mode_sharing == unim::config::ModeSharingMode::Global {
        ctx.app_rule_seq = Some(ctx.mode_seq_seen);
    }
    crate::register::dbg_log(&format!(
        "app_rules: 규칙 적용 exe={exe} rule={cat:?} before={before:?} after={after:?}"
    ));
}

/// `mode_sharing: Global` — 이 키로 한/영이 바뀌었으면 공유 칸에 게시한다(내 순번으로 기록).
fn publish_shared_mode(ctx: &mut ImeContext, cfg: &Config, before: InputCategory) {
    let after = ctx.engine.input_category();
    if !unim::mode_share::should_publish(cfg.engine.mode_sharing, before, after) {
        return;
    }
    match unim_windows_common::mode_share::publish(after) {
        Ok(seq) => {
            ctx.mode_seq_seen = seq;
            crate::register::dbg_log(&format!("mode_share: 게시 category={after:?} seq={seq}"));
        }
        Err(why) => share_unavailable(why),
    }
}

/// Read the current modifier state from an IMM32 key-state snapshot.
///
/// `key_state` is the `lpbKeyState` pointer passed to `ImeProcessKey` /
/// `ImeToAsciiEx`: a 256-byte array indexed by virtual-key code, where bit 7 is
/// "down" and bit 0 is "toggled". This is the IMM32 analogue of the live
/// `GetKeyState` reads in `key_handler::get_modifier_state` (lifted verbatim in
/// spirit; the bit semantics are identical to `GetKeyState`'s return sign/LSB).
///
/// # Safety
/// `key_state` must point to a readable 256-byte array (the IMM32 contract
/// guarantees this for the documented callbacks). A null pointer yields an
/// all-false [`ModifierState`].
pub fn get_modifier_state(key_state: *const u8) -> ModifierState {
    unsafe { unim_windows_common::modifier::modifier_state_from_key_array(key_state) }
}

/// PURE should-consume probe — does this key get eaten by `ImeToAsciiEx`?
///
/// Mirrors `key_handler::test_key_down` (the TSF `OnTestKeyDown` path) against the
/// engine WITHOUT mutating it: no `press_key`, no commit/preedit drain. The
/// engine is borrowed `&` only (read-only `input_category`/`is_composing`).
///
/// Decision order (identical to TSF, minus popup which IMM32 wires later):
///  - modifier-only key → false
///  - Ctrl+Shift+Space (manual `AutoTypeFix`) → true
///  - 한/영 (`VK_HANGUL`) → true
///  - ATF 토글 핫키 (수정자 정확 일치 — 조합 포함) → true
///  - Ctrl/Alt/Super combo → false (system shortcut)
///  - Hanja / F9 → true
///  - Korean mode + character key → true
///  - English mode + character key + `AutoTypeFix` forward → true
///  - composing + Back/Space/Enter/Tab/Esc/arrows → true
///  - else false
///
/// ORDER MIRRORS `key_handler::test_key_down`: configured 한/영 toggle keys are
/// resolved first (so a modifier toggle key like `RightAlt` bypasses the
/// `is_modifier()` guard), then the shortcut filters, then the per-mode rules.
///
/// 한/영 토글키 처리 (`RightAlt` 포함): 엔진 `InputEngine::press_key` 가 설정된
/// `toggle_keys` 를 `is_modifier` 가드 *앞에서* 처리하도록 고쳐졌으므로(RightAlt 가
/// 자기 Alt 비트 때문에 단축키로 분류돼 토글이 죽던 버그 수정), 프로브도 동일하게
/// `engine.is_toggle_key()` 로 판정해 토글키를 소비한다. 소비 여부와 실제 토글
/// 동작을 정확히 일치시켜야 `RightAlt` 가 "먹히기만 하고 토글은 안 되는" 어긋남이
/// 생기지 않는다.
pub fn should_consume(ctx: &ImeContext, cfg: &Config, vkey: u32, key_state: *const u8) -> bool {
    let keycode = KeyCode::from_win32_vk(unim_num::loword(vkey as usize));
    let modifiers = get_modifier_state(key_state);
    let engine = &ctx.engine;

    // 설정된 한/영 전환키 여부 (엔진과 동일 판정). is_modifier 가드보다 먼저 구한다.
    let is_toggle = engine.is_toggle_key(keycode);

    // 수정자 키만 누른 경우 통과 — 단, 토글키(RightAlt 등)는 아래에서 소비 판정.
    if keycode.is_modifier() && !is_toggle {
        return false;
    }

    // Ctrl+Shift+Space: 수동 AutoTypeFix 소비
    if modifiers.control && modifiers.shift && keycode == KeyCode::Space {
        return true;
    }

    // 한/영 전환 키 — RightAlt 같은 수정자 토글키 포함, 단축키 조합(Ctrl/Super,
    // 또는 토글키가 수정자가 아닌데 Alt)일 때는 제외. 엔진 press_key 의 토글 판정과
    // 정확히 일치시킨다.
    if is_toggle {
        let self_is_modifier = keycode.is_modifier();
        let shortcut_combo = modifiers.control
            || modifiers.super_key
            || (modifiers.alt && !self_is_modifier);
        if !shortcut_combo {
            return true;
        }
    }

    // AutoTypeFix 토글 단축키 — press_key 의 atf_hotkey_kind 와 동일한 **수정자
    // 정확-일치** 판정(test_key_down 과 동일)이라 조합 표기(기본 `Shift+F8` 등)가
    // Linux 와 그대로 동작한다. 소비하지 않으면 앱이 ImeToAsciiEx 를 호출하지 않아
    // press_key 매칭 자체가 불가능하다. 정확-일치라 조합의 맨 base 키·미설정 조합은
    // 소비되지 않고, 목록이 비면 항상 false → 무회귀. 아래 Ctrl/Alt/Super 통과보다
    // 앞서야 조합 핫키가 살아남는다.
    if engine.is_atf_hotkey(keycode, modifiers) {
        return true;
    }

    // Ctrl/Alt/Super 조합은 통과 (단축키)
    if modifiers.control || modifiers.alt || modifiers.super_key {
        return false;
    }

    // 한자키 — 사용자 설정 `hanja_keys`(기본 Hanja·F9)를 엔진과 같은 기준으로 판정한다
    // (test_key_down 과 동일). 고정 목록이면 다른 키로 바꾼 사용자의 한자키가 앱으로 샌다.
    if engine.is_hanja_key(keycode) {
        return true;
    }

    // 한국어 모드: 문자 키 소비
    if engine.input_category() == InputCategory::Korean && keycode.is_character_key() {
        return true;
    }

    // 영문 모드 + ATF 순방향 ON: 문자 키를 소비해 IME 경로로 커밋한다.
    // (test_key_down 과 동일 — IMM32 앱에서 순방향 ATF 가 키를 관찰하려면 필요.)
    // 비밀번호/PIN 필드(content_purpose 감지 시)에서는 소비하지 않는다 — IMM32 에는
    // ATF 버퍼가 없어 소비 이득이 0 인데, 비번 문자를 WM_CHAR 대신 IME 결과 문자열
    // 경로로 우회시키는 호환성 리스크만 남기 때문. 통과시키면 앱이 문자를 직접 받는다.
    // 영문 자판이 QWERTY 가 아니면(Colemak 등) 글자를 바꿔 넣는 것이 엔진이라 교정이 꺼져도 소비한다.
    if engine.input_category() == InputCategory::English
        && keycode.is_character_key()
        && ((cfg.engine.auto_typefix.enabled && cfg.engine.auto_typefix.forward)
            || !matches!(
                cfg.engine.english.layout.trim().to_ascii_lowercase().as_str(),
                "" | unim::config::ENGLISH_LAYOUT_QWERTY
            ))
        && !engine.content_purpose().should_block_hangul()
    {
        return true;
    }

    // 조합 중: Backspace, Space, Enter, Tab, Esc, 화살표 소비
    engine.is_composing()
        && matches!(
            keycode,
            KeyCode::Backspace
                | KeyCode::Space
                | KeyCode::Enter
                | KeyCode::Tab
                | KeyCode::Escape
                | KeyCode::Left
                | KeyCode::Right
                | KeyCode::Up
                | KeyCode::Down
        )
}

/// 소비하지 않아 앱으로 곧장 가는 키를 엔진에 알린다 — `press_key` 를 거치지 않는 경로라서다.
///
/// 수정자 없는 Space·Enter·Tab·Esc 는 낱말 경계(`note_word_boundary`), 영문 모드의 글자 키는 낱말 안
/// 글자(`note_text_committed`)다. 홀로 쌍초성 풀어쓰기의 "앞 글자 없음" 판정에만 쓰이는 표시이며
/// 조합·확정 상태는 바꾸지 않는다. 수정자 단독·Ctrl/Alt/Super 조합(단축키)은 건드리지 않는다.
pub fn note_passthrough_key(ctx: &mut ImeContext, vkey: u32, key_state: *const u8) {
    let keycode = KeyCode::from_win32_vk(unim_num::loword(vkey as usize));
    // 고정키 잔류 수정자는 TSF(`key_handler.rs`)와 같이 걸러 본다(전환 뒤 Enter 에 남은 Alt).
    let modifiers = ctx.engine.peek_sticky_masked_modifiers(get_modifier_state(key_state));
    if keycode.is_modifier() || modifiers.control || modifiers.alt || modifiers.super_key {
        return;
    }
    if matches!(
        keycode,
        KeyCode::Space | KeyCode::Enter | KeyCode::Tab | KeyCode::Escape
    ) {
        ctx.engine.note_word_boundary();
    } else if ctx.engine.input_category() == InputCategory::English && keycode.is_character_key() {
        ctx.engine.note_text_committed();
    }
}

/// Result of feeding one key through the engine (the commit/preedit drain).
///
/// This is the IMM32 analogue of the `key_handler.rs:307-407` flow: call
/// `press_key`, then drain `commit_str` (clearing it) and read `preedit_str`.
/// `composition.rs` turns this pair into the COMPOSITIONSTRING + transmsgs.
pub struct KeyFeed {
    /// Whether the engine consumed the key (drives `ImeToAsciiEx` semantics /
    /// fallthrough decisions).
    pub consumed: bool,
    /// Newly committed (result) text this keystroke, already drained from the
    /// engine. Empty when nothing was committed.
    pub commit: String,
    /// Current preedit (composition) text after the keystroke.
    pub preedit: String,
    /// Whether the preedit changed (engine flag, passed through for callers).
    pub preedit_changed: bool,
    /// Whether commit changed (engine flag).
    pub commit_changed: bool,
}

/// Feed one key into the engine and drain its output.
///
/// Mirrors the non-fallback branch of `KeyDown::handle`:
///   `press_key` → if `commit_changed` take+clear `commit_str` → read `preedit_str`.
/// MUTATES the engine — call only from `ImeToAsciiEx`, never from the probe.
pub fn feed_key(ctx: &mut ImeContext, cfg: &mut Config, vkey: u32, key_state: *const u8) -> KeyFeed {
    let keycode = KeyCode::from_win32_vk(unim_num::loword(vkey as usize));
    let modifiers = get_modifier_state(key_state);

    // Global 한/영 공유: 키 처리 전에 다른 프로세스의 변경을 채택하고(ImeProcessKey 가 이미 했다면 no-op),
    // 처리 뒤 바뀐 최종 카테고리를 게시한다(한/영 키·자동 영문·ATF 포함).
    adopt_shared_mode(ctx, cfg, false);
    let prev_category = ctx.engine.input_category();
    let result = ctx.engine.press_key(keycode, modifiers, cfg);
    publish_shared_mode(ctx, cfg, prev_category);

    // ── ATF 토글 핫키 드레인 (press_key 매칭분 소비) ──
    // press_key 가 매칭한 ATF 토글을 여기서 소비해 config 플래그를 제자리 반전하고
    // 영속화한다. enabled/forward/reverse 는 press_key/should_consume 이 매 키 config
    // 에서 직접 읽으므로(엔진 캐시 아님) in-memory 반전만으로 다음 키부터 즉시 효력이
    // 난다. save_to_default_path 는 영속화 + 타 앱 전파용.
    //
    // TSF(text_service.rs)와 달리 IMM32 에는 config mtime 폴링·langbar·비프 인프라가
    // 없으므로 mtime 스냅샷 갱신과 차등 비프는 이식하지 않는다(자기 저장을 재감지하는
    // 폴링 자체가 없어 스퓨리어스 엔진 재생성 문제도 발생하지 않는다). 저장 실패는
    // IMM32 로깅 관례대로 로그만 남기고 삼킨다.
    let toggled = ctx.engine.take_atf_toggle();
    // 읽기부터 저장까지 잠가 다른 프로그램의 저장을 덮지 않는다. 잠깐 기다려 못 잡으면 그냥 저장한다.
    let lock = toggled.map(|_| Config::lock_default_file(std::time::Duration::from_millis(200)));
    if let Some(Err(e)) = &lock {
        crate::register::dbg_log(&format!("설정 잠금 실패, 잠그지 않고 저장: {e:?}"));
    }
    if toggled == Some(AtfToggleKind::Keypad) {
        // 이 창의 엔진은 설정을 다시 읽지 않는다(키패드 자판도 지원하지 않는다). 다른 앱에 알리기만 한다.
        let mut disk = Config::load_from_default_path();
        disk.engine.toggle_keypad();
        if let Err(e) = disk.save_to_default_path() {
            crate::register::dbg_log(&format!("숫자패드 입력 토글 저장 실패: {e:?}"));
        }
    } else if let Some(kind) = toggled {
        // 이 창은 설정을 다시 읽지 않으므로 뒤집는 기준은 이 창에서 지금 듣는 값이다.
        let now_on = {
            let atf = &mut cfg.engine.auto_typefix;
            let flag = match kind {
                AtfToggleKind::Enabled => &mut atf.enabled,
                AtfToggleKind::Forward => &mut atf.forward,
                AtfToggleKind::Reverse | AtfToggleKind::Keypad => &mut atf.reverse,
            };
            *flag = !*flag;
            *flag
        };
        // cfg 는 앱을 켤 때 읽은 값이다(리로드 없음). 통째로 쓰면 그 뒤에 바꾼 설정이 되돌아가므로
        // 디스크 최신 값에 이 플래그만 얹어 저장한다.
        let mut disk = Config::load_from_default_path();
        let atf = &mut disk.engine.auto_typefix;
        match kind {
            AtfToggleKind::Enabled => atf.enabled = now_on,
            AtfToggleKind::Forward => atf.forward = now_on,
            AtfToggleKind::Reverse | AtfToggleKind::Keypad => atf.reverse = now_on,
        }
        if let Err(e) = disk.save_to_default_path() {
            crate::register::dbg_log(&format!("ATF 토글 config 저장 실패: {e:?}"));
        }
        crate::register::dbg_log(&format!("feed_key: ATF 토글 핫키 {kind:?} → on={now_on}"));
    }
    drop(lock);

    let commit = if result.commit_changed {
        let c = ctx.engine.commit_str().to_string();
        ctx.engine.clear_commit();
        c
    } else {
        String::new()
    };
    let preedit = ctx.engine.preedit_str().to_string();

    KeyFeed {
        consumed: result.consumed,
        commit,
        preedit,
        preedit_changed: result.preedit_changed,
        commit_changed: result.commit_changed,
    }
}
