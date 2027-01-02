//! 키 이벤트 처리 — VK → `KeyCode` → `InputEngine`

use std::sync::atomic::{AtomicUsize, Ordering};

use windows::core::BOOL;
use windows::Win32::Foundation::{WPARAM, RECT};
use windows::Win32::UI::TextServices::{ITfContext, ITfContextView, TF_SELECTION, ITfCompositionSink};

use unim::config::{Config, InputCategory};
use unim::input_engine::{HanjaReplacement, HanjaSource, InputEngine, InputResult};
use unim::keycode::{KeyCode, ModifierState};

use crate::auto_typefix::{self, AutoFixApply, AutoTypeFixState, UndoKey};
use crate::compartment;
use crate::composition::{self, CompositionManager, ReplaceOutcome};
use crate::popup_ipc::{to_render_state, PopupClient, RevEnvelope, RevEvent};
use crate::preedit_window::PreeditWindow;
use crate::snippet_gate::TailCheck;

/// [`KeyDown::handle`] 의 반환 — eaten + b1 Phase2 플러시 예약 신호.
///
/// `schedule_flush=true` 이면 순방향/역방향 synth 폴백이 Phase1(BS×N)만 수행하고
/// `PendingInsert` 를 적재했으므로, 호출부(`text_service`)가 `SetTimer` 로 Phase2 삽입을
/// 예약해야 한다.
#[derive(Default)]
pub struct KeyDownOutcome {
    pub eaten: bool,
    pub schedule_flush: bool,
    /// 오버레이 폴백(composition 미지원 앱) 경로로 진입해 이 키에서 ATF(자동교정)가
    /// 조용히 비활성화됐음을 호출부에 알리는 신호. `text_service` 가 이를 받아
    /// **앱(HWND)당 1회** 로그 + 랭바 툴팁/스크린리더로 "이 앱은 자동교정 제한"을
    /// 고지한다(과도 알림 방지=HWND 기억). 폴백 외 경로에서는 항상 false.
    pub atf_fallback: bool,
    /// 상용구 키가 호출부에 남긴 뒤처리(락을 모두 푼 뒤 한다).
    pub snippet: SnippetFollowup,
}

/// 상용구 키 처리 뒤 호출부가 락 밖에서 할 일. 한 키에서 둘 중 하나만 생긴다.
#[derive(Default)]
pub enum SnippetFollowup {
    #[default]
    None,
    /// 상용구 등록 단축키가 눌렸다 — 등록 창에 넘길 선택 글(없으면 빈 문자열). 호출부가 락을 정리한
    /// 뒤 `register::launch_snippet_register` 로 창을 띄운다. 글 평문은 로그에 남기지 않는다.
    Register(String),
    /// 상용구 되돌리기 키(Shift+Backspace)를 `OnTestKeyDown` 이 이미 먹었는데 문서 대조로 거부됐다 —
    /// 사용자의 Backspace 가 사라지지 않도록 호출부가 락 밖에서 Backspace 한 번을 보낸다.
    /// 엔진 꼬리는 비웠으므로 다시 들어온 키는 되돌리기로 잡히지 않고 앱으로 간다.
    Backspace,
}


/// 현재 Win32 수정자 키 상태를 조회합니다.
///
/// 우리가 다시 보낸 사용자 키(`synth_input::requeue_user_key`)를 처리하는 동안에는 그 키를 처음 쳤을 때의
/// 값으로 본다 — 다시 올 때는 Shift 를 이미 뗐거나 `CapsLock` 을 바꿨거나 다음
/// 단축키 때문에 Ctrl 을 새로 눌렀을 수 있다.
/// Ctrl·Alt·Win 조합은 다시 보내지 않으므로 셋은 늘 뗀 상태다.
pub fn get_modifier_state() -> ModifierState {
    crate::synth_input::requeued_modifiers()
        .unwrap_or_else(unim_windows_common::modifier::modifier_state_live)
}

/// 눌러도 글과 캐럿이 그대로인 키인가: 수정자, CapsLock·NumLock·ScrollLock, Pause(0x13)·
/// PrintScreen(0x2C), 볼륨(0xAD-0xAF)·재생(0xB0-0xB3).
pub fn leaves_text_alone(vk: u16) -> bool {
    KeyCode::from_win32_vk(vk).is_modifier()
        || matches!(vk, 0x10..=0x14 | 0x2C | 0x90 | 0x91 | 0xAD..=0xB3)
}

/// 호스트 프로세스가 UNIM 자체 설정 GUI(unim-settings.exe)인지 — 프로세스 상수라 1회
/// 계산 캐시. DLL 은 자신이 로드된 프로세스에서 동작하므로 `current_exe` 가 곧 호스트 exe 다.
/// 설정 앱의 영문 글쇠는 자판이 글자를 바꿀 때만 소비한다(`snippet_gate::english_char_consumed`).
fn is_own_gui_host() -> bool {
    use std::sync::OnceLock;
    static CACHE: OnceLock<bool> = OnceLock::new();
    *CACHE.get_or_init(|| {
        std::env::current_exe()
            .ok()
            .and_then(|p| p.file_name().and_then(|n| n.to_str()).map(str::to_ascii_lowercase))
            .is_some_and(|name| name == "unim-settings.exe")
    })
}

/// 후보 팝업이 떠 있을 때 이 키를 먹을까.
fn popup_consumes_key(engine: &InputEngine, keycode: KeyCode, modifiers: ModifierState) -> bool {
    // Ctrl/Alt/Super 조합은 팝업 중에도 통과 (시스템 단축키 허용).
    // RightAlt 토글키도 Alt 비트를 세우므로 팝업 중엔 여기서 통과된다(종전 동작).
    if modifiers.control || modifiers.alt || modifiers.super_key {
        return false;
    }
    // 한자키 재타도 소비해야 OnKeyDown 이 불려 엔진이 대상을 접미 축소한다
    // (HANJA_WORD_SPEC Q7(a)). 사용자 설정 hanja_keys 라 고정 목록에 넣을 수 없다.
    // 한국어 모드의 문자 키도 소비한다 — 통과시키면 OnKeyDown 이 안 불려 POPUP_SPEC 「기타 키:
    // 닫고 재처리」가 안 되고, 키가 팝업을 연 채 앱으로 곧장 간다(재변환 선택이 「/」 로 대체,
    // 2026-11-19 VM 실측). 영문 모드는 종전대로(winit 설정 창 영문 통과 예외 보존).
    is_popup_key(keycode)
        || engine.wants_keypad(keycode, modifiers)
        || engine.is_hanja_key(keycode)
        || (engine.input_category() == InputCategory::Korean && keycode.is_character_key())
}

/// `OnTestKeyDown`: 이 키를 소비할지 판단합니다.
#[allow(clippy::too_many_lines)] // 소비 판정을 위에서 아래로 한 번에 읽는다
pub fn test_key_down(
    engine: &mut InputEngine,
    config: &Config,
    wparam: WPARAM,
    context: Option<&ITfContext>,
    popup_active: bool,
) -> bool {
    let vk = unim_num::loword(wparam.0);
    let keycode = KeyCode::from_win32_vk(vk);
    // 고정키(Sticky Keys) 래치 잔류 마스킹 미리보기(비소비). 수정자 토글키(RightAlt
    // 등)로 전환이 성사된 직후라면, 고정키가 다음 키에 세워둔 잔류 수정자 비트를 지운
    // 사본으로 소비 판정을 한다. 이렇게 해야 전환 직후 첫 문자키가 아래 단축키 가드
    // (control||alt||super)에 걸려 앱으로 새지 않고 IME 로 소비(→OnKeyDown 발화)된다.
    // 실제 비트 제거·마스크 소비는 press_key(OnKeyDown)가 하며, 여기선 peek 만 한다.
    // 마스크 미예약(평소 경로)이면 원본과 바이트 동일 — 무회귀.
    let modifiers = engine.peek_sticky_masked_modifiers(get_modifier_state());

    // [imm32 진입 진단] OnTestKeyDown 무조건 진입 로그. KakaoTalk/아래아한글에서
    // 키가 sink 에 아예 도달하는지(=이 줄이 찍히는지) 재현 확인용.
    crate::register::dbg_log_ev!(
        "OnTestKeyDown ENTER",
        "OnTestKeyDown ENTER vk=0x{:02X} ctrl={} alt={} shift={} super={}",
        vk, modifiers.control, modifiers.alt, modifiers.shift, modifiers.super_key
    );

    // 설정된 한/영 전환키 여부 (엔진과 동일 판정). RightAlt 같은 수정자 토글키도
    // 포함되므로 is_modifier 가드보다 먼저 구한다.
    let is_toggle = engine.is_toggle_key(keycode);

    // 수정자 키만 누른 경우 통과 — 단, 토글키(RightAlt 등)는 아래에서 소비 판정.
    if keycode.is_modifier() && !is_toggle {
        return false;
    }

    // ── TSF keyboard-disabled 컨텍스트 게이트 ──────────────────────────────
    //
    // 호스트가 "이 문서는 입력을 받지 않는다"고 표시한 컨텍스트
    // (Chromium `InitializeDisabledContext`: 편집 요소 미포커스 · 비밀번호 칸)에서는
    // 아래의 모든 소비 판정을 건너뛰고 키를 앱으로 흘려보낸다. 이 게이트가 없으면
    // 한글 모드일 때 문자키를 무조건 소비해 Chrome 의 스페이스 스크롤 · `/` 검색 ·
    // j/k 이동 같은 단축키가 전부 죽는다(MS 입력기에는 없는 현상).
    //
    // 예외(keyboard_disabled_allows): 한/영 전환키와 ATF 토글 핫키는 종전대로 소비한다.
    // 통과시키면 대부분의 호스트가 `OnKeyDown` 을 부르지 않아 토글/핫키 자체가 죽는다
    // (아래 is_toggle · is_atf_hotkey 분기의 주석과 같은 논리).
    //
    // 팝업 활성 중에는 게이트를 적용하지 않는다 — 비활성 컨텍스트에서 후보 팝업이
    // 열려 있을 일은 없지만, 만약 열려 있다면 내비게이션 키를 계속 소비해야 팝업이
    // 조작 불능이 되지 않는다(안전측 폴백, 종전 동작 유지).
    //
    // 참고: `text_service` 의 `OnTestKeyDown` 이 더 앞에서 같은 게이트를 적용하므로
    // 실사용 경로에서는 여기 도달하기 전에 결정된다. 이 블록은 해당 선행 게이트를
    // 타지 않는 직접 호출 경로에 대한 방어선이다.
    if !popup_active && compartment::context_keyboard_disabled(context) {
        return crate::key_gate::keyboard_disabled_allows(
            is_toggle,
            keycode.is_modifier(),
            engine.is_atf_hotkey(keycode, modifiers),
            modifiers,
        );
    }

    // Ctrl+Shift+Space: 수동 AutoTypeFix 소비
    if modifiers.control && modifiers.shift && keycode == KeyCode::Space {
        return true;
    }

    // 팝업 활성 시: 팝업 내비게이션 키를 모두 소비
    // (엔진이 press_key 내부에서 process_popup_key 로 처리)
    if popup_active {
        return popup_consumes_key(engine, keycode, modifiers);
    }

    // 한/영 전환 키는 소비 — RightAlt 같은 수정자 토글키도 포함하되, 단축키 조합
    // (Ctrl/Super, 또는 토글키가 수정자가 아닌데 Alt)일 때는 제외한다.
    // (엔진 press_key 의 토글 판정과 정확히 일치시켜, 소비 여부와 실제 토글 동작이
    //  어긋나지 않게 한다 — 어긋나면 RightAlt 가 먹히기만 하고 토글은 안 되는 버그.)
    if is_toggle {
        let shortcut_combo = modifiers.control
            || modifiers.super_key
            || (modifiers.alt && !keycode.is_modifier());
        if !shortcut_combo {
            return true;
        }
    }

    // AutoTypeFix 토글 단축키도 소비 — press_key 의 atf_hotkey_kind 와 동일한
    // **수정자 정확-일치** 판정이라 Linux 와 같은 조합(기본 `Shift+F8`, `Ctrl+F7`
    // 등)이 그대로 동작한다. 소비하지 않으면(OnTestKeyDown=FALSE) 대부분의 앱이
    // OnKeyDown 을 호출하지 않아 press_key 자체가 불리지 않고 핫키가 죽는다
    // (is_toggle 선례 — engine.rs is_atf_hotkey 주석 명시). 정확-일치라 조합의 맨
    // base 키(맨 F8)나 미설정 조합은 소비되지 않고, 목록이 비면 항상 false → 무회귀.
    // 이 분기는 아래 Ctrl/Alt/Super 통과보다 앞서야 조합 핫키가 살아남는다.
    if engine.is_atf_hotkey(keycode, modifiers) {
        return true;
    }

    // 상용구 등록·되돌리기 단축키 — ATF 핫키와 같은 이유로 여기서 소비해야 OnKeyDown 이 불린다.
    // 수정자 상태는 이 시점의 실제 값(`get_modifier_state`)으로 정확 일치를 본다. 소비 판정과 엔진
    // `press_key` 처리가 어긋나면 키만 사라지므로(되돌리기는 조합·팝업 중이면 엔진이 안 받는다)
    // `snippet_gate` 가 엔진 쪽 조건과 맞춘다. 비밀번호 칸은 엔진 판정이 이미 false 다.
    // 이 분기는 아래 Ctrl/Alt/Super 통과보다 앞서야 등록 단축키(기본 Ctrl+Shift+F8)가 살아남는다.
    if crate::snippet_gate::register_key_consumed(
        engine.is_snippet_register_key(keycode, modifiers),
        popup_active,
    ) || crate::snippet_gate::undo_key_consumed(
        engine.is_snippet_undo_armed(keycode, modifiers),
        crate::snippet_gate::UndoBusy {
            composing: engine.is_composing(),
            english_hold: false,
            popup: popup_active,
        },
    ) {
        return true;
    }

    // 키패드 자판이 켜져 있으면 숫자패드 글쇠도 소비한다(영문 숫자패드가 꺼져 있으면 영문 모드에서는 `/` 만).
    if engine.wants_keypad(keycode, modifiers) {
        return true;
    }

    // D-1: 자동 영문 전환 "조합" 트리거(`key:Ctrl+B` 등) 판정 — 매칭 시 엔진
    // 입력 카테고리만 영문으로 전환한다(멱등, 커밋 부작용 없음 — 헬퍼 문서 참조).
    // eaten 은 그대로 false 로 둔다: 이 키는 앱이 받아야 한다(tmux prefix Ctrl+B 등).
    // 이 호출이 없으면 — 대부분의 호스트가 eaten=false 인 키에 대해 OnKeyDown 을
    // 아예 부르지 않으므로 — 엔진이 조합 트리거를 영영 관찰 못 해 자동 영문 전환이
    // 조용히 무시된다(CHANGELOG 결함). Word 류처럼 OnTestKeyDown 이 같은 키에 대해
    // 투기적으로 여러 번 불려도 헬퍼가 멱등이라 안전하다.
    engine.try_auto_english_combo(keycode, modifiers);

    // Ctrl/Alt/Super 조합은 통과 (단축키)
    if modifiers.control || modifiers.alt || modifiers.super_key {
        return false;
    }

    // 한자키 — 사용자 설정 `hanja_keys`(기본 Hanja·F9)를 엔진과 같은 기준으로 판정한다.
    // 고정 목록이면 F3 등 다른 키로 바꾼 사용자는 OnTestKeyDown 에서 탈락해, 사전
    // 확인을 거치는 앱(winit/Slint 설정 창 등)에서 OnKeyDown 이 불리지 않는다.
    if engine.is_hanja_key(keycode) {
        return true;
    }

    // 한국어 모드: 문자 키 소비
    if engine.input_category() == InputCategory::Korean && keycode.is_character_key() {
        return true;
    }

    // 영문 모드 + ATF 순방향 ON: 문자 키를 소비해 IME 경로로 커밋한다.
    // 소비하지 않으면(OnTestKeyDown=FALSE) 대부분의 앱이 OnKeyDown 을 아예
    // 호출하지 않아 ATF 가 영문 키를 관찰할 수 없다 — IMM32 앱에서 순방향이
    // 무반응이던 원인. 엔진은 영문 문자를 consumed=true/commit='x' 로 직접
    // 커밋하므로(메모장 검증 경로) 일반 타이핑 결과는 동일하다.
    //
    // 예외: 호스트가 UNIM 자체 설정 GUI(unim-settings.exe)고 영문 자판이 QWERTY 면 소비하지 않고
    // 앱이 직접 받게 둔다. 설정 UI 라 순방향 자동교정 상실은 수용한다(한글 조합 입력은 불변).
    //
    // 상용구도 영문으로 친 약어를 엔진이 봐야 하므로 같은 이유로 소비한다(`snippet_enabled` 는
    // 호스트가 설정·제외 앱·색인 유무로 정한다 — 등록된 상용구가 없으면 종전 동작 그대로).
    // 영문 자판이 QWERTY 가 아니면(Colemak 등) 글자를 바꿔 넣는 것이 엔진이라 늘 소비한다.
    if engine.input_category() == InputCategory::English
        && keycode.is_character_key()
        && crate::snippet_gate::english_char_consumed(
            &config.engine,
            engine.snippet_enabled(),
            // 비밀번호/PIN 필드에서는 소비하지 않는다 — 소비하면 OnKeyDown 경로로 영문 키가
            // ATF 버퍼에 관찰돼 비번 키스트로크가 잔류한다. 미소비 시 앱이 문자를 직접 받아
            // (영문 강제 상태) 정상 입력되며 IME 무접촉.
            engine.content_purpose().should_block_hangul(),
            is_own_gui_host(),
        )
    {
        return true;
    }

    // 영문 모드의 글자 키가 위 소비 조건에 못 들어 앱으로 직행하는 경우(ATF 순방향 꺼짐·자체 설정
    // GUI): 엔진은 이 글자를 못 보지만 낱말 안 글자다 — 홀로 쌍초성 풀어쓰기가 "hi" 뒤 한/영
    // 전환 직후 쌍자음을 풀지 않게 알린다(비밀번호 칸은 엔진이 무시한다).
    if engine.input_category() == InputCategory::English && keycode.is_character_key() {
        engine.note_text_committed();
    }

    // 조합 중: Backspace, Space, Enter 등 소비
    if engine.is_composing() {
        matches!(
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
        ) || keycode.is_character_key() // 숫자패드로 치는 중인 영문 글자를 먼저 확정해야 차례가 맞는다
    } else {
        // 음성(Windows): 듣는 중 맨 Esc 는 엔진이 소비하고 멈춤 신호를 세우므로(`try_voice_stop`)
        // OnKeyDown 이 불리게 먹는다. 조합·팝업 중이면 위에서 이미 갈렸고, 비밀번호 칸은 엔진이 안 먹는다.
        let voice_stop =
            crate::voice_gate::voice_stop_key(crate::voice_commit::active(), keycode, modifiers)
                && !engine.content_purpose().should_block_hangul();
        // 조합이 없을 때의 Space·Enter·Tab·Esc 는 엔진에 닿지 않고 앱으로 곧장 간다. 낱말 경계이므로
        // 엔진에 알린다(홀로 쌍초성 풀어쓰기의 "앞 글자 없음" 판정). 음성 중지 Esc 는 경계가 아니다.
        // 이 지점은 Ctrl/Alt/Super 조합이 이미 걸러진 뒤다.
        if !voice_stop
            && matches!(
                keycode,
                KeyCode::Space | KeyCode::Enter | KeyCode::Tab | KeyCode::Escape
            )
        {
            engine.note_word_boundary();
        }
        voice_stop
    }
}

/// 조합 중 "확정 후 앱으로 통과"시켜야 하는 네비게이션/기능 키.
///
/// `OnTestKeyDown` 에서 이 키들은 현재 composition 을 확정하고 pIsEaten=FALSE 로
/// 흘려보낸다(NavilIME 패턴). 그래야 `OnKeyDown` 이 호출되지 않아 키가 IME 에
/// 먹히지 않고, 앱이 Enter(개행)·화살표(커서 이동)·Tab·Esc 를 직접 처리한다.
/// (commit 을 `OnKeyDown` 에서 한 뒤 false 를 반환하면 CUAS 가 이미 test 단계에서
/// claim 된 키를 앱으로 흘려보내지 않아 동작하지 않는다.) 팝업 활성 시에는
/// 이 키들이 후보 내비게이션용이므로 적용하지 않는다(호출부에서 가드).
pub fn is_commit_passthrough_key(keycode: KeyCode) -> bool {
    matches!(
        keycode,
        KeyCode::Enter
            | KeyCode::Tab
            | KeyCode::Escape
            | KeyCode::Left
            | KeyCode::Right
            | KeyCode::Up
            | KeyCode::Down
            | KeyCode::Home
            | KeyCode::End
            | KeyCode::PageUp
            | KeyCode::PageDown
    )
}

/// 넘패드(NumLock ON) 숫자/기호 키의 Win32 VK 인지 판단.
///
/// VK_NUMPAD0..9(0x60-0x69) + `VK_MULTIPLY/ADD/SEPARATOR/SUBTRACT/DECIMAL/DIVIDE`
/// (0x6A-0x6F). 이 글쇠들은 `is_character_key()=false` 라, 조합 중 `OnTestKeyDown` 의 문자/네비/커밋
/// 패스쓰루 게이트를 전부 통과하지 못한다. 그 결과 `OnKeyDown` 이 호출되지 않아
/// 한글이 확정되지 않은 채 앱이 넘패드 문자를 먼저 받아 입력 순서가 역전된다.
/// 이 헬퍼로 식별해 조합을 먼저 확정(`commit_for_passthrough`)한 뒤 FALSE 로
/// 통과시켜 "한글 확정 → 넘패드 문자" 의 올바른 순서를 맞춘다. 키패드 자판이 가져가는
/// 글쇠(`InputEngine::wants_keypad`)는 호출부가 먼저 거른다.
///
/// `NumLock` OFF 면 같은 물리 키가 `VK_HOME/VK_LEFT` 등 다른 VK 로 오므로
/// (0x60-0x6F 범위 밖) 별도 `NumLock` 검사가 필요 없다 — 그 경우는 기존
/// navkey(`is_commit_passthrough_key`) 경로가 동일하게 확정·통과한다.
pub fn is_numpad_vk(vk: u16) -> bool {
    (0x60..=0x6F).contains(&vk)
}

/// 팝업 활성 시 소비해야 할 키인지 판단.
///
/// 엔진의 `keycode_to_popup_key` 매핑과 동일한 범위를 소비한다.
fn is_popup_key(keycode: KeyCode) -> bool {
    matches!(
        keycode,
        // 숫자 직접 선택
        KeyCode::Num1
            | KeyCode::Num2
            | KeyCode::Num3
            | KeyCode::Num4
            | KeyCode::Num5
            | KeyCode::Num6
            | KeyCode::Num7
            | KeyCode::Num8
            | KeyCode::Num9
            // 방향키 내비게이션
            | KeyCode::Up
            | KeyCode::Down
            | KeyCode::Left
            | KeyCode::Right
            // 페이지 이동
            | KeyCode::PageUp
            | KeyCode::PageDown
            | KeyCode::Home
            | KeyCode::End
            // 기능키
            | KeyCode::Enter
            | KeyCode::Escape
            | KeyCode::Tab
            | KeyCode::Space    // 북마크 토글
            | KeyCode::Backspace
            | KeyCode::Period   // 9x9 ↔ compact 토글
            // 컬럼 점프: Q~O (물리 위치 기준)
            | KeyCode::Q
            | KeyCode::W
            | KeyCode::E
            | KeyCode::R
            | KeyCode::T
            | KeyCode::Y
            | KeyCode::U
            | KeyCode::I
            | KeyCode::O
            // 이모지 카테고리 단축키: A~L (홈 행)
            | KeyCode::A
            | KeyCode::S
            | KeyCode::D
            | KeyCode::F
            | KeyCode::G
            | KeyCode::H
            | KeyCode::J
            | KeyCode::K
            | KeyCode::L
    )
}

/// composition range 의 스크린 좌표를 구한다.
/// 실패 시 `None` 반환 → 호출자에서 마우스 커서 fallback.
fn get_composition_screen_pos(context: &ITfContext, tid: u32) -> Option<(i32, i32)> {
    unsafe {
        let view: ITfContextView = context.GetActiveView().ok()?;
        // 현재 selection range 를 구한다.
        // GetSelection(ec, ulindex, pselection, pcfetched) — ulindex: TF_DEFAULT_SELECTION(u32::MAX)
        let mut sel = TF_SELECTION::default();
        let mut fetched: u32 = 0;
        context
            .GetSelection(u32::MAX, 1, std::slice::from_mut(&mut sel), &raw mut fetched)
            .ok()?;
        if fetched == 0 {
            return None;
        }
        // ManuallyDrop 에서 소유권을 가져와 범위 끝에서 Release 되게 한다(빌리기만 하면 누수).
        let range = std::mem::ManuallyDrop::take(&mut sel.range)?;
        let mut rect = RECT::default();
        let mut clipped = BOOL::default();
        view.GetTextExt(tid, &range, &raw mut rect, &raw mut clipped)
            .ok()?;
        // 텍스트 rect 의 아래쪽 왼쪽을 팝업 위치로 사용
        Some((rect.left, rect.bottom))
    }
}

/// composition range 의 스크린 rect 전체(left, top, right, bottom, 물리 픽셀)를 구한다.
/// 후보 팝업 캐럿 앵커링(돋보기 추종)용 — `RenderState.caret_rect` 에 담아 렌더러로 보낸다.
/// `GetTextExt` 미지원·실패 앱은 `None` → 렌더러가 모니터 중앙으로 폴백.
/// 성공했으나 전(全) 0 rect(초기화 안 됨)면 무효로 보고 `None`.
fn get_composition_screen_rect(context: &ITfContext, tid: u32) -> Option<(i32, i32, i32, i32)> {
    unsafe {
        let view: ITfContextView = context.GetActiveView().ok()?;
        let mut sel = TF_SELECTION::default();
        let mut fetched: u32 = 0;
        context
            .GetSelection(u32::MAX, 1, std::slice::from_mut(&mut sel), &raw mut fetched)
            .ok()?;
        if fetched == 0 {
            return None;
        }
        // ManuallyDrop 에서 소유권을 가져와 범위 끝에서 Release 되게 한다(빌리기만 하면 누수).
        let range = std::mem::ManuallyDrop::take(&mut sel.range)?;
        let mut rect = RECT::default();
        let mut clipped = BOOL::default();
        view.GetTextExt(tid, &range, &raw mut rect, &raw mut clipped).ok()?;
        // 전 0 rect = GetTextExt 성공했으나 좌표 미산출(일부 앱) → 무효 처리.
        if rect.left == 0 && rect.top == 0 && rect.right == 0 && rect.bottom == 0 {
            return None;
        }
        Some((rect.left, rect.top, rect.right, rect.bottom))
    }
}

/// 누른 키 한 번의 정체와 진입 시점에 정해지는 값.
#[derive(Clone, Copy)]
struct Key {
    vk: u16,
    keycode: KeyCode,
    modifiers: ModifierState,
    /// ATF 관찰·교정·undo 를 허용하는가(비밀번호/PIN 칸이면 false).
    atf_active: bool,
    /// 키패드 자판이 가져가는 숫자패드 글쇠인가.
    pad: bool,
}

/// 엔진이 키를 처리하기 직전의 상태.
#[derive(Clone, Copy)]
struct Before {
    was_composing: bool,
    prev_mode: InputCategory,
}

/// `OnKeyDown` 한 번: 실제 키 처리 + 조합 갱신 + 팝업 라우팅 + `AutoTypeFix`.
pub struct KeyDown<'a> {
    pub engine: &'a mut InputEngine,
    pub config: &'a Config,
    pub comp_mgr: &'a mut CompositionManager,
    pub popup: &'a mut PopupClient,
    pub preedit_win: &'a mut Option<PreeditWindow>,
    pub atf_state: &'a mut AutoTypeFixState,
    pub context: &'a ITfContext,
    pub tid: u32,
    pub wparam: WPARAM,
    pub comp_sink: &'a ITfCompositionSink,
    /// composition 미지원 앱(wezterm 등) 폴백 모드. `text_service` 가 전달.
    pub composition_unsupported: bool,
    /// 폴백 모드에서 문서에 떠있는 미확정 글자 수 (다음 키에서 지울 양).
    pub fallback_pending: &'a AtomicUsize,
    /// Phase 4 — 포커스 창이 `cuas_windows` 에 학습된 즉시-terminate(CUAS/IMM32 브리지) 앱인지.
    /// true 면 영문 라이브 보유를 하지 않는다(B2 즉시-terminate 학습 재발 차단). Word 는
    /// 정식 TSF 앱이라 `cuas_windows` 미등록 불변식 → 항상 false(방어적 게이트).
    pub known_cuas: bool,
    /// 현재 문서가 정식 TSF 문서로 확정됐는지(`DOC_STANDARD`). 조합 selection 스타일 판정용.
    pub standard_doc: bool,
    /// 한자 재변환 결과(`HANJA_WORD_SPEC` §2.4c) — `text_service` 가 락 밖에서 앱에 물어 얻었다.
    /// `Some` 이면 앱이 그 단어를 이미 선택했다.
    pub reconv: Option<&'a crate::reconvert::ReconvWord>,
    /// 재변환이 남긴 앱 선택의 원문(팝업이 확정 없이 닫히면 다시 쳐서 푼다).
    pub reconv_live: &'a mut Option<String>,
}

impl KeyDown<'_> {
    /// 키 하나를 처리한다.
    pub fn handle(mut self) -> KeyDownOutcome {
        let outcome = self.process();
        self.atf_state.remember_live(self.engine.preedit_str());
        outcome
    }

    #[allow(clippy::too_many_lines)] // 키 처리 단계를 차례대로 적는다
    fn process(&mut self) -> KeyDownOutcome {
        let vk = unim_num::loword(self.wparam.0);
        let keycode = KeyCode::from_win32_vk(vk);
        let modifiers = get_modifier_state();

        self.forget_closed_reconvert();

        // 비밀번호/PIN 필드 여부 — AutoTypeFix 전 경로 런타임 AND-게이트. content_purpose 는
        // OnSetFocus 에서 세팅되어 키 처리 중 불변이므로 진입 시 1회 산출한다. false 면 ATF
        // 관찰·교정·undo 를 모두 차단해 비번 키스트로크가 어떤 버퍼·학습에도 잔류하지 않게
        // 한다(수동 토글 상태는 config 무접촉이라 구조적으로 보존 — 이탈 시 자동 복원).
        let atf_active = !self.engine.content_purpose().should_block_hangul();
        let pad = self.engine.wants_keypad(keycode, modifiers);
        let k = Key { vk, keycode, modifiers, atf_active, pad };

        if modifiers.control && modifiers.shift && keycode == KeyCode::Space {
            return self.manual_typefix();
        }
        if atf_active {
            self.atf_state.continue_learning(keycode, modifiers);
        }
        if let Some(outcome) = self.undo_typefix(k) {
            return outcome;
        }
        if let Some(outcome) = self.handle_english_hold(k) {
            return outcome;
        }

        if let Some(outcome) = self.type_in_own_gui(k) {
            return outcome;
        }

        // ── Backspace 관찰 (blacklist 재트리거 감지용) ──
        // 비번 필드(atf_active=false)에서는 관찰 금지 — recent_corrections 에 잔류 방지.
        if k.atf_active && k.keycode == KeyCode::Backspace {
            auto_typefix::observe_backspace(self.atf_state, &self.config.engine.auto_typefix);
        }

        let (hanja_key_read, reconv_word) = self.feed_hanja_surrounding(k);
        let before = Before {
            was_composing: self.engine.is_composing(),
            prev_mode: self.engine.input_category(),
        };

        // ── 상용구: 이 키 직전 상태 ──
        // 엔진은 조합 중이던 글을 이번 키의 확정으로 보고 `delete_text` 에서 뺀다. 그 글이 문서 안에
        // 조합으로 떠 있었다면 교체 때 함께 지워야 하므로 키 처리 전에 기억한다(영문 보유·오버레이
        // 조합은 따로 다룬다 — `apply_snippet_replacement`). 꼬리가 비어 경계를 모르면 커서 앞
        // 글자를 읽어 엔진에 알린다(엔진은 TSF 가 보지 못하는 키·클릭 뒤 낡은 꼬리를 `snippet_reset`
        // 으로 비우므로, 새 글 시작이 줄 머리·공백 뒤인지는 문서에서만 알 수 있다).
        let snippet_on = k.atf_active && self.engine.snippet_enabled();
        if snippet_on && !k.keycode.is_modifier() {
            crate::caret_guard::note_key();
        }
        let snippet_pre_preedit: String = if snippet_on
            && before.was_composing
            && self.comp_mgr.is_active()
            && !self.composition_unsupported
            && !self.comp_mgr.english_hold_active()
        {
            self.engine.preedit_str().to_string()
        } else {
            String::new()
        };
        let snippet_fed_surrounding = self.feed_snippet_context(k, before);
        self.engine.set_vowel_pull_retract_capable(self.can_retract_for_pull());
        // 조합을 한 글자만 보여 주는 CUAS 문서에서는 키패드 자판이 앞 음절을 붙들지 않는다.
        self.engine.set_keypad_hold(self.composition_unsupported || !self.known_cuas);
        let result = self.engine.press_key(k.keycode, k.modifiers, self.config);
        if self.engine.take_key_backspace() {
            // 조합이 없을 때의 숫자패드 `-`: 앱에 진짜 Backspace 를 보낸다(선택 영역도 지워진다).
            self.atf_state.forget_after_passthrough();
            crate::synth_input::send_key_tap(windows::Win32::UI::Input::KeyboardAndMouse::VK_BACK.0);
            return KeyDownOutcome { eaten: true, ..Default::default() };
        }
        if snippet_fed_surrounding {
            // 한자키가 읽어 넣은 평문과 같은 이유로 키 처리 직후 비운다(공용 엔진에 평문을 남기지 않는다).
            self.engine.set_surrounding_text(String::new(), 0, 0);
        }
        // 상황 알림: 비밀번호 칸이라 한/영 전환이 거부됐다면 이벤트를 남긴다(NOTIFY_SPEC §2.1 E4).
        // `last_toggle_blocked` 는 다음 press_key 진입 때 false 로 돌아가므로(ATF replay 의 press_key 포함)
        // **반드시 이 키의 press_key 직후**에 읽는다. 게이트·표시는 호출자(text_service)가 한다.
        if self.engine.last_toggle_blocked() {
            self.atf_state.note_toggle_blocked();
        }
        if let Some(outcome) = self.take_snippet_register(k) {
            return outcome;
        }
        // 한자키가 읽어 넣은 문서 평문·선택은 대상 해석(press_key) 직후 비운다 — 팝업 확정은
        // surrounding 을 쓰지 않고 Q7(a) 재타는 다시 읽는다. 공용 엔진에 남기면 다른 앱·
        // 수동 typefix 가 stale 선택을 쓰게 된다. 빈 값이라도 surrounding_seen 은 유지된다.
        if hanja_key_read {
            self.engine.set_surrounding_text(String::new(), 0, 0);
            self.engine.set_surrounding_prefix_unverifiable(false);
        }

        let reinject_after_drain = self.settle_reconvert(reconv_word);

        crate::register::dbg_log_ev!(
            &format!(
                "handle_key_down: consumed={} commit_changed={} preedit_changed={} was_composing={} comp_active={}",
                result.consumed, result.commit_changed, result.preedit_changed, before.was_composing, self.comp_mgr.is_active()
            ),
            "handle_key_down: vk=0x{:02X} consumed={} commit_changed={} preedit_changed={} was_composing={} comp_active={}",
            k.vk, result.consumed, result.commit_changed, result.preedit_changed, before.was_composing, self.comp_mgr.is_active()
        );

        // 모드 전환 관찰 (사용자 수동 전환 — ATF 자체 전환과 구분은 process_after_key 내부에서)
        // 비번 필드(atf_active=false)에서는 관찰 금지.
        let current_mode = self.engine.input_category();
        if k.atf_active && before.prev_mode != current_mode {
            auto_typefix::observe_mode_switch(self.atf_state, &self.config.engine.auto_typefix);
        }

        if let Some(word) = reinject_after_drain {
            return self.reinject_key(k, result.consumed, &word);
        }

        if !result.consumed && !result.commit_changed && !result.preedit_changed {
            // 앱이 처리할 키(화살표·Esc·붙여넣기 등) 뒤에는 캐럿 앞이 교정문도, 방금 친 글도 아닐 수
            // 있다. OnTestKeyDown 을 부르지 않는 앱은 여기서만 알 수 있다. 수정자만 누른 것은 Ctrl+Z 의
            // 앞 단계라 뺀다.
            if !leaves_text_alone(k.vk) {
                self.atf_state
                    .note_passthrough(k.keycode, k.modifiers, crate::caret_guard::key_stamp());
            }
            // 되돌릴 글이 없는 팝업(이모지·선택 영역 한자)은 닫히기만 하고 여기로 온다.
            if self.popup.is_active() {
                drain_popup_actions(self.engine, self.popup, None);
            }
            return KeyDownOutcome { eaten: false, schedule_flush: false, ..Default::default() };
        }

        // ── 팝업 액션 drain ──
        // press_key 가 내부적으로 process_popup_key 를 수행했으면 PopupAction 이 쌓임.
        // 액션 루프는 first(Show*)/hide(HidePopup)/flash(★해제) 플래그만 수집하고,
        // 렌더 데이터는 엔진 SoT view_model → to_render_state(§4) → send_render 로 보낸다.
        // 이것이 H3/H4/H5/H9/H14 일괄 해소 지점 (첫 Show 부터 격자·헤더·뜻·★ 정확).
        // 캐럿 rect(조합 range 스크린 좌표)를 함께 넘겨 팝업을 캐럿 하단에 앵커링(돋보기 추종).
        let caret_rect = get_composition_screen_rect(self.context, self.tid);
        drain_popup_actions(self.engine, self.popup, caret_rect);

        if let Some(outcome) = self.apply_engine_replacement(&snippet_pre_preedit) {
            return outcome;
        }

        // ── 단어별 preedit caret 정책 힌트 ──
        // 코어 word 모드(winword.exe 포커스 게이트 = engine.is_word_mode())를 조합 dispatch
        // 직전에 CompositionManager 로 넘긴다. word 모드면 start/update/commit_and_restart 가
        // 조합 selection 을 끝-caret 으로 둬 caret 이 마지막 글자를 따라가고, 그 외에는 기존
        // 전체 range selection(CUAS 즉시-terminate 회피 불변식)을 그대로 쓴다. 코어 한글
        // 조합 로직·ATF·synth 와 무관한 TSF 표시(selection) 분기다.
        // syllable 모드라도 정식 TSF 문서(메모장·WPF)는 끝-caret 을 쓴다(전체 range selection 이
        // 밑줄을 가림). CUAS·판정 불가는 전체 range 유지 — `use_end_caret_selection`.
        self.comp_mgr.set_selection_style(
            self.engine.is_word_mode(),
            self.composition_unsupported || self.known_cuas,
            self.standard_doc,
        );

        // ── commit / preedit 처리 ──
        // atf_fallback: 오버레이 폴백 경로에서 ATF 를 조용히 끈 순간을 호출부에 알리는 신호(앱당 1회 고지용).
        let (commit, preedit, atf_fallback) = if self.composition_unsupported {
            (None, None, self.render_overlay(result))
        } else {
            let (commit, preedit) = self.render_in_document(result, k, before);
            (commit, preedit, false)
        };

        let schedule_flush = self.run_typefix(k, before, commit.as_deref(), preedit.as_deref());
        KeyDownOutcome {
            eaten: result.consumed,
            schedule_flush,
            atf_fallback,
            ..Default::default()
        }
    }

    /// 수정자 없이(또는 Shift 만으로) 정한 UNIM 단축키인가. 글자로 넣지 않고 엔진에 맡긴다.
    fn is_plain_hotkey(&self, k: Key) -> bool {
        let (key, m) = (k.keycode, k.modifiers);
        self.engine.is_toggle_key(key)
            || self.engine.is_hanja_press(key, m)
            || self.engine.is_atf_hotkey(key, m)
            || self.engine.is_voice_hotkey(key, m)
            || self.engine.is_snippet_register_key(key, m)
            || self.engine.is_snippet_undo_armed(key, m)
    }

    /// UNIM 설정 창의 영문 글자: 고른 자판의 글자만 넣는다. 해당하지 않으면 `None`.
    ///
    /// QWERTY 에서는 이 글쇠를 앱이 직접 받아 자동 교정과 상용구가 걸리지 않는다. 다른 자판도 같게 한다.
    fn type_in_own_gui(&mut self, k: Key) -> Option<KeyDownOutcome> {
        let m = k.modifiers;
        if !is_own_gui_host()
            || self.engine.input_category() != InputCategory::English
            || !k.keycode.is_character_key()
            || m.control
            || m.alt
            || m.super_key
            || self.engine.is_composing()
            || self.comp_mgr.english_hold_active()
            || self.popup.is_active()
            || self.is_plain_hotkey(k)
        {
            return None;
        }
        let ch = self.engine.english_key_char(k.keycode, m)?;
        // 엔진이 보지 못한 키다 — 앱이 직접 받은 글자와 똑같이 알린다.
        self.engine.forget_text_before_caret();
        self.engine.note_text_committed();
        self.atf_state.forget_after_passthrough();
        if let Some((keyval, state)) = crate::voice_gate::interrupt_hint(k.keycode, m) {
            self.engine.surrounding_hint(unim::input_engine::SURROUNDING_HINT_KEY, keyval, state);
        }
        self.comp_mgr.insert_text(self.context, self.tid, &ch.to_string());
        Some(KeyDownOutcome { eaten: true, ..Default::default() })
    }

    /// 키 처리 밖에서 재변환 팝업이 닫혔으면 앱 선택의 기억을 지운다.
    fn forget_closed_reconvert(&mut self) {
        // 재변환 팝업이 이 키 전에 이미 닫혔다(마우스 확정·포커스 이동 등) — 선택은 앱이 이미
        // 정리했으므로 손대지 않고 잊는다(낡은 원문을 다시 치면 엉뚱한 곳에 글자가 생긴다).
        if self.reconv_live.is_some() && !self.engine.is_hanja_mode() {
            // 알려진 한계 진단용(HANJA_WORD_SPEC §2.4c): 바깥 클릭으로 확정 없이 닫혔다면 선택이
            // 남아 있을 수 있다. 길이만 남긴다(§2.8).
            crate::register::dbg_log(&format!(
                "hanja reconvert: 팝업이 키 밖에서 닫힘 → 선택 상태 잊음 (word_len={})",
                self.reconv_live.as_deref().map_or(0, |w| w.chars().count())
            ));
            *self.reconv_live = None;
        }
    }

    /// Ctrl+Shift+Space: 선택 영역을 한/영으로 바꾼다(수동 `AutoTypeFix`).
    fn manual_typefix(&mut self) -> KeyDownOutcome {
        // ── Ctrl+Shift+Space: 수동 AutoTypeFix (typefix_convert) ──
        //
        // 갭 2 수정: TSF ReadOnly EditSession 으로 선택 영역 텍스트를 읽어
        // engine.set_surrounding_text() 설정 후 typefix_convert() 를 호출한다.
        // 선택 읽기 실패(비선택 상태, 앱 거부 등) 시 surrounding 을 비운다(fail-closed) —
        // 엔진은 컨텍스트 공용이고 reset() 이 surrounding 을 보존하므로, 이전 한자키(대상②)
        // 등이 남긴 stale 선택을 typefix_convert 가 변환해 캐럿 앞 엉뚱한 글자를 지우지 않게.
        // (typefix_convert 는 선택 구간 필수라 빈 값이면 None — 종전 비선택 동작과 동일.)
        match composition::read_selection_text(self.context, self.tid) {
            // 선택 영역이 실제로 존재하는 경우만 (cursor != anchor)
            Some(sel) if sel.cursor != sel.anchor => {
                self.engine.set_surrounding_text(sel.surrounding_text, sel.cursor, sel.anchor);
            }
            _ => self.engine.set_surrounding_text(String::new(), 0, 0),
        }
        // surrounding 설정 여부에 무관하게 typefix_convert 호출
        let mut schedule_flush = false;
        if let Some((_offset, delete_count, replacement)) = self.engine.typefix_convert(0) {
            // 문서가 바뀐다 — 엔진이 기억한 커서 앞 글이 낡는다.
            self.engine.forget_text_before_caret();
            let outcome = self.comp_mgr.replace_surrounding(
                self.context,
                self.tid,
                delete_count,
                &replacement,
                "",
                self.comp_sink,
            );
            // 수동 typefix 는 preedit="" 라 Normal(native) 또는 SynthBatch(synth)만
            // 발생한다(PhaseSplit 은 미발생 — exhaustive 위해 arm 만 존재).
            match outcome {
                ReplaceOutcome::Normal => {}
                ReplaceOutcome::PhaseSplit => schedule_flush = true, // native(형식상 안전망)
                ReplaceOutcome::SynthBatch => self.engine.remove_preedit(),
                ReplaceOutcome::SynthHeadTail => {
                    // preedit="" 경로라 미발생(방어적). 엔진 preedit 클리어 + 슬롯 폐기.
                    let _ = crate::synth_input::discard_pending_tail();
                    self.engine.remove_preedit();
                }
            }
        }
        KeyDownOutcome { eaten: true, schedule_flush, ..Default::default() }
    }

    /// Ctrl+Z 나 Backspace 로 교정을 되돌린다. 되돌릴 교정이 없거나 그럴 차례가 아니면 `None`.
    fn undo_typefix(&mut self, k: Key) -> Option<KeyDownOutcome> {
        // ── AutoTypeFix 되돌리기 (press_key 전에 먼저 검사) ──
        // 비번 필드(atf_active=false)에서는 진입 자체를 차단한다 — undo_states 는 이미
        // 클리어됐고 관찰도 게이트돼 새 undo 가 형성되지 않으나, 방어적으로 try_undo 호출
        // (내부 undo.take)까지 막아 일반 Ctrl+Z 로 자연 폴백시킨다.
        if !k.atf_active {
            return None;
        }
        let stamp = crate::caret_guard::key_stamp();
        let key = UndoKey::of(k.keycode, k.modifiers, stamp)?;
        let live = live_text(self.engine);
        if key != UndoKey::CtrlZ && (self.popup.is_active() || self.composition_unsupported) {
            // 후보 창의 글쇠이거나, 확정한 글을 세지 못하는 폴백 화면이다.
            self.atf_state.discard_undo();
            return None;
        }
        let target = self.atf_state.undo_target(key, &live);
        if key != UndoKey::CtrlZ {
            self.atf_state.count_backspace(stamp, &live);
        }
        let corrected = target?;
        let delete_chars = match undo_delete_span(
            self.context,
            self.tid,
            self.comp_mgr,
            &corrected,
        ) {
            Ok(n) => n,
            Err(reason) => {
                // 커서 앞 글이 교정문이 아니다 — 문서를 건드리지 않고 앱의 실행 취소에 맡긴다.
                crate::register::dbg_log(&format!("ATF undo: 문서 대조 거부 reason={reason} → 앱에 전달"));
                self.atf_state.discard_undo();
                return None;
            }
        };
        let restored = auto_typefix::restored_text(self.atf_state, key)?;
        // 문서가 바뀐다 — 엔진이 기억한 커서 앞 글이 낡는다.
        self.engine.forget_text_before_caret();
        // 이 키 직전에 단어 모드가 꺼졌으면(`reapply_word_gate`) 떠 있던 조합이 확정 대기 글로 옮겨져
        // 있다. 그 글은 아래에서 원문으로 바뀌므로 비운다 — 남기면 다음 키에 되살아난다(옛 메모장 실측).
        self.engine.clear_commit();
        // 순방향 교정은 마지막 음절(단어 모드는 단어 전체)을 조합으로 남긴다. 조합이 떠 있는 채로
        // 커서 앞을 지우면 조합 글과 확정 글이 어긋나므로 먼저 정리한다.
        if self.comp_mgr.is_active() {
            let whole = self.engine.preedit_str() == corrected;
            self.engine.remove_preedit();
            if whole {
                // 교정문 전체가 조합이다(Word 는 확정 글 삭제를 막는다) — 조합만 원문으로 바꿔 확정한다.
                self.comp_mgr.end_composition_with_text(self.context, self.tid, &restored);
                if self.comp_mgr.take_edit_failed() {
                    crate::register::dbg_log("ATF undo: 조합 바꾸기 실패 → 앱에 전달");
                    self.atf_state.discard_undo();
                    return Some(KeyDownOutcome { eaten: false, ..Default::default() });
                }
                self.atf_state.finish_undo(self.engine, &self.config.engine.auto_typefix, &restored);
                return Some(KeyDownOutcome { eaten: true, ..Default::default() });
            }
            self.comp_mgr.end_composition_keep_text(self.context, self.tid);
        }
        let outcome = self.comp_mgr.replace_surrounding(
            self.context,
            self.tid,
            delete_chars,
            &restored,
            "",
            self.comp_sink,
        );
        if self.comp_mgr.take_edit_failed() {
            // 앱이 편집을 거부했다 — 문서에는 교정문이 확정된 채 남았고 엔진 조합도 비어 서로 맞는다.
            // 되돌리지 못했으므로 키를 앱에 돌려준다.
            crate::register::dbg_log("ATF undo: 편집 세션 실패 → 앱에 전달");
            self.atf_state.discard_undo();
            return Some(KeyDownOutcome { eaten: false, ..Default::default() });
        }
        // undo 는 preedit="" 라 Normal(native) 또는 SynthBatch(synth)만 발생한다
        // (PhaseSplit 은 미발생 — exhaustive 위해 arm 만 존재).
        let mut schedule_flush = false;
        match outcome {
            ReplaceOutcome::Normal => {}
            ReplaceOutcome::PhaseSplit => schedule_flush = true,
            ReplaceOutcome::SynthBatch => self.engine.remove_preedit(),
            ReplaceOutcome::SynthHeadTail => {
                // preedit="" 경로라 미발생(방어적). 엔진 preedit 클리어 + 슬롯 폐기.
                let _ = crate::synth_input::discard_pending_tail();
                self.engine.remove_preedit();
            }
        }
        self.atf_state.finish_undo(self.engine, &self.config.engine.auto_typefix, &restored);
        Some(KeyDownOutcome { eaten: true, schedule_flush, ..Default::default() })
    }

    /// 보유 영문(라이브 조합)이 떠 있을 때의 Backspace 와 경계 키를 처리한다.
    ///
    /// 해당하지 않으면 `None` — 평소 경로로 간다.
    fn handle_english_hold(&mut self, k: Key) -> Option<KeyDownOutcome> {
        // ── Phase 4(S1): 보유 영문 라이브 조합 중 Backspace ──
        //
        // 보유 영문(english_hold = committed=0 라이브 조합)은 코어 엔진이 추적하지 않는 TSF-측
        // 조합이다. 이 상태의 Backspace 를 press_key 로 보내면(영문 모드라 엔진이 미소비) 앱으로
        // 흘러가 english_hold 가 불변인 채 desync 가 나고, 다음 영문 키의 hold_english 가 전체를
        // 덮어써 백스페이스가 무효화된다. 따라서 여기서 직접 처리한다(한글 word 모드 Backspace=
        // 코어 키스트로크 재생과는 별개 — 보유 영문은 항상 영문 모드라 섞이지 않는다):
        //  ① english_hold 마지막 문자 pop + 라이브 조합 재렌더(비면 조합 종료/보유 해제),
        //  ② ATF 키스트로크 버퍼도 1개 동기 축소(둘 다 키당 1자 → 순방향 delete_chars 매칭 유지),
        //  ③ 앱에는 전달하지 않고 소비(eaten=true).
        // OnTestKeyDown 에서 이미 소비(eaten=TRUE)되어 OnKeyDown 호출이 보장된다.
        if k.keycode == KeyCode::Backspace && self.comp_mgr.english_hold_active() && !self.popup.is_active() {
            self.comp_mgr.backspace_english_hold(self.context, self.tid);
            self.atf_state.pop_keystroke();
            // 보유 영문은 엔진이 확정한 글(상용구 꼬리)에 들어 있다 — 꼬리도 한 글자 줄인다.
            self.engine.snippet_note_host_backspace();
            crate::register::dbg_log(
                "handle_key_down: 보유 영문 Backspace → english_hold pop + ATF 버퍼 동기 축소(앱 미전달)",
            );
            return Some(KeyDownOutcome {
                eaten: true,
                schedule_flush: false,
                ..Default::default()
            });
        }

        // ── 단어모드 GAP2: 보유 영문 경계확정 (OnTestKeyDown 미발화 앱 = wmux 전용 보강) ──
        //
        // 보유 영문(english_hold)은 코어가 추적하지 않는 TSF-측 committed=0 라이브 조합이다.
        // 경계/네비키(Enter/Tab/Esc/방향/Home/End/PgUp·Dn) 또는 넘패드(NumLock 숫자)가 오면
        // 보유분을 먼저 영문 그대로 확정한 뒤 키를 앱에 통과시켜야 한다. 정상 TSF 앱
        // (wezterm/Word)은 OnTestKeyDown 의 commit_for_passthrough(text_service/key_sink.rs)가
        // 이를 처리하지만, wmux(xterm.js/Blink)는 OnTestKeyDown 을 발화하지 않아 그 게이트가
        // 죽는다. 그러면 press_key 가 이 키를 미소비 → 아래 397 early-return 으로 빠져
        // confirm_english_hold(:501)에 도달하지 못해 보유 조합이 문서에 잔류한 채 키만 앱으로
        // 통과 → desync. 여기서 press_key 전에 직접 확정한다.
        //
        // 한글 라이브 단어(word 모드)는 여기서 건드리지 않는다 — 엔진 press_key 의
        // committed_passthrough(press_key.rs:238/507)가 확정하므로. 그래서 게이트는
        // english_hold_active 전용. 이중확정 안전: OnTestKeyDown 발화 앱은 거기서 이미 확정해
        // english_hold 가 비어 active=false → 이 블록 미진입(앱별 상호배타).
        if self.comp_mgr.english_hold_active()
            && !self.popup.is_active()
            && (is_commit_passthrough_key(k.keycode) || (is_numpad_vk(k.vk) && !k.pad))
        {
            self.comp_mgr.confirm_english_hold(self.context, self.tid);
            // press_key 를 거치지 않으므로 홀로 쌍초성 풀어쓰기 표시를 여기서 맞춘다: 수정자 없는
            // Enter·Tab·Esc 는 낱말 경계, 그 밖(화살표·넘패드)은 확정된 낱말 안 글자다.
            if matches!(k.keycode, KeyCode::Enter | KeyCode::Tab | KeyCode::Escape)
                && !(k.modifiers.control || k.modifiers.alt || k.modifiers.super_key)
            {
                self.engine.note_word_boundary();
            } else {
                self.engine.note_text_committed();
            }
            crate::register::dbg_log_ev!(
                "handle_key_down: 보유 영문 경계확정(navkey/numpad) → 통과(eaten=false)",
                "handle_key_down: 보유 영문 경계확정(navkey/numpad vk=0x{:02X}) → 통과(eaten=false)",
                k.vk
            );
            return Some(KeyDownOutcome {
                eaten: false,
                schedule_flush: false,
                ..Default::default()
            });
        }
        None
    }

    /// 한자키면 커서 주변 글(또는 재변환 단어)을 엔진에 넣는다.
    ///
    /// 반환: `(한자키라 읽었는가, 재변환 단어)`.
    fn feed_hanja_surrounding(&mut self, k: Key) -> (bool, Option<String>) {
        // ── 한자 단어: 한자키 직전 surrounding 갱신 (HANJA_WORD_SPEC §4.4, Q9) ──
        //
        // 조합 중이든 idle 이든 실제 문서의 커서 앞 텍스트를 읽어 넣는다. 이 컨텍스트는 한 번
        // 이라도 surrounding 을 받으면(surrounding_seen) 이후 빈 값이 "검증 실패" 라, 조합 중에
        // 빈 값을 넣으면 확정 접두가 있는 대상① 이 늘 단음절로 퇴화한다. 읽기 실패는 빈 값 →
        // 안전한 쪽(단음절)으로 떨어진다.
        // - 조합(조합 range 가 selection)이 떠 있으면 선택을 무시하고 선택 끝을 커서로 삼는다
        //   (조합 중 선택 무시 §2.4.4 — selection 은 조합 range 이지 사용자 선택이 아니다).
        // - `surrounding_includes_preedit` 는 조합 텍스트가 실제로 문서 안에 있을 때만 켠다.
        //   오버레이 앱은 preedit 이 창에만 있어 `prefix+pre` 절을 열면 클릭 드리프트(문서의
        //   기존 "…대한민국" 뒤 클릭 + 오버레이 "국")가 검증을 뚫는다(§2.2.3).
        // 비번 필드(atf_active=false)에서는 문서 텍스트를 읽지 않는다(엔진도 차단).
        //
        // CUAS 조합-only 문서(HANJA_WORD_SPEC §2.2.3 CUAS 예외·§2.4c — Telegram 등 Qt IMM32 앱):
        // - 조합 중: 문서가 조합 글자만 보여 접두 대조가 늘 실패한다. 학습된 CUAS 창에서 조합이
        //   문서에 있고 읽은 값이 조합 글자뿐이면 이 키 한 번만 대조를 생략한다(버퍼를 믿는다).
        //   클릭은 조합 종료(마우스 가드)·포커스 정리가 버퍼를 비운다.
        // - idle: text_service 가 앱에서 받은 재변환 단어(`reconv`, 앱이 이미 선택)를 선택으로 넣는다.
        if !(k.atf_active && self.engine.is_hanja_press(k.keycode, k.modifiers)) {
            return (false, None);
        }
        let reconv_word: Option<String> = self.reconv.as_ref().map(|w| {
            w.text
                .chars()
                .skip(w.start as usize)
                .take(w.end.saturating_sub(w.start) as usize)
                .collect()
        });
        let doc_composition = self.comp_mgr.is_active() && !self.composition_unsupported;
        let collapse = self.engine.is_composing() || self.comp_mgr.is_active();
        let mut unverifiable = false;
        if let (Some(w), Some(_)) = (self.reconv.as_ref(), reconv_word.as_ref()) {
            self.engine.set_surrounding_includes_preedit(false);
            crate::register::dbg_log(&format!(
                "hanja surrounding: 재변환 len={} cursor={} anchor={}",
                w.text.chars().count(),
                w.end,
                w.start
            ));
            self.engine.set_surrounding_text(w.text.clone(), w.end, w.start);
        } else {
            self.engine.set_surrounding_includes_preedit(doc_composition);
            if let Some(s) = composition::read_hanja_surrounding(self.context, self.tid, collapse) {
                // 조합이 실제로 문서에 있을 때만(오버레이 폴백 모드는 클릭이 조합 종료를
                // 부르지 않아 버퍼가 옮겨진 캐럿을 모른다 — 종전대로 단음절로 퇴화).
                unverifiable = self.known_cuas
                    && self.engine.is_composing()
                    && doc_composition
                    && !s.surrounding_text.is_empty()
                    && s.surrounding_text == self.engine.preedit_str();
                crate::register::dbg_log(&format!(
                    "hanja surrounding: len={} cursor={} anchor={} collapse={collapse} in_doc={doc_composition} cuas_comp_only={unverifiable}",
                    s.surrounding_text.chars().count(),
                    s.cursor,
                    s.anchor
                ));
                self.engine.set_surrounding_text(s.surrounding_text, s.cursor, s.anchor);
            } else {
                crate::register::dbg_log(
                    "hanja surrounding: 읽기 실패 → 빈 값(확정 접두 대상① 단음절 퇴화)",
                );
                self.engine.set_surrounding_text(String::new(), 0, 0);
            }
        }
        self.engine.set_surrounding_prefix_unverifiable(unverifiable);
        (true, reconv_word)
    }

    /// 상용구 꼬리가 비었으면 커서 앞 글을 엔진에 알린다. 넣었으면 `true`(키 처리 뒤 비워야 한다).
    fn feed_snippet_context(&mut self, k: Key, before: Before) -> bool {
        if k.atf_active
            && self.engine.snippet_enabled()
            && self.engine.snippet_tail().is_empty()
            && !before.was_composing
            && !self.comp_mgr.is_active()
            && !self.popup.is_active()
            && k.keycode.is_character_key()
            && !(k.modifiers.control || k.modifiers.alt || k.modifiers.super_key)
            && let Some(r) = composition::read_hanja_surrounding(self.context, self.tid, false) {
                // 커서 뒤 글은 엔진에 넘기지 않는다(경계 판정에 필요한 건 커서 앞뿐이다).
                let text_before: String = r.surrounding_text.chars().take(r.cursor as usize).collect();
                crate::register::dbg_log(&format!(
                    "snippet feed: before_len={} cursor={} anchor={}",
                    text_before.chars().count(),
                    r.cursor,
                    r.anchor
                ));
                self.engine.set_surrounding_text(text_before, r.cursor, r.anchor);
                return true;
            }
        false
    }

    /// 상용구 등록 단축키였으면 넘길 선택 글을 담아 돌려준다.
    fn take_snippet_register(&mut self, k: Key) -> Option<KeyDownOutcome> {
        // 엔진은 TSF 에서 선택 글을 모른다(surrounding 을 키마다 받지 않는다) — 비어 있으면 문서에서
        // 직접 읽는다(클립보드는 쓰지 않는다). 비밀번호 칸에서는 엔진이 이 신호를 내지 않는다.
        let sel = self.engine.take_snippet_register()?;
        let text = if sel.is_empty() && k.atf_active {
            composition::read_selection_text(self.context, self.tid)
                .and_then(|r| {
                    crate::snippet_gate::selection_from_read(&r.surrounding_text, r.cursor, r.anchor)
                })
                .unwrap_or_default()
        } else {
            sel
        };
        crate::register::dbg_log(&format!(
            "snippet register: 등록 단축키 selection_len={}",
            text.chars().count()
        ));
        Some(KeyDownOutcome {
            eaten: true,
            snippet: SnippetFollowup::Register(text),
            ..Default::default()
        })
    }

    /// 한자 재변환 선택을 정리한다(`HANJA_WORD_SPEC` §2.4c).
    ///
    /// 반환: 엔진 출력을 버리고 원문을 다시 친 뒤 이 키를 재주입해야 하면 그 원문.
    fn settle_reconvert(&mut self, reconv_word: Option<String>) -> Option<String> {
        // 재변환 단어로 선택 변환 팝업이 떴으면 원문을 기억해 둔다(확정이 선택을 대체한다).
        // 팝업이 안 떴거나(사전에 없음·공백 단어) 확정 없이 닫혔으면 원문을 그대로 다시 쳐서
        // 앱 선택을 푼다 — 남겨 두면 다음 글자가 단어를 지운다. 합성 UNICODE 는 팝업이 떠 있어도
        // sink 에서 통과한다(synth_input echo 카운터).
        if let Some(word) = reconv_word {
            if self.engine.is_hanja_mode() && self.engine.hanja_source() == HanjaSource::Selection {
                *self.reconv_live = Some(word);
            } else {
                crate::register::dbg_log(&format!(
                    "hanja reconvert: 팝업 없음 → 선택 풀기 len={}",
                    word.chars().count()
                ));
                crate::synth_input::send_replacement_batch(0, &word);
            }
        } else if self.reconv_live.is_some() && !self.engine.is_hanja_mode() {
            let word = self.reconv_live.take().unwrap_or_default();
            if self.engine.popup_reprocessed() {
                // 팝업 미지원 키(자모·문장부호 등)로 닫혀 그 키가 재처리됐다. 그 출력을 지금 문서에
                // 쓰면 아직 선택된 단어를 먼저 대체하고, 뒤늦게 도착한 원문 다시 치기가 그 뒤에 붙는다
                // (「우리 ㅇ학교」, VM 실측). 엔진 출력을 버리고 [원문 다시 치기 → 같은 키 재주입]을
                // 입력 큐 순서로 보내 「우리 학교ㅇ」 이 되게 한다 — 아래 조기 반환들보다 앞에서 처리.
                return Some(word);
            } else if !self.engine.commit_str().is_empty() {
                // `commit_changed` 는 Esc 취소에도 켜진다(실측) — 확정 버퍼에 글자가 있어야 확정이다.
                crate::register::dbg_log("hanja reconvert: 확정 → 선택 대체");
            } else {
                crate::register::dbg_log(&format!(
                    "hanja reconvert: 확정 없이 닫힘 → 선택 풀기 len={}",
                    word.chars().count()
                ));
                crate::synth_input::send_replacement_batch(0, &word);
            }
        }
        None
    }

    /// 원문 다시 치기로 앱 선택을 푼 뒤 이 키를 다시 보낸다.
    fn reinject_key(&mut self, k: Key, consumed: bool, word: &str) -> KeyDownOutcome {
        // 팝업 hide 액션을 먼저 내보낸다(reset 이 대기 액션을 지운다). 재주입은 재처리가 글자를
        // 냈거나 엔진이 소비하지 않은 키만 — 소비만 하고 글자가 없는 키(한/영 전환 등)를 다시
        // 보내면 두 번 토글된다. 원 키는 이 경로에서 늘 먹는다(미소비 키를 통과시키면 앱이 아직
        // 선택된 단어에 적용해 Backspace 가 단어를 지운다).
        let caret_rect = get_composition_screen_rect(self.context, self.tid);
        drain_popup_actions(self.engine, self.popup, caret_rect);
        let reinject = !consumed
            || !self.engine.commit_str().is_empty()
            || !self.engine.preedit_str().is_empty();
        self.engine.reset();
        crate::register::dbg_log(&format!(
            "hanja reconvert: 재처리 키로 닫힘 → 선택 풀기(다시 치기) len={} 재주입={} vk=0x{:02X}",
            word.chars().count(),
            reinject,
            k.vk
        ));
        // 선택은 원문 다시 치기(UNICODE)로 푼다. → 키로 접는 방식은 CUAS 미러 선택이 늦게 갱신돼
        // 재주입 키의 조합이 선택된 단어를 대체했다(단어 삭제, r12 VM 실측) — 쓰지 않는다.
        crate::synth_input::send_replacement_batch(0, word);
        if reinject {
            crate::synth_input::send_key_tap(k.vk);
        }
        KeyDownOutcome {
            eaten: true,
            ..Default::default()
        }
    }

    /// 엔진이 낸 교체 페이로드(한자 단어·상용구·모음 끌어오기)를 문서에 적용한다.
    ///
    /// 적용했거나 키를 먹어야 하면 결과를, 평소 경로로 이어 가야 하면 `None` 을 돌려준다.
    fn apply_engine_replacement(&mut self, snippet_pre_preedit: &str) -> Option<KeyDownOutcome> {
        // ── 한자 단어 대상① 확정 — 교체 페이로드 (HANJA_WORD_SPEC §4.4) ──
        // 확정 접두가 있는 대상① 확정은 commit_buffer 가 아니라 페이로드로 나온다(preedit ""
        // 갱신만 보고). 아래 commit/preedit 처리로 내려가면 조합 음절만 지워지고 접두가 남으므로
        // 여기서 교체하고 끝낸다(ATF 오케스트레이션도 건너뛴다 — 버퍼는 교체 함수가 폐기).
        if let Some(rep) = self.engine.take_hanja_replacement() {
            let schedule_flush = apply_hanja_payload(
                self.engine,
                self.comp_mgr,
                self.context,
                self.tid,
                self.comp_sink,
                self.composition_unsupported,
                self.preedit_win,
                self.fallback_pending,
                self.atf_state,
                &rep,
            );
            return Some(KeyDownOutcome {
                eaten: true,
                schedule_flush,
                ..Default::default()
            });
        }

        // ── 상용구 교체 페이로드 (확장·되돌리기) ──
        // 이 키의 확정 글은 앱에 보내지 않고, 커서 앞 약어+트리거(또는 확장 내용)를 지운 뒤 내용(또는
        // 약어+트리거)을 넣는다. 커밋·preedit 처리와 AutoTypeFix 는 건너뛴다.
        if let Some(rep) = self.engine.take_snippet_replacement() {
            let key_commit = self.engine.commit_str().to_string();
            match apply_snippet_replacement(
                self.engine,
                self.comp_mgr,
                self.context,
                self.tid,
                self.comp_sink,
                self.composition_unsupported,
                self.preedit_win,
                self.fallback_pending,
                self.atf_state,
                &rep,
                snippet_pre_preedit,
                &key_commit,
                crate::caret_guard::tail_check(self.known_cuas && !self.standard_doc),
            ) {
                SnippetApply::Done { schedule_flush } => {
                    self.engine.clear_commit();
                    return Some(KeyDownOutcome {
                        eaten: true,
                        schedule_flush,
                        ..Default::default()
                    });
                }
                SnippetApply::Rejected(reason) => {
                    // 문서가 엔진이 아는 모습과 다르다(클릭·미소비 키로 캐럿이 옮겨졌거나 읽을 수 없는
                    // 문서) — 문서는 그대로다. 꼬리를 버리고, 확장 키는 보통 글자로 계속 처리한다.
                    self.engine.snippet_reset();
                    crate::register::dbg_log(&format!(
                        "snippet replace: 거부 reason={reason} kind={:?} delete_chars={}",
                        rep.kind, rep.delete_chars
                    ));
                    if rep.kind == unim::input_engine::SnippetReplaceKind::Undo {
                        return Some(KeyDownOutcome {
                            eaten: true,
                            snippet: SnippetFollowup::Backspace,
                            ..Default::default()
                        });
                    }
                }
            }
        }
        self.apply_vowel_pull()
    }

    /// 모음 끌어오기(순아래 두벌식)가 확정된 앞 음절을 지우고 다시 넣을 수 있는 앱인가.
    ///
    /// 문서 안 조합과 커서 앞 삭제가 되어야 한다. 오버레이 폴백(조합 미지원)·CUAS 앱에서는 끄고,
    /// 그때 엔진은 끌지 않고 친 그대로 둔다. 터미널은 CUAS 로 잡혀도 자동 교정과 같은 합성
    /// Backspace 가 통하므로 켠다. 캐럿이 옮겨졌을 수 있으면 `reapply_snippet_gate` 가 키열을 버린다.
    fn can_retract_for_pull(&self) -> bool {
        !self.composition_unsupported
            && (!self.known_cuas || crate::caret_guard::foreground_is_terminal())
    }

    /// 모음 끌어오기 교체(순아래 두벌식, 음절 모드)를 적용한다.
    fn apply_vowel_pull(&mut self) -> Option<KeyDownOutcome> {
        // ── 모음 끌어오기 교체 (순아래 두벌식, 음절 모드) ──
        // 엔진이 확정된 앞 음절을 고쳐 다시 확정했다(학 + 교 → 하 + 꾜). 역방향 교정과 같은 모양:
        // 조합 중 음절을 글자로 남긴 채 끝내고, 앞 확정분과 함께 지운 뒤 확정문 + 새 조합을 넣는다
        // (commit 과 새 조합은 replace_surrounding 이 펌프-분할로 나눠 넣는다 —
        // docs/dev/windows/INVARIANT-chrome-pump-split.md). ATF 감지·되돌리기와는 무관하다.
        let pull_retract = self.engine.take_pull_retract();
        if pull_retract == 0 {
            return None;
        }
        let commit = self.engine.commit_str().to_string();
        self.engine.clear_commit();
        let preedit = self.engine.preedit_str().to_string();
        let mut span = u32::try_from(pull_retract).unwrap_or(u32::MAX);
        if self.comp_mgr.is_active() {
            self.comp_mgr.end_composition_keep_text(self.context, self.tid);
            span += 1;
        }
        let outcome = self.comp_mgr.replace_surrounding(self.context, self.tid, span, &commit, &preedit, self.comp_sink);
        // 문서와 ATF 키 버퍼·되돌리기 기준이 어긋나므로 둘 다 버린다(데몬의 키 버퍼·UndoState
        // 제거와 같은 처리).
        self.atf_state.clear_keystrokes();
        self.atf_state.discard_last_correction();
        let mut schedule_flush = false;
        if self.comp_mgr.take_edit_failed() {
            // 문서가 바뀌지 않았다(조합 음절은 위에서 글자로 남았다). 엔진을 비워 문서와 맞춘다 —
            // 끌어오기는 사라지고 친 글이 그대로 남는다.
            self.engine.reset();
            crate::register::dbg_log("vowel pull: replace_surrounding 편집 세션 실패 → 엔진 reset");
        } else {
            match outcome {
                ReplaceOutcome::Normal => {}
                ReplaceOutcome::PhaseSplit | ReplaceOutcome::SynthHeadTail => schedule_flush = true,
                ReplaceOutcome::SynthBatch => self.engine.preedit_committed_by_host(),
            }
            crate::register::dbg_log(&format!(
                "vowel pull: 교체 span={} commit={}자 preedit={}자",
                span,
                commit.chars().count(),
                preedit.chars().count()
            ));
        }
        Some(KeyDownOutcome { eaten: true, schedule_flush, ..Default::default() })
    }

    /// 조합을 못 쓰는 앱: 확정 글만 문서에 넣고 조합은 오버레이 창에 그린다.
    ///
    /// 반환: 이 키에 조합 활동이 있었는가(= ATF 제한을 고지할 때).
    fn render_overlay(&mut self, result: InputResult) -> bool {
        // ── 폴백 경로: client-side preedit (wezterm 등 터미널·레거시 앱) ──
        //
        // 과거 방식(매 키마다 문서를 del+재삽입)은 터미널에서 깨졌다: ShiftStart
        // 역방향 삭제를 앱이 거부(shifted=0) → 삭제가 안 먹고 삽입만 누적되어
        // "ㄱ기깋기혀현현"(실측)이 됐다. 삽입(SetText)만 정상 동작.
        //
        // 새 방식(리눅스 fcitx/ibus 의 client-side preedit): 조합 중 음절(preedit)은
        // 문서가 아니라 UNIM 오버레이 창(preedit_win)에 그린다. 엔진 commit 은
        // append-only 라 절대 되돌릴 필요가 없으므로, 확정된 글자만 insert_text 로
        // 문서에 추가한다 → 삭제가 영원히 불필요.
        let commit = if result.commit_changed {
            let c = self.engine.commit_str().to_string();
            self.engine.clear_commit();
            c
        } else {
            String::new()
        };
        let preedit = self.engine.preedit_str().to_string();
        // 폴백 경로에서는 ATF(주변 텍스트 교체)도 동일 삭제 한계로 깨지므로 비활성.
        // 실제 조합 활동(commit/preedit 변화)이 있는 키에서만 "이 앱은 자동교정 제한"을
        // 고지하도록 신호를 세운다. 순수 통과키(활동 없음)에는 노이즈를 내지 않는다.
        // (순방향 부활 가능성: 오버레이가 append-only 삽입만 하므로, 향후 순방향 교정은
        //  삭제 없이 SetText 치환으로 되살릴 여지가 있다 — 후속 과제.)
        let active = result.commit_changed || result.preedit_changed;
        if active {
            crate::register::dbg_log_ev!(
                "fallback(overlay): commit/preedit changed",
                "fallback(overlay): commit='{}' preedit='{}'",
                commit, preedit
            );
            // 1) 확정 글자 → 문서에 영구 삽입 (삭제 없음, wezterm 정상 동작)
            if !commit.is_empty() {
                self.comp_mgr.insert_text(self.context, self.tid, &commit);
            }
            // 2) 조합 중 음절 → 오버레이 창 (캐럿 위치는 selection 기준)
            if preedit.is_empty() {
                if let Some(win) = self.preedit_win.as_mut() {
                    win.hide();
                }
            } else {
                let pos = get_composition_screen_pos(self.context, self.tid);
                // 오버레이 창 lazy 생성. panic=abort 하에서 이 경로는 COM 콜백(OnKeyDown)
                // 내부이므로, 생성 실패(리소스 부족·세션0·핸들 고갈 등)에 .expect() 로
                // 패닉하면 host(wezterm 등 터미널·레거시 앱)를 통째로 abort 시킨다.
                // 로그 후 오버레이만 스킵한다 — 확정 글자 삽입·입력 기능은 정상 유지.
                if self.preedit_win.is_none() {
                    match PreeditWindow::create() {
                        Ok(w) => *self.preedit_win = Some(w),
                        Err(e) => {
                            crate::register::dbg_log(&format!(
                                "PreeditWindow 생성 실패 → preedit 오버레이 스킵(host abort 회피): {e:?}"
                            ));
                        }
                    }
                }
                if let Some(win) = self.preedit_win.as_mut() {
                    win.show(&preedit, pos);
                }
            }
            // reload-guard / is_busy 가 참조하는 "활성 preedit" 표식.
            self.fallback_pending.store(preedit.chars().count(), Ordering::SeqCst);
        }
        active
    }

    /// 조합을 쓰는 앱: 확정과 조합을 문서에 반영한다. 반환: ATF 가 볼 `(확정, 조합)`.
    fn render_in_document(&mut self, result: InputResult, k: Key, before: Before) -> (Option<String>, Option<String>) {
        // ── 정상 경로 (composition 지원 앱: 메모장 등) ──
        let commit = if result.commit_changed {
            let c = self.engine.commit_str().to_string();
            self.engine.clear_commit();
            c
        } else {
            String::new()
        };
        let preedit = self.engine.preedit_str().to_string();
        let commit_for_atf = if commit.is_empty() { None } else { Some(commit.clone()) };
        let preedit_for_atf = if result.preedit_changed { Some(preedit.clone()) } else { None };

        // 영문 모드 + word 게이트(winword) + 협조앱(!known_cuas) + ATF 가 영문 글쇠를 보고,
        // 코어가 막 확정한 출력이 단일 영문 알파벳이면, 문서에 즉시 삽입(insert_text)하지 않고
        // committed=0 라이브 조합으로 누적한다(hold_english). 그래야 ATF 순방향이 이 조합을
        // 교정 한글로 SetText 치환할 수 있다(아래 word_live_forward). 게이트 불충족(비-word/
        // 비협조/한글/경계문자/forward off) → 종전 경로(보유분 있으면 먼저 영문 확정).
        let hold_eligible = self.engine.is_word_mode()
            && !self.known_cuas
            && k.atf_active // 비번 필드에서는 순방향 교정용 영문 라이브 보유 금지
            && self.config.engine.auto_typefix.watches_english()
            && self.engine.input_category() == InputCategory::English
            && before.prev_mode == InputCategory::English
            && preedit.is_empty()
            // 숫자패드로 친 글자는 이미 조합으로 떠 있었고 교정 대상도 아니다.
            && !k.pad
            && !before.was_composing
            && commit.chars().count() == 1
            && commit
                .chars()
                .all(|c| c.is_ascii_alphabetic() || (c.is_ascii() && self.engine.is_hangul_layout_char(c)));
        if hold_eligible {
            self.comp_mgr.hold_english(self.context, self.tid, &commit, self.comp_sink);
        } else {
            self.write_composition(result, before, &commit, &preedit);
        }
        (commit_for_atf, preedit_for_atf)
    }

    /// 보유 영문을 먼저 확정한 뒤, 이 키의 확정·조합을 조합 수명주기에 맞춰 적는다.
    fn write_composition(&mut self, result: InputResult, before: Before, commit: &str, preedit: &str) {
        // 보유 중이던 영문 조합이 있는데 비-연장 키(경계/한글/모드전환)가 왔으면, 종전 경로
        // 진입 전에 보유 영문을 영문 그대로 먼저 확정한다(미교정 영문 단어 경계 확정).
        // 순수 확정(경계 문자, 새 조합 없음)이면 보유와 한 세션으로 묶는다 — Word 가 같은 키의
        // 두 번째 sync 세션을 거부해 공백이 사라진다(`confirm_english_hold_with`).
        let mut commit_merged = false;
        if self.comp_mgr.english_hold_active() {
            // 보유 중에 숫자패드로 영문 글자를 시작했다. 같은 까닭으로 확정과 새 조합도 한 세션으로 묶는다.
            if !preedit.is_empty() && !before.was_composing {
                let held = self.comp_mgr.english_hold_text() + commit;
                self.comp_mgr.clear_english_hold();
                self.comp_mgr.commit_and_restart(self.context, self.tid, &held, preedit, self.comp_sink);
                return;
            }
            if !commit.is_empty() && preedit.is_empty() && !before.was_composing {
                self.comp_mgr.confirm_english_hold_with(self.context, self.tid, commit);
                commit_merged = true;
            } else {
                self.comp_mgr.confirm_english_hold(self.context, self.tid);
            }
        }
        let composing = before.was_composing || self.comp_mgr.is_active();

        if !commit.is_empty() && result.preedit_changed && !preedit.is_empty() && composing {
            // 음절 전환(확정 + 새 조합)을 단일 edit session 으로 처리한다.
            // 과거엔 end_composition_with_text(commit) + start_composition(preedit) 를
            // 두 개의 별도 sync 세션으로 호출했는데, CUAS(wezterm 등 IMM32 브리지)가
            // "조합 종료 직후 새 조합 시작"을 거부해 새 composition 을 즉시
            // OnCompositionTerminated 시켰다(매 음절 전환마다 오버레이로 떨어짐).
            // 한 트랜잭션(EndComposition→StartComposition)으로 합치면 CUAS 가 연속
            // 조합으로 인식할 여지가 생긴다.
            self.comp_mgr.commit_and_restart(self.context, self.tid, commit, preedit, self.comp_sink);
        } else {
            // commit 처리(보유와 묶어 이미 넣었으면 건너뜀)
            if !commit.is_empty() && !commit_merged {
                if composing {
                    self.comp_mgr.end_composition_with_text(self.context, self.tid, commit);
                } else {
                    // 비조합 commit(영문 문자 등)은 단순 삽입(InsertTextEditSession).
                    //
                    // 과거엔 replace_surrounding(delete=0) 으로 composition 으로 감싸
                    // 삽입했으나, 영문 비조합 글자는 미확정 조합이 아닌데도 매 글자
                    // StartComposition→EndComposition 을 돌려 CUAS(카톡 등 IMM32 브리지)
                    // 가 즉시-terminate 학습(cuas_windows)하게 만들었다 → ATF 게이트가
                    // 영구 폴백되어 교정이 아예 안 됨(B2 1차 원인). 단순 SetText 삽입은
                    // composition 라이프사이클을 만들지 않아 오학습을 막는다. (delete=0
                    // 삽입은 ShiftStart 역확장이 없어 Blink 첫 글자 누락과도 무관.)
                    self.comp_mgr.insert_text(self.context, self.tid, commit);
                }
            }
            // preedit 처리
            if result.preedit_changed {
                if preedit.is_empty() {
                    if self.comp_mgr.is_active() {
                        self.comp_mgr.end_composition(self.context, self.tid);
                    }
                } else if self.comp_mgr.is_active() {
                    self.comp_mgr.update_composition(self.context, self.tid, preedit);
                } else {
                    self.comp_mgr.start_composition(self.context, self.tid, preedit, self.comp_sink);
                }
            }
        }
    }

    /// 키 처리 뒤 `AutoTypeFix` 를 판정하고 문서에 적용한다. 반환: 2단계 플러시를 예약할까.
    fn run_typefix(&mut self, k: Key, before: Before, commit: Option<&str>, preedit: Option<&str>) -> bool {
        // ── AutoTypeFix 오케스트레이션 ──
        // 팝업 활성 중에는 발동 금지 (엔진이 popup_key 처리 중).
        //
        // CUAS/폴백(터미널·레거시·카톡 등 IMM32 브리지) 경로에서도 ATF 를 적용한다.
        // 과거엔 `!composition_unsupported` 가드로 CUAS 앱에서 ATF 가 전면 봉쇄돼
        // 원문이 잔류했다(B2 1차 원인). replace_surrounding 이 GetSelection 기반
        // ShiftStart 역확장 + shifted 검증으로 확정 텍스트(result-string)까지 교체
        // 하도록 보강(composition.rs)됐으므로, CUAS 에서도 동일 경로로 교정한다.
        if self.popup.is_active() || !k.atf_active {
            return false;
        }
        // 키패드 자판의 글쇠는 본 자판 오타가 될 수 없다. 앞서 모은 글쇠도 이어지지 않는다.
        if k.pad {
            self.atf_state.forget_after_passthrough();
            return false;
        }
        // Word 라이브 조합 치환 분기는 코어가 계산한 `apply.replace_composition` 을 신호로 쓴다.
        // 코어 check_forward/check_reverse 는 process_after_key 내부 engine.reset() **이전**의
        // `engine.is_word_mode()`(= 현재 포커스 word 모드; 순방향은 word 모드, 역방향은
        // word 모드 && committed=0)로 이 값을 판정하므로, 프런트가 호출 전에 word 모드를 따로
        // 포착할 필요가 없다(다음 키 reapply_word_gate 가 word 모드를 재보장 — text_service.rs).
        let snippet_blocks_atf = self.engine.snippet_blocks_atf();
        let snippet_mark = self.engine.snippet_mark();
        let Some(apply) = auto_typefix::process_after_key(
            self.atf_state,
            self.engine,
            self.config,
            k.keycode,
            k.modifiers,
            before.prev_mode,
            before.was_composing,
            commit,
            preedit,
            // 상용구가 오타 교정보다 우선 — 커서 앞 낱말이 약어의 앞부분이면 교정 판정만 건너뛴다.
            snippet_blocks_atf,
        ) else {
            return false;
        };
        // 교정은 문서를 바꾼다(재생 press_key 가 꼬리에 글을 더하기도 한다) — 꼬리를 교정 뒤 글로
        // 맞춘다. 아래에서 교정을 철회하면 버린다.
        self.engine.snippet_follow_typefix(&snippet_mark, apply.delete_chars as usize, &apply.commit_text);
        let _ = self.engine.take_snippet_replacement();
        // ── Word 모드 라이브 조합 영문 치환 (역방향 한→영) — Phase 3b ──
        // Word(winword.exe 게이트)에서 한글 단어는 committed=0 인 단일 라이브 조합으로
        // 떠 있다. 역방향 교정 시, 확정문 삭제(Word 가 차단)를 동반하는 replace_surrounding
        // 대신 라이브 조합을 영문으로 SetText 치환·확정(end_composition_with_text)한다 —
        // 미확정 조합 SetText 는 Word 가 허용(D1). 삭제·SendInput 0, 단일 edit session.
        //
        // 게이트(하나라도 불충족 → 기존 경로 바이트 동일): replace_composition(코어 word
        // 모드 && committed=0) + 활성 조합 + 역방향(replay 비어있음 + 영문 commit) +
        // committed 삭제 0(순수 라이브 조합). delete_chars==0 은 replace_composition 이
        // 이미 함의하나 명시 유지(중복·무해).
        let word_live_reverse = apply.replace_composition
            && self.comp_mgr.is_active()
            && apply.replay_preedit.is_empty()
            && apply.delete_chars == 0
            && !apply.commit_text.is_empty();
        if word_live_reverse {
            // 엔진은 process_after_key 가 이미 리셋(InputEngine::new)·영문 모드 전환 완료 →
            // 라이브 조합만 영문으로 치환·확정하면 문서=영문 확정/엔진=빈 조합 동기.
            self.comp_mgr.end_composition_with_text(self.context, self.tid, &apply.commit_text);
            // N1(방어): 역방향(한→영)은 영문 보유와 양립하지 않으므로 논리상 도달하지
            // 않으나, 만에 하나 보유가 잔존하면 후속 confirm_english_hold 가 중복 삽입할
            // 수 있어 방어적으로 비운다(보유 없으면 no-op).
            self.comp_mgr.clear_english_hold();
            if self.comp_mgr.take_edit_failed() {
                // 문서는 한글 그대로다. 되돌리기를 남기면 다음 Backspace 가 들어간 적 없는 글을 지운다.
                self.atf_state.discard_last_correction();
                self.engine.reset();
                self.engine.set_input_category(before.prev_mode);
                self.engine.snippet_reset();
                crate::register::dbg_log("ATF word-rev: 편집 세션 실패 → 교정 철회·모드 복원");
                return false;
            }
            crate::register::dbg_log_ev!(
                "ATF word-rev: 라이브 조합 → SetText 치환·확정(delete=0, no SendInput)",
                "ATF word-rev: 라이브 조합 → '{}' SetText 치환·확정(delete=0, no SendInput)",
                apply.commit_text
            );
            false
        } else if apply.replace_composition
            && self.comp_mgr.english_hold_active()
            && !apply.replay_preedit.is_empty()
        {
            self.apply_word_forward(&apply);
            false
        } else {
            self.apply_typefix_by_replace(&apply, before.prev_mode)
        }
    }

    /// 단어 모드 순방향(영→한): 보유 영문 라이브 조합을 교정 한글로 갈아 끼운다.
    fn apply_word_forward(&mut self, apply: &AutoFixApply) {
        // ── Phase 4 순방향(영→한) — 보유 영문 라이브 조합을 교정 한글로 SetText 치환 ──
        // 보유 영문(committed=0 라이브 조합)을 교정 한글로 바꾼다. Word 가 차단하는 확정문
        // 삭제(replace_surrounding) 대신 미확정 조합 SetText(update_composition)만 쓴다
        // (삭제·SendInput 0, 단일 edit session). process_after_key 가 word 모드면 엔진을
        // word 모드 + 전체 한글 누적으로 리셋하고 commit_text="" / replay_preedit=전체 한글
        // (word_buffer+음절)을 돌려준다. 길이 일치(보유 영문 글자수 == delete_chars) +
        // commit_text 비었음을 확인해 SetText 치환하고, 교정 한글은 word 모드 라이브 조합
        // 으로 계속 보유한다(committed=0, 이어치기 → 다음 한글 키가 정상 word 경로로 연장).
        if self.comp_mgr.is_active()
            && apply.commit_text.is_empty()
            && self.comp_mgr.english_hold_text().chars().count() == apply.delete_chars as usize
        {
            self.comp_mgr.update_composition(self.context, self.tid, &apply.replay_preedit);
            if self.comp_mgr.take_edit_failed() {
                // SetText 치환 실패 — 문서는 보유 영문 그대로다. 길이 불일치 분기와 같은
                // 안전 degrade(영문 확정 + 엔진 reset·영문 복원)에 교정 흔적 폐기를 더한다.
                self.comp_mgr.confirm_english_hold(self.context, self.tid);
                self.atf_state.discard_last_correction();
                self.engine.reset();
                self.engine.set_input_category(InputCategory::English);
                self.engine.snippet_reset();
                crate::register::dbg_log(
                    "ATF word-fwd: 보유 영문 SetText 치환 실패 → 영문 확정·교정 철회·영문 복원",
                );
                return;
            }
            self.comp_mgr.clear_english_hold();
            crate::register::dbg_log_ev!(
                "ATF word-fwd: 보유 영문 라이브 조합 → SetText 치환(삭제0, live 유지)",
                "ATF word-fwd: 보유 영문 라이브 조합 → '{}' SetText 치환(삭제0, live 유지)",
                apply.replay_preedit
            );
        } else {
            // 길이/형태 불일치(주로 expiry desync — 희귀) → 손상 0 안전책: 보유 영문 그대로
            // 확정하고 교정 스킵(replace_surrounding 미진입 — committed 삭제 오작동 방지).
            self.comp_mgr.confirm_english_hold(self.context, self.tid);
            // 문서에 들어가지 않은 교정이다. 남기면 다음 Backspace 가 친 글을 한 번 더 넣는다.
            self.atf_state.discard_last_correction();
            // S2: process_after_key 가 엔진을 이미 한글 word(전체 한글 word_buffer +
            // 음절 preedit)로 리셋해둔 상태다. 영문만 확정하고 떠나면 문서=영문/엔진=한글
            // word 가 어긋나, 다음 키가 엔진의 잔존 한글 word 를 연장해 "english한글"
            // 이중출력이 난다. 엔진을 reset(빈 조합)한 뒤 영문 모드로 복원해 문서(영문
            // 확정)와 동기화한다 → 손상 0 안전 degrade 실현. reset 이 korean_context·
            // commit·preedit 를 모두 비우므로, 이어지는 set_input_category 의 flush_preedit
            // 가 stale 한글을 commit 으로 흘리지 않는다(reset → set 순서 필수).
            self.engine.reset();
            self.engine.set_input_category(InputCategory::English);
            self.engine.snippet_reset();
            crate::register::dbg_log(
                "ATF word-fwd: 보유 영문 길이 불일치 → 영문 확정 + 엔진 reset·영문복원(이중출력 제거, 손상 0)",
            );
        }
    }

    /// 커서 앞 글을 지우고 교정문을 넣는다. 반환: 2단계 플러시를 예약할까.
    fn apply_typefix_by_replace(&mut self, apply: &AutoFixApply, prev_mode: InputCategory) -> bool {
        // 역방향(한→영): 활성 composition(조합 중 음절)을 **텍스트를 지우지 않고**
        // (keep_text) 종료해 조합 자모를 확정 텍스트로 materialize 한 뒤, committed +
        // 조합(1) 전체 span 을 replace_surrounding 으로 통째 삭제한다.
        //
        // 과거엔 end_composition(clear=range.SetText(empty))로 조합 자모를 제거하고
        // committed(apply.delete_chars)만 삭제했다. 그러나 xterm.js(wmux)/일부 CUAS 는
        // 이 clear SetText 가 시각적으로 무효라 조합 자모가 화면에 잔류 →
        // ShiftStart(-committed)가 뒤 committed 글자만 덮어써 첫 자모가 생존했다
        // ("ㄹㅊㅊ"→"ㄹoo"). materialize 후 전체 span 삭제는 clear 성공 여부와 무관해
        // 앱-독립적으로 정확하다(정상앱은 materialize→삭제 결과가 clear→삭제와 동일).
        let mut delete_span = apply.delete_chars;
        if apply.end_composition && self.comp_mgr.is_active() {
            self.comp_mgr.end_composition_keep_text(self.context, self.tid);
            // materialize 된 조합 음절(1자)을 삭제 span 에 포함. is_active 로 실제 종료를
            // 확인한 경우에만 +1 하므로, 조합이 이미 없으면 committed 만 삭제(구 동작 동일).
            delete_span += 1;
        }
        let outcome = self.comp_mgr.replace_surrounding(
            self.context,
            self.tid,
            delete_span,
            &apply.commit_text,
            &apply.replay_preedit,
            self.comp_sink,
        );
        if self.comp_mgr.take_edit_failed() {
            // 편집 세션 실패 — 교정이 문서에 적용되지 않았다. 성공 토스트·undo·최근 교정
            // 기록을 버리고 엔진을 교정 이전 모드(prev_mode)로 되돌린다. 원 키 출력은 이
            // 키에서 이미 문서에 들어갔으므로(위 insert/commit) 다시 넣지 않는다 — 재삽입은
            // 세션이 거부된 같은 이유로 실패하거나, 문서가 안 바뀐 경우 글자를 겹친다.
            self.atf_state.discard_last_correction();
            self.engine.reset();
            self.engine.set_input_category(prev_mode);
            self.engine.snippet_reset();
            crate::register::dbg_log(
                "ATF: replace_surrounding 편집 세션 실패 → 교정 철회(토스트·undo 폐기)·모드 복원",
            );
            return false;
        }
        match outcome {
            ReplaceOutcome::Normal => false,
            ReplaceOutcome::PhaseSplit => {
                // native(full=true) 펌프-분할: 세션1 이 full 조합을 만들었고 commit
                // 정착은 SetTimer → WM_UNIM_FLUSH2 → Phase2b(commit_and_restart)로
                // 수행한다. 마지막 음절("기")을 TSF 조합으로 유지하므로 엔진의 잔여
                // preedit("기")을 **보존**한다(remove_preedit 금지). 그래야 사용자가
                // 이어서 받침을 쳐도 엔진 상태가 일치한다(replay 후 engine.clear_commit()
                // 은 commit 만 비우고 preedit "기" 는 보존 — auto_typefix.rs:389 확인).
                crate::register::dbg_log(
                    "native: PhaseSplit → SetTimer→WM_UNIM_FLUSH2 Phase2b, 엔진 preedit 보존",
                );
                true
            }
            ReplaceOutcome::SynthBatch => {
                // 단일배치가 교정문 전체(commit+마지막음절)를 확정했다 →
                // 보존돼 있던 마지막음절 preedit("기")까지 비워 문서=엔진 동기.
                // schedule_flush 는 false 유지(타이머/Phase2 미진입).
                self.atf_state.note_committed(&apply.replay_preedit);
                self.engine.preedit_committed_by_host();
                crate::register::dbg_log("synth 단일배치 → 엔진 preedit 클리어(no flush)");
                false
            }
            ReplaceOutcome::SynthHeadTail => {
                // R6b — 머리(commit "우간")만 단일배치 확정. 꼬리("다")는
                // store_pending_tail 에 적재돼 PENDING==0 게이트(WM_UNIM_TAIL) 후 라이브
                // 조합으로 띄운다. **엔진 preedit "다" 보존**(remove 금지) → 사용자가 다음
                // 자모를 치면 press_key 가 "다"→"단" 갱신, update_composition 라이브 연장.
                // 안전망 타이머 무장(게이트 누락·echo 미복귀·rev_window 부재 대비).
                crate::register::dbg_log(
                    "synth head-tail → 머리 확정 + 꼬리 라이브 예약(엔진 preedit 보존)",
                );
                true
            }
        }
    }
}

/// 문서에 떠 있는 조합 글. 이 키 직전에 단어 모드가 꺼졌으면 확정 대기 글에 들어 있다.
pub(crate) fn live_text(engine: &InputEngine) -> String {
    format!("{}{}", engine.commit_str(), engine.preedit_str())
}

/// 커서 앞 글이 교정문(`corrected`)과 같은지 문서에서 읽어 보고, 되돌릴 때 지울 글자 수를 돌려준다.
///
/// 클릭이나 앱이 처리한 키로 캐럿이 옮겨졌을 수 있어 글자 수만 믿고 지우면 엉뚱한 글이 사라진다.
///
/// 문서를 보여 주지 않는 앱(옛 메모장·터미널 등)은 다음 둘 중 하나일 때만 글자 수로 되돌린다.
/// - 교정이 남긴 조합이 아직 떠 있다 — 클릭하면 조합이 끝나므로 캐럿이 그대로다.
/// - `OnTestKeyDown` 을 부르지 않는 앱(터미널류)이다 — Ctrl+Z 를 넘기면 실행 취소가 아니라 셸 멈춤
///   같은 다른 뜻이 되므로 종전 동작을 지킨다.
pub(crate) fn undo_delete_span(
    context: &ITfContext,
    tid: u32,
    comp_mgr: &CompositionManager,
    corrected: &str,
) -> Result<u32, &'static str> {
    // 지우는 쪽은 UTF-16 단위로 센다(`snippet_gate::plan_replace` 와 같은 까닭).
    if corrected.chars().any(|c| c.len_utf16() > 1) {
        return Err("non_bmp");
    }
    let by_count = || u32::try_from(corrected.chars().count()).unwrap_or(u32::MAX);
    // 조합이 있으면 selection 은 조합 range 이므로 선택으로 보지 않는다.
    let collapse = comp_mgr.is_active();
    let read = composition::read_hanja_surrounding(context, tid, collapse);
    let hidden = read
        .as_ref()
        .is_none_or(|r| crate::snippet_gate::doc_hidden(&r.surrounding_text, r.cursor, corrected));
    if hidden && (collapse || crate::synth_input::sink_asymmetric()) {
        return Ok(by_count());
    }
    let read = read.ok_or("unreadable")?;
    crate::snippet_gate::verify_before_cursor(
        &read.surrounding_text,
        read.cursor,
        read.anchor,
        collapse,
        corrected,
    )
    .map(|n| u32::try_from(n).unwrap_or(u32::MAX))
}

/// `apply_snippet_replacement` 결과.
enum SnippetApply {
    /// 교체를 수행했다(또는 실패해 이 키의 글을 되살렸다). 호출부는 키를 소비한다.
    Done { schedule_flush: bool },
    /// 문서가 엔진이 아는 모습과 맞지 않거나 안전하게 지울 수 없다 — 문서는 그대로다.
    Rejected(&'static str),
}

/// 교체 전에 커서 앞 글을 확인하고 지울 글자 수를 돌려준다. 문서는 바꾸지 않는다.
fn snippet_delete_span(
    engine: &InputEngine,
    comp_mgr: &CompositionManager,
    context: &ITfContext,
    tid: u32,
    kind: unim::input_engine::SnippetReplaceKind,
    plan: &crate::snippet_gate::ReplacePlan,
    check: TailCheck,
) -> Result<usize, &'static str> {
    // 조합이 있으면 selection 은 조합 range 이므로 선택을 무시한다.
    let collapse = comp_mgr.is_active();
    let read = composition::read_hanja_surrounding(context, tid, collapse);
    let seen = read.as_ref().map(|r| (r.surrounding_text.as_str(), r.cursor, r.anchor));
    if check == TailCheck::TrustHidden
        && crate::snippet_gate::tail_hidden(seen, collapse, &plan.expected)
    {
        if kind == unim::input_engine::SnippetReplaceKind::Expand
            && !crate::caret_guard::trigger_in_time(engine.snippet_trigger().chars().count())
        {
            return Err("hidden_slow_trigger");
        }
        return crate::snippet_gate::hidden_delete_count(plan);
    }
    let read = read.as_ref().ok_or("read_failed")?;
    crate::snippet_gate::verify_before_cursor(
        &read.surrounding_text,
        read.cursor,
        read.anchor,
        collapse,
        &plan.expected,
    )
    .inspect_err(|reason| {
        // 원인 구분용 수치만 남긴다(글 평문은 남기지 않는다): 문서를 못 읽은 것인지(앞 글 0),
        // 늦게 읽힌 것인지(끝이 일부만 맞음)를 가린다.
        let before: String = read.surrounding_text.chars().take(read.cursor as usize).collect();
        crate::register::dbg_log(&format!(
            "snippet verify: reason={reason} before_len={} cursor={} anchor={} expected_len={} tail_match={} collapse={collapse} check={check:?}",
            before.chars().count(),
            read.cursor,
            read.anchor,
            plan.expected.chars().count(),
            crate::snippet_gate::trailing_match_len(&before, &plan.expected),
        ));
    })
}

/// 상용구 교체(확장·되돌리기)를 문서에 적용한다.
///
/// 한자 단어 대상① 교체(`apply_hanja_replacement`)와 같은 수단이다 — 조합을 지우지 않고
/// 확정 텍스트로 만든 뒤(`end_composition_keep_text`) `replace_surrounding` 으로 커서 앞을 통째
/// 교체한다. 교체는 새 조합을 시작하지 않으므로(preedit "") 펌프-분할 불변식
/// (`INVARIANT-chrome-pump-split.md`)에 걸리지 않는다 — 확정 교체와 새 조합 시작을 한 편집
/// 세션에 합치지 않는다.
///
/// 한자와 다른 점은 **문서 대조**다. 엔진의 꼬리는 TSF 가 보지 못하는 키·마우스 클릭으로 낡을
/// 수 있어, 교체 전에 문서에서 커서 앞 글을 읽어 엔진이 말한 글과 같을 때만 지운다. 다르면
/// 문서를 건드리지 않고 `Rejected` 를 돌려준다(fail-closed). 확정된 글을 보여 주지 않는 CUAS
/// 문서(IMM32 앱)는 `TailCheck::TrustHidden` 일 때만 꼬리를 믿는다 — 캐럿이 옮겨지면 꼬리가 비워진다
/// (`caret_guard`). 사용자 평문은 로그에 남기지 않는다 — 글자 수·이유만.
#[allow(clippy::too_many_arguments)]
fn apply_snippet_replacement(
    engine: &mut InputEngine,
    comp_mgr: &mut CompositionManager,
    context: &ITfContext,
    tid: u32,
    comp_sink: &ITfCompositionSink,
    composition_unsupported: bool,
    preedit_win: &mut Option<PreeditWindow>,
    fallback_pending: &AtomicUsize,
    atf_state: &mut AutoTypeFixState,
    rep: &unim::input_engine::SnippetReplacement,
    pre_preedit: &str,
    key_commit: &str,
    check: TailCheck,
) -> SnippetApply {
    let hold = comp_mgr.english_hold_active();
    let in_doc = comp_mgr.is_active() && !composition_unsupported;
    // 문서 안에 조합으로 떠 있던 글: 한글 조합(엔진 preedit)만. 영문 보유는 엔진이 확정한 글(꼬리)에
    // 이미 들어 있고, 오버레이 조합은 문서에 없다.
    let preedit_in_doc = if in_doc && !hold { pre_preedit } else { "" };

    let plan = match crate::snippet_gate::plan_replace(rep, preedit_in_doc) {
        Ok(p) => p,
        Err(reason) => return SnippetApply::Rejected(reason),
    };

    let delete_in_doc = match snippet_delete_span(engine, comp_mgr, context, tid, rep.kind, &plan, check) {
        Ok(n) => n,
        Err(reason) => return SnippetApply::Rejected(reason),
    };

    // 조합을 지우지 않고 확정 텍스트로 만든다 — 아래 교체가 전체 span 을 통째 지운다.
    if hold {
        comp_mgr.confirm_english_hold(context, tid);
    } else if comp_mgr.is_active() {
        comp_mgr.end_composition_keep_text(context, tid);
    } else if composition_unsupported {
        // 오버레이 폴백: 조합 음절은 창에만 있다 — 폴백 경로의 빈 preedit 처리와 동일.
        if let Some(win) = preedit_win.as_mut() {
            win.hide();
        }
        fallback_pending.store(0, Ordering::SeqCst);
    }

    let outcome = comp_mgr.replace_surrounding(
        context,
        tid,
        u32::try_from(delete_in_doc).unwrap_or(u32::MAX),
        &plan.insert,
        "",
        comp_sink,
    );
    // ATF 키스트로크 버퍼·undo 기준이 문서와 어긋난다(한자 교체와 같다). 엔진의 상용구 꼬리와
    // 되돌리기 상태는 성공하면 엔진이 이미 교체 뒤 모습으로 맞춰 두었으므로 건드리지 않는다.
    atf_state.reset_on_focus();
    if comp_mgr.take_edit_failed() {
        engine.snippet_reset();
        // 교체 세션이 실패했다 — 문서는 (조합을 확정 텍스트로 만든 것 말고는) 그대로다. 되돌리기는
        // 할 일이 없고, 확장이면 이 키로 친 글(트리거 마지막 글자 등)을 되살려 입력이 사라지지 않게 한다.
        let revive = if rep.kind == unim::input_engine::SnippetReplaceKind::Expand {
            key_commit.strip_prefix(preedit_in_doc).unwrap_or("")
        } else {
            ""
        };
        if !revive.is_empty() {
            comp_mgr.insert_text(context, tid, revive);
        }
        crate::register::dbg_log(&format!(
            "snippet replace: 편집 세션 실패 → 철회 revive_len={}",
            revive.chars().count()
        ));
        return SnippetApply::Done { schedule_flush: false };
    }
    let mut schedule_flush = false;
    match outcome {
        ReplaceOutcome::Normal => {}
        ReplaceOutcome::PhaseSplit => schedule_flush = true, // preedit "" 라 미발생(형식상 안전망)
        ReplaceOutcome::SynthBatch => engine.remove_preedit(),
        ReplaceOutcome::SynthHeadTail => {
            // preedit="" 경로라 미발생(방어적). 엔진 preedit 클리어 + 슬롯 폐기.
            let _ = crate::synth_input::discard_pending_tail();
            engine.remove_preedit();
        }
    }
    crate::register::dbg_log(&format!(
        "snippet replace: kind={:?} delete={} (doc={delete_in_doc}) preedit_in_doc={} insert_len={} outcome={outcome:?}",
        rep.kind,
        rep.delete_chars,
        preedit_in_doc.chars().count(),
        plan.insert.chars().count()
    ));
    SnippetApply::Done { schedule_flush }
}

/// 한자 단어 교체 페이로드 분기 — 대상③ 은 커서 기준 앞·뒤 삭제(`apply_surrounding_word_replacement`),
/// 그 외(대상①·RecentWord)는 종전 `apply_hanja_replacement`. 키보드·마우스 확정 두 호출부 공용.
/// 반환: b1 Phase2 플러시 예약 필요 여부.
#[allow(clippy::too_many_arguments)]
fn apply_hanja_payload(
    engine: &mut InputEngine,
    comp_mgr: &mut CompositionManager,
    context: &ITfContext,
    tid: u32,
    comp_sink: &ITfCompositionSink,
    composition_unsupported: bool,
    preedit_win: &mut Option<PreeditWindow>,
    fallback_pending: &AtomicUsize,
    atf_state: &mut AutoTypeFixState,
    rep: &HanjaReplacement,
) -> bool {
    // 한자 교체는 문서를 바꾼다 — 상용구 꼬리가 낡는다.
    engine.snippet_reset();
    if rep.source == HanjaSource::SurroundingWord {
        return apply_surrounding_word_replacement(context, tid, atf_state, rep);
    }
    apply_hanja_replacement(
        engine,
        comp_mgr,
        context,
        tid,
        comp_sink,
        composition_unsupported,
        preedit_win,
        fallback_pending,
        atf_state,
        rep,
    )
}

/// 대상③ 교체 적용(`HANJA_WORD_SPEC` §4.4·§2.4b.5) — 문서 범위 `[c−a, c+b)` 를 한 편집 세션에서
/// 대조(target 과 같을 때만)하고 `SetText` 로 치환한다.
///
/// 대상③ 은 idle(조합 없음)에서만 열리므로 조합 종료·오버레이 정리가 필요 없다. 실패
/// (`range_failed`·`selection`·`delete_failed`·`verify_mismatch`)하면 문서를 건드리지 않고
/// 커밋하지 않는다. 성공하면 ATF 상태를 비운다(§2.6 — 키스트로크 버퍼·undo 기준이 문서와
/// 어긋난다). 사용자 평문은 남기지 않는다(§2.8) — 글자 수·이유만.
/// 반환: 항상 false(교체는 preedit "" 라 b1 플러시 불필요).
fn apply_surrounding_word_replacement(
    context: &ITfContext,
    tid: u32,
    atf_state: &mut AutoTypeFixState,
    rep: &HanjaReplacement,
) -> bool {
    let result = composition::replace_around_cursor(
        context,
        tid,
        rep.delete_chars,
        rep.delete_after_chars,
        &rep.expect_text,
        &rep.text,
    );
    if result.is_ok() {
        atf_state.reset_on_focus();
    }
    crate::register::dbg_log(&format!(
        "surrounding word replace: a={} b={} text_len={} result={}",
        rep.delete_chars,
        rep.delete_after_chars,
        rep.text.chars().count(),
        match result {
            Ok(()) => "ok",
            Err(reason) => reason,
        }
    ));
    false
}

/// 한자 단어 대상① 교체 페이로드를 문서에 적용한다 (키보드·마우스 확정 공용,
/// `HANJA_WORD_SPEC` §4.4).
///
/// 역방향 `AutoTypeFix` 와 같은 레시피: 조합("국")을 지우지 않고 확정 텍스트로 materialize
/// (`end_composition_keep_text`) 한 뒤 `확정 접두 + 조합` 전체 span 을 `replace_surrounding`
/// 으로 통째 교체한다 — clear `SetText` 가 시각적으로 무효인 CUAS/xterm.js 앱에서도 조합
/// 자모가 잔류하지 않는다. 오버레이 조합 앱은 preedit 이 문서에 없으므로 span 은 확정
/// 접두만이고 오버레이 창을 비운다. 교체는 항상 preedit "" 라 `PhaseSplit`/`SynthHeadTail`
/// 은 발생하지 않는다(exhaustive arm 만 존재 — 수동 typefix 블록과 동일).
///
/// 끝에 ATF 상태를 비운다(§2.6 — 교체로 키스트로크 버퍼·undo 기준 텍스트가 문서와 어긋나므로
/// 소비 후 폐기; undo 를 남기면 Ctrl+Z 가 교정 글자 수만큼 한자 텍스트를 지운다).
/// 반환: b1 Phase2 플러시 예약 필요 여부(`KeyDownOutcome.schedule_flush`).
#[allow(clippy::too_many_arguments)]
fn apply_hanja_replacement(
    engine: &mut InputEngine,
    comp_mgr: &mut CompositionManager,
    context: &ITfContext,
    tid: u32,
    comp_sink: &ITfCompositionSink,
    composition_unsupported: bool,
    preedit_win: &mut Option<PreeditWindow>,
    fallback_pending: &AtomicUsize,
    atf_state: &mut AutoTypeFixState,
    rep: &HanjaReplacement,
) -> bool {
    let mut span = rep.delete_chars;
    let in_doc = comp_mgr.is_active();
    // fail-closed: 정상 앱인데 조합이 사라졌다 = 팝업 대기 중 앱이 조합을 종료했다. 종료된
    // 조합 텍스트는 평문으로 문서에 남아 있어 delete_chars 만 지우면 캐럿 앞 조합 음절을
    // 접두로 오인해 지운다("대大韓民國"). 문서를 건드리지 않고 버린다(§2.2.3 — 잘못 지우는
    // 것이 최악). 1차 방어는 OnCompositionTerminated 의 한자 모드 취소다.
    if !in_doc && !composition_unsupported && rep.preedit_chars > 0 {
        atf_state.reset_on_focus();
        crate::register::dbg_log(&format!(
            "hanja replace: composition gone → dropped (delete={} preedit={})",
            rep.delete_chars, rep.preedit_chars
        ));
        return false;
    }
    if in_doc {
        comp_mgr.end_composition_keep_text(context, tid);
        span += rep.preedit_chars;
    } else if composition_unsupported {
        // 오버레이 폴백: 조합 음절은 창에만 있다 — 폴백 경로의 빈 preedit 처리와 동일.
        if let Some(win) = preedit_win.as_mut() {
            win.hide();
        }
        fallback_pending.store(0, Ordering::SeqCst);
    }
    let outcome = comp_mgr.replace_surrounding(context, tid, span, &rep.text, "", comp_sink);
    let mut schedule_flush = false;
    match outcome {
        ReplaceOutcome::Normal => {}
        ReplaceOutcome::PhaseSplit => schedule_flush = true, // native(형식상 안전망)
        ReplaceOutcome::SynthBatch => engine.remove_preedit(),
        ReplaceOutcome::SynthHeadTail => {
            // preedit="" 경로라 미발생(방어적). 엔진 preedit 클리어 + 슬롯 폐기.
            let _ = crate::synth_input::discard_pending_tail();
            engine.remove_preedit();
        }
    }
    atf_state.reset_on_focus();
    // 사용자 입력 평문은 남기지 않는다 — 글자 수만.
    crate::register::dbg_log(&format!(
        "hanja replace: delete={} preedit={} in_doc={in_doc} span={span} text_len={} outcome={outcome:?}",
        rep.delete_chars,
        rep.preedit_chars,
        rep.text.chars().count()
    ));
    schedule_flush
}

/// b1 Phase2 — 보류 삽입(PendingInsert)을 TSF 로 삽입한다 (타이머 발화 / race-flush
/// 공용). 1회성: `take_pending_insert()` 가 None 이면 즉시 반환(중복 호출 무해).
///
/// - `commit_text`("서")는 composition 으로 감싸 확정 삽입.
/// - `last_syllable`("기")은 `start_composition` 으로 미확정 조합 유지.
/// - Blink 가 신규 조합을 즉시 terminate 하면 확정 폴백 + 엔진 preedit 제거(동기).
///
/// 호출자는 `engine·comp_mgr` 락을 보유한 상태로 호출한다(SendInput 미사용이라
/// edit session 안전). 어떤 실패도 패닉 금지(`dbg_log`).
///
/// 반환: 실제로 삽입을 수행했으면 true(타이머가 `KillTimer` 판단에 사용).
pub fn flush_pending_insert(
    engine: &mut InputEngine,
    comp_mgr: &mut CompositionManager,
    context: &ITfContext,
    tid: u32,
    comp_sink: &ITfCompositionSink,
) -> bool {
    let Some(pending) = crate::synth_input::take_pending_insert() else {
        return false;
    };
    // D3: 실제 삽입을 1회 수행하는 이 시점에 read-back 게이트도 함께 해제한다(타이머·
    // race-flush·WM_UNIM_FLUSH·degrade 공용 진입점이라 stale 게이트 잔존을 원천 차단).
    crate::synth_input::disarm_readback_gate();
    crate::register::dbg_log(&format!(
        "b1: flush commit_len={} last_len={}",
        pending.commit_text.chars().count(),
        pending.last_syllable.chars().count()
    ));
    let composed_fallback = comp_mgr.insert_pending(
        context,
        tid,
        &pending.commit_text,
        &pending.last_syllable,
        comp_sink,
    );
    // 마지막 음절을 조합으로 유지하지 못하고 확정 폴백했으면(Blink 즉시 terminate)
    // 엔진의 잔여 preedit("기")도 비워 "문서=확정, 엔진=빈 조합" 동기를 맞춘다.
    if composed_fallback {
        engine.preedit_committed_by_host();
        crate::register::dbg_log("b1: flush compose 폴백 → 엔진 preedit 리셋");
    }
    true
}

/// b1[D] Phase2b — 메시지 펌프(`WM_UNIM_FLUSH2`) 후 보류 재시작을 `commit_and_restart` 로
/// 확정한다. Phase2a(`insert_pending` case3)가 세션A 조합을 만들고 `PENDING_RESTART` 를
/// 적재한 뒤 호출부가 펌프를 돌린 다음 진입한다. 보류 재시작이 없으면 no-op.
///
/// 호출자는 engine→composition 락을 보유한 상태로 호출한다(SendInput 미사용 →
/// edit session 안전). 어떤 실패도 패닉 금지(`dbg_log`).
/// 반환: 실제로 확정을 수행했으면 true.
pub fn flush_restart_phase_b(
    engine: &mut InputEngine,
    comp_mgr: &mut CompositionManager,
    context: &ITfContext,
    tid: u32,
    comp_sink: &ITfCompositionSink,
) -> bool {
    let Some((commit_text, last_syllable)) = crate::synth_input::take_pending_restart() else {
        return false;
    };
    crate::register::dbg_log(&format!(
        "b1[D]: Phase2b flush commit_len={} last_len={}",
        commit_text.chars().count(),
        last_syllable.chars().count()
    ));
    let composed_fallback =
        comp_mgr.insert_restart_phase_b(context, tid, &commit_text, &last_syllable, comp_sink);
    if composed_fallback {
        engine.preedit_committed_by_host();
        crate::register::dbg_log("b1[D]: Phase2b compose 폴백 → 엔진 preedit 리셋");
    }
    true
}

/// R6b — 보류 꼬리(`PENDING_TAIL`)를 라이브 조합 또는 degrade 확정한다. 1회성(take).
///
/// 진입점: `text_service` 의 WM_UNIM_TAIL(게이트)·WM_TIMER(안전망)·race-flush·rev_window
/// 부재 동기 degrade. 호출자는 engine→composition 락 보유. PENDING 으로 라이브 가능
/// 여부를 **내부 판정**한다:
/// - `deletes_still_pending`(`PENDING>head_residual`: BS echo 미복귀 → 캐럿 미정착):
///   라이브 불가 → `append_tail_batch` FIFO degrade.
/// - PENDING<=`head_residual`(`BS` 드레인 완료, 머리 no-echo 잔류 포함): `start_composition` 시도.
///   성공=라이브(`set_tail_live` + `clear_synth_echo`, 엔진 preedit 보존),
///   거부=`append_tail_batch` degrade.
///
/// degrade 시 엔진 preedit 클리어(문서=확정/엔진=빈조합 동기). `SendInput` 은 edit session
/// 밖에서만 호출되므로(이 함수는 wndproc/OnKeyDown 비-세션 컨텍스트에서 호출) 안전.
/// 반환: degrade(확정 폴백)했으면 true, 라이브 유지면 false.
pub fn flush_pending_tail(
    engine: &mut InputEngine,
    comp_mgr: &mut CompositionManager,
    context: &ITfContext,
    tid: u32,
    comp_sink: &ITfCompositionSink,
) -> bool {
    let Some(tail) = crate::synth_input::take_pending_tail() else {
        return false;
    };
    if crate::synth_input::deletes_still_pending() {
        // BS 삭제 echo 미복귀(PENDING>head_residual) → 캐럿 미정착 → 라이브 불가.
        // 입력큐 FIFO degrade(누적).
        crate::synth_input::append_tail_batch(&tail);
        engine.preedit_committed_by_host();
        crate::register::dbg_log(
            "synth tail: 삭제 미복귀(PENDING>residual) → FIFO degrade(append) + preedit 클리어",
        );
        return true;
    }
    comp_mgr.start_composition(context, tid, &tail, comp_sink);
    if comp_mgr.is_active() {
        crate::synth_input::set_tail_live();
        // 라이브 성립 확정 → 합성 echo 회계 정리. 로그에 pending/residual 값을 남겨 device-QA
        // 에서 conhost/Blink(예 1/1)와 wezterm(0/N) 경로를 구분한다(clear 전에 스냅샷).
        let (p, r) = crate::synth_input::synth_echo_state();
        crate::synth_input::clear_synth_echo();
        crate::register::dbg_log(&format!(
            "synth tail: 삭제완료(머리 no-echo residual) → 라이브 조합 성립(conhost/Blink) pending={p} residual={r}"
        ));
        false
    } else {
        crate::synth_input::append_tail_batch(&tail);
        engine.preedit_committed_by_host();
        crate::register::dbg_log("synth tail: start_composition 거부 → degrade(append) + preedit 클리어");
        true
    }
}

/// engine 의 pending `PopupAction` 을 모두 소비해 out-of-process 렌더러로 송신한다 (§6.5).
///
/// 액션 루프는 **플래그만 수집**한다:
/// - `first` = Show*(ShowHanja/ShowSpecial/ShowEmoji) 수신 (새 팝업).
/// - `hide`  = `HidePopup` 수신 (선택 확정 또는 Esc).
/// - `flash` = `HanjaCandidatesReordered` 에서 `was_bookmarked && !bookmarked` (★ 해제 신호).
///
/// 렌더 데이터는 액션이 아니라 **엔진 `SoT`** 에서 추출한다:
/// `engine.popup_state().view_model(home_row)` → `to_render_state`(§4 column-major 평탄화)
/// → `send_render`. `rows/cols/total_pages`·헤더·뜻·탭·초기★ 가 첫 Show 부터 정확하므로
/// H3(전치)/H4(하이라이트)/H5(첫표시 격자)/H9(헤더·뜻)/H14(초기★)가 일괄 해소된다.
///
/// `selected`(=`sel_row`) 필드는 어디서도 사용하지 않는다 (좌표 `SoT` 만 신뢰).
fn drain_popup_actions(
    engine: &mut InputEngine,
    popup: &mut PopupClient,
    // 조합 range 스크린 rect(left,top,right,bottom) — 렌더러 캐럿 앵커링용. None=중앙 폴백.
    caret_rect: Option<(i32, i32, i32, i32)>,
) {
    use unim::input_engine::PopupAction;

    let mut first = false; // Show* 수신
    let mut hide = false; // HidePopup 수신
    let mut flash = false; // ★ 해제 신호
    let mut any = false;

    while let Some(action) = engine.take_popup_action() {
        any = true;
        // PopupAction 의 모든 variant 를 명시 match (신규 variant 추가 시 컴파일 에러로 감지).
        match &action {
            PopupAction::ShowHanja { .. }
            | PopupAction::ShowSpecial { .. }
            | PopupAction::ShowEmoji { .. } => first = true,
            PopupAction::HidePopup => hide = true,
            PopupAction::HanjaCandidatesReordered {
                bookmarked,
                was_bookmarked,
                ..
            } => flash = *was_bookmarked && !*bookmarked,
            // Navigate/PageJump/BookmarkChanged → view_model 이 전부 반영하므로 플래그 불필요.
            PopupAction::PopupNavigate { .. }
            | PopupAction::PageJump { .. }
            | PopupAction::HanjaBookmarkChanged { .. } => {}
        }
        crate::register::dbg_log(&format!(
            "popup_ipc: drain action variant first={first} hide={hide} flash={flash}"
        ));
    }

    if hide {
        popup.hide();
        return;
    }
    if !any {
        return;
    }

    // 엔진 SoT 에서 완성된 view model 추출 (H3/H4/H5/H9/H14 일괄 해소 지점).
    let home_row = engine.home_row_labels().to_string();
    if let Some(state) = engine.popup_state() {
        let mut rs = to_render_state(&state.view_model(&home_row));
        // 캐럿 앵커링(돋보기 추종) — 렌더러가 이 rect 하단에 팝업을 배치한다.
        rs.caret_rect = caret_rect;
        popup.send_render(rs, first, flash);
    } else if popup.is_active() {
        // 액션은 있었는데 상태가 없음 — 방어적 Hide.
        crate::register::dbg_log("popup_ipc: actions present but popup_state()=None → defensive hide");
        popup.hide();
    }
}

/// 역채널 마우스 이벤트를 엔진에 적용한다 (§11.G — TSF 스레드 wndproc 에서만 호출).
///
/// **코어 무수정 제약**: `popup_select`/`popup_cancel` 은 `pub(super)` 라 직접 호출
/// 불가하므로, 동등한 **공개 `press_key` 경로**로 라우팅한다:
/// - cell 선택 → `handle_click` 으로 sel 이동 후 `press_key(Enter)` (`Enter→Select→popup_select`)
/// - 외부 취소 → `press_key(Escape)` (`Escape→Cancel→popup_cancel`: 원본 한글 커밋+HidePopup)
/// - 탭 전환 → `press_key(CatLetter 키)` (엔진 카테고리 점프 + `ShowEmoji` 재발행)
///
/// 키보드 경로와 **완전 동일한 엔진 상태 전이**를 재사용하므로 `SoT` 일관성이 보장된다.
///
/// 적용 후 `drain_popup_actions` 로 `view_model` 재전송/hide 하고, `commit_buffer` 가
/// 차 있으면 보관된 `ITfContext` 로 비조합 문서 삽입한다.
///
/// 어떤 실패도 panic 금지 — 전부 `dbg_log`. 엔진 락은 호출자(wndproc)가 짧게 보유.
/// `last_owner`/`last_seq` 는 마지막 `send_render` 의 식별자 (stale 차단용).
#[allow(clippy::too_many_arguments)]
pub fn apply_reverse_event(
    engine: &mut InputEngine,
    config: &Config,
    comp_mgr: &mut CompositionManager,
    popup: &mut PopupClient,
    context: Option<&ITfContext>,
    tid: u32,
    comp_sink: &ITfCompositionSink,
    env: &RevEnvelope,
    last_owner: u64,
    last_seq: u64,
    // 한자 단어 교체(apply_hanja_replacement)용 오버레이·ATF 상태 — 호출부가 기존 락
    // (engine → config → composition → popup → last_context) 뒤에 취득해 넘긴다.
    composition_unsupported: bool,
    preedit_win: &mut Option<PreeditWindow>,
    fallback_pending: &AtomicUsize,
    atf_state: &mut AutoTypeFixState,
) {
    // ── stale 차단: 포커스 전환 race 로 옛 팝업에 보낸 이벤트는 무시 ──
    // owner_hwnd 와 seq 가 모두 마지막 send_render 와 일치해야 적용한다.
    if env.owner_hwnd != last_owner || env.seq != last_seq {
        crate::register::dbg_log(&format!(
            "popup_rev: stale evt owner={:#x}/cur={:#x} seq={}/cur={} → ignore",
            env.owner_hwnd, last_owner, env.seq, last_seq
        ));
        return;
    }
    // 팝업이 이미 닫혔으면 무시.
    if engine.popup_state().is_none() {
        crate::register::dbg_log("popup_rev: popup_state()=None → ignore evt");
        return;
    }

    crate::register::dbg_log(&format!("popup_rev: apply {:?}", env.event));

    route_popup_click(engine, config, &env.event);

    // ── 적용 후 재렌더/확정 처리 ──
    // pending PopupAction 을 소비해 view_model 재전송 또는 hide.
    // 재렌더 시에도 캐럿 앵커 유지(페이지/탭/확장 전환 후 위치 고정) — context 있으면 rect 계산.
    let caret_rect = context.and_then(|ctx| get_composition_screen_rect(ctx, tid));
    drain_popup_actions(engine, popup, caret_rect);

    // 한자 단어 대상① 마우스 확정 — 교체 페이로드(키보드 경로와 같은 공용 함수). 교체는
    // preedit "" 라 PhaseSplit/SynthHeadTail 이 없어 schedule_flush 는 로그만 남긴다.
    // 이어지는 commit_str 블록은 페이로드 확정 시 commit_buffer 가 비어 no-op.
    if let Some(rep) = engine.take_hanja_replacement() {
        match context {
            Some(ctx) => {
                let schedule_flush = apply_hanja_payload(
                    engine,
                    comp_mgr,
                    ctx,
                    tid,
                    comp_sink,
                    composition_unsupported,
                    preedit_win,
                    fallback_pending,
                    atf_state,
                    &rep,
                );
                crate::register::dbg_log(&format!(
                    "popup_rev: hanja replacement applied (schedule_flush={schedule_flush})"
                ));
            }
            None => {
                crate::register::dbg_log("popup_rev: no context — hanja replacement dropped");
            }
        }
    }

    // 마우스 확정 텍스트(commit_buffer)가 있으면 보관 컨텍스트로 비조합 문서 삽입.
    let commit = if engine.commit_str().is_empty() {
        String::new()
    } else {
        let c = engine.commit_str().to_string();
        engine.clear_commit();
        c
    };
    if !commit.is_empty() {
        match context {
            Some(ctx) => {
                // 비조합 삽입 (키보드 Enter 와 달리 활성 composition 없음).
                // 잔류 composition 이 있으면 먼저 종료해 잔상 방지.
                if comp_mgr.is_active() {
                    comp_mgr.end_composition(ctx, tid);
                }
                comp_mgr.insert_text(ctx, tid, &commit);
                crate::register::dbg_log_ev!(
                    "popup_rev: commit inserted",
                    "popup_rev: commit inserted '{commit}'"
                );
            }
            None => {
                crate::register::dbg_log_ev!(
                    "popup_rev: no context — commit deferred (dropped)",
                    "popup_rev: no context — commit '{commit}' deferred (dropped)"
                );
            }
        }
    }
    let _ = comp_sink; // 비조합 삽입 경로는 comp_sink 불필요 (서명 일관성 위해 보유).
}

/// 팝업 마우스 이벤트 하나를 같은 뜻의 키 입력·팝업 조작으로 바꿔 엔진에 넣는다.
fn route_popup_click(engine: &mut InputEngine, config: &Config, event: &RevEvent) {
    let modifiers = ModifierState::default();
    match event {
        RevEvent::CellClick { row, col } => {
            // 1) 클릭한 셀로 selection 이동 (column-major 좌표 그대로 엔진에 전달).
            let result = match engine.popup_state_mut() {
                Some(state) => state.handle_click(*row as usize, *col as usize),
                None => return,
            };
            match result {
                unim::popup::PopupKeyResult::Select(_) => {
                    // 키보드 Enter 와 동일 경로로 확정 (popup_select → commit_buffer+HidePopup).
                    let _ = engine.press_key(KeyCode::Enter, modifiers, config);
                }
                _ => {
                    crate::register::dbg_log(
                        "popup_rev: cell_click non-select (empty/consumed) → re-render only",
                    );
                }
            }
        }
        RevEvent::PageClick { dir } => {
            let page_dir = if *dir == crate::popup_ipc::evt_kind::PAGE_DIR_PREV {
                unim::input_engine::PageDirection::Prev
            } else {
                unim::input_engine::PageDirection::Next
            };
            let _ = engine.popup_change_page(page_dir);
        }
        RevEvent::TabClick { index } => {
            // 이모지 카테고리 점프 — 키보드 CatLetter(홈행 ASDFGHJKL) 경로 재사용.
            // 엔진이 refresh_emoji_category_items + ShowEmoji 재발행 + sel 리셋을 일괄 처리.
            let key = cat_index_to_keycode(*index);
            if let Some(kc) = key {
                let _ = engine.press_key(kc, modifiers, config);
            } else {
                crate::register::dbg_log(&format!(
                    "popup_rev: tab_click index={index} out of 0..8 → ignore"
                ));
            }
        }
        RevEvent::ExpandToggle => {
            // 한자 확장/축소 — PopupState 의 공개 메서드 직접 호출 (키보드 Period 동치).
            if let Some(state) = engine.popup_state_mut() {
                state.toggle_hanja_expanded();
            }
        }
        RevEvent::OutsideCancel => {
            // 키보드 Escape 와 동일 경로 → popup_cancel (원본 한글 커밋 + HidePopup).
            let _ = engine.press_key(KeyCode::Escape, modifiers, config);
        }
        // 음성 이벤트는 `rev_drain_and_apply` 가 앞에서 처리해 여기 오지 않는다(방어).
        RevEvent::VoiceCommit { .. } | RevEvent::VoiceActive { .. } => {}
    }
}

/// 이모지 카테고리 인덱스(0..8) → 홈행 물리 키 `KeyCode` (ASDFGHJKL).
///
/// 엔진 `keycode_to_popup_key` 의 `KeyCode::A..L → CatLetter(0..8)` 매핑과 동일.
fn cat_index_to_keycode(index: u32) -> Option<unim::keycode::KeyCode> {
    use unim::keycode::KeyCode;
    Some(match index {
        0 => KeyCode::A,
        1 => KeyCode::S,
        2 => KeyCode::D,
        3 => KeyCode::F,
        4 => KeyCode::G,
        5 => KeyCode::H,
        6 => KeyCode::J,
        7 => KeyCode::K,
        8 => KeyCode::L,
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::leaves_text_alone;

    /// 낱말 가운데 볼륨 키를 눌러도 친 글의 기억이 남아야 한다. 캐럿을 옮기거나 글을 바꾸는 키는 아니다.
    #[test]
    fn only_harmless_keys_leave_text_alone() {
        for vk in [0x10, 0x13, 0x14, 0x2C, 0x90, 0xAD, 0xAE, 0xAF, 0xB3] {
            assert!(leaves_text_alone(vk), "{vk:#x}");
        }
        // Backspace, Enter, Space, End, Home, ←, Insert, Delete, 넘패드 0
        for vk in [0x08, 0x0D, 0x20, 0x23, 0x24, 0x25, 0x2D, 0x2E, 0x60] {
            assert!(!leaves_text_alone(vk), "{vk:#x}");
        }
    }
}
