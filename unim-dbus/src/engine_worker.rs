//! 엔진 워커 모듈
//!
//! `InputEngine`은 `Send + Sync`를 구현하지 않으므로,
//! 별도의 전용 스레드에서 실행되어야 합니다.
//! 이 모듈은 엔진 스레드 실행 및 요청 처리를 담당합니다.

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex, OnceLock};
use std::thread;
use std::time::{Duration, Instant};

use tokio::sync::mpsc;

use crate::notify_task::{build_notify_outs, detect_auto_lang, NotifyOut};
use crate::replace_verify::ReplaceVerifier;
use crate::service::{
    popup_render_flags, DeferOutcome, DeferredPopup, EmojiShowPayload, EngineRequest, EngineResponse,
    ExternalCommitPrep, PopupRenderPayload,
};
use unim::auto_typefix::{self, KeystrokeBuffer};
use unim::config::{CommitUnit, Config, ContentPurpose, EnglishLayout, KoreanLayout};
use unim::input_engine::{AtfToggleKind, DeferTrigger, InputEngine, PageDirection};
use unim::keycode::{KeyCode, ModifierState, UNIM_KEY_REPEAT_MASK, UNIM_REPEAT_AWARE_MASK};
use unim::notify::{Lang, NotifyEvent, NotifyGate};
use unim::input_engine::SnippetReplacement;
use unim::popup::PopupKind;
use unim::snippet::{SnippetIndex, SnippetStore};
use unim::typefix_blacklist::{Blacklist, Direction};
use unim::typefix_userdict::UserDictionary;
use unim::unim_log;

/// Ctrl+Z 되돌리기 전용 상태. AutoTypeFix 트리거 직후 생성되며,
/// 다음 이벤트 중 하나로 소멸된다:
/// - Ctrl+Z → 되돌리기 수행 후 제거
/// - 10초 타임아웃 / 포커스 변경 → 제거
struct UndoState {
    corrected: String,
    original: String,
    observed_at: Instant,
    /// `corrected` 가 문서에 확정되지 않고 프런트에 **라이브 조합(preedit)** 으로만
    /// 존재하는지 여부. 순방향 word 교정(`replace_composition && Forward`)일 때만 `true`.
    /// `true` 면 되돌리기 시 `delete_surrounding` 대신 엔진 라이브 조합을 폐기해야 한다
    /// (그러지 않으면 조합 이전의 무관한 문서 텍스트를 삭제 — P0 데이터 손실).
    corrected_is_live: bool,
}

impl UndoState {
    fn is_expired(&self) -> bool {
        self.observed_at.elapsed().as_secs() > 10
    }
}

/// 최근 AutoTypeFix 교정 기록. 관찰 창 내에서 사용자가
/// **BS(preedit 삭제 포함) AND 모드 전환**을 모두 수행하면
/// 오탐으로 간주해 blacklist에 tentative로 등록한다.
///
/// 두 이벤트의 순서는 무관(BS→전환, 전환→BS, BS→전환→BS 모두 허용).
/// 각각 단독으로는 정당한 편집/전환일 수 있으므로 AND 게이트로 구분한다.
struct RecentCorrection {
    ascii: String,
    direction: Direction,
    korean_layout: KoreanLayout,
    english_layout: EnglishLayout,
    corrected_at: Instant,
    erasure_observed: bool,
    mode_switch_observed: bool,
}

/// window_id에서 앱 식별자를 추출합니다.
/// 형식: "app_name:window_specific_id" → "app_name"
/// ':' 가 없으면 window_id 전체를 app_id로 사용합니다.
fn extract_app_id(window_id: &str) -> &str {
    window_id.split(':').next().unwrap_or(window_id)
}

/// 단어 단위(라이브 조합) 모드를 강제로 제외하는 터미널·멀티플렉서 app_id 목록
/// (소문자 정확일치 비교 대상).
///
/// config 가 아니라 **데몬 상수**인 이유: 터미널 preedit 은 미검증/취약하고(보고서 §4.2),
/// 안전장치를 사용자 실수로 풀 수 없게 하기 위함이다. `app_id` 는 window_id 의 ':' 앞부분
/// (prgname 또는 wm_class)이며, [`word_gate_verdict`] 가 `eq_ignore_ascii_case` 로 비교한다.
const TERMINAL_DENY: &[&str] = &[
    "ghostty",
    "com.mitchellh.ghostty",
    "kitty",
    "wezterm",
    "org.wezfurlong.wezterm",
    "alacritty",
    "foot",
    "gnome-terminal-server",
    "konsole",
    "xterm",
    "urxvt",
    "rxvt",
    "tilix",
    "terminator",
    "st",
    "kgx",
    "org.gnome.console",
    "ptyxis",
    "org.gnome.ptyxis",
    "wmux",
];

/// word 모드 게이트의 **판정 사유**. `Allowed` 만이 라이브 조합(preedit 누적) 대상이고,
/// 나머지는 모두 음절 강등이며 서로 다른 강등 이유를 구분한다.
///
/// 존재 이유: 단순 `bool` 게이트는 "왜 음절로 강등됐는지"를 로그에
/// 남길 수 없다. 이 열거형으로 사유를 표기하면 FocusIn·CreateContext·리로드 재게이트에서
/// `[WordGate]` 로그 한 줄로 강등 원인(터미널/프런트/모아치기 등)을 즉시 확인할 수 있다
/// (사용자가 "단어 단위가 안 된다"고 재신고할 때 journalctl 한 줄이면 원인 확정).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum WordGateVerdict {
    /// 라이브 조합 대상 — word 모드 활성.
    Allowed,
    /// `commit_unit=Syllable` — 사용자가 음절 단위로 명시 설정.
    SyllableConfigured,
    /// 모아치기(chord) 활성 — 코어가 word 를 sequential 전용으로 두므로 강등.
    ChordActive,
    /// 프런트 제외 — XIM(`unim-xim`/`xim-win-`)·순수 Wayland(`unim-wayland`)·ibus(`ibus-` 접두).
    FrontendExcluded,
    /// 터미널·멀티플렉서([`TERMINAL_DENY`]) — preedit 취약으로 안전 강등.
    TerminalDenied,
    /// `Smart` 인데 `word_mode_apps` 화이트리스트 미포함 — word 비대상 앱.
    NotInWordModeApps,
}

/// 해당 컨텍스트에서 단어 단위(라이브 조합) 모드를 켜야 하는지 판정하고 **사유까지** 돌려주는
/// **순수 함수**. [`desired_word_mode`] 는 이 함수의 `== Allowed` 위임이다.
///
/// 설계: `plan-word-input.md` Q3·Q4 / `MASTER_PLAN` §3-A 결정 3(모아치기 강등).
///
/// 판정 순서(먼저 걸리는 사유를 반환):
/// - `Syllable` → [`WordGateVerdict::SyllableConfigured`](사용자 설정 자체가 사유).
/// - `chord_active`(모아치기 사용 중) → [`WordGateVerdict::ChordActive`]. 코어가 word 를
///   sequential 전용으로 두므로(`hangul/input_context.rs`) 미정의 동작 차단을 위해 강등.
/// - **프런트 제외**: XIM(`unim-xim`)·순수 Wayland(`unim-wayland`)·ibus(`ibus-` 접두)·
///   XIM FocusIn(`xim-win-` 접두)는 preedit 미검증/앱 식별 불가라
///   [`WordGateVerdict::FrontendExcluded`].
/// - **앱 제외**: `app_id` 가 [`TERMINAL_DENY`] 에 있으면
///   [`WordGateVerdict::TerminalDenied`](터미널 preedit 취약).
/// - `Smart` 인데 `word_mode_apps` 정확일치(대소문자 무시) 미포함 →
///   [`WordGateVerdict::NotInWordModeApps`].
/// - 위 제외를 모두 통과하면 [`WordGateVerdict::Allowed`].
///
/// `client_name` 은 프런트 종류 식별자다. 데몬 경로에서는 공유
/// `EngineRequest::CreateContext` variant 에 필드를 추가할 수 없어(비소유 `ibus_compat`
/// 호출부가 깨짐 — MASTER_PLAN §1 파일 소유권), 컨텍스트별 `context_windows`(window_id)를
/// 프런트 식별에 그대로 사용한다. XIM/Wayland 프런트는 window_id 를 각 client 상수와 동일하게
/// 보내므로(`unim-frontends/{xim,wayland}`) 배제 결과가 실 client_name 사용과 동치다.
/// 순수 함수라 진리표 단위테스트로 검증한다.
fn word_gate_verdict(
    commit_unit: CommitUnit,
    client_name: &str,
    window_id: &str,
    app_id: &str,
    word_mode_apps: &[String],
    chord_active: bool,
) -> WordGateVerdict {
    // 사용자가 음절로 명시 설정 — 그 자체가 확정 사유(다른 강등 판정보다 우선 표기).
    if commit_unit == CommitUnit::Syllable {
        return WordGateVerdict::SyllableConfigured;
    }

    // 모아치기 활성 시 Word/Smart 모두 음절로 강등(결정 3).
    if chord_active {
        return WordGateVerdict::ChordActive;
    }

    // 프런트 제외: XIM/순수 Wayland/ibus 호환. XIM 프런트는 CreateContext 에서만 "unim-xim"
    // 을 보내고 FocusIn 에서는 "xim-win-0x{ic}" 를 보낸다(unim-frontends/xim/src/handler.rs).
    // handle_focus_in 이 context_windows 를 이 값으로 덮어쓰므로, 접두 배제까지 해야 첫
    // FocusIn 이후에도 XIM 이 word 모드로 켜지지 않는다('XIM 항상 음절' 안전 약속 유지).
    if client_name == "unim-xim"
        || client_name == "unim-wayland"
        || window_id.starts_with("ibus-")
        || window_id.starts_with("xim-win-")
    {
        return WordGateVerdict::FrontendExcluded;
    }

    // 앱 제외: 터미널·멀티플렉서(preedit 취약).
    if TERMINAL_DENY
        .iter()
        .any(|deny| deny.eq_ignore_ascii_case(app_id))
    {
        return WordGateVerdict::TerminalDenied;
    }

    // Smart 는 화이트리스트 정확일치(대소문자 무시) 앱만 word 대상.
    if commit_unit == CommitUnit::Smart
        && !word_mode_apps
            .iter()
            .any(|app| app.eq_ignore_ascii_case(app_id))
    {
        return WordGateVerdict::NotInWordModeApps;
    }

    WordGateVerdict::Allowed
}

/// [`word_gate_verdict`] 의 `== Allowed` 를 돌려주는 bool 위임 — **진리표 테스트 전용
/// 동치 앵커**다. 프로덕션 경로는 [`context_word_gate_verdict`] 로 verdict 를 직접 쓰므로
/// 이 얇은 래퍼의 유일한 호출부는 테스트 헬퍼 `dwm` 이다(그래서 `#[cfg(test)]`). 기존 진리표
/// 시그니처를 그대로 유지해, verdict 이관이 bool 동작을 바꾸지 않았음을 회귀로 가드한다.
#[cfg(test)]
fn desired_word_mode(
    commit_unit: CommitUnit,
    client_name: &str,
    window_id: &str,
    app_id: &str,
    word_mode_apps: &[String],
    chord_active: bool,
) -> bool {
    word_gate_verdict(
        commit_unit,
        client_name,
        window_id,
        app_id,
        word_mode_apps,
        chord_active,
    ) == WordGateVerdict::Allowed
}

/// 현재 자판이 모아치기(chord)를 실제 지원하는지 — 프로필 `moachigi` capability.
///
/// 코어 `InputEngine::compute_chord_window_ms`(crate-private)의 capability 게이트를
/// 미러한다: `supports_moachigi=false` 자판(두벌식 등)은 config `chord_window_ms`
/// 설정값이 남아 있어도 chord 가 강제 OFF 다. 따라서 [`context_desired_word_mode`] 의
/// 모아치기 강등 판정은 이 capability 까지 반영해야, 안마태에서 값을 켜 둔 채 두벌식으로
/// 자판만 바꾼 경우 Word/Smart 가 잘못 음절로 강등되지 않는다. 프로필 조회/해석 실패는
/// 보수적으로 미지원(`false`)으로 본다.
fn layout_supports_moachigi(config: &Config) -> bool {
    use unim::keystroke::profile::{resolve_inherits, ProfileRegistry};

    let name = config.engine.korean.effective_layout_name();
    let registry = ProfileRegistry::new();
    let Some(raw) = registry.find_raw(&name) else {
        return false;
    };
    resolve_inherits(&raw, &registry)
        .map(|p| p.moachigi.is_some())
        .unwrap_or(false)
}

/// 컨텍스트의 window_id·config 로부터 word 게이트 **판정 사유**를 계산한다.
///
/// window_id 미등록 컨텍스트면 `None`(보수적으로 음절 — 로그도 생략).
/// [`context_desired_word_mode`] 와 `[WordGate]` 로깅이 공유하는 단일 판정 지점이다.
/// `client_name` 은 위 설계대로 window_id 를 그대로 전달한다.
fn context_word_gate_verdict(
    config: &Config,
    context_windows: &HashMap<u32, String>,
    context_id: u32,
) -> Option<WordGateVerdict> {
    let window_id = context_windows.get(&context_id)?;
    let app_id = extract_app_id(window_id);
    // 모아치기 강등은 config 설정값(chord_window_ms>0)과 자판 capability 를 **모두** 만족해야
    // 성립한다. 자판이 supports_moachigi=false 면 코어가 chord 를 강제 OFF 하므로, 잔존 설정값만
    // 보고 음절로 강등하면 안 된다(툴팁·계획 결정 3 과 정합).
    let chord_active = config
        .engine
        .korean
        .chord_window_ms
        .is_some_and(|ms| ms > 0)
        && layout_supports_moachigi(config);
    Some(word_gate_verdict(
        config.engine.korean.commit_unit,
        window_id,
        window_id,
        app_id,
        &config.engine.korean.word_mode_apps,
        chord_active,
    ))
}

/// 컨텍스트의 window_id(및 config)로부터 word 모드 게이트 `desired` 를 계산한다.
///
/// window_id 미등록 컨텍스트면 보수적으로 `false`(음절).
/// [`context_word_gate_verdict`] 의 `== Allowed` 위임(시그니처·호출부 불변).
fn context_desired_word_mode(
    config: &Config,
    context_windows: &HashMap<u32, String>,
    context_id: u32,
) -> bool {
    matches!(
        context_word_gate_verdict(config, context_windows, context_id),
        Some(WordGateVerdict::Allowed)
    )
}

/// word 게이트 판정을 develop 로그(`UNIM_DEVELOP=1`)에 1줄 남긴다 — 재발 시 journalctl
/// 한 줄로 강등 사유를 즉시 확인하기 위한 관측 지점. `phase` 는 판정 시점 식별자
/// (`focus`/`create`/`reload`). 미등록 컨텍스트(verdict `None`)면 로그를 생략한다.
fn log_word_gate(
    phase: &str,
    context_id: u32,
    context_windows: &HashMap<u32, String>,
    commit_unit: CommitUnit,
    verdict: Option<WordGateVerdict>,
) {
    if let (Some(verdict), Some(window_id)) = (verdict, context_windows.get(&context_id)) {
        unim_log!(
            "ENGINE_WORKER",
            "[WordGate] ({}) ctx={} window={} unit={:?} verdict={:?}",
            phase,
            context_id,
            window_id,
            commit_unit,
            verdict
        );
    }
}

/// word 모드 게이트를 엔진에 적용한다 — **desired ≠ 현재일 때만** `set_word_mode` 호출.
///
/// `set_word_mode` 는 `flush_preedit` 를 동반하므로(engine.rs), 불필요한 확정 유발을 막기
/// 위해 상태가 실제로 바뀔 때만 호출한다(TSF `reapply_word_gate` 정책 미러).
fn apply_word_gate(engine: &mut InputEngine, desired: bool) {
    if engine.is_word_mode() != desired {
        engine.set_word_mode(desired);
    }
}

/// 엔진의 확정 버퍼를 배출한다 — 비어 있지 않으면 문자열을 돌려주고 버퍼를 비운다.
///
/// 게이트를 `KeyResult::commit_changed` 로만 두면 안 된다 — 버퍼에 남아 있는 확정
/// 텍스트가 통째로 사라지는 경로가 있다. 설정 리로드가 조합 중에 끼어들면
/// `rebuild_korean_context()` 가 조합 글자를 `flush_preedit()` 로 commit_buffer 에
/// 밀어 넣는데, 그 **직후의 키**는 조합이 없으니 `not_consumed`(commit_changed=false)
/// 로 끝난다. 옛 게이트에서는 그 글자가 응답에 실리지 않아 화면에서 사라졌다
/// (2026-09-03 실측: `multiline-compose` 의 '한' 이 Enter 와 함께 유실).
///
/// 그래서 판정을 버퍼 자체로 바꾼다 — 비어 있지 않으면 무조건 배출하고 비운다.
/// Windows TSF 프런트(`unim-tsf/src/key_handler.rs`)도 이미 같은 방식이다.
///
/// 리로드 시점의 조합 단절 자체는 `pending_korean_rebuild` 지연으로 따로 막지만
/// (근본 수정), 이 배출 규칙은 그와 **독립적인 안전망**이다 — 외부 편집·프로필
/// 갱신 등 다른 경로로 flush 가 일어나도 확정 텍스트는 반드시 흘러나가야 한다.
fn drain_commit(engine: &mut InputEngine) -> Option<String> {
    let s = engine.commit_str().to_string();
    if s.is_empty() {
        None
    } else {
        engine.clear_commit();
        Some(s)
    }
}

/// 이 컨텍스트가 '조합 중' 인가 — 파괴적 재구성을 미뤄야 하는지의 판정.
///
/// `is_composing()` 은 한국어 컨텍스트(조합기) 상태만 본다. 그런데 화면에 떠 있는
/// preedit 은 `preedit_cache` 이고, 모아치기 chord 대기·단어 모드 누적처럼 조합기가
/// '조합 중' 이라 답하지 않는 중간 상태에서도 캐시가 남아 있을 수 있다. 화면에 글자가
/// 떠 있는 동안에는 어느 쪽이든 끊으면 안 되므로 **둘 중 하나라도 참이면 미룬다**.
///
/// ⚠️ 지연의 상한은 음절 하나가 아니라 **현재 조합 런 전체**다. 이 판정이 false 로
/// 떨어지는 시점은 preedit 이 비는 때 — 즉 음절 단위 모드에서도 자모를 계속 이어
/// 치는 동안에는 계속 참이고, 단어 모드에서는 단어 경계(스페이스·마침표 등)까지
/// 참이다(2026-09-03 실측: 조합 중 자판 변경 후 `g` 5연타가 모두 옛 자판, Space 뒤
/// 첫 키부터 새 자판).
fn is_mid_composition(engine: &InputEngine) -> bool {
    engine.is_composing() || !engine.preedit_str().is_empty()
}

/// 한국어 컨텍스트 재구성이 **실제로 필요한지** 판정하기 위한 지문.
///
/// `rebuild_korean_context()` + `build_korean_context()` 가 읽는 config 필드만 모은다
/// (`src/input_engine/engine.rs::rebuild_korean_context`,
///  `src/input_engine/mod.rs::build_korean_context`, `compute_chord_window_ms`).
/// 값이 그대로면 재구성은 순수한 낭비인 데다 `flush_preedit()` 로 조합을 끊으므로,
/// 이 지문이 바뀔 때만 재구성한다.
///
/// `KoreanConfig` 에 `PartialEq` 를 새로 달지 않고 `Debug` 문자열로 비교하는 이유:
/// 이 함수는 리로드가 실제로 일어난 순간에만 도는 저빈도 경로이고, config 타입에
/// derive 를 추가하면 3지점 싱크(엔진/GUI/CLI) 밖의 타입까지 파급되기 때문이다.
///
/// ⚠️ `korean.layout_rule_sets`(GUI 전용 캐시)와 ATF·전환키 설정은 일부러 뺐다 —
/// 전자는 데몬이 읽지 않고, 후자는 비파괴 재적용(`set_atf_hotkeys`/`set_switch_keys`)
/// 이라 조합을 끊지 않는다.
///
/// ⚠️ config.yaml **밖의** 입력도 한 항목 들어간다 — 사용자 자판 프로필 디렉토리
/// (`~/.config/unim/layouts/`). `build_korean_context`(`src/input_engine/mod.rs`)와
/// `compute_chord_window_ms`(`src/input_engine/engine.rs`)는 재구성 때마다
/// `ProfileRegistry::new()` 로 이 디렉토리를 새로 스캔한다. 종전에는 config.yaml 의
/// 아무 값이나 바뀌면 재구성이 돌아 프로필 편집이 딸려 반영됐는데, 지문 게이트를
/// 달면 한국어 필드가 바뀌어야만 돈다. 그래서 디렉토리·파일 mtime 지문
/// (`user_dir_fingerprint`)을 넣어 그 경로를 되살린다.
fn korean_context_fingerprint(config: &Config) -> String {
    let k = &config.engine.korean;
    format!(
        "{}|{:?}|{:?}|{:?}|{:?}|{:?}|{}|{:?}|{}|{:?}",
        k.effective_layout_name(),
        k.active_rule_sets,
        k.bidirectional_combine,
        k.chord_window_ms,
        k.commit_unit,
        k.word_mode_apps,
        // 끌어오기 늘여쓰기 되돌리기 — 엔진 컨텍스트 생성 시 주입되므로 지문에 포함.
        k.vowel_pull.stretch_cancel,
        // 홀로 쌍자음 풀어쓰기(layout/on/off) — 컨텍스트 생성 시 주입된다.
        k.unpack_lone_double,
        // 영어 자판은 한국어 키맵 생성(`create_keyboard_map`)의 짝이므로 함께 본다.
        config.engine.english.layout,
        // 사용자 자판 프로필 디렉토리의 변화(파일 추가·삭제·제자리 편집).
        unim::keystroke::profile::user_dir_fingerprint(),
    )
}

/// 리로드된 설정을 한 컨텍스트에 **파괴적으로** 재적용한다.
///
/// `rebuild_korean_context()` 는 조합 중이던 글자를 `flush_preedit()` 로 밀어내므로
/// 호출부는 `engine.is_composing()` 이 false 임을 보장해야 한다(그래서 이름에 파괴적
/// 이라 적는다). 조합 중이면 호출을 미루는 것이 호출부의 책임이다.
fn apply_korean_rebuild(
    engine: &mut InputEngine,
    config: &Config,
    context_id: u32,
    context_windows: &HashMap<u32, String>,
    phase: &str,
) {
    engine.rebuild_korean_context(config);
    engine.set_english_layout(config.engine.english.layout.clone());

    // word 모드 게이트 재적용: rebuild_korean_context 가 Word 면 전 컨텍스트
    // accumulate 를 켜므로, 컨텍스트별 게이트(터미널/XIM/Smart 앱판정·모아치기
    // 강등)로 재판정한다.
    let verdict = context_word_gate_verdict(config, context_windows, context_id);
    let desired = matches!(verdict, Some(WordGateVerdict::Allowed));
    // 게이트가 실제로 뒤집힐 때만 로깅 — 리로드는 열려 있는 모든 컨텍스트를 순회하므로
    // 무조건 로깅하면 다중 컨텍스트 스팸이 된다. word 모드 flip(=사용자가 체감하는
    // 변화) 시점만 남긴다.
    if engine.is_word_mode() != desired {
        log_word_gate(
            phase,
            context_id,
            context_windows,
            config.engine.korean.commit_unit,
            verdict,
        );
    }
    apply_word_gate(engine, desired);
}

/// 활성 popup 의 view_model 을 DBus payload 로 변환. popup 비활성이면 None.
///
/// engine 의 `home_row_labels` 를 view_model 에 주입 (이모지 카테고리 단축키 표시용).
fn build_render_state(engine: &unim::input_engine::InputEngine) -> Option<PopupRenderPayload> {
    let state = engine.popup_state()?;
    let vm = state.view_model(engine.home_row_labels());

    let kind = match vm.kind {
        unim::popup::PopupKind::Hanja => 0u32,
        unim::popup::PopupKind::SpecialChar => 1u32,
        unim::popup::PopupKind::Emoji => 2u32,
    };

    let rows = vm.cells.len() as u32;
    let cols = vm.cells.first().map(|r| r.len()).unwrap_or(0) as u32;

    // column-major 직렬화: cells[col*rows + row] = cells[row][col]
    let mut cells_flat: Vec<(String, String, u32)> =
        Vec::with_capacity((rows * cols) as usize);
    for c in 0..cols as usize {
        for r in 0..rows as usize {
            let cell_opt = vm.cells.get(r).and_then(|row| row.get(c)).and_then(|x| x.as_ref());
            match cell_opt {
                Some(cd) => {
                    let mut flags = popup_render_flags::HAS_DATA;
                    if cd.is_selected {
                        flags |= popup_render_flags::SELECTED;
                    }
                    if cd.is_col_highlight {
                        flags |= popup_render_flags::COL_HIGHLIGHT;
                    }
                    if cd.is_row_highlight {
                        flags |= popup_render_flags::ROW_HIGHLIGHT;
                    }
                    if cd.is_bookmarked {
                        flags |= popup_render_flags::BOOKMARKED;
                    }
                    cells_flat.push((
                        cd.text.clone(),
                        cd.meaning.clone().unwrap_or_default(),
                        flags,
                    ));
                }
                None => {
                    cells_flat.push((String::new(), String::new(), 0));
                }
            }
        }
    }

    let col_headers: Vec<(String, bool)> = vm
        .col_headers
        .iter()
        .zip(vm.col_header_active.iter())
        .map(|(t, a)| (t.clone(), *a))
        .collect();
    let row_headers: Vec<(String, bool)> = vm
        .row_headers
        .iter()
        .zip(vm.row_header_active.iter())
        .map(|(t, a)| (t.clone(), *a))
        .collect();

    Some(PopupRenderPayload {
        kind,
        target: vm.target,
        header_text: vm.header_text,
        footer_text: vm.footer_text,
        show_footer: vm.show_footer,
        rows,
        cols,
        sel_row: vm.sel_row as u32,
        sel_col: vm.sel_col as u32,
        current_page: vm.current_page as u32,
        total_pages: vm.total_pages as u32,
        cells: cells_flat,
        col_headers,
        row_headers,
        expand_visible: vm.expand_visible,
        expand_text: vm.expand_text,
        tab_labels: vm.tab_labels,
        active_tab_index: vm.active_tab_index as u32,
    })
}

/// Popup RPC (PopupChangePage / ToggleHanjaBookmark) 라우팅 보정.
///
/// 호출 context (`caller`) 에 popup 이 활성이면 그대로 반환. 비활성이면
/// `popup_state` 가 `Some` 인 다른 context 를 찾아 그 ID 를 반환한다 — GNOME
/// extension 은 자체 InputContext 를 두지만, 실제 popup 은 다른 frontend
/// (GTK4_IM, Qt, XIM 등) 의 context 에 살 수 있다. 시그널은 글로벌 구독으로
/// 모두 받지만 RPC 만 호출 context 로 가는 비대칭을 보정한다.
///
/// 활성 popup 을 가진 context 가 없으면 `caller` 를 그대로 반환 — 호출자가
/// "no popup" no-op 분기로 빠지게 한다.
fn resolve_popup_owner(contexts: &HashMap<u32, InputEngine>, caller: u32) -> u32 {
    if contexts
        .get(&caller)
        .and_then(|e| e.popup_state())
        .is_some()
    {
        return caller;
    }
    contexts
        .iter()
        .find(|(_, e)| e.popup_state().is_some())
        .map(|(id, _)| *id)
        .unwrap_or(caller)
}

/// Ctrl+Z 되돌리기의 삭제 글자 수 — **P0 데이터 손실 가드**([`effective_reverse_delete`] 와 동형).
///
/// 순방향 word(라이브 조합) 교정은 `corrected` 한글 전체가 프런트 preedit 이고 문서
/// 확정분이 0자다(A2). 이때 `corrected` 글자수만큼 `delete_surrounding` 하면 조합 이전의
/// 무관한 문서 텍스트가 삭제된다. 그 외(음절 순방향·역방향)에서는 `corrected` 가 실제
/// 확정문이므로 그 글자 수를 그대로 삭제한다 — 기존 경로와 동일.
fn undo_delete_chars(corrected_is_live: bool, corrected: &str) -> u32 {
    if corrected_is_live {
        0
    } else {
        corrected.chars().count() as u32
    }
}

/// 이 키 이벤트에서 AutoTypeFix 관찰(순방향/역방향 교정)이 활성이어야 하는지.
///
/// 비밀번호/PIN 필드에서는 `enabled` 설정과 무관하게 항상 `false` — config 를 건드리지
/// 않는 **런타임 AND-게이트**라 사용자의 수동 토글 상태가 구조적으로 보존된다(별도 저장/
/// 복원 없음). 이 게이트로 비번 키스트로크가 keystroke_buffer 에 push 되는 지점 자체가
/// 차단되어 undo_states/recent_corrections/blacklist 학습·dev 로그로 새어 나갈 경로가
/// 원천 봉쇄된다. 필드를 벗어나면(SetContentType Normal) 즉시 정상 관찰이 재개된다.
/// 외부 입력원(음성 등) 커밋을 막을 필드인가 — 비밀번호·PIN 칸에 받아쓴 글이 들어가면 안 된다.
fn external_commit_blocked(purpose: ContentPurpose) -> bool {
    purpose.should_block_hangul()
}

fn atf_active_for_field(atf_enabled: bool, purpose: ContentPurpose) -> bool {
    atf_enabled && !purpose.should_block_hangul()
}

/// Ctrl+Z AutoTypeFix 되돌리기 시도.
/// 해당 컨텍스트에 활성 UndoState가 있고 키가 Ctrl+Z이면 되돌리기 응답을 반환한다.
/// 그렇지 않으면 None (일반 키 처리 계속).
///
/// 순방향 word 교정의 되돌리기(`corrected_is_live`)는 삭제를 0으로 두고, 데몬 엔진의
/// 라이브 word 조합을 폐기(reset)한다 — 그러지 않으면 (1) `delete_surrounding` 이 조합
/// 이전 문서 텍스트를 삭제하고(P0), (2) 엔진이 word_buffer 를 계속 보유해 다음 키 입력에서
/// '유령' preedit 이 되살아난다. auto_typefix 페이로드의 3번째 인자 `""` 가 프런트 preedit
/// 표시를 클리어하므로(immodule `on_auto_typefix`) 별도 preedit 시그널은 불필요하다.
#[allow(clippy::too_many_arguments)]
fn try_autotypefix_undo(
    undo_states: &mut HashMap<u32, UndoState>,
    keystroke_buffers: &mut HashMap<u32, KeystrokeBuffer>,
    engine: &mut InputEngine,
    config: &Config,
    context_windows: &HashMap<u32, String>,
    context_id: u32,
    key: KeyCode,
    modifier: ModifierState,
) -> Option<EngineResponse> {
    if key != KeyCode::Z || !modifier.control || modifier.shift || modifier.alt {
        return None;
    }
    let obs = undo_states.remove(&context_id)?;
    keystroke_buffers.remove(&context_id);

    let delete_chars = undo_delete_chars(obs.corrected_is_live, &obs.corrected);
    if obs.corrected_is_live {
        // 라이브 word 조합 폐기(유령 preedit 부활 방지). reset 은 accumulate_word 를
        // 보존하므로 카테고리·word 게이트를 명시 재동기한다.
        let current_category = engine.input_category();
        engine.reset();
        engine.set_input_category(current_category);
        let desired = context_desired_word_mode(config, context_windows, context_id);
        engine.set_word_mode(desired);
    }
    unim_log!(
        "ENGINE_WORKER",
        "[Engine Worker] AutoTypeFix 되돌리기: {}자 → {}자 (delete={}, live_composition={})",
        obs.corrected.chars().count(),
        obs.original.chars().count(),
        delete_chars,
        obs.corrected_is_live
    );
    // R10 — 이 키는 `press_key` 를 거치지 않고 문서를 바꾸므로 판정 보류를 여기서 취소한다.
    engine.cancel_deferred_hanja();
    // 문서가 꼬리 밖에서 바뀌었다 — 상용구 꼬리·되돌리기 상태를 버린다.
    engine.snippet_reset();
    Some(EngineResponse {
        consumed: true,
        preedit: None,
        commit: None,
        mode_changed: None,
        popup_action: None,
        auto_typefix: Some((delete_chars, obs.original, String::new())),
        auto_typefix_bytes: None,
        snippet_replace: false,
        render_state: None,
        chord_pending: None,
        atf_toggled: None,
        atf_config_json: None,
        replace_surrounding: None,
        deferred_hanja: None,
    })
}

/// 포커스 이탈 뒤 같은 컨텍스트로 FocusIn 이 돌아오기를 기다리는 유예(ms). 창을 다시 activate 하면
/// 같은 컨텍스트에 FocusOut→FocusIn 한 쌍이 오는데, 그건 클릭·이동이 아니라서 멈추지 않는다.
const VOICE_FOCUS_OUT_GRACE_MS: u64 = 300;

/// 유예 중인 포커스 이탈 — `(순번, 컨텍스트)`. 순번은 타이머 스레드가 자기 후보가 아직 유효한지 본다.
#[derive(Debug, Default)]
struct FocusOutGrace {
    seq: u64,
    pending: Option<(u64, u32, String)>,
}

impl FocusOutGrace {
    /// 이탈을 후보로 올린다(앞선 후보는 대체). 반환값이 이 후보의 순번.
    fn on_focus_out(&mut self, context_id: u32, window_id: &str) -> u64 {
        self.seq += 1;
        self.pending = Some((self.seq, context_id, window_id.to_string()));
        self.seq
    }

    /// FocusIn 도착. 같은 컨텍스트·같은 창이면 후보를 지우고 `false`(멈추지 않음), 다른 컨텍스트이거나
    /// 다른 창이면(GNOME 은 확장의 컨텍스트 하나를 창마다 재사용한다) 후보를 지우고 `true`(즉시 멈춤).
    /// 후보가 없으면 `false`.
    ///
    /// 창 id 가 창마다 고유하지 않은 프런트(unim-wayland 는 늘 `"unim-wayland"`, 컨텍스트도 하나)는
    /// "같은 창 복귀"를 가릴 수 없다 — 그 경우 FocusIn 은 곧 다른 칸·창으로의 이동으로 보고 멈춘다
    /// (그 프런트는 클릭 힌트가 없어 포커스 변경이 클릭을 대신하는 유일한 신호다).
    fn on_focus_in(&mut self, context_id: u32, window_id: &str) -> bool {
        match self.pending.take() {
            Some((_, ctx, win)) => {
                ctx != context_id || win != window_id || !window_id_identifies_window(window_id)
            }
            None => false,
        }
    }

    /// 유예가 끝났다. 후보가 아직 `seq` 그대로면 비우고 `true`(멈춤).
    fn on_deadline(&mut self, seq: u64) -> bool {
        if self.pending.as_ref().is_some_and(|(s, _, _)| *s == seq) {
            self.pending = None;
            true
        } else {
            false
        }
    }
}

/// 창 id 로 창을 가릴 수 있는가 — 빈 값, 프런트 상수(`unim-wayland`), 고유성을 모르는 ibus 호환 id 는 아니다.
fn window_id_identifies_window(window_id: &str) -> bool {
    !window_id.is_empty() && window_id != "unim-wayland" && !window_id.starts_with("ibus-")
}

static FOCUS_OUT_GRACE: std::sync::Mutex<FocusOutGrace> =
    std::sync::Mutex::new(FocusOutGrace { seq: 0, pending: None });

fn voice_stop_for_focus_change(why: &str) {
    // `is_active` 가 아니라 실제 세션 단계로 본다 — Esc·토글로 끈 뒤 마지막 구간을 인식하는 동안에도
    // 다른 칸으로 옮기면 그 구간을 버려야 한다(안 그러면 앞 칸에서 한 말이 새 칸에 들어간다).
    // 듣는 중 단계의 `key_interrupt` 판정은 이탈 시점([`voice_interrupt_on_focus_out`])에서 이미 했다.
    if crate::voice_client::focus_move_should_stop(true) {
        unim_log!("ENGINE_WORKER", "[Engine Worker] 음성 입력 중 {} → Voice.Cancel", why);
        crate::voice_client::note_stop_requested();
        crate::voice_client::call_detached_if_running("Cancel");
    }
}

/// PerApp 앱별 한/영 기억 상한. XIM·IBus 는 창·컨텍스트마다 새 키를 만들기도 해서, 넣기만
/// 하면 장기 세션에서 끝없이 자란다. 넘치면 비운다(기억을 잃을 뿐 동작은 기본값으로 돌아간다).
const APP_MODES_CAP: usize = 512;

fn app_modes_insert(
    app_modes: &mut HashMap<String, unim::config::InputCategory>,
    app_id: &str,
    mode: unim::config::InputCategory,
) {
    if app_modes.len() >= APP_MODES_CAP && !app_modes.contains_key(app_id) {
        app_modes.clear();
    }
    app_modes.insert(app_id.to_string(), mode);
}

/// 듣는 중 포커스가 빠졌을 때의 음성 멈춤 후보 — 입력기는 마우스 클릭을 직접 못 보므로 포커스 변경이
/// "클릭" 신호의 대용이다. 곧바로 멈추지 않고 [`VOICE_FOCUS_OUT_GRACE_MS`] 동안 같은 컨텍스트의
/// FocusIn 을 기다린다(워커는 막지 않고 타이머 스레드가 판정). 다른 컨텍스트 FocusIn 은 즉시 멈춤
/// ([`voice_interrupt_on_focus_in`]). 듣는 중에는 `engine.voice.key_interrupt = stop` 일 때만, 인식
/// 처리 중(끈 뒤의 마무리 포함)에는 설정과 무관하게 본다([`crate::voice_client::focus_move_should_stop`]).
fn voice_interrupt_on_focus_out(config: &unim::config::Config, context_id: u32, window_id: &str) {
    let stop_mode = config.engine.voice.key_interrupt == unim::config::VoiceKeyInterrupt::Stop;
    if !crate::voice_client::focus_move_should_stop(stop_mode) {
        return;
    }
    let seq = match FOCUS_OUT_GRACE.lock() {
        Ok(mut g) => g.on_focus_out(context_id, window_id),
        Err(_) => return,
    };
    let spawned = thread::Builder::new().name("unim-voice-focus-grace".into()).spawn(move || {
        thread::sleep(Duration::from_millis(VOICE_FOCUS_OUT_GRACE_MS));
        let fire = FOCUS_OUT_GRACE.lock().map(|mut g| g.on_deadline(seq)).unwrap_or(false);
        if fire {
            voice_stop_for_focus_change("포커스 이탈");
        }
    });
    if spawned.is_err() {
        // 스레드를 못 만들면 유예 없이 멈춘다.
        if FOCUS_OUT_GRACE.lock().map(|mut g| g.on_deadline(seq)).unwrap_or(false) {
            voice_stop_for_focus_change("포커스 이탈");
        }
    }
}

/// FocusIn 도착 — 유예 중인 이탈과 같은 컨텍스트면 취소, 다른 컨텍스트면 즉시 멈춤.
fn voice_interrupt_on_focus_in(context_id: u32, window_id: &str) {
    let stop = FOCUS_OUT_GRACE.lock().map(|mut g| g.on_focus_in(context_id, window_id)).unwrap_or(false);
    if stop {
        voice_stop_for_focus_change("다른 칸·창으로 포커스 이동");
    }
}

#[cfg(test)]
mod focus_grace_tests {
    use super::FocusOutGrace;

    #[test]
    fn same_context_focus_in_cancels_candidate() {
        let mut g = FocusOutGrace::default();
        let s = g.on_focus_out(7, "w");
        assert!(!g.on_focus_in(7, "w"), "같은 칸 재진입은 멈추지 않는다");
        assert!(!g.on_deadline(s), "후보가 지워져 기한이 와도 멈추지 않는다");
    }

    #[test]
    fn other_context_focus_in_stops_immediately() {
        let mut g = FocusOutGrace::default();
        let s = g.on_focus_out(7, "w");
        assert!(g.on_focus_in(8, "w"));
        assert!(!g.on_deadline(s), "이미 멈췄으니 기한에서 또 멈추지 않는다");
    }

    #[test]
    fn same_context_other_window_stops_immediately() {
        let mut g = FocusOutGrace::default();
        g.on_focus_out(7, "a");
        assert!(g.on_focus_in(7, "b"), "GNOME 은 컨텍스트 하나를 창마다 쓴다 — 다른 창 = 이동");
    }

    #[test]
    fn deadline_without_focus_in_stops_once() {
        let mut g = FocusOutGrace::default();
        let s = g.on_focus_out(7, "w");
        assert!(g.on_deadline(s));
        assert!(!g.on_deadline(s));
    }

    #[test]
    fn stale_deadline_is_ignored_after_newer_candidate() {
        let mut g = FocusOutGrace::default();
        let old = g.on_focus_out(7, "w");
        let new = g.on_focus_out(9, "w");
        assert!(!g.on_deadline(old));
        assert!(g.on_deadline(new));
    }

    #[test]
    fn non_identifying_window_id_refocus_stops() {
        // unim-wayland: 컨텍스트 하나·창 id 상수 → Deactivate→Activate 가 같은 값으로 와도 이동이다.
        let mut g = FocusOutGrace::default();
        g.on_focus_out(1, "unim-wayland");
        assert!(g.on_focus_in(1, "unim-wayland"));
        let mut g = FocusOutGrace::default();
        g.on_focus_out(1, "");
        assert!(g.on_focus_in(1, ""));
    }

    #[test]
    fn focus_in_without_candidate_is_noop() {
        assert!(!FocusOutGrace::default().on_focus_in(1, "w"));
    }
}

/// FocusIn 처리: AutoTypeFix 상태 초기화 + window_id 매핑 + PerApp/app_rules 기반 모드 적용.
/// 반환값: 해당 컨텍스트의 현재 입력 모드가 한국어인지 여부(UI 동기화용).
#[allow(clippy::too_many_arguments)]
fn handle_focus_in(
    contexts: &mut HashMap<u32, InputEngine>,
    app_modes: &mut HashMap<String, unim::config::InputCategory>,
    context_windows: &mut HashMap<u32, String>,
    keystroke_buffers: &mut HashMap<u32, KeystrokeBuffer>,
    undo_states: &mut HashMap<u32, UndoState>,
    recent_corrections: &mut HashMap<u32, Vec<RecentCorrection>>,
    config: &Config,
    context_id: u32,
    window_id: &str,
) -> bool {
    // AutoTypeFix 상태 초기화 — 다른 창으로 포커스가 이동했으므로 버퍼 보존 의미 없음.
    keystroke_buffers.remove(&context_id);
    undo_states.remove(&context_id);
    recent_corrections.remove(&context_id);

    // 한자 단어: surrounding preedit 포함 관측 학습은 앱(포커스) 속성이라 포커스 이동 시 해제.
    // (FocusOut·Reset 은 엔진 재생성이 이미 초기화한다.)
    if let Some(engine) = contexts.get_mut(&context_id) {
        engine.clear_learned_includes_preedit();
        engine.set_now_ms(mono_ms());
        // 대상③: 이전 앱의 신선도·선택 가능 표시를 믿지 않는다(능력 비트는 유지).
        engine.surrounding_word_focus_in();
    }

    // 컨텍스트-창 매핑은 항상 업데이트 (팝업 바이패스 등에서 사용).
    // 이미 파괴된 컨텍스트(늦게 도착한 FocusIn)는 넣지 않는다 — 지울 사람이 없어 남는다.
    if contexts.contains_key(&context_id) {
        context_windows.insert(context_id, window_id.to_string());
    }

    let app_id = extract_app_id(window_id);

    // PerApp 모드: 앱별 저장된 입력 카테고리 복원
    if config.engine.mode_sharing == unim::config::ModeSharingMode::PerApp {
        if let Some(engine) = contexts.get_mut(&context_id) {
            if let Some(&saved_mode) = app_modes.get(app_id) {
                engine.set_input_category(saved_mode);
            }
        }
    }

    // Global 모드: default_category 를 engine 에 적용 — 다른 context 에서 토글로
    // 갱신된 전역 모드를 FocusIn 시 자동 동기화. press_key 직후 propagate 와 별개로
    // 새로 생성된 context · stale context · timing race 모두 보호.
    if config.engine.mode_sharing == unim::config::ModeSharingMode::Global {
        if let Some(engine) = contexts.get_mut(&context_id) {
            engine.set_input_category(config.engine.default_category);
        }
    }

    // 앱별 기본 모드 규칙 적용 (해당 앱을 처음 본 경우에만)
    if !config.engine.app_rules.is_empty() {
        if let Some(engine) = contexts.get_mut(&context_id) {
            if !app_modes.contains_key(app_id) {
                for rule in &config.engine.app_rules {
                    if window_id.contains(&rule.app_pattern) {
                        engine.set_input_category(rule.default_category);
                        app_modes_insert(app_modes, app_id, rule.default_category);
                        unim_log!(
                            "ENGINE_WORKER",
                            "[Engine Worker] 앱 규칙 적용: pattern='{}', window_id={}, mode={:?}",
                            rule.app_pattern,
                            window_id,
                            rule.default_category
                        );
                        break;
                    }
                }
            }
        }
    }

    // word 모드 게이트 재적용 (앱 전환 시 재판정 — TSF OnSetFocus 등가).
    // preedit 은 FocusIn 시점에 비어 있어 set_word_mode 의 flush 무해.
    // FocusIn 은 저빈도(포커스 변경 시에만)라 매 판정을 로깅해도 스팸 없음 —
    // 터미널 등에서 verdict=TerminalDenied 를 남겨 강등 사유를 즉시 확인 가능.
    let verdict = context_word_gate_verdict(config, context_windows, context_id);
    log_word_gate(
        "focus",
        context_id,
        context_windows,
        config.engine.korean.commit_unit,
        verdict,
    );
    if let Some(engine) = contexts.get_mut(&context_id) {
        apply_word_gate(engine, matches!(verdict, Some(WordGateVerdict::Allowed)));
        // 상용구 켜기·제외 앱 재판정(앱 전환). 윈도 id 가 FocusIn 에서 바뀌는 프런트(XIM)도 따른다.
        apply_snippet_host(engine, config, window_id);
    }

    contexts
        .get(&context_id)
        .map(|e| e.input_category() == unim::config::InputCategory::Korean)
        .unwrap_or(false)
}

/// 상황 알림 발송 허브 (NOTIFY_SPEC §3.2) — 워커 스레드가 단독 소유한다.
///
/// 게이트(`NotifyGate`)와 알림 채널 송신 측을 묶는다. 이벤트는 요청 처리 중 지역 `Vec` 에
/// 모았다가 `dispatch` 로 **정확히 1회** 심사한다(규칙 6 — ATF 교정이 통과하면 같은 묶음의
/// ATF 유발 `mode_changed` 제거). 채널은 `try_send` 라 키 경로를 막지 않는다.
struct NotifyHub {
    tx: mpsc::Sender<NotifyOut>,
    gate: NotifyGate,
    /// `notify.language=auto` 일 때 쓸 로케일 판정 (워커 시작 시 env 에서 1회)
    auto_lang: Lang,
}

impl NotifyHub {
    fn new(tx: mpsc::Sender<NotifyOut>) -> Self {
        Self {
            tx,
            gate: NotifyGate::new(),
            auto_lang: detect_auto_lang(),
        }
    }

    /// 이벤트 묶음을 심사해 통과분을 알림 채널로 보낸다. 가득 차면 폐기(kind 만 로그).
    fn dispatch(&mut self, evs: Vec<NotifyEvent>, purpose: ContentPurpose, config: &Config) {
        if evs.is_empty() {
            return;
        }
        let outs = build_notify_outs(
            &mut self.gate,
            evs,
            purpose,
            &config.engine.notify,
            self.auto_lang,
            Instant::now(),
        );
        for out in outs {
            let kind = out.kind;
            if self.tx.try_send(out).is_err() {
                // title/body 는 남기지 않는다(§2.3).
                unim_log!(
                    "ENGINE_WORKER",
                    "[Engine Worker] 알림 채널 가득 참/닫힘 — 폐기: kind={}",
                    kind
                );
            }
        }
    }

    /// 포커스가 다른 컨텍스트로 옮겨 온 직후 호출: 비밀번호 진입/이탈 알림.
    ///
    /// GTK 처럼 위젯마다 IM 컨텍스트를 갖는 툴킷은 포커스 없는 위젯의 목적(예: 아직 포커스를
    /// 못 받은 비밀번호 칸)도 `SetContentType` 으로 미리 보낸다 — 그 전이는 사용자가 그 칸에
    /// 들어온 것이 아니므로 [`Self::on_content_type_unfocused`] 가 알림을 만들지 않고, 실제
    /// 진입은 여기서 이전 포커스 컨텍스트와의 차단 상태 비교로 잡는다.
    fn on_focus_change(
        &mut self,
        config: &Config,
        prev: Option<(u32, ContentPurpose)>,
        new_id: u32,
        new: ContentPurpose,
    ) {
        if let Some(ev) =
            focus_transition_event(prev, new_id, new, config.engine.auto_typefix.enabled)
        {
            self.dispatch(vec![ev], new, config);
        }
    }

    /// 포커스가 없는 컨텍스트의 목적 변경: 규칙 2 리셋만 하고 알림은 만들지 않는다.
    fn on_content_type_unfocused(
        &mut self,
        context_id: u32,
        prev: Option<ContentPurpose>,
        new: Option<ContentPurpose>,
    ) {
        if prev.is_some() && new.is_some() && prev != new {
            self.gate.on_purpose_change(context_id);
        }
    }

    /// 필드 목적이 바뀐 직후 호출: 규칙 2 리셋 + 비밀번호 진입/이탈 알림.
    ///
    /// `prev`/`new` 는 `apply_content_type` 호출 **전·후** 의 엔진 목적(컨텍스트 없으면 None).
    /// 엔진 재생성 경로(`reset_engine_and_capture_commit`)는 이 함수를 거치지 않으므로
    /// 전이를 만들지 않는다.
    fn on_content_type(
        &mut self,
        config: &Config,
        context_id: u32,
        prev: Option<ContentPurpose>,
        new: Option<ContentPurpose>,
    ) {
        let (Some(prev), Some(new)) = (prev, new) else {
            return;
        };
        if prev != new {
            self.gate.on_purpose_change(context_id);
        }
        if let Some(ev) = purpose_transition_event(
            prev,
            new,
            context_id,
            config.engine.auto_typefix.enabled,
        ) {
            self.dispatch(vec![ev], new, config);
        }
    }
}

/// 포커스 이동에 따른 비밀번호 진입/이탈 알림 이벤트 (NOTIFY_SPEC §2.1·§2.2-4).
///
/// 비차단→차단이면 새 컨텍스트의 `password_enter`, 차단→비차단이면 **떠난 컨텍스트**의
/// `password_leave`(게이트의 진입 기록이 그 컨텍스트 키이므로). 이전 포커스가 없으면 비차단으로 본다.
fn focus_transition_event(
    prev: Option<(u32, ContentPurpose)>,
    new_id: u32,
    new: ContentPurpose,
    atf_on: bool,
) -> Option<NotifyEvent> {
    let prev_block = prev.is_some_and(|(_, p)| p.should_block_hangul());
    match (prev_block, new.should_block_hangul()) {
        (false, true) => Some(NotifyEvent::password_enter(new_id, atf_on)),
        (true, false) => prev.map(|(id, _)| NotifyEvent::password_leave(id)),
        _ => None,
    }
}

/// 필드 목적 전이 → 알림 이벤트 (`password_enter`: 비차단→차단, `password_leave`: 차단→비차단).
/// 차단 상태(`should_block_hangul`)가 그대로면 None.
fn purpose_transition_event(
    prev: ContentPurpose,
    new: ContentPurpose,
    context_id: u32,
    atf_on: bool,
) -> Option<NotifyEvent> {
    match (prev.should_block_hangul(), new.should_block_hangul()) {
        (false, true) => Some(NotifyEvent::password_enter(context_id, atf_on)),
        (true, false) => Some(NotifyEvent::password_leave(context_id)),
        _ => None,
    }
}

/// 입력 필드 목적 반영 (`SetContentType` / `SetContentTypeWithReply` 공용).
///
/// 반환값: 비밀번호/PIN 진입으로 열려 있던 팝업을 **재커밋 없이** 닫았으면 true
/// (HANJA_WORD_SPEC §2.8). 워커에는 시그널 발행 수단이 없으므로 호출부가 응답으로
/// 돌려주고 `service.rs` 가 `HidePopup` 을 발행한다.
fn apply_content_type(
    contexts: &mut HashMap<u32, InputEngine>,
    keystroke_buffers: &mut HashMap<u32, KeystrokeBuffer>,
    undo_states: &mut HashMap<u32, UndoState>,
    recent_corrections: &mut HashMap<u32, Vec<RecentCorrection>>,
    context_id: u32,
    purpose: u32,
) -> bool {
    let Some(engine) = contexts.get_mut(&context_id) else {
        return false;
    };
    let content_purpose = unim::config::ContentPurpose::from_u32(purpose);
    engine.set_content_purpose(content_purpose);
    let mut popup_closed = false;
    // 비밀번호/PIN 진입: 직전 타이핑이 남긴 per-context ATF 상태를 즉시
    // 폐기한다(FocusIn 초기화 선례). 관찰 게이트와 함께 이중 방어 —
    // 비번 진입 직전의 버퍼·되돌리기 원문·최근 교정이 잔류하지 않게 한다.
    if content_purpose.should_block_hangul() {
        keystroke_buffers.remove(&context_id);
        undo_states.remove(&context_id);
        recent_corrections.remove(&context_id);
        // 엔진 차단 분기가 팝업(한자·특수문자·이모지)을 취소했으면 HidePopup 을
        // 적재한다 — 여기서 드레인해 응답으로 돌려준다(다음 ProcessKeyEvent 로 새지 않게).
        popup_closed = engine.take_popup_action().is_some();
    }
    unim_log!(
        "ENGINE_WORKER",
        "[Engine Worker] SetContentType: context_id={}, purpose={:?}, popup_closed={}",
        context_id,
        content_purpose,
        popup_closed
    );
    popup_closed
}

/// `CancelHanja` RPC 의 엔진 쪽 처리 — 한자 모드일 때만 정리하고 취소 텍스트를 돌려준다.
///
/// cancel 전에 팝업 진입 당시 preedit 전체를 저장해 즉시 커밋할 수 있도록 반환한다
/// (단어 모드·다음절 preedit 포함). 대상②(선택 영역)는 "" — 커밋 없이 팝업만 닫는다.
/// 한자 모드였으면 빈 문자열이라도 Some 으로 돌려 HidePopup 을 보장한다.
///
/// 한자 모드가 아니면 아무것도 건드리지 않는다 — 팝업 서비스의 한자 창 hide 훅이 늦게
/// 보내는 CancelHanja 가, 그 사이 열린 이모지 팝업 상태(popup_state)까지 지워 Escape 가
/// 앱으로 새던 경합(L3 v1.6 qt5 cursor-exhaust)을 막는다. 이모지 팝업은
/// `CancelEmojiPopup` RPC 가 따로 닫는다.
fn cancel_hanja_if_active(engine: &mut InputEngine) -> Option<String> {
    if !engine.is_hanja_mode() {
        return None;
    }
    let t = engine.hanja_cancel_text();
    engine.cancel_hanja();
    if !t.is_empty() {
        engine.mark_surrounding_stale(); // 원문 재커밋 — 문서가 바뀐다
        engine.note_text_committed(); // 낱말 안 앞 글자(홀로 쌍초성 풀어쓰기 판정)
    }
    Some(t)
}

/// 코어에 넘기는 단조 ms — 프로세스 시작 기준(`Instant`). 코어는 시계를 읽지 않는다.
///
/// 가상 시계([`TestClock`])를 단 워커 스레드에서는 그 시계 값을 돌려준다(시험 전용 — 실서비스는 항상 실시계).
pub(crate) fn mono_ms() -> u64 {
    if let Some(ms) = WORKER_CLOCK.with(|c| c.borrow().as_ref().map(|c| c.now_ms())) {
        return ms;
    }
    static START: std::sync::OnceLock<Instant> = std::sync::OnceLock::new();
    START.get_or_init(Instant::now).elapsed().as_millis() as u64
}

/// 시험 전용 가상 시계. 한자키 판정 보류(150ms)·클릭 안정(300ms)처럼 **시간 창이 판정을 가르는**
/// 경로를 실시간 sleep 없이 결정적으로 시험하려는 것이다 — 실시계 시험은 CPU 가 붐비면 스케줄이
/// 밀려 기한이 먼저 지나 간헐 실패했다.
///
/// 시계는 스스로 흐르지 않는다. [`TestClock::advance`] 로만 앞으로 가며, 워커(`mono_ms`)와 서비스의
/// 보류 타이머(`arm_defer`)가 같은 시계를 본다. `spawn_engine_worker_with_clock` 과
/// `InputMethodService::with_test_clock` 에 같은 인스턴스를 넘겨 쓴다.
pub struct TestClock {
    now: std::sync::atomic::AtomicU64,
    tick: tokio::sync::watch::Sender<u64>,
}

impl TestClock {
    /// 새 가상 시계. 0 이 아닌 값에서 시작해 `saturating_sub` 류 경계가 0 에 붙지 않게 한다.
    pub fn new() -> Arc<Self> {
        const START_MS: u64 = 1_000_000;
        let (tick, _) = tokio::sync::watch::channel(START_MS);
        Arc::new(Self { now: std::sync::atomic::AtomicU64::new(START_MS), tick })
    }

    /// 현재 가상 시각(ms).
    pub fn now_ms(&self) -> u64 {
        self.now.load(std::sync::atomic::Ordering::SeqCst)
    }

    /// 시계를 `ms` 만큼 앞으로 보내고, 기한을 기다리던 타이머를 깨운다.
    pub fn advance(&self, ms: u64) {
        let v = self.now.fetch_add(ms, std::sync::atomic::Ordering::SeqCst) + ms;
        let _ = self.tick.send(v);
    }
}

thread_local! {
    /// 이 스레드(엔진 워커)가 쓰는 가상 시계. 없으면 실시계.
    static WORKER_CLOCK: std::cell::RefCell<Option<Arc<TestClock>>> =
        const { std::cell::RefCell::new(None) };
}

/// 단조 ms `deadline_ms` 가 될 때까지 잔다. 가상 시계가 있으면 시계가 그 시각까지 `advance` 될 때만
/// 깨어난다(실시간으로는 흐르지 않음). 없으면 실시계 남은 시간만큼 `tokio::time::sleep`.
pub(crate) async fn sleep_until_ms(clock: Option<&Arc<TestClock>>, deadline_ms: u64) {
    match clock {
        None => {
            let now = mono_ms();
            if deadline_ms > now {
                tokio::time::sleep(Duration::from_millis(deadline_ms - now)).await;
            }
        }
        Some(c) => loop {
            // 구독 뒤에 시각을 다시 본다 — 그 사이 `advance` 가 와도 `changed()` 가 즉시 돌아온다.
            let mut rx = c.tick.subscribe();
            if c.now_ms() >= deadline_ms {
                return;
            }
            if rx.changed().await.is_err() {
                return;
            }
        },
    }
}

/// 서비스 쪽에서 쓰는 현재 단조 ms — 가상 시계가 있으면 그 값.
pub(crate) fn mono_ms_with(clock: Option<&Arc<TestClock>>) -> u64 {
    clock.map_or_else(mono_ms, |c| c.now_ms())
}

/// pull 경로(`GetHanjaCandidates`)의 한자 변환 시작. 열려 있던 한자 팝업이 이 호출로
/// 닫혔으면(대상③ 후보 소진, I4) true — 서비스가 `HidePopup` 을 내 이어지는 `ProcessKey`
/// 폴백이 팝업(후보 소진이면 이모지)을 열 수 있게 한다. 폴백 `ProcessKey` 가 반드시 이모지를 여는 것은
/// 아니다 — push 컨텍스트면 폴백 쪽도 판정을 보류(`deferred_hanja`)할 수 있다.
fn start_hanja_pull(engine: &mut InputEngine) -> bool {
    let was_hanja_mode = engine.is_hanja_mode();
    engine.set_now_ms(mono_ms());
    engine.start_hanja_conversion();
    // pull 경로(`GetHanjaCandidates`)는 응답이 곧 결과라 보류를 서비스에 넘길 수단이 없다. pull 프런트는
    // S 비트를 선언해 Defer 가 나오지 않으므로(push 전용 규칙) 방어로만 두며, 나오면 보류를 취소해
    // 팝업 없음(후보 비어 있음)으로 답한다 — 이어지는 ProcessKey 폴백이 이모지를 연다. (여기서
    // `resume_deferred_hanja` 를 부르면 거절 때 이모지를 직접 열어 폴백과 두 번 열릴 수 있다.)
    // 진짜 보류는 ProcessKey 경로(`deferred_hanja`)만 쓴다.
    engine.cancel_deferred_hanja();
    was_hanja_mode && !engine.is_hanja_mode()
}

/// 판정 보류(R7~R9)를 다시 판정한다 — F2 도착(`Report`)·기한(`Deadline`) 공통.
///
/// 판정이 끝나면 평소 `ProcessKey` 응답이 싣는 것과 같은 팝업 페이로드(`take_popup_action` +
/// `build_render_state`)를 돌려준다. 서비스는 이를 기존 팝업 발행 경로로 내보낸다.
fn defer_poll(engine: &mut InputEngine, trigger: DeferTrigger) -> DeferOutcome {
    if engine.deferred_hanja_deadline().is_none() {
        return DeferOutcome::Idle;
    }
    match engine.poll_deferred_hanja(mono_ms(), trigger) {
        None => match engine.deferred_hanja_deadline() {
            Some(deadline_ms) => DeferOutcome::Wait { deadline_ms },
            None => DeferOutcome::Idle,
        },
        Some(_) => DeferOutcome::Resolved(Box::new(DeferredPopup {
            popup_action: engine.take_popup_action(),
            render_state: build_render_state(engine),
        })),
    }
}

/// 서비스 타이머가 깨웠다(`DeferDue`). 기한 전이면(타이머가 일찍 깼거나 보고로 기한이 늦춰짐) 새 기한으로
/// 대기를 이어가라고 답한다. 보류가 없으면(키·포커스·Reset 으로 취소됨) `Idle`.
fn defer_due(engine: &mut InputEngine) -> DeferOutcome {
    match engine.deferred_hanja_deadline() {
        None => DeferOutcome::Idle,
        Some(deadline_ms) if deadline_ms > mono_ms() => DeferOutcome::Wait { deadline_ms },
        Some(_) => defer_poll(engine, DeferTrigger::Deadline),
    }
}

/// `SetSurroundingText` 공통 처리 — 교체 검증 관측 + 엔진 반영. 반환: 저장된 글자 수(컨텍스트 없으면 `None`).
fn apply_surrounding_text(
    contexts: &mut HashMap<u32, InputEngine>,
    replace_verify: &mut ReplaceVerifier,
    context_id: u32,
    text: String,
    cursor_pos: u32,
    anchor_pos: u32,
) -> Option<usize> {
    // 교체 검증: 발행 뒤 첫 보고를 원래 surrounding 과 비교(관측 전용 — 엔진 저장과 무관).
    if let Some(line) = replace_verify.on_surrounding(context_id, &text, cursor_pos, Instant::now()) {
        unim_log!("ENGINE_WORKER", "{}", line);
    }
    let stored = if let Some(engine) = contexts.get_mut(&context_id) {
        engine.set_now_ms(mono_ms());
        engine.set_surrounding_text(text, cursor_pos, anchor_pos);
        // 비밀번호 필드면 저장 후 0 이 된다. 평문은 남기지 않고 길이만 기록.
        Some(engine.surrounding_text().0.chars().count())
    } else {
        None
    };
    unim_log!(
        "ENGINE_WORKER",
        "[Engine Worker] SetSurroundingText: context_id={}, cursor={}, anchor={}, len={}자, stored={}",
        context_id,
        cursor_pos,
        anchor_pos,
        stored.unwrap_or(0),
        stored.is_some()
    );
    stored
}

/// `SelectHanja` 확정의 채널 결정. 반환 `(결과, 교체 채널 여부)`.
///
/// 교체 페이로드가 없으면 일반 커밋, 있으면 출처로 분기한다 — 대상③(`SurroundingWord`)은
/// `ReplaceSurroundingText`, 대상①은 `AutoTypefixApply` 교체.
fn select_hanja_outcome(
    engine: &mut InputEngine,
    index: usize,
) -> (crate::service::SelectHanjaOutcome, bool) {
    use crate::service::{ReplaceSurrounding, SelectHanjaOutcome};
    match engine.select_hanja(index) {
        Some(text) => match engine.take_hanja_replacement() {
            Some(r) if r.source == unim::input_engine::HanjaSource::SurroundingWord => (
                SelectHanjaOutcome::ReplaceSurrounding(ReplaceSurrounding {
                    delete_before: r.delete_chars,
                    delete_after: r.delete_after_chars,
                    commit_text: r.text,
                    expect_text: r.expect_text,
                }),
                true,
            ),
            Some(r) => (
                SelectHanjaOutcome::Replace {
                    delete_chars: r.delete_chars,
                    text: r.text,
                },
                true,
            ),
            None => (SelectHanjaOutcome::Commit(text), false),
        },
        None => (SelectHanjaOutcome::None, false),
    }
}

/// 이 엔진에 팝업(한자·특수문자·이모지)이 열려 있는가 — 컨텍스트 파괴 시 `HidePopup` 판정.
fn popup_open(engine: &InputEngine) -> bool {
    engine.is_hanja_mode() || engine.is_special_char_mode() || engine.popup_state().is_some()
}

/// 데몬용 엔진 생성 — `InputEngine::new` 의 유일한 진입점(테스트 제외).
///
/// 데몬은 한자 단어 교체 페이로드(`take_hanja_replacement`)를 `AutoTypefixApply` 로
/// 내보내는 호스트라 `hanja_word_replace_capable` 을 켠다(HANJA_WORD_SPEC §2.2.2 4).
/// 생성 경로 하나라도 이 헬퍼를 거치지 않으면 그 경로 뒤 컨텍스트에서 확정 접두 단어
/// 변환이 조용히 꺼진다(단음절로 퇴화) — 새 생성 지점도 반드시 이 헬퍼를 쓴다.
///
/// 단, IBus 호환 컨텍스트(`ibus-` 접두 window_id)는 끈다. 그 응답 소비자
/// (`ibus_compat::ibus_context::emit_engine_response`)는 commit·preedit 만 내보내고
/// `auto_typefix` 를 버리므로, 켜 두면 교체 확정 시 preedit 만 지워지고 한자는 삽입되지
/// 않는다(데이터 유실). 끄면 단음절 확정(`commit`)으로 퇴화한다 — `word_gate_verdict`
/// 의 프런트 제외 접두와 같은 기준.
/// 음성 입력 서비스가 있을 때만 음성 단축키를 켠다(없으면 그 조합을 앱에 넘긴다).
fn apply_voice_hotkeys(engine: &mut InputEngine, config: &Config) {
    if crate::voice_client::is_available() {
        engine.set_voice_hotkeys(config);
    } else {
        engine.clear_voice_hotkeys();
    }
}

fn new_daemon_engine(config: &Config, window_id: &str) -> InputEngine {
    let mut engine = InputEngine::new(config);
    engine.set_hanja_word_replace_capable(host_emits_hanja_replacement(window_id));
    // 엔진이 재생성되는 모든 경로(FocusOut·Reset·재구성)에서 상용구 색인·능력이 이어진다.
    apply_snippet_host(&mut engine, config, window_id);
    // 모음 끌어오기(순아래 두벌식)의 확정 글자 교체도 같은 통로(AutoTypefixApply)를 쓴다.
    engine.set_vowel_pull_retract_capable(host_emits_hanja_replacement(window_id));
    // 데몬은 음성 입력 토글 단축키를 처리하는 호스트다 — 켜지 않은 엔진은 그 조합을 소비하지 않는다.
    apply_voice_hotkeys(&mut engine, config);
    engine.set_client_tag(client_tag_from_window_id(window_id));
    engine
}

/// 이 컨텍스트의 프런트가 한자 단어 교체 페이로드(`AutoTypefixApply`)를 소비하는가.
fn host_emits_hanja_replacement(window_id: &str) -> bool {
    !window_id.starts_with("ibus-")
}

/// 데몬 전체가 공유하는 상용구 색인. 워커가 `snippets.toml` 을 (재)읽을 때 갱신하고,
/// 엔진 생성 지점([`new_daemon_engine`])이 읽어 간다. 엔진이 FocusOut·Reset·재구성으로
/// 재생성돼도 색인을 따로 들고 다닐 필요가 없다.
static SNIPPET_INDEX: Mutex<Option<Arc<SnippetIndex>>> = Mutex::new(None);

fn shared_snippet_index() -> Arc<SnippetIndex> {
    SNIPPET_INDEX
        .lock()
        .ok()
        .and_then(|g| g.clone())
        .unwrap_or_default()
}

/// 상용구 파일을 (재)읽은 뒤 공유 색인을 바꾸고 살아 있는 모든 엔진에 밀어 넣는다.
fn publish_snippet_index(store: &SnippetStore, contexts: &mut HashMap<u32, InputEngine>) {
    let index = Arc::new(store.index());
    if let Ok(mut g) = SNIPPET_INDEX.lock() {
        *g = Some(Arc::clone(&index));
    }
    for engine in contexts.values_mut() {
        engine.set_snippet_index(Arc::clone(&index));
    }
}

/// 이 컨텍스트에서 상용구 교체·등록 창을 실행할 수 있는가. 교체 페이로드를 소비하는 프런트
/// (`AutoTypefixApply` 채널)와 같은 기준이다 — IBus 호환 컨텍스트는 페이로드를 버려 문서가
/// 어긋나므로 끈다.
fn host_supports_snippet(window_id: &str) -> bool {
    if window_id.starts_with("ibus-") {
        // IBus 호환: 교체를 `DeleteSurroundingText` + `CommitText` 로 보낸다
        // (`ibus_compat::ibus_context::emit_engine_response`). 클라이언트가 surrounding 을
        // 지원한다고 알린 컨텍스트만 — GTK im-ibus 는 앱이 surrounding 을 못 주면 이 비트를 끈다.
        let Some(id) = ibus_window_context_id(window_id) else {
            return false;
        };
        return IBUS_SURROUNDING_CONTEXTS
            .lock()
            .map(|s| s.contains(&id))
            .unwrap_or(false);
    }
    host_emits_hanja_replacement(window_id)
}

/// IBus window id 끝의 컨텍스트 id. 생성 때는 `ibus-{client}-{id}`·`ibus-portal-{client}-{id}`,
/// FocusIn 뒤에는 `ibus-ctx-{id}` 로 바뀌므로 window id 문자열 대신 이 id 로 찾는다.
fn ibus_window_context_id(window_id: &str) -> Option<u32> {
    window_id.rsplit('-').next()?.parse().ok()
}

/// `IBUS_CAP_SURROUNDING_TEXT` 를 알린 IBus 호환 컨텍스트 id.
static IBUS_SURROUNDING_CONTEXTS: Mutex<std::collections::BTreeSet<u32>> =
    Mutex::new(std::collections::BTreeSet::new());

fn set_ibus_surrounding_context(context_id: u32, capable: bool) {
    if let Ok(mut s) = IBUS_SURROUNDING_CONTEXTS.lock() {
        if capable {
            s.insert(context_id);
        } else {
            s.remove(&context_id);
        }
    }
}

/// 엔진에 상용구 호스트 설정을 건다: 트리거·단축키(config), 색인(공유), 처리 능력(프런트),
/// 켜기(`enabled` + 능력 + 제외 앱). 앱 판정은 word 게이트와 같은 `extract_app_id(window_id)`.
/// 엔진 생성·설정 리로드·FocusIn(앱 전환)에서 부른다. 이미 같은 상태면 꼬리를 건드리지 않는다.
fn apply_snippet_host(engine: &mut InputEngine, config: &Config, window_id: &str) {
    let sc = &config.engine.snippet;
    let capable = host_supports_snippet(window_id);
    engine.set_snippet_config(config);
    engine.set_snippet_index(shared_snippet_index());
    engine.set_snippet_replace_capable(capable);
    engine.set_snippet_register_capable(capable);
    let enabled = sc.enabled && capable && !sc.is_app_excluded(extract_app_id(window_id));
    if engine.snippet_enabled() != enabled {
        engine.set_snippet_enabled(enabled);
    }
}

/// 이 컨텍스트가 순수 Wayland 프런트인가(`NoteFrontend` 이름, 모르면 window_id 상수).
fn is_wayland_context(
    context_frontends: &HashMap<u32, String>,
    context_windows: &HashMap<u32, String>,
    context_id: u32,
) -> bool {
    context_frontends
        .get(&context_id)
        .is_some_and(|f| f == "Wayland")
        || context_windows
            .get(&context_id)
            .is_some_and(|w| w == "unim-wayland")
}

/// 상용구 교체 프레임을 응답 형식으로 바꾼다. 한자 단어 교체(대상①)와 같은 교체 채널
/// `(delete_chars, insert, "")` 이고, 호출부가 `fix_has_replay=false` 로 두면 이 프레임의
/// 확정·preedit 이 억제된다. `exact_bytes` 는 Wayland 프런트가 바이트 수를 추정하지 않도록
/// `delete_text` 의 UTF-8 길이를 따로 싣는다(Wayland 컨텍스트일 때만 Some).
fn snippet_frame(r: &SnippetReplacement, wayland: bool) -> ((u32, String, String), Option<u32>) {
    (
        (r.delete_chars, r.insert.clone(), String::new()),
        wayland.then_some(r.delete_text.len() as u32),
    )
}

/// 등록 창(`unim-settings --snippet-add`)을 띄운다. 선택 글은 표준 입력으로만 넘기고
/// (프로세스 목록 노출 방지) 기다리지 않는다. 쓰기·회수는 별도 스레드가 맡는다.
fn spawn_snippet_register(selection: String) {
    use std::io::Write;
    use std::process::{Command, Stdio};
    // 단축키를 누르고 있으면 자동 반복마다 신호가 온다 — 등록 창은 단일 인스턴스 잠금을 건너뛰므로
    // 1.5초 안의 재요청은 버린다(TSF `register::launch_snippet_register` 와 같은 간격).
    static LAST: Mutex<Option<Instant>> = Mutex::new(None);
    if let Ok(mut last) = LAST.lock() {
        let now = Instant::now();
        if last.is_some_and(|t| now.duration_since(t) < Duration::from_millis(1500)) {
            return;
        }
        *last = Some(now);
    }
    let program = snippet_settings_program();
    let chars = selection.chars().count();
    thread::spawn(move || {
        let child = Command::new(&program)
            .arg("--snippet-add")
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn();
        match child {
            Ok(mut child) => {
                if let Some(mut stdin) = child.stdin.take() {
                    // 선택이 없으면 빈 입력. 받는 쪽이 닫혀 있어도 무시한다.
                    let _ = stdin.write_all(selection.as_bytes());
                }
                // 창이 닫힐 때까지 기다려 좀비를 남기지 않는다(워커와 별개 스레드).
                let _ = child.wait();
            }
            Err(e) => unim_log!("ENGINE_WORKER", "[snippet] 등록 창 실행 실패: {}", e),
        }
    });
    unim_log!("ENGINE_WORKER", "[snippet] 등록 창 실행: 선택 {}자", chars);
}

/// 설정 앱 실행 파일: 데몬과 짝인 설치 위치(`$PREFIX/libexec/unim-daemon` ↔
/// `$PREFIX/bin/unim-settings`, 개발 빌드는 같은 폴더)를 먼저 보고, 없으면 PATH.
fn snippet_settings_program() -> std::path::PathBuf {
    if let Some(dir) = std::env::current_exe().ok().and_then(|e| e.parent().map(|d| d.to_path_buf())) {
        let mut cands = vec![dir.join("unim-settings")];
        if let Some(prefix) = dir.parent() {
            cands.push(prefix.join("bin").join("unim-settings"));
        }
        if let Some(found) = cands.into_iter().find(|p| p.is_file()) {
            return found;
        }
    }
    std::path::PathBuf::from("unim-settings")
}

/// 프런트 표시 이름(`detect_frontend_type` 결과)을 판정 로그용 꼬리표로 바꾼다.
/// 알 수 없으면 `unknown`. (코어 로그 전용 — 동작에 쓰지 않는다.)
fn client_tag_from_frontend(frontend: &str) -> &'static str {
    match frontend {
        "GTK3" => "gtk3",
        "GTK4" => "gtk4",
        "Qt5" => "qt5",
        "Qt6" => "qt6",
        "GNOME" => "gnome",
        "XIM" => "xim",
        "Wayland" => "wayland",
        _ => "unknown",
    }
}

/// 컨텍스트 생성 시점에 알 수 있는 꼬리표 — IBus 호환 컨텍스트(`ibus-` 접두)만 확정되고
/// 나머지는 `NoteFrontend` 가 도착해 정한다.
fn client_tag_from_window_id(window_id: &str) -> &'static str {
    if window_id.starts_with("ibus-") {
        "ibus"
    } else {
        "unknown"
    }
}

/// 포커스 아웃 / Reset 공통 처리: 팝업을 커밋 텍스트로 변환하고 엔진을 초기화한다.
///
/// `preserve_mode=true` (FocusOut / Reset의 PerApp·Context-local 모드 유지) 시
/// 초기화 후에도 이전 입력 카테고리를 복원한다.
///
/// `desired_word` 는 재생성 직후 재적용할 word 모드 게이트(호출부에서
/// [`context_desired_word_mode`] 로 산출). `InputEngine::new` 는 commit_unit=Word/Smart 면
/// accumulate_word 를 무조건 켜므로(engine.rs), 여기서 재판정하지 않으면 터미널·XIM·모아치기
/// 강등이 다음 FocusIn 까지 무력화된다(마우스 클릭 유발 Reset 등).
/// `window_id` 는 재생성 엔진의 교체 능력 판정용([`new_daemon_engine`]).
/// 반환값: 커밋할 텍스트(preedit/팝업 타겟) 또는 None.
fn reset_engine_and_capture_commit(
    engine: &mut InputEngine,
    config: &Config,
    preserve_mode: bool,
    desired_word: bool,
    window_id: &str,
) -> Option<String> {
    let mut commit_text = String::new();

    // R10 — 판정을 미룬 한자키가 있으면 조용히 취소한다(재생성되는 엔진은 보류를 이월하지 않는다).
    engine.cancel_deferred_hanja();

    // chord buffer 선처리: FocusOut/Reset 시 대기 중인 chord 자모를 flush 후 커밋.
    // idle flush 타이머보다 먼저 도착하므로 여기서 처리해야 커밋이 누락되지 않는다.
    if let Some(chord_text) = engine.chord_idle_flush_commit() {
        commit_text.push_str(&chord_text);
    }

    if engine.is_hanja_mode() {
        // 팝업 진입 당시 preedit 전체(단어 모드·다음절 preedit 포함, 대상② 는 "").
        // 종전 `get_hanja_target()` 은 target 만 돌려줘 preedit 2자 이상에서 앞부분이 빠졌다.
        let t = engine.hanja_cancel_text();
        engine.cancel_hanja();
        if !t.is_empty() {
            commit_text.push_str(&t);
        }
    } else if engine.is_special_char_mode() {
        let t = engine.get_special_char_target().to_string();
        engine.cancel_special_char();
        if !t.is_empty() {
            commit_text.push_str(&t);
        }
    } else {
        let preedit = engine.preedit_str();
        if !preedit.is_empty() {
            commit_text.push_str(preedit);
        }
    }

    let current_mode = engine.input_category();
    // 필드 목적은 조합 상태가 아니라 포커스 컨텍스트다(`InputEngine::reset` 과 같은 계약).
    // 프런트는 리셋 뒤 목적을 다시 보내지 않으므로(캐시 dedupe), 재생성이 Normal 로
    // 되돌리면 비밀번호 칸 클릭 한 번에 ATF·한영 차단이 풀리고 키가 ATF 버퍼에 남는다.
    let purpose = engine.content_purpose();
    let pre_password_mode = engine.saved_category();
    // 대상③ 능력·신선도·선택 거부 상태는 앱·포커스 속성 — 재생성을 건너 이월한다.
    let sw_carry = engine.surrounding_word_carry();
    *engine = new_daemon_engine(config, window_id);
    engine.restore_surrounding_word_carry(sw_carry);
    // 재생성은 `InputEngine::reset` 과 같이 커서 앞 글을 모르게 된다(새 엔진은 "새 입력 칸"
    // 낙관값으로 시작하지만, 포커스 이동·클릭·외부 커밋 뒤에는 앞 글을 알 수 없다). 경계는
    // 앱의 surrounding 으로 다시 정해진다.
    engine.snippet_reset();
    if !commit_text.is_empty() {
        engine.mark_surrounding_stale(); // 조합·원문 재커밋이 문서에 들어간다
    }
    if preserve_mode {
        // 비밀번호 칸이면 영문 강제 이전 모드로 되돌린 뒤 아래에서 다시 저장·강제한다.
        engine.set_input_category(pre_password_mode.unwrap_or(current_mode));
    }
    engine.set_content_purpose(purpose);
    // 엔진 재생성 직후 word 모드 게이트 재적용 (컨텍스트별 터미널/XIM/Smart·모아치기 강등).
    apply_word_gate(engine, desired_word);

    if commit_text.is_empty() {
        None
    } else {
        Some(commit_text)
    }
}

/// 방향별 rollback 관찰 게이트.
///
/// 롤백이 "관찰 완료"로 간주되기 위한 조건. 실제 blacklist 등록은 이 함수 결과만으로
/// 일어나지 않고, 동일 ASCII의 AutoTypeFix **재트리거** 시점에 일어난다 ([`is_retrigger`]).
///
/// - **Forward**: BS **AND** 모드 전환을 모두 관찰.
///   (순방향은 replay_keys로 preedit이 살아있어 BS가 IM → engine까지 forward됨.)
/// - **Reverse**: BS **OR** 모드 전환 중 하나만 관찰되어도 충분.
///   역방향은 `clear_preedit=true` 이후 GTK/Qt IM module이 BS를 consume하지 않아
///   engine_worker까지 도달하지 않는 구조적 제약이 있으므로, 관찰창 내의 수동
///   모드 전환만으로도 롤백 시도로 간주한다.
fn rollback_threshold_met(r: &RecentCorrection) -> bool {
    match r.direction {
        Direction::Forward => r.erasure_observed && r.mode_switch_observed,
        Direction::Reverse => r.erasure_observed || r.mode_switch_observed,
    }
}

/// 영문 모드의 단어 경계 키(순방향 ATF 의 마지막 판정 기회)인가.
///
/// 맨 Space 가 영문 모드에서 소비되고 공백 하나를 확정 버퍼에 남긴 경우만이다. Enter·Tab 은
/// 소비되지 않고 앱으로 그대로 전달되는 키라, 비동기로 도착하는 교정 시그널이 그 키 뒤에 적용돼
/// 삭제가 어긋난다 — 경계로 보지 않는다(종전처럼 버퍼만 비운다). 수식 키(Ctrl/Alt/Super)가 붙은
/// Space 는 단축키라 제외한다.
fn is_forward_boundary_key(
    key: KeyCode,
    modifier: ModifierState,
    mode: unim::config::InputCategory,
    consumed: bool,
    commit: Option<&str>,
) -> bool {
    key == KeyCode::Space
        && mode == unim::config::InputCategory::English
        && consumed
        && !modifier.control
        && !modifier.alt
        && !modifier.super_key
        && commit == Some(" ")
}

/// 역방향 AutoTypeFix의 최종 삭제 글자 수를 결정한다 — **P0 데이터 손실 가드**.
///
/// word(라이브 조합) 모드에서는 한글 전체가 preedit(문서에 확정된 글자 0자)이므로
/// 코어 `check_reverse`가 `replace_composition = true` 를 산출한다
/// ([`unim::auto_typefix`] reverse.rs). 이때 `real_delete`(트리거 전 키스트로크의
/// 한글 글자 수)를 그대로 프런트에 넘기면 `delete_surrounding(-real_delete)` 가
/// **조합 이전부터 있던 무관한 문서 텍스트를 삭제**해 비가역 데이터 손실을 낸다.
/// word 라이브 조합 치환은 응답 preedit 클리어 + 시그널 `commit_text` 만으로
/// 완결되므로 삭제는 0이어야 한다.
///
/// 음절 모드(`replace_composition = false`)에서는 확정 텍스트가 실존하므로
/// `real_delete` 를 그대로 반환한다 — 기존 경로와 바이트 동일.
fn effective_reverse_delete(replace_composition: bool, real_delete: u32) -> u32 {
    if replace_composition {
        0
    } else {
        real_delete
    }
}

/// 현재 시도가 "재트리거" 인지 판정하며, 매칭 항목의 레이아웃을 반환한다.
///
/// 관찰창 내 RecentCorrection 중 **동일 ASCII + 동일 방향**으로
/// [`rollback_threshold_met`] 이 `true` 인 항목이 있으면 `Some((kl, el))`.
/// 반환된 레이아웃은 사용자가 실제로 타이핑한 당시의 레이아웃이며, blacklist
/// 등록에 그대로 사용된다.
///
/// 재트리거 판정이 나면 2차 AutoTypeFix를 억제(None)하고 해당 ASCII를
/// blacklist tentative로 등록한다 — 즉 "롤백 관찰 + 같은 단어 재입력"만이
/// 등록 조건. 롤백 관찰 자체는 플래그로만 남아 있어, 재입력이 없으면
/// observation_timeout 이후 자연 만료되어 오탐이 남지 않는다.
fn find_retrigger_layouts(
    recent: &[RecentCorrection],
    ascii: &str,
    direction: Direction,
) -> Option<(unim::config::KoreanLayout, unim::config::EnglishLayout)> {
    recent
        .iter()
        .find(|r| r.direction == direction && r.ascii == ascii && rollback_threshold_met(r))
        .map(|r| (r.korean_layout.clone(), r.english_layout.clone()))
}

/// BS / 모드 전환 관찰을 RecentCorrection 플래그에 반영한다. 순서 무관.
///
/// 등록은 여기서 하지 않는다 — `find_retrigger_layouts` 기반 재트리거 감지 시점까지 연기된다.
fn observe_rollback_event(
    recent_corrections: &mut HashMap<u32, Vec<RecentCorrection>>,
    context_id: u32,
    erasure: bool,
    switch: bool,
) {
    let Some(list) = recent_corrections.get_mut(&context_id) else {
        return;
    };
    for r in list.iter_mut() {
        if erasure {
            r.erasure_observed = true;
        }
        if switch {
            r.mode_switch_observed = true;
        }
    }
}

/// ignore_key_repeat 폴백 판정 창. X/GNOME 기본 반복 interval(30-40ms) < 80ms <
/// 인간 최속 동일키 의도 연타(~100-150ms) 사이에 놓아 오탐을 최소화한다.
const REPEAT_INFER_WINDOW: Duration = Duration::from_millis(80);

/// unaware 프런트용 시간창 폴백: 직전 press 가 동일 keycode 이고 창(`REPEAT_INFER_WINDOW`)
/// 안이면 자동반복으로 추정한다. release 미전달 한계로 "눌린 키 집합"은 못 쓰므로
/// per-context `(keycode, Instant)` 만 본다. 실패 모드는 항상 미억제(현행 유지) 방향(fail-safe).
fn infer_repeat_fallback(last: Option<&(u32, Instant)>, keycode: u32, now: Instant) -> bool {
    infer_repeat_within(last, keycode, now, REPEAT_INFER_WINDOW)
}

/// [`infer_repeat_fallback`] 의 창을 지정하는 일반형.
fn infer_repeat_within(
    last: Option<&(u32, Instant)>,
    keycode: u32,
    now: Instant,
    window: Duration,
) -> bool {
    matches!(last, Some(&(k, at)) if k == keycode && now.duration_since(at) < window)
}

/// 음성 입력 단축키 반복 추정 창 (unaware 프런트: GTK3/4·XIM·ibus_compat 용).
///
/// 80ms(`REPEAT_INFER_WINDOW`)는 반복 **간격**(30~40ms)만 잡는다. 홀드의 첫 반복은 최초 눌림
/// 뒤 반복 지연(GNOME 500ms·X11 기본 660ms, 사용자 설정 최대 약 1초) 뒤에 오므로 그 창으로는
/// 첫 반복이 새 눌림으로 오인돼 `Toggle` 이 두 번 불린다. 음성 단축키는 눌러서 켠 직후 1초 안에
/// 다시 끄는 일이 없으므로 넉넉히 1초로 잡고, 매 이벤트마다 시각을 갱신해 홀드 내내 유지한다.
/// (unaware 프런트는 릴리스를 못 알려 줘서, 떼었다 1초 안에 다시 누르면 반복으로 간주된다.)
const VOICE_REPEAT_INFER_WINDOW: Duration = Duration::from_millis(1000);

/// 음성 입력 단축키 눌림이 자동반복인가 — aware 프런트는 `state` 의 반복 비트, 그 외는 추정값.
fn voice_key_is_repeat(state: u32, inferred: bool) -> bool {
    if state & UNIM_REPEAT_AWARE_MASK != 0 {
        state & UNIM_KEY_REPEAT_MASK != 0
    } else {
        inferred
    }
}

/// 키만 소비하고 조합은 건드리지 않은 응답(음성 토글 등)에 현재 preedit 을 에코한다.
///
/// `preedit: None` 은 DBus 계층에서 `""` 로 평탄화돼 XIM 같은 프런트가 '조합 종료' 로
/// 오해석한다 — 화면 preedit 을 지우고, 뒤이은 스팟 변화에 Reset 이 조합을 조기 확정한다
/// (키 반복 억제 응답과 같은 이유). 동일 문자열 에코는 프런트에서 무해하다.
/// 소비되지 않은 키(수식키 단독 등)는 그대로 둔다 — 프런트가 빈 응답을 '변화 없음' 으로 본다.
fn echo_preedit_if_untouched(
    consumed: bool,
    preedit: Option<String>,
    commit: Option<String>,
    engine_preedit: &str,
) -> (Option<String>, Option<String>) {
    if consumed && preedit.is_none() && commit.is_none() && !engine_preedit.is_empty() {
        (Some(engine_preedit.to_string()), None)
    } else {
        (preedit, commit)
    }
}

/// ignore_key_repeat 억제 여부 판정 — 순수 함수(단위테스트 대상). Windows
/// `text_service.rs:914-927` 이식.
///
/// aware 프런트(Qt/GNOME/Wayland)는 무누출 — GNOME 은 vfunc·드레인 큐·X11 captured 세
/// 경로 모두 태깅(T5). unaware(GTK3/4·XIM·ibus_compat)는 `inferred` 폴백을 쓰며 첫 반복
/// 1회 누출·80ms 초과 interval 미검출 한계가 있다(fail-safe: 누출은 항상 "반복 통과" 방향).
/// 억제 대상은 토글키 또는 (한글모드 문자키)뿐 — 편집키/영문 직접입력 반복은 통과시킨다.
fn should_suppress_repeat(
    ignore_on: bool,
    state: u32,
    inferred: bool,
    is_toggle: bool,
    is_char: bool,
    korean: bool,
) -> bool {
    if !ignore_on {
        return false;
    }
    let is_repeat = if state & UNIM_REPEAT_AWARE_MASK != 0 {
        state & UNIM_KEY_REPEAT_MASK != 0
    } else {
        inferred
    };
    is_repeat && (is_toggle || (is_char && korean))
}

/// 엔진 워커를 시작하고 요청 수신 채널을 반환합니다.
///
/// `notify_tx` 는 상황 알림 채널(NOTIFY_SPEC §3.2)의 송신 측이다 — 워커는 `try_send` 만 한다.
///
/// # Returns
///
/// 엔진 워커에게 요청을 보낼 수 있는 `mpsc::Sender`
pub fn spawn_engine_worker(
    config: Config,
    notify_tx: mpsc::Sender<NotifyOut>,
) -> mpsc::Sender<EngineRequest> {
    spawn_engine_worker_with_clock(config, notify_tx, None)
}

/// [`spawn_engine_worker`] 에 시험용 가상 시계를 다는 판(`None` 이면 실시계 — 실서비스 경로).
pub fn spawn_engine_worker_with_clock(
    config: Config,
    notify_tx: mpsc::Sender<NotifyOut>,
    clock: Option<Arc<TestClock>>,
) -> mpsc::Sender<EngineRequest> {
    let (tx, rx) = mpsc::channel::<EngineRequest>(256);

    thread::spawn(move || {
        if clock.is_some() {
            WORKER_CLOCK.with(|c| *c.borrow_mut() = clock);
        }
        run_engine_worker(rx, config, notify_tx);
    });

    tx
}

/// 받아쓴 글(음성 등 외부 입력원)을 넣을 칸이 지금 있는가 — 마지막으로 FocusIn 한 컨텍스트가
/// 아직 포커스 중이고, 네이티브 컨텍스트(`NoteFrontend` 를 보낸 것)이며, 외부 커밋이 막히지 않은
/// (비밀번호·PIN 아닌) 칸이면 참. `PrepareExternalCommit` 의 대상 고르기·포커스·비밀번호 판정을 따른다
/// (아무 포커스 컨텍스트나 보면 GNOME 확장 컨텍스트가 남아 비밀번호 칸에서도 참이 되고, IBus 호환
/// 컨텍스트는 커밋 경로가 없어 실제로는 넣지 못한다). 요청을 하나 처리할 때마다 다시 계산하고, 바뀔 때만 알린다.
/// 서비스의 [`crate::service`] 감시 태스크가 늦춰 내림을 붙여 `InputTargetChanged` 시그널로 낸다.
static INPUT_TARGET: OnceLock<tokio::sync::watch::Sender<bool>> = OnceLock::new();

fn input_target() -> &'static tokio::sync::watch::Sender<bool> {
    INPUT_TARGET.get_or_init(|| tokio::sync::watch::channel(false).0)
}

/// [`INPUT_TARGET`] 구독.
pub fn input_target_watch() -> tokio::sync::watch::Receiver<bool> {
    input_target().subscribe()
}

fn input_target_ready(
    last_focused: Option<u32>,
    focused_now: &HashSet<u32>,
    context_frontends: &HashMap<u32, String>,
    contexts: &HashMap<u32, InputEngine>,
) -> bool {
    last_focused.is_some_and(|id| {
        focused_now.contains(&id)
            && context_frontends.contains_key(&id)
            && contexts
                .get(&id)
                .is_some_and(|e| !external_commit_blocked(e.content_purpose()))
    })
}

/// 엔진 워커 메인 루프 (블로킹)
fn run_engine_worker(
    mut rx: mpsc::Receiver<EngineRequest>,
    mut config: Config,
    notify_tx: mpsc::Sender<NotifyOut>,
) {
    let mut contexts: HashMap<u32, InputEngine> = HashMap::new();
    // 음성 입력 서비스 유무 — 없으면 음성 단축키를 켜지 않는다(설정 리로드 때 다시 본다).
    crate::voice_client::refresh_available();
    // 앱별 모드 저장: app_id -> InputCategory (PerApp 모드용)
    let mut app_modes: HashMap<String, unim::config::InputCategory> = HashMap::new();
    // 컨텍스트 -> 창 ID 매핑
    let mut context_windows: HashMap<u32, String> = HashMap::new();
    // 마지막 포커스된 컨텍스트 ID (글로벌 TypeFix용)
    let mut last_focused_context_id: Option<u32> = None;
    // 지금 포커스를 가진 컨텍스트들 — FocusOut·Destroy 에서 뺀다(`last_focused_context_id` 와 달리).
    // 외부 입력원(음성) 커밋이 포커스가 빠진 직전 창으로 새지 않게 하는 게이트.
    // 집합인 이유: GNOME 에서는 확장의 컨텍스트와 앱 IM 모듈의 컨텍스트가 함께 포커스를 가질 수
    // 있고, 서비스의 `last_active` 는 `ReportCursorRect` 로도 바뀌어 단일 값과 어긋난다.
    let mut focused_now: HashSet<u32> = HashSet::new();
    // AutoTypeFix: 컨텍스트별 키스트로크 버퍼
    let mut keystroke_buffers: HashMap<u32, KeystrokeBuffer> = HashMap::new();
    // AutoTypeFix: Ctrl+Z 되돌리기 전용 상태
    let mut undo_states: HashMap<u32, UndoState> = HashMap::new();
    // AutoTypeFix: 재트리거 감지용 최근 교정 기록 (컨텍스트별)
    let mut recent_corrections: HashMap<u32, Vec<RecentCorrection>> = HashMap::new();
    // ignore_key_repeat 폴백: unaware 프런트(GTK3/4·XIM·ibus_compat)용 per-context (keycode, 시각).
    // 설정 off 시 미갱신(오버헤드 0). AWARE 비트가 있으면 판정에 미사용.
    let mut last_key_presses: HashMap<u32, (u32, std::time::Instant)> = HashMap::new();
    // 음성 입력 단축키 반복 추정용 per-context (keycode, 시각) — 음성 핫키 눌림일 때만 갱신한다.
    let mut last_voice_presses: HashMap<u32, (u32, std::time::Instant)> = HashMap::new();
    // AutoTypeFix: 학습형 억제 단어 목록 (파일 기반, mtime 감지 reload)
    let mut blacklist = Blacklist::load_from_default_path();
    // AutoTypeFix: 역방향 사용자 사전 (파일 기반, mtime 감지 reload)
    let mut user_dict = UserDictionary::load_from_default_path();
    // 상용구: `snippets.toml` (mtime 감지 reload). 색인은 공유 슬롯에 올려 엔진이 가져간다.
    let mut snippet_store = SnippetStore::load_from_default_path();
    publish_snippet_index(&snippet_store, &mut contexts);
    // 설정 리로드 시 한국어 컨텍스트를 정말 다시 지어야 하는지 판정하는 지문.
    // (필드 목록·제외 근거는 `korean_context_fingerprint` 문서 주석)
    let mut korean_fp = korean_context_fingerprint(&config);
    // 사용자 자판 폴더(`~/.config/unim/layouts/`) 변화는 config.yaml 과 **따로** 본다 —
    // 키맵 스튜디오에서 자판을 저장해도 config.yaml 은 그대로라 설정 리로드 게이트에
    // 걸리지 않기 때문이다. 폴더 지문은 read_dir+stat 이라 1초에 한 번만 확인한다.
    let mut layouts_fp = unim::keystroke::profile::user_dir_fingerprint();
    let mut layouts_checked = Instant::now();
    // 음성 입력 연산 장치 — 바뀌면 떠 있는 음성 서비스를 내려 다음 토글 때 새 설정으로 뜨게 한다.
    let mut voice_backend = config.engine.voice.backend;
    let mut voice_model = config.engine.voice.model.clone();
    let mut voice_engine = config.engine.voice.engine;
    // 조합 중이라 재구성을 미뤄둔 컨텍스트. 조합이 끝나는 즉시(다음 요청 진입 시)
    // 적용한다 — 자세한 근거는 리로드 블록 주석 참조.
    let mut pending_korean_rebuild: HashSet<u32> = HashSet::new();
    // 상황 알림: 게이트 + 알림 채널 (NOTIFY_SPEC §3.2). `notify.*` 설정은 `config` 를 그대로 따른다.
    let mut notify = NotifyHub::new(notify_tx);
    // 대상③ 교체 검증(관측 전용, `replace_verify.rs`): 컨텍스트별 발행 직전 surrounding(메모리만)과
    // 프런트 이름. 평문은 로그에 남기지 않는다(HANJA_WORD_SPEC §2.8).
    let mut replace_verify = ReplaceVerifier::new();
    let mut context_frontends: HashMap<u32, String> = HashMap::new();

    unim_log!("ENGINE_WORKER", "[Engine Worker] 시작됨");

    // 블로킹으로 요청 수신 (tokio 런타임 밖에서 실행)
    while let Some(request) = rx.blocking_recv() {
        // 교체 검증: 3초 안에 다음 SetSurroundingText 가 오지 않은 대기를 timeout 으로 확정한다.
        // (워커에는 타이머가 없어 다음 요청 진입 시 청산한다.)
        for line in replace_verify.sweep(Instant::now()) {
            unim_log!("ENGINE_WORKER", "{}", line);
        }
        // ===== 설정 파일 변경 감지·리로드 (2초 throttling) =====
        //
        // ⚠️ 이 블록은 **조합 중인 글자를 죽일 수 있는 자리**다. 리로드 자체는
        // 무해하지만 `rebuild_korean_context()` 가 `flush_preedit()` 로 조합을
        // 강제 확정하고 컨텍스트를 새로 만들기 때문이다. 실사용에서는
        // "설정 GUI/CLI 로 저장하는 순간 조합 중이던 글자가 끊긴다" 로 나타난다
        // (2026-09-03 실측: 하네스의 시나리오별 SetConfig 때문에
        //  `backspace-decompose` 의 preedit 이 '한' 대신 'ㅏㄴ' 으로 관측).
        //
        // 설계 판정 — 세 후보 중 (b)+(c) 를 택했다:
        //   (a) SetConfig 가 쓴 mtime 을 기록해 '자기 메아리' 리로드를 건너뛴다
        //       → **이 워커에는 쓸 수 없다.** `run_engine_worker` 는 자기 소유의
        //         `Config` 를 들고 있고(spawn 시 move), DBus service 의
        //         `Arc<RwLock<Config>>` 와 별개다. 워커가 SetConfig 결과를 아는
        //         유일한 통로가 이 파일 mtime 폴링이므로, 메아리를 막으면 설정이
        //         영영 반영되지 않는다. (service 쪽 자기 메아리 방지는
        //         `service.rs` 의 저장 직후 `last_modified` 동기화로 따로 처리.)
        //   (b) 한국어 컨텍스트에 실제로 영향을 주는 필드가 바뀐 경우에만 재구성
        //       → 지문(`korean_context_fingerprint`) 비교. ATF 토글·블랙리스트
        //         갱신·GUI 캐시 필드처럼 무관한 저장은 조합을 건드리지 않는다.
        //   (c) 그래도 바뀌었으면, **조합 중인 컨텍스트만** 재구성을 미룬다
        //       → `pending_korean_rebuild` 에 넣고 조합이 끝난 뒤 첫 요청에서 적용.
        //         미루는 동안 그 컨텍스트는 옛 자판으로 조합을 마저 끝내는데, 이는
        //         다른 IME 들과 같은 동작이자 사용자가 기대하는 결과다.
        //         ⚠️ 지연 범위는 음절 하나가 아니라 **현재 조합 런**(preedit 이 빌
        //         때까지 = 단어 모드면 단어 경계까지)이다. 자판 변경이 "다음 한 글자"
        //         가 아니라 "다음 조합"부터 보이는 것이 정상이다.
        //
        // 사용자가 config.yaml 을 직접 편집하는 외부 경로도 그대로 살아 있다 —
        // (b) 는 '값이 진짜 바뀌었나' 만 보고 '누가 썼나' 는 보지 않기 때문이다.
        let mut layouts_changed = false;
        if layouts_checked.elapsed() >= Duration::from_secs(1) {
            layouts_checked = Instant::now();
            let fp = unim::keystroke::profile::user_dir_fingerprint();
            if fp != layouts_fp {
                layouts_fp = fp;
                layouts_changed = true;
            }
        }
        let config_changed = config.reload_if_changed();
        if config_changed || layouts_changed {
            let new_fp = korean_context_fingerprint(&config);
            let korean_changed = new_fp != korean_fp;
            korean_fp = new_fp;
            crate::voice_client::refresh_available();
            if config.engine.voice.backend != voice_backend {
                unim_log!(
                    "ENGINE_WORKER",
                    "[Engine Worker] 음성 연산 장치 {} → {} — 음성 서비스 종료 요청",
                    voice_backend.as_str(),
                    config.engine.voice.backend.as_str()
                );
                voice_backend = config.engine.voice.backend;
                crate::voice_client::call_detached_if_running("Quit");
            }
            if config.engine.voice.engine != voice_engine {
                unim_log!(
                    "ENGINE_WORKER",
                    "[Engine Worker] 음성 인식 엔진 {} → {} — 음성 서비스 종료 요청",
                    voice_engine.as_str(),
                    config.engine.voice.engine.as_str()
                );
                voice_engine = config.engine.voice.engine;
                crate::voice_client::call_detached_if_running("Quit");
            }
            if config.engine.voice.model != voice_model {
                unim_log!(
                    "ENGINE_WORKER",
                    "[Engine Worker] 음성 인식 모델 {} → {} — 음성 서비스 종료 요청",
                    voice_model.as_str(),
                    config.engine.voice.model.as_str()
                );
                voice_model = config.engine.voice.model.clone();
                crate::voice_client::call_detached_if_running("Quit");
            }
            unim_log!(
                "ENGINE_WORKER",
                "[Engine Worker] {} 변경 감지 - 리로드 완료 (한국어 컨텍스트 재구성 {})",
                if config_changed { "설정 파일" } else { "사용자 자판 폴더" },
                if korean_changed { "필요" } else { "불필요" }
            );

            for (id, engine) in contexts.iter_mut() {
                // --- 비파괴 재적용: 조합 중이어도 항상 즉시 반영 ---
                // ATF 토글 핫키 재적용: GUI/CLI 로 키를 편집한 뒤 재로그인 없이 살아있는
                // 컨텍스트에 즉시 반영한다.
                // (로그 중복 억제는 엔진 파서 쪽 `log_state_changed` 게이트가 담당 — word_gate 와 같은 결.)
                engine.set_atf_hotkeys(&config);
                // 음성 입력 토글 단축키도 같은 방식으로 즉시 재적용한다(서비스가 있을 때만).
                apply_voice_hotkeys(engine, &config);
                // 한/영 전환키·한자키 재적용: 종전엔 toggle_keys/hanja_keys 가 이 리로드
                // 루프에서 재파싱되지 않아, GUI/CLI 로 전환·한자 키를 편집해도 재로그인
                // 전까지 옛 키가 살아있는 live-reload 갭이 있었다(F4). set_switch_keys 로
                // ATF 핫키와 동일하게 즉시 재적용해 갭을 해소한다.
                engine.set_switch_keys(&config);
                // 한자 출력 형식 재적용(비파괴 — 캐시 필드만 바꾼다, 조합 유지).
                engine.set_hanja_output_format(&config);
                // 상용구 트리거·되돌리기/등록 키·켜기·제외 앱 재적용(비파괴).
                let wid = context_windows.get(id).map(String::as_str).unwrap_or("");
                apply_snippet_host(engine, &config, wid);

                if !korean_changed {
                    continue;
                }

                // --- 파괴적 재구성: 조합 중이면 미룬다 ---
                //
                // `rebuild_korean_context` 는 layout 동일·active_rule_sets 만 변경된
                // 경우에도 v1 builder 경로로 한국어 컨텍스트를 다시 만든다(옛 코드가
                // `set_korean_layout` 만 불러 layout 동일이면 no-op 이던 회귀의 수정).
                if is_mid_composition(engine) {
                    pending_korean_rebuild.insert(*id);
                    unim_log!(
                        "ENGINE_WORKER",
                        "[Engine Worker] ctx={} 조합 중 — 한국어 컨텍스트 재구성을 조합 종료까지 지연",
                        id
                    );
                    continue;
                }
                apply_korean_rebuild(engine, &config, *id, &context_windows, "reload");
            }
        }

        // 조합이 끝난 컨텍스트에 미뤄둔 재구성을 적용한다.
        //
        // 이 자리는 **요청을 처리하기 전**이다. 그래서 조합을 끝낸 다음 키는
        // 이미 새 자판으로 처리된다(한 키 지연이 생기지 않는다). 반대로 아직
        // 조합 중이면 그 키는 옛 자판으로 처리돼 **조합 런이 온전히 끝난다**
        // (음절 하나가 아니라 preedit 이 빌 때까지 — `is_mid_composition` 주석 참조).
        if !pending_korean_rebuild.is_empty() {
            let cfg = &config;
            let wins = &context_windows;
            pending_korean_rebuild.retain(|id| match contexts.get_mut(id) {
                // 컨텍스트가 사라졌으면 폐기 (DestroyContext)
                None => false,
                Some(engine) => {
                    if is_mid_composition(engine) {
                        true // 아직 조합 중 — 계속 보류
                    } else {
                        apply_korean_rebuild(engine, cfg, *id, wins, "reload-deferred");
                        false
                    }
                }
            });
        }

        // 학습형 억제 단어 목록: GUI가 파일을 직접 수정할 수 있으므로
        // 매 요청마다 mtime 기반 reload(2초 throttling) + 만료 tentative 전환.
        if blacklist.reload_if_changed() {
            unim_log!(
                "ENGINE_WORKER",
                "[Engine Worker] typefix-blacklist 파일 변경 감지 - 리로드 완료"
            );
        }
        blacklist.expire_tentatives(config.engine.auto_typefix.tentative_expiry_hours);

        // 역방향 사용자 사전: CLI/GUI가 파일 수정 시 반영.
        if user_dict.reload_if_changed() {
            unim_log!(
                "ENGINE_WORKER",
                "[Engine Worker] typefix-userdict 파일 변경 감지 - 리로드 완료"
            );
        }

        // 상용구: 등록 창·CLI 가 파일을 고치면 살아 있는 모든 엔진에 새 색인을 밀어 넣는다.
        // 약어·내용은 로그에 남기지 않고 개수만 남긴다.
        if snippet_store.reload_if_changed() {
            publish_snippet_index(&snippet_store, &mut contexts);
            unim_log!(
                "ENGINE_WORKER",
                "[Engine Worker] snippets 파일 변경 감지 - 리로드 완료 ({}개)",
                snippet_store.len()
            );
        }

        match request {
            EngineRequest::CreateContext {
                id,
                window_id,
                response,
            } => {
                let mut engine = new_daemon_engine(&config, &window_id);

                // PerApp 모드에서는 앱별 저장된 모드 적용
                if config.engine.mode_sharing == unim::config::ModeSharingMode::PerApp {
                    let app_id = extract_app_id(&window_id);
                    if let Some(&saved_mode) = app_modes.get(app_id) {
                        engine.set_input_category(saved_mode);
                        unim_log!(
                            "ENGINE_WORKER",
                            "[Engine Worker] 앱별 모드 복원: app_id={}, mode={:?}",
                            app_id,
                            saved_mode
                        );
                    }
                }

                context_windows.insert(id, window_id);
                contexts.insert(id, engine);
                // word 모드 게이트: InputEngine::new 가 Word 면 accumulate 를 선주입하므로,
                // 컨텍스트별 게이트(터미널/XIM/Smart 앱판정·모아치기 강등)로 재판정한다.
                let verdict = context_word_gate_verdict(&config, &context_windows, id);
                log_word_gate(
                    "create",
                    id,
                    &context_windows,
                    config.engine.korean.commit_unit,
                    verdict,
                );
                if let Some(engine) = contexts.get_mut(&id) {
                    apply_word_gate(engine, matches!(verdict, Some(WordGateVerdict::Allowed)));
                }
                unim_log!("ENGINE_WORKER", "[Engine Worker] 컨텍스트 생성: id={}", id);
                let _ = response.send(());
            }

            EngineRequest::DestroyContext { id, response } => {
                // 컨텍스트 ID에 묶인 모든 per-context 상태를 함께 정리한다.
                // (이관 누락 시 context_id가 단조 증가하는 IBus Portal 경로에서 HashMap이 무제한 누적됨)
                let had_popup = contexts.remove(&id).is_some_and(|e| popup_open(&e));
                set_ibus_surrounding_context(id, false);
                context_windows.remove(&id);
                keystroke_buffers.remove(&id);
                undo_states.remove(&id);
                recent_corrections.remove(&id);
                last_key_presses.remove(&id);
                last_voice_presses.remove(&id);
                if let Some(line) = replace_verify.cancel(id) {
                    unim_log!("ENGINE_WORKER", "{}", line);
                }
                context_frontends.remove(&id);
                // 알림 게이트: 컨텍스트별 1회·비밀번호 칸 기록 정리 (규칙 4 맵은 여기서만 지운다).
                notify.gate.on_destroy(id);
                if last_focused_context_id == Some(id) {
                    last_focused_context_id = None;
                }
                focused_now.remove(&id);
                unim_log!(
                    "ENGINE_WORKER",
                    "[Engine Worker] 컨텍스트 파괴: id={}, popup={}",
                    id,
                    had_popup
                );
                let _ = response.send(had_popup);
            }

            EngineRequest::ProcessKey {
                context_id,
                keyval: _,
                keycode,
                state,
                response,
            } => {
                // 팝업 바이패스: 다른 context에 한자/특수문자 팝업이 활성이고
                // 현재 context의 윈도우가 UNIM 자체 GUI 프로세스(인디케이터/설정/팝업 서비스)이면
                // 키를 소비하지 않음 → 키가 팝업 윈도우로 전달되도록 한다.
                let popup_bypass = contexts.iter().any(|(&id, engine)| {
                    id != context_id && (engine.is_hanja_mode() || engine.is_special_char_mode())
                }) && context_windows
                    .get(&context_id)
                    .map(|wid| {
                        wid.starts_with("unim-indicator")
                            || wid.starts_with("unim-settings")
                            || wid.starts_with("unim-popup-service")
                    })
                    .unwrap_or(false);

                if popup_bypass {
                    unim_log!(
                        "ENGINE_WORKER",
                        "[Engine Worker] ProcessKey 바이패스 (팝업 활성, UNIM GUI 윈도우): context_id={}",
                        context_id
                    );
                    let _ = response.send(EngineResponse {
                        consumed: false,
                        preedit: None,
                        commit: None,
                        mode_changed: None,
                        popup_action: None,
                        auto_typefix: None,
                        auto_typefix_bytes: None,
                        snippet_replace: false,
                        render_state: None,
                        chord_pending: None,
                        atf_toggled: None,
                        atf_config_json: None,
                        replace_surrounding: None,
                        deferred_hanja: None,
                    });
                    continue;
                }

                // Global 모드 변경 시 다른 context 들에 전파할 새 mode (engine 빌림이
                // 끝난 후 blocking 없이 iter_mut 으로 적용).
                let mut global_mode_propagate: Option<unim::config::InputCategory> = None;
                // 한자 단어 교체 프레임 여부 — engine 빌림 해제 후 ATF Global 동기화 게이트에
                // 쓰므로 빌림 블록 밖에 둔다(HANJA_WORD_SPEC §4.1 상호배제).
                let mut hanja_replaced = false;
                // 상용구 교체 프레임 여부 — 한자 교체와 마찬가지로 ATF 모드 전환이 아니므로
                // Global 모드 동기화 게이트에서 뺀다.
                let mut snippet_replaced = false;
                // ATF 토글 단축키: press_key 가 매칭해 pending 에 적재한 대상 플래그를
                // engine 빌림 안에서 드레인해 여기 보관하고, config.auto_typefix 불변 대여가
                // 끝난 뒤(borrow 해제 후) 반전·persist·통지한다(Risk 4 — 대여 충돌 회피).
                let mut atf_toggle_pending: Option<AtfToggleKind> = None;
                // 상황 알림: 이 요청에서 생긴 이벤트를 모아 응답 직후 `dispatch` 로 1회 심사한다
                // (규칙 6 — 요청 단위 우선순위. NOTIFY_SPEC §3.2).
                let mut notify_events: Vec<NotifyEvent> = Vec::new();

                let mut resp = if let Some(engine) = contexts.get_mut(&context_id) {
                    // keycode를 KeyCode로 변환
                    let key = KeyCode::from_evdev_keycode(keycode as u16);
                    let modifier = ModifierState::from_x11_mask(state);

                    // 음성 입력 단축키 자동반복 판정 — 홀드 한 번에 Toggle 이 두 번 불리지 않게 엔진에
                    // 알린다(반복은 소비만 하고 신호 없음). ignore_key_repeat 설정과 무관하게 항상 동작.
                    // aware 프런트(Qt/GNOME/Wayland)는 state 비트, unaware(GTK3/4·XIM)는 시간창 추정.
                    let voice_repeat = if engine.is_voice_hotkey(key, modifier) {
                        let now = std::time::Instant::now();
                        let inferred = infer_repeat_within(
                            last_voice_presses.get(&context_id),
                            keycode,
                            now,
                            VOICE_REPEAT_INFER_WINDOW,
                        );
                        last_voice_presses.insert(context_id, (keycode, now));
                        voice_key_is_repeat(state, inferred)
                    } else {
                        false
                    };
                    engine.set_voice_key_repeat(voice_repeat);
                    // 음성 입력이 듣는 중이면 맨 Esc 는 엔진이 소비하고 중지 신호를 세운다.
                    // 키마다 갱신하므로 컨텍스트가 몇 개든(살아 있는 전부) 값이 항상 같다.
                    engine.set_voice_active(crate::voice_client::is_active());

                    // [P0] ignore_key_repeat 집행 — Windows text_service.rs:914-927 이식.
                    // (ATF 갈래는 press_key 의 ATF_HOTKEY_DEBOUNCE 가 기존 커버 → 제외해
                    //  off 시 변화 0 보장. off 면 첫 조건 탈락 + 트래커 미갱신으로 오버헤드 0.)
                    if config.engine.ignore_key_repeat {
                        let now = std::time::Instant::now();
                        let inferred =
                            infer_repeat_fallback(last_key_presses.get(&context_id), keycode, now);
                        let suppress = should_suppress_repeat(
                            true,
                            state,
                            inferred,
                            engine.is_toggle_key(key),
                            key.is_character_key(),
                            engine.input_category() == unim::config::InputCategory::Korean,
                        );
                        // 억제 여부 무관 갱신 — 연속 반복이 계속 창 안에 머물러 계속 억제되도록.
                        last_key_presses.insert(context_id, (keycode, now));
                        if suppress {
                            unim_log!(
                                "ENGINE_WORKER",
                                "[Engine Worker] key repeat 억제: ctx={}, keycode={}",
                                context_id,
                                keycode
                            );
                            // 억제 중에도 현재 조합(preedit)을 그대로 에코한다. None → DBus
                            // 계층(service.rs)이 "" 로 평탄화 → 4개 프런트 전부 'preedit
                            // 클리어'로 오해석해 조합 중 preedit-end 발사/조합 증발(ghostty
                            // 잠금 계열). 동일 문자열 에코는 GTK last_preedit dedup(무발사),
                            // Qt m_composing 유지, GNOME/Wayland 무해한 동일값 갱신이 된다.
                            let _ = response.send(EngineResponse {
                                consumed: true,
                                preedit: Some(engine.preedit_str().to_string()),
                                commit: None,
                                mode_changed: None,
                                popup_action: None,
                                auto_typefix: None,
                                auto_typefix_bytes: None,
                                snippet_replace: false,
                                render_state: None,
                                chord_pending: None,
                                atf_toggled: None,
                                atf_config_json: None,
                                replace_surrounding: None,
                                deferred_hanja: None,
                            });
                            continue;
                        }
                    }

                    let atf_config = &config.engine.auto_typefix;
                    // 비밀번호/PIN 필드 여부(런타임 AND-게이트) — press_key 는 content_purpose
                    // 를 바꾸지 않으므로 이 키 이벤트 동안 안정. 관찰·rollback·undo 세 지점을
                    // 이 값 하나로 차단해 비번 키스트로크가 버퍼·학습·로그에 닿지 않게 한다.
                    let atf_password_block = engine.content_purpose().should_block_hangul();

                    // 만료된 undo 상태 정리 (10초 타임아웃)
                    if let Some(obs) = undo_states.get(&context_id) {
                        if obs.is_expired() {
                            undo_states.remove(&context_id);
                        }
                    }

                    // 만료된 recent_corrections 정리 (관찰 창)
                    let observation_window =
                        Duration::from_secs(atf_config.observation_timeout_secs as u64);
                    if let Some(list) = recent_corrections.get_mut(&context_id) {
                        list.retain(|r| r.corrected_at.elapsed() <= observation_window);
                        if list.is_empty() {
                            recent_corrections.remove(&context_id);
                        }
                    }

                    // Backspace: 지우는 행위 감지 (preedit BS도 키 레벨에서는 동일).
                    // 여기선 플래그만 세팅. 실제 blacklist 등록은 동일 ASCII 재트리거 시.
                    // 비번 필드에서는 관찰하지 않는다(recent_corrections 잔류 차단).
                    if key == KeyCode::Backspace
                        && atf_config.rollback_detection
                        && !atf_password_block
                    {
                        observe_rollback_event(&mut recent_corrections, context_id, true, false);
                    }

                    // Ctrl+Z: AutoTypeFix 되돌리기 (헬퍼에 위임). 순방향 word 되돌리기는
                    // 엔진 라이브 조합 폐기가 필요하므로 engine·config·context_windows 를 넘긴다.
                    // 비번 필드에서는 undo 경로 자체를 우회(undo_states 는 진입 시 이미 클리어됨).
                    if !atf_password_block {
                        if let Some(undo_resp) = try_autotypefix_undo(
                            &mut undo_states,
                            &mut keystroke_buffers,
                            engine,
                            &config,
                            &context_windows,
                            context_id,
                            key,
                            modifier,
                        ) {
                            let _ = response.send(undo_resp);
                            continue;
                        }
                    }

                    // 처리 전 상태 저장
                    let prev_mode = engine.input_category();

                    // 키 처리
                    engine.set_now_ms(mono_ms());
                    let result = engine.press_key(key, modifier, &config);
                    // 한자키 판정 보류(push 전용, R7·R8): 키는 소비·팝업 없음으로 즉시 응답하고,
                    // 응답의 `deferred_hanja`(기한)로 서비스가 타이머를 건다. 재판정은
                    // SetSurroundingText(F2, `SetSurroundingTextDeferred`) 또는 기한(`DeferDue`)에 한다.

                    // 비밀번호/PIN 칸이라 한/영 전환을 거부했는가 — 직후에 읽어야 한다
                    // (아래 ATF replay 의 press_key 가 플래그를 다시 리셋한다).
                    if engine.last_toggle_blocked() {
                        notify_events.push(NotifyEvent::mode_toggle_suppressed(context_id));
                    }

                    // ATF 토글 단축키 드레인: press_key 가 매칭 시 pending 에 적재한다.
                    // 매칭이 없으면 None. config 반전은 atf_config 불변 대여 종료 후 수행.
                    atf_toggle_pending = engine.take_atf_toggle();

                    // 상용구 등록 단축키 드레인: 키는 이미 엔진이 소비했다. 등록 창은 별도
                    // 프로세스라 기다리지 않는다. 비밀번호/PIN 칸은 엔진이 신호를 내지 않지만
                    // 선택 글이 새지 않도록 한 번 더 막는다.
                    if let Some(selection) = engine.take_snippet_register() {
                        if atf_password_block {
                            unim_log!(
                                "ENGINE_WORKER",
                                "[snippet] 등록 단축키 — 비밀번호/PIN 칸이라 창 실행 생략"
                            );
                        } else {
                            spawn_snippet_register(selection);
                        }
                    }

                    // 음성 입력 토글 단축키 드레인: 키는 이미 엔진이 소비했다. 서비스는 D-Bus
                    // 활성화에 수 초 걸릴 수 있으므로 **기다리지 않고** 별도 스레드에서 호출한다
                    // (실패는 그쪽에서 경고 로그만 — 키 처리 경로는 절대 막지 않는다).
                    if engine.take_voice_toggle() {
                        // 비밀번호/PIN 칸에서는 음성 입력을 켜지 않는다(말한 내용이 입력될 수 있는
                        // 민감 칸). 키는 이미 소비됐고 로그만 남긴다 — ATF 비번 차단과 같은 판정.
                        if atf_password_block {
                            unim_log!(
                                "ENGINE_WORKER",
                                "[Engine Worker] 음성 입력 토글 단축키 — 비밀번호/PIN 칸이라 Toggle 호출 생략"
                            );
                        } else {
                            unim_log!("ENGINE_WORKER", "[Engine Worker] 음성 입력 토글 단축키 → Voice.Toggle");
                            if crate::voice_client::is_active() {
                                crate::voice_client::note_stop_requested(); // 켜진 상태의 Toggle = 끄기
                            }
                            crate::voice_client::call_detached("Toggle");
                        }
                    }

                    // 음성 입력 중 Esc 드레인: 엔진이 이미 소비했다(조합·팝업·비밀번호 칸이면 신호 없음).
                    // 지금까지 말한 글은 유지하고 끈다 — Toggle 로 끄는 것과 같다(Cancel 아님).
                    if engine.take_voice_stop() {
                        unim_log!("ENGINE_WORKER", "[Engine Worker] 음성 입력 중 Esc → Voice.Stop");
                        crate::voice_client::note_stop_requested();
                        crate::voice_client::call_detached("Stop");
                    }

                    // 음성 입력 중 본문·커서를 바꾸는 키: 이미 커밋된 글은 두고 인식·처리 중인 마지막
                    // 구간은 버리며 끈다(Cancel). 키는 엔진이 소비하지 않았고 평소처럼 처리됐다.
                    if engine.take_voice_interrupt() {
                        unim_log!("ENGINE_WORKER", "[Engine Worker] 음성 입력 중 키 입력 → Voice.Cancel");
                        crate::voice_client::note_stop_requested();
                        crate::voice_client::call_detached_if_running("Cancel");
                    }

                    // 모드 변경 감지
                    let current_mode = engine.input_category();
                    let mut mode_changed = if prev_mode != current_mode {
                        // 모드 전환 관찰 → 플래그만 세팅. 실제 blacklist 등록은 동일 ASCII
                        // 재트리거 시점(AutoTypeFix 결과 발생 직전)에서 수행.
                        // AutoTypeFix에 의한 자동 전환(아래 블록)은 별도 경로이므로 기록하지 않는다.
                        if atf_config.rollback_detection {
                            observe_rollback_event(
                                &mut recent_corrections,
                                context_id,
                                false,
                                true,
                            );
                        }
                        // 모드 변경 시 키스트로크 버퍼 초기화
                        keystroke_buffers.remove(&context_id);

                        // PerApp 모드에서는 앱별 모드 저장
                        if config.engine.mode_sharing == unim::config::ModeSharingMode::PerApp {
                            if let Some(window_id) = context_windows.get(&context_id) {
                                let app_id = extract_app_id(window_id);
                                app_modes_insert(&mut app_modes, app_id, current_mode);
                                unim_log!(
                                    "ENGINE_WORKER",
                                    "[Engine Worker] 앱별 모드 저장: app_id={}, mode={:?}",
                                    app_id,
                                    current_mode
                                );
                            }
                        }
                        // Global 모드: default_category 도 함께 갱신. FocusOut 시
                        // reset 이 default 를 적용하더라도 같은 모드 유지되고, 다른
                        // context FocusIn 시에도 동일 모드로 동기화 (블록 종료 후
                        // `global_mode_propagate` 변수로 처리).
                        if config.engine.mode_sharing == unim::config::ModeSharingMode::Global {
                            config.engine.default_category = current_mode;
                            global_mode_propagate = Some(current_mode);
                            unim_log!(
                                "ENGINE_WORKER",
                                "[Engine Worker] Global 모드 갱신: default_category={:?}",
                                current_mode
                            );
                        }
                        Some(current_mode == unim::config::InputCategory::Korean)
                    } else {
                        None
                    };

                    // 응답 생성
                    let mut preedit = if result.preedit_changed {
                        Some(engine.preedit_str().to_string())
                    } else {
                        None
                    };

                    // 확정 버퍼 배출 — 규칙과 근거는 `drain_commit` 문서 주석 참조
                    // (`commit_changed` 가 아니라 버퍼 자체로 판정한다).
                    let commit = drain_commit(engine);

                    // 팝업 동작 감지
                    let popup_action = engine.take_popup_action();
                    // 한자 단어 교체 페이로드(대상① 확정 접두 > 0 확정 프레임에서만 Some).
                    // 소비 후 ATF 키스트로크 버퍼는 문서와 어긋나므로 폐기한다(§4.1).
                    let hanja_repl = engine.take_hanja_replacement();
                    hanja_replaced = hanja_repl.is_some();
                    if hanja_replaced {
                        keystroke_buffers.remove(&context_id);
                    }
                    // 상용구 교체 페이로드(확장·되돌리기). 한자 교체와 같은 교체 채널을 탄다.
                    // 한 프레임에 둘이 겹치는 일은 없다(한자키 vs 트리거 글자). 겹치면 한자
                    // 쪽을 따르고 상용구 꼬리는 문서와 어긋났으므로 비운다.
                    let snip = engine.take_snippet_replacement();
                    let snip = if snip.is_some() && hanja_replaced {
                        engine.snippet_reset();
                        None
                    } else {
                        snip
                    };
                    snippet_replaced = snip.is_some();
                    if snippet_replaced {
                        // 이 키의 확정(트리거 글자)은 아래 교체 분기가 버린다. ATF 키스트로크
                        // 버퍼와 Ctrl+Z 되돌리기는 문서와 어긋나므로 폐기한다.
                        keystroke_buffers.remove(&context_id);
                        undo_states.remove(&context_id);
                    }
                    // 약어가 아직 완성되지 않았지만 등록된 약어의 앞부분이면 오타 교정을 미룬다
                    // (상용구가 우선). 이번 키 반영 뒤 상태로 본다.
                    let snippet_blocks_atf =
                        engine.snippet_blocks_atf();
                    // 모음 끌어오기 교체(음절 모드): 앞 확정 글자 n 개를 지우고 이번 키 확정문과
                    // preedit 을 넣는다. 한자 단어 교체와 같은 통로이고, ATF 감지·되돌리기
                    // (UndoState·blacklist)와는 무관하다. 문서가 바뀌었으므로 ATF 키 버퍼는 버린다.
                    let pull_retract = engine.take_pull_retract();
                    if pull_retract > 0 {
                        keystroke_buffers.remove(&context_id);
                        undo_states.remove(&context_id);
                    }

                    // === AutoTypeFix: 키스트로크 버퍼 기반 감지 ===
                    let mut fix_has_replay = false;
                    let mut auto_typefix_result = if atf_active_for_field(
                        atf_config.enabled,
                        engine.content_purpose(),
                    )
                        && mode_changed.is_none()
                        && popup_action.is_none()
                        && hanja_repl.is_none()
                        && !snippet_replaced
                        && pull_retract == 0
                    {
                        let buf = keystroke_buffers
                            .entry(context_id)
                            .or_default();

                        // 알파벳 키면 버퍼에 추가
                        let pushed = buf.push(key, modifier);
                        // 영문 모드의 단어 경계(Space) — 버퍼에 들어가지 않아 글자 키 판정이 못 본
                        // 마지막 기회라 영어 단어 앞부분 대기 없이 한 번 더 판정한다
                        // (thro=소개·antl=무시·rheo=고대). 교정이 없으면 종전처럼 버퍼를 비운다.
                        let at_boundary = !pushed
                            && is_forward_boundary_key(
                                key,
                                modifier,
                                current_mode,
                                result.consumed,
                                commit.as_deref(),
                            );
                        if pushed || at_boundary {
                            // 시간 윈도우 밖 엔트리 제거 (방향별 독립 윈도우)
                            let window_ms = match current_mode {
                                unim::config::InputCategory::English => {
                                    atf_config.forward_time_window_ms
                                }
                                unim::config::InputCategory::Korean => {
                                    atf_config.reverse_time_window_ms
                                }
                            };
                            buf.expire(window_ms);

                            // commit/preedit 추적 (역방향용)
                            //
                            // ⚠️ 리로드 flush 와의 상호작용: 설정 리로드가 조합 중에
                            // 끼어들면 `rebuild_korean_context()` 가 조합 글자를
                            // commit_buffer 로 밀어내고, 그 확정 텍스트가 바로 이
                            // 줄에서 ATF 추적기로 들어간다. 즉 "사용자가 그 키로 확정한
                            // 것" 이 아닌 글자가 역방향 후보 문자열에 섞일 수 있다.
                            //
                            // 지금은 **의도적으로 건너뛰지 않는다**:
                            //  1) 근본 수정(`pending_korean_rebuild` 지연)으로 조합 중
                            //     flush 자체가 거의 일어나지 않게 됐다.
                            //  2) 남는 경우(외부 편집 등)에도 flush 된 글자는 사용자가
                            //     실제로 친 자모의 확정형이라 추적기에 넣는 편이 맞다 —
                            //     건너뛰면 오히려 buf 의 한글 문자열과 키스트로크 열이
                            //     어긋나 역방향 교정이 엉뚱한 결과를 낸다.
                            // 리로드 직후 한 번 ATF 갱신을 건너뛰는 플래그는 이 어긋남
                            // 위험 때문에 채택하지 않았다.
                            if pushed {
                                if let Some(ref c) = commit {
                                    buf.update_on_commit(c);
                                }
                                if let Some(ref p) = preedit {
                                    buf.update_on_preedit(p);
                                } else if commit.is_some() {
                                    // commit은 있지만 preedit 변경 없음
                                    // (preedit이 이전 값 유지 — 변경 없으므로 건드리지 않음)
                                }
                            }

                            // 라이브 조합(word 모드) 반영 — 코어가 이 값으로
                            // replace_composition(조합 SetText 치환) 여부를 판정한다.
                            buf.word_mode = engine.is_word_mode();

                            // 방향에 따라 감지 (blacklist 억제 게이트 포함)
                            let (outcome, direction) = match current_mode {
                                unim::config::InputCategory::English if at_boundary => (
                                    auto_typefix::check_forward_boundary_outcome_for_config(
                                        buf,
                                        atf_config,
                                        &config,
                                        &blacklist,
                                    ),
                                    Direction::Forward,
                                ),
                                unim::config::InputCategory::English => (
                                    auto_typefix::check_forward_outcome_for_config(
                                        buf,
                                        atf_config,
                                        &config,
                                        &blacklist,
                                    ),
                                    Direction::Forward,
                                ),
                                unim::config::InputCategory::Korean => (
                                    auto_typefix::check_reverse_outcome(
                                        buf,
                                        atf_config,
                                        &config.engine.korean.layout,
                                        &config.engine.english.layout,
                                        &blacklist,
                                        &user_dict,
                                    ),
                                    Direction::Reverse,
                                ),
                            };
                            // 억제 사유가 있으면 알림 이벤트로 남긴다(블랙리스트 적중). 단어는
                            // `show_text=true` 일 때만 문구에 쓰이고, 비밀번호 칸은 ATF 자체가
                            // 꺼져 여기 도달하지 않는다(이중 방어는 게이트 §2.3).
                            if !snippet_blocks_atf && outcome.suppressed().is_some() {
                                notify_events.push(NotifyEvent::atf_suppressed(
                                    context_id,
                                    &buf.to_ascii_string(&config.engine.english.layout),
                                ));
                            }
                            // 상용구 우선: 커서 앞 낱말이 등록 약어의 앞부분이면 이 키에서는
                            // 교정하지 않는다. 키는 버퍼에 이미 쌓였으므로 낱말이 약어에서
                            // 벗어나는 키부터 평소처럼 전체 낱말로 판정한다.
                            let fix = if snippet_blocks_atf {
                                None
                            } else {
                                outcome.into_fix()
                            };

                            // 재트리거 감지: 관찰창 내에서 동일 ASCII의 AutoTypeFix가
                            // 이미 rollback 관찰(BS/모드전환) 된 적 있으면, 이번 트리거를
                            // 억제하고 blacklist에 tentative로 등록한다.
                            let fix = if let Some(fix) = fix {
                                let key = match direction {
                                    Direction::Forward => fix.original.clone(),
                                    Direction::Reverse => fix.corrected.clone(),
                                };
                                // 매칭되는 RecentCorrection 항목의 레이아웃을 캡처
                                // (등록 시 사용 — 사용자가 실제로 타이핑한 당시 레이아웃을 반영).
                                let retrigger_layouts = if atf_config.rollback_detection {
                                    recent_corrections.get(&context_id).and_then(|list| {
                                        find_retrigger_layouts(list, &key, direction)
                                    })
                                } else {
                                    None
                                };
                                if let Some((kl, el)) = retrigger_layouts {
                                    blacklist.add_or_hit_tentative(&key, direction, &kl, &el);
                                    // 재트리거 분기는 `fix` 를 None 으로 바꾸므로 같은 키에서
                                    // `atf_corrected_*` 와 상호 배타다(§2.1).
                                    notify_events.push(NotifyEvent::blacklist_learned(
                                        context_id,
                                        &key,
                                        atf_config.tentative_expiry_hours,
                                    ));
                                    if let Err(e) = blacklist.save_to_default_path() {
                                        unim_log!(
                                            "ENGINE_WORKER",
                                            "[Engine Worker] blacklist 저장 실패: {}",
                                            e
                                        );
                                    }
                                    if let Some(list) = recent_corrections.get_mut(&context_id) {
                                        list.retain(|r| {
                                            !(r.direction == direction
                                                && r.ascii == key
                                                && rollback_threshold_met(r))
                                        });
                                        if list.is_empty() {
                                            recent_corrections.remove(&context_id);
                                        }
                                    }
                                    unim_log!(
                                        "ENGINE_WORKER",
                                        "[Engine Worker] 재트리거 감지({:?}) → 억제 + blacklist tentative 추가: {}자",
                                        direction,
                                        key.chars().count()
                                    );
                                    // 버퍼는 초기화하여 같은 키스트로크가 또 감지되지 않도록 한다.
                                    buf.clear();
                                    None
                                } else {
                                    Some(fix)
                                }
                            } else {
                                None
                            };

                            if let Some(ref fix) = fix {
                                fix_has_replay = !fix.replay_keys.is_empty();
                                // Ctrl+Z 되돌리기용 상태 저장.
                                // 순방향 word 교정만 corrected 가 라이브 조합(문서 미확정)이다.
                                // 역방향 word 는 corrected(영문)가 실제 커밋되므로 라이브가 아니다.
                                // 단어 경계 교정은 단어 전체가 이미 문서에 확정(공백 포함)되므로 라이브가
                                // 아니고, 되돌리기는 뒤따른 공백까지 함께 지우고 되살려야 한다.
                                let boundary_tail = if fix.at_boundary {
                                    commit.clone().unwrap_or_default()
                                } else {
                                    String::new()
                                };
                                let corrected_is_live = !fix.at_boundary
                                    && fix.replace_composition
                                    && direction == Direction::Forward;
                                undo_states.insert(
                                    context_id,
                                    UndoState {
                                        corrected: format!("{}{}", fix.corrected, boundary_tail),
                                        original: format!("{}{}", fix.original, boundary_tail),
                                        observed_at: Instant::now(),
                                        corrected_is_live,
                                    },
                                );
                                // 재트리거 감지용 최근 교정 기록.
                                // blacklist 매칭 키는 `check_forward` / `check_reverse`가
                                // `is_suppressed(&ascii, ...)`에 넘기는 `buffer.to_ascii_string()`과
                                // 일치해야 한다. 순방향은 `fix.original`이 그 ASCII지만,
                                // 역방향은 `original`이 Ctrl+Z undo 용도로 비어 있으므로
                                // `corrected`(eng)을 사용한다.
                                let suppression_key = match direction {
                                    Direction::Forward => fix.original.clone(),
                                    Direction::Reverse => fix.corrected.clone(),
                                };
                                recent_corrections.entry(context_id).or_default().push(
                                    RecentCorrection {
                                        ascii: suppression_key,
                                        direction,
                                        korean_layout: config.engine.korean.layout.clone(),
                                        english_layout: config.engine.english.layout.clone(),
                                        corrected_at: Instant::now(),
                                        erasure_observed: false,
                                        mode_switch_observed: false,
                                    },
                                );

                                unim_log!(
                                    "ENGINE_WORKER",
                                    "[Engine Worker] AutoTypeFix: delete={}, corrected={}자, clear_preedit={}",
                                    fix.delete_chars,
                                    fix.corrected.chars().count(),
                                    fix.clear_preedit
                                );

                                // 교정 후 모드 전환: 영→한이면 한글로, 한→영이면 영어로
                                let new_mode = match current_mode {
                                    unim::config::InputCategory::English => {
                                        unim::config::InputCategory::Korean
                                    }
                                    unim::config::InputCategory::Korean => {
                                        unim::config::InputCategory::English
                                    }
                                };
                                engine.set_input_category(new_mode);
                                config.engine.default_category = new_mode;
                                // Global 동기화는 contexts borrow 해제 후 별도 처리
                                mode_changed =
                                    Some(new_mode == unim::config::InputCategory::Korean);

                                unim_log!(
                                    "ENGINE_WORKER",
                                    "[Engine Worker] AutoTypeFix 모드 전환: {:?}",
                                    new_mode
                                );

                                // 버퍼 초기화 전에 ascii 미리 캡처
                                // (역방향의 delete_chars 계산에 사용)
                                let buf_ascii = buf.to_ascii_string(&config.engine.english.layout);

                                // 상황 알림: 자동 교정 발동. 역방향은 `fix.original` 이 비어 있어
                                // before 를 버퍼 ASCII 의 한글 환산(화면 글자의 근사치)으로 만든다.
                                let notify_before = match direction {
                                    Direction::Forward => fix.original.clone(),
                                    Direction::Reverse => {
                                        unim::typefix::KoreanSimulator::cached(&config)
                                            .convert(&buf_ascii)
                                    }
                                };
                                notify_events.push(NotifyEvent::atf_corrected(
                                    direction,
                                    context_id,
                                    &notify_before,
                                    &fix.corrected,
                                ));

                                // Phase A2(순방향 word 라이브 조합 유지): word 모드일 때 전체 단어를
                                // 하나의 라이브 조합으로 재구성하려면 전체 키스트로크가 필요하다
                                // (fix.replay_keys 는 마지막 음절만 담는다). buf.clear() 전에 전체
                                // 시퀀스를 포착해 둔다. 비-word/역방향에선 사용하지 않으므로 무해.
                                // (Windows 미러: unim-tsf/src/auto_typefix.rs:376-381)
                                let all_keys: Vec<(KeyCode, ModifierState)> = buf
                                    .entries_vec()
                                    .iter()
                                    .map(|e| (e.keycode, e.modifier))
                                    .collect();

                                // 교정 후 버퍼 초기화
                                buf.clear();

                                if fix.at_boundary {
                                    // 단어 경계 교정: 앱에는 입력한 영문 N자가 그대로 있고(경계 키의
                                    // 공백은 억제돼 아직 없다) 조합은 남기지 않는다. N자를 지우고
                                    // 교정 단어 + 경계 키(공백)를 한 번에 확정한다 — 공백이 교정
                                    // 앞서 앱에 닿아 삭제에 휘말리지 않는다. 엔진은 영문 조합이
                                    // 없으므로 reset 후 카테고리·word 게이트만 재동기한다.
                                    let current_category = engine.input_category();
                                    engine.reset();
                                    engine.set_input_category(current_category);
                                    let desired = context_desired_word_mode(
                                        &config,
                                        &context_windows,
                                        context_id,
                                    );
                                    engine.set_word_mode(desired);
                                    preedit = Some(String::new());
                                    Some((
                                        fix.delete_chars,
                                        format!("{}{}", fix.commit_text, boundary_tail),
                                        String::new(),
                                    ))
                                } else if !fix.replay_keys.is_empty() {
                                    // 순방향: 엔진에 replay하여 preedit 상태 생성
                                    // 엔진 리셋 (조합 상태 초기화). InputEngine::new 재생성
                                    // (≈6.45MB 한자사전 재파싱) 대신 reset()+카테고리·word 재동기.
                                    // reset 은 accumulate_word 를 보존하므로(engine.rs) word
                                    // 게이트 desired 로 명시 재동기가 필수다.
                                    let current_category = engine.input_category();
                                    engine.reset();
                                    engine.set_input_category(current_category);
                                    let desired = context_desired_word_mode(
                                        &config,
                                        &context_windows,
                                        context_id,
                                    );
                                    engine.set_word_mode(desired);

                                    // Phase A2(순방향 word 라이브 조합 유지): word 모드
                                    // (fix.replace_composition==true)면 전체 단어를 하나의 라이브
                                    // 조합으로 재구성한다. fix.replay_keys 는 마지막 음절만 담으므로,
                                    // buf.clear() 전에 포착해 둔 all_keys(전체 키스트로크)를 재생하면
                                    // preedit_str()(=word_buffer+현재 음절)이 전체 한글 단어가 되어,
                                    // 프런트가 보유 영문 라이브 조합을 그 단어로 치환(조합 SetText)하고
                                    // committed=0 라이브 조합으로 계속 보유한다(이어치기). commit_text
                                    // 는 ""(전체가 단일 라이브 조합). 비-word 는 종전대로 마지막 음절만
                                    // replay 하여 바이트 동일. (Windows 미러: auto_typefix.rs:448-463)
                                    let (replay_commit, replay_preedit) = if fix.replace_composition
                                    {
                                        engine.set_word_mode(true);
                                        for (key, modifier) in &all_keys {
                                            engine.press_key(*key, *modifier, &config);
                                        }
                                        // replay 결과: preedit이 전체 한글 단어
                                        let full_word = engine.preedit_str().to_string();
                                        // replay에서 발생한 commit은 무시 (전체가 라이브 조합 preedit)
                                        engine.clear_commit();
                                        // 되돌리기는 화면에 실제로 만든 단어를 지운다. 재생이 시뮬레이터와
                                        // 다르게 조합할 수 있다(순아래 모음 끌어오기 등).
                                        if let Some(u) = undo_states.get_mut(&context_id) {
                                            u.corrected = full_word.clone();
                                        }
                                        (String::new(), full_word)
                                    } else {
                                        // reset 이 지운 "낱말 안 앞 글자 있음" 표시를 되살린다: 이미 문서에
                                        // 확정된 앞 음절(fix.commit_text)이 있으면 재생한 마지막 음절은
                                        // 낱말 첫 글자가 아니다(홀로 쌍초성 풀어쓰기 판정).
                                        if !fix.commit_text.is_empty() {
                                            engine.note_text_committed();
                                        }
                                        // replay 키(마지막 음절)를 엔진에 밀어넣기
                                        for (key, modifier) in &fix.replay_keys {
                                            engine.press_key(*key, *modifier, &config);
                                        }
                                        // replay 결과: preedit이 마지막 음절
                                        let last_syllable = engine.preedit_str().to_string();
                                        // replay에서 발생한 commit은 무시 (시그널의 commit_text에 이미 포함)
                                        engine.clear_commit();
                                        // 한자 단어 버퍼 시드(HANJA_WORD_SPEC §4.1): reset 으로 비워진
                                        // 최근 확정 음절 버퍼를 교정된 접두("대한민")로 채워, 곧바로
                                        // 한자키를 누르면 target 이 "대한민"+preedit"국" 이 되게 한다.
                                        // 반드시 replay·clear_commit **뒤** — replay 중 commit 델타가
                                        // 래퍼로 시드 위에 추가 push 되면 검증 없는 과다 삭제가 된다.
                                        engine.recent_clear();
                                        for c in fix.commit_text.chars() {
                                            engine.recent_push_char(c);
                                        }
                                        (fix.commit_text.clone(), last_syllable)
                                    };

                                    unim_log!(
                                        "ENGINE_WORKER",
                                        "[Engine Worker] AutoTypeFix replay(word={}): preedit={}자, commit_text={}자",
                                        fix.replace_composition,
                                        replay_preedit.chars().count(),
                                        replay_commit.chars().count()
                                    );

                                    // preedit은 시그널 경유로 프론트엔드가 처리
                                    // EngineResponse.preedit은 비워둠 (타이밍 문제 방지)
                                    preedit = Some(String::new());

                                    // delete_chars 는 그대로 fix.delete_chars(=입력한 영문 전체 길이).
                                    // 하류(:1146-1149)에서 순방향 공통으로 -1 되어 최종 시그널은
                                    // (delete_chars-1, commit, preedit)이 된다 — 트리거 키 commit 이
                                    // 억제되어 앱에 N-1 자만 확정되어 있기 때문. word/비-word 동일.
                                    Some((
                                        fix.delete_chars,
                                        replay_commit,
                                        replay_preedit,
                                    ))
                                } else {
                                    // 역방향: 엔진 리셋 (한글 조합 상태 제거).
                                    // InputEngine::new 재생성 대신 reset()+카테고리·word 재동기
                                    // (reset 은 accumulate_word 를 보존하므로 명시 재동기 필수).
                                    let current_category = engine.input_category();
                                    engine.reset();
                                    engine.set_input_category(current_category);
                                    let desired = context_desired_word_mode(
                                        &config,
                                        &context_windows,
                                        context_id,
                                    );
                                    engine.set_word_mode(desired);
                                    // reset 이 지운 "낱말 안 앞 글자 있음" 표시를 되살린다: 교정한 영문
                                    // 단어(fix.commit_text)가 공백 없이 문서에 확정된다.
                                    if !fix.commit_text.is_empty() {
                                        engine.note_text_committed();
                                    }

                                    // delete_chars = trigger 키 제외한 키스트로크의 eng_to_kor 글자 수.
                                    // trigger 키의 commit은 억제(final_commit=None)되고
                                    // preedit은 cleared(final_preedit=Some(""))되므로,
                                    // trigger 키가 만든 글자는 화면에 없다.
                                    // 따라서 trigger 전까지의 키스트로크만 시뮬하여 글자 수 산출.
                                    let ascii_before_trigger =
                                        &buf_ascii[..buf_ascii.len().saturating_sub(1)];
                                    let kor_sim = unim::typefix::KoreanSimulator::cached(&config)
                                        .convert(ascii_before_trigger);
                                    // trigger 키 제외 시뮬 결과에서 마지막 글자는 preedit(조합 중).
                                    // trigger 키의 ProcessKeyEvent 응답이 preedit을 clear하므로
                                    // 그 글자는 화면에서 사라짐 → 추가로 1개 차감.
                                    let real_delete =
                                        kor_sim.chars().count().saturating_sub(1) as u32;

                                    // P0 가드: word(라이브 조합) 모드면 확정문이 없으므로
                                    // 삭제를 0으로 강제한다. 그렇지 않으면 조합 이전의
                                    // 무관한 문서 텍스트가 삭제되어 데이터가 유실된다.
                                    // (fix.replace_composition == false 이면 real_delete 그대로)
                                    let effective_delete = effective_reverse_delete(
                                        fix.replace_composition,
                                        real_delete,
                                    );

                                    unim_log!(
                                        "ENGINE_WORKER",
                                        "[Engine Worker] 역방향 real_delete: ascii={}자, kor_sim={}자, real_delete={}, word_guard={}, effective_delete={}, layout={:?}",
                                        buf_ascii.chars().count(),
                                        kor_sim.chars().count(),
                                        real_delete,
                                        fix.replace_composition,
                                        effective_delete,
                                        config.engine.korean.layout
                                    );

                                    Some((effective_delete, fix.commit_text.clone(), String::new()))
                                }
                            } else {
                                // 교정 안 됨 → 사용자가 다른 알파벳 키를 계속 입력한 상황.
                                // 직전 교정에 대한 Ctrl+Z 되돌리기 여지는 사라졌으므로 undo 상태 폐기.
                                undo_states.remove(&context_id);
                                // 경계 키는 단어를 끝낸 것이므로 버퍼도 비운다(비알파벳 키와 동일).
                                if at_boundary {
                                    buf.clear();
                                }
                                None
                            }
                        } else {
                            // 비알파벳 키 → 버퍼 초기화.
                            // Backspace는 undo 상태를 남겨두고(추가 삭제 중일 수 있음),
                            // 그 외(Enter/Space/Tab 등)는 "되돌리기 맥락 종료"로 간주하여 폐기.
                            buf.clear();
                            if key != KeyCode::Backspace {
                                undo_states.remove(&context_id);
                            }
                            None
                        }
                    } else {
                        // 모드 변경 또는 팝업 활성 → 버퍼 초기화.
                        // 모드 변경 옵저버 처리는 이미 mode_changed 감지 블록에서 완료됨.
                        if mode_changed.is_some() || popup_action.is_some() {
                            keystroke_buffers.remove(&context_id);
                        }
                        None
                    };
                    // ATF 교정이 적용됐다 — 문서가 꼬리 밖에서 바뀌었으므로 상용구 꼬리를 비운다
                    // (교정 뒤 마지막 음절 replay 가 꼬리에 다시 쌓은 글도 포함).
                    if auto_typefix_result.is_some() {
                        engine.snippet_reset();
                    }

                    // 한자 단어 교체: 기존 교체 채널(`auto_typefix` → AutoTypefixApply)에
                    // 실어 보낸다. 아래 역방향 분기(`!fix_has_replay`)가 응답을 preedit ""·
                    // commit 없음으로 만들어 프런트가 조합 음절을 먼저 지운다(§2.6·§4.1).
                    // 대상③(커서 주변 단어)은 AutoTypefixApply 가 아니라 전용 시그널
                    // (`ReplaceSurroundingText`)로 내보낸다 — 응답은 preedit·commit 변경 없음
                    // (엔진이 consumed 를 돌려준다, I5).
                    let mut sw_repl: Option<crate::service::ReplaceSurrounding> = None;
                    let mut snippet_bytes: Option<u32> = None;
                    if hanja_repl.is_some() {
                        // 한자 단어 교체(대상①·③)는 문서를 꼬리 밖에서 바꾼다.
                        engine.snippet_reset();
                    }
                    if let Some(r) = hanja_repl {
                        if r.source == unim::input_engine::HanjaSource::SurroundingWord {
                            unim_log!(
                                "ENGINE_WORKER",
                                "[Engine Worker] 대상③ 교체: a={}, b={}, text={}자",
                                r.delete_chars,
                                r.delete_after_chars,
                                r.text.chars().count()
                            );
                            // 교체 검증용 스냅샷(발행 직전 surrounding — 메모리 전용, 로그 평문 없음).
                            let (st, sc, _) = engine.surrounding_text();
                            if let Some(line) = replace_verify.issue(
                                context_id,
                                context_frontends
                                    .get(&context_id)
                                    .map(String::as_str)
                                    .unwrap_or(""),
                                st,
                                sc,
                                r.delete_chars,
                                r.delete_after_chars,
                                &r.text,
                                Instant::now(),
                            ) {
                                unim_log!("ENGINE_WORKER", "{}", line);
                            }
                            sw_repl = Some(crate::service::ReplaceSurrounding {
                                delete_before: r.delete_chars,
                                delete_after: r.delete_after_chars,
                                commit_text: r.text,
                                expect_text: r.expect_text,
                            });
                        } else {
                            unim_log!(
                                "ENGINE_WORKER",
                                "[Engine Worker] 한자 단어 교체: delete={}, text={}자",
                                r.delete_chars,
                                r.text.chars().count()
                            );
                            auto_typefix_result = Some((r.delete_chars, r.text, String::new()));
                            fix_has_replay = false;
                        }
                    }
                    // 상용구 확장·되돌리기: 같은 교체 채널. `fix_has_replay=false` 라 아래 분기가
                    // 이 프레임의 확정(트리거 글자 포함)과 preedit 을 억제하고(`(Some(""), None)`),
                    // delete_chars 는 그대로 나간다(문서에 이미 있는 글자 수).
                    // 약어·내용은 로그에 남기지 않고 글자 수만 남긴다.
                    if let Some(r) = snip.as_ref() {
                        let wayland = is_wayland_context(&context_frontends, &context_windows, context_id);
                        let (frame, bytes) = snippet_frame(r, wayland);
                        unim_log!(
                            "ENGINE_WORKER",
                            "[Engine Worker] 상용구 {:?}: delete={}, insert={}자",
                            r.kind,
                            r.delete_chars,
                            r.insert.chars().count()
                        );
                        auto_typefix_result = Some(frame);
                        snippet_bytes = bytes;
                        fix_has_replay = false;
                    }
                    if pull_retract > 0 {
                        unim_log!(
                            "ENGINE_WORKER",
                            "[Engine Worker] 끌어오기 교체: delete={}, commit={}자, preedit={}자",
                            pull_retract,
                            commit.as_deref().map_or(0, |c| c.chars().count()),
                            engine.preedit_str().chars().count()
                        );
                        auto_typefix_result = Some((
                            pull_retract as u32,
                            commit.clone().unwrap_or_default(),
                            engine.preedit_str().to_string(),
                        ));
                        fix_has_replay = false;
                    }
                    // ATF 교정 프레임은 문서를 바꿨다 — 대상③ 신선도를 낡음으로(한자 교체는 엔진이
                    // 이미 표시했다).
                    if auto_typefix_result.is_some() && !hanja_replaced {
                        engine.mark_surrounding_stale();
                    }

                    // AutoTypeFix 트리거 시:
                    // 순방향 (영→한, replay_keys 있음): commit 억제 + delete_chars-1
                    //   영어 모드에서 현재 키 commit을 막아야 시그널이 깔끔하게 교체
                    // 역방향 (한→영, replay_keys 없음): commit/preedit 그대로 유지
                    //   한글 조합은 이미 화면에 있고, 시그널이 교체 처리
                    let (final_preedit, final_commit) =
                        if let Some(ref mut atf) = auto_typefix_result {
                            if !fix_has_replay {
                                // 역방향: commit/preedit 억제, delete_chars 유지
                                // 한글은 키:글자 비율이 1:1이 아니므로
                                // committed_chars + has_preedit이 정확한 화면 글자 수
                                (Some(String::new()), None)
                            } else {
                                // 순방향: commit 억제, delete_chars 1 감소
                                if atf.0 > 0 {
                                    atf.0 -= 1;
                                }
                                (Some(String::new()), None)
                            }
                        } else {
                            echo_preedit_if_untouched(
                                result.consumed,
                                preedit,
                                commit,
                                engine.preedit_str(),
                            )
                        };

                    let render_state = build_render_state(engine);
                    // chord 진행 중이면 idle flush 타이머 정보를 응답에 포함.
                    // service.rs 가 tokio::spawn 으로 타이머를 시작한다.
                    let chord_pending = engine.chord_pending_info();

                    // [비프 ①ProcessKey — mode_changed 최종 소비 지점] 사용자 토글과 ATF
                    // 자동 한/영 전환을 모두 이 지점에서 확정된 mode_changed 로 통지한다.
                    // (:1052 계산 직후가 아님 — ATF 자동 전환 블록이 mode_changed 를 mut
                    // 재설정하므로 최종 소비 지점 훅이어야 두 경로 모두 통지된다. Windows
                    // text_service.rs 의 트리거 무관 통지와 패리티.) 접근성 옵션(기본 false).
                    if config.engine.toggle_announce_beep {
                        if let Some(is_korean) = mode_changed {
                            crate::beep::announce_mode(is_korean);
                        }
                    }
                    // 상황 알림 mode_changed — 같은 최종 소비 지점. ATF 유발 전환은 게이트
                    // (`offer_batch`)가 교정 알림이 통과했을 때 제거한다(규칙 6).
                    if let Some(is_korean) = mode_changed {
                        notify_events.push(NotifyEvent::mode_changed(context_id, is_korean));
                    }

                    EngineResponse {
                        consumed: result.consumed,
                        preedit: final_preedit,
                        commit: final_commit,
                        mode_changed,
                        popup_action,
                        auto_typefix: auto_typefix_result,
                        auto_typefix_bytes: snippet_bytes,
                        snippet_replace: snippet_replaced,
                        render_state,
                        chord_pending,
                        // atf_config 불변 대여 종료 후 아래 블록에서 실측값으로 채운다.
                        atf_toggled: None,
                        atf_config_json: None,
                        replace_surrounding: sw_repl,
                        // 응답을 만드는 이 시점의 보류(ATF 재생이 press_key 를 다시 불렀으면 이미 취소됨).
                        deferred_hanja: engine.deferred_hanja_deadline(),
                    }
                } else {
                    EngineResponse {
                        consumed: false,
                        preedit: None,
                        commit: None,
                        mode_changed: None,
                        popup_action: None,
                        auto_typefix: None,
                        auto_typefix_bytes: None,
                        snippet_replace: false,
                        render_state: None,
                        chord_pending: None,
                        atf_toggled: None,
                        atf_config_json: None,
                        replace_surrounding: None,
                        deferred_hanja: None,
                    }
                };

                // ATF 토글 단축키 처리: config.auto_typefix 불변 대여(atf_config)가 위
                // 블록에서 끝난 뒤에만 반전할 수 있다(Risk 4). enabled 는 마스터 게이트,
                // forward/reverse 는 독립 플래그(현행 시멘틱 유지). 반전 결과를 응답에 실어
                // service.rs 가 config_changed 시그널로 GUI/확장에 통지한다.
                if let Some(kind) = atf_toggle_pending {
                    // ⚠️ persist 는 워커가 들고 있는 config 를 **통째로** 파일에 덮어쓴다.
                    // 마지막 리로드 이후(스로틀 때문에 최대 2초) GUI/CLI 의 SetConfig 가
                    // 파일을 고쳤다면 그 변경이 통째로 되돌아간다(lost update — 실측:
                    // `SetConfig korean_layout=ko_3bul390` 직후 2초 내 Shift+F8 → 파일이
                    // ko_2bulstd 로 복귀). 그래서 스로틀을 우회해 디스크 최신 상태를 먼저
                    // 읽고, 그 위에 토글 필드만 얹어 저장한다.
                    if config.reload_now() {
                        unim_log!(
                            "ENGINE_WORKER",
                            "[Engine Worker] ATF 토글 persist 직전 최신 설정 재로드 (덮어쓰기 유실 방지)"
                        );
                    }
                    let new_value = match kind {
                        AtfToggleKind::Enabled => {
                            config.engine.auto_typefix.enabled = !config.engine.auto_typefix.enabled;
                            config.engine.auto_typefix.enabled
                        }
                        AtfToggleKind::Forward => {
                            config.engine.auto_typefix.forward = !config.engine.auto_typefix.forward;
                            config.engine.auto_typefix.forward
                        }
                        AtfToggleKind::Reverse => {
                            config.engine.auto_typefix.reverse = !config.engine.auto_typefix.reverse;
                            config.engine.auto_typefix.reverse
                        }
                    };
                    // persist.
                    if let Err(e) = config.save_to_default_path() {
                        unim_log!(
                            "ENGINE_WORKER",
                            "[Engine Worker] ATF 토글 config 저장 실패: {:?}",
                            e
                        );
                    }
                    // mtime 스냅샷을 **무효화**해 다음 리로드가 반드시 파일을 다시 읽게 한다.
                    //
                    // 종전에는 여기서 `sync_last_modified()` 로 스냅샷을 방금 쓴 파일
                    // 시간에 맞춰 '자기 메아리 리로드' 를 없앴다. 그런데 그러면 위
                    // `reload_now()` 로 방금 주워 온 남의 변경(예: korean_layout)이
                    // 엔진에 적용되지 않은 채 스냅샷만 앞으로 밀려 **영영 반영되지 않는다**.
                    // 지금은 지문 게이트가 있어 자기 메아리는 무해하다 — ATF 필드만
                    // 달라졌으면 `korean_context_fingerprint` 가 그대로라 재구성이 돌지
                    // 않고(조합도 안 끊기고), 남의 변경이 섞여 있으면 정규 리로드 경로가
                    // 지연 재구성까지 포함해 제대로 처리한다. 저장 실패 시에도 스냅샷을
                    // 비워 두는 편이 안전하다(메모리와 파일이 어긋난 채 굳지 않는다).
                    config.last_modified = None;
                    unim_log!(
                        "ENGINE_WORKER",
                        "[Engine Worker] ATF 토글 단축키: {:?} → {}",
                        kind,
                        new_value
                    );
                    resp.atf_toggled = Some((kind, new_value));
                    notify_events.push(NotifyEvent::feature_toggled(context_id, kind, new_value));
                    // 전체 config JSON 동반 — service 가 config_changed_json 으로 방출해
                    // GNOME 확장(ConfigChangedJson 구독)까지 토글 피드백을 전달한다.
                    // 여기서 소유·persist 한 config 를 직렬화하므로 stale 위험이 없다.
                    resp.atf_config_json = serde_json::to_string(&config).ok();

                    // [ATF 토글 비프] 켜짐(높은 음 2번)/꺼짐(낮은 음 1번)을 청각으로 통지한다(접근성).
                    if config.engine.toggle_announce_beep {
                        crate::beep::announce_atf_toggle(new_value);
                    }
                }

                // AutoTypeFix 모드 전환 시 Global 동기화 (contexts borrow 해제 후)
                if resp.auto_typefix.is_some()
                    && !hanja_replaced
                    && !snippet_replaced
                    && config.engine.mode_sharing == unim::config::ModeSharingMode::Global
                {
                    let new_mode = config.engine.default_category;
                    // 상태 파일은 위 ATF 모드 전환 블록의 자기 컨텍스트 set_input_category 가 이미 썼다(`sync_input_category` 문서 참조).
                    for (&cid, eng) in contexts.iter_mut() {
                        if cid != context_id {
                            eng.sync_input_category(new_mode);
                        }
                    }
                }

                let _ = response.send(resp);

                // 상황 알림: 응답을 먼저 돌려준 뒤 이 요청의 이벤트를 1회 심사·발송한다.
                // (try_send 라 키 경로를 막지 않는다 — 가득 차면 폐기.)
                if !notify_events.is_empty() {
                    let purpose = contexts
                        .get(&context_id)
                        .map(|e| e.content_purpose())
                        .unwrap_or_default();
                    notify.dispatch(notify_events, purpose, &config);
                }

                // Global 모드에서 한/영 토글 발생 시 다른 활성 context 들에도 동일
                // 모드 즉시 적용 — 같은 앱 안 여러 윈도우 / 다른 앱 무관하게 모드
                // 일관성 보장 (Global 정책의 의도). 위 engine 빌림이 종료된 후 처리.
                if let Some(new_mode) = global_mode_propagate {
                    // 상태 파일은 토글한 자기 컨텍스트가 이미 썼다(`sync_input_category` 문서 참조).
                    for (cid, eng) in contexts.iter_mut() {
                        if *cid != context_id {
                            eng.sync_input_category(new_mode);
                        }
                    }
                }
            }

            EngineRequest::FocusIn {
                context_id,
                window_id,
                response,
            } => {
                if let Some(line) = replace_verify.cancel(context_id) {
                    unim_log!("ENGINE_WORKER", "{}", line);
                }
                // 이미 파괴된 컨텍스트에 늦게 온 FocusIn: 포커스 기록을 바꾸지 않는다 — 남은 id 는
                // 지울 사람이 없고, 마지막 포커스를 죽은 id 로 덮으면 글로벌 TypeFix 등이 멈춘다.
                if !contexts.contains_key(&context_id) {
                    unim_log!(
                        "ENGINE_WORKER",
                        "[FocusIn] 없는 컨텍스트 {} — 무시",
                        context_id
                    );
                    let _ = response.send(false);
                    continue;
                }
                // 마지막 포커스된 컨텍스트 추적 (글로벌 TypeFix용)
                let refocus = last_focused_context_id == Some(context_id);
                let prev_focus = last_focused_context_id
                    .filter(|p| *p != context_id)
                    .and_then(|p| contexts.get(&p).map(|e| (p, e.content_purpose())));
                last_focused_context_id = Some(context_id);
                focused_now.insert(context_id);
                voice_interrupt_on_focus_in(context_id, &window_id);

                let is_korean = handle_focus_in(
                    &mut contexts,
                    &mut app_modes,
                    &mut context_windows,
                    &mut keystroke_buffers,
                    &mut undo_states,
                    &mut recent_corrections,
                    &config,
                    context_id,
                    &window_id,
                );
                // 다른 컨텍스트에서 옮겨 왔으면 비밀번호 진입/이탈 알림(같은 컨텍스트 재포커스는 전이 없음)
                if !refocus {
                    if let Some(new_purpose) =
                        contexts.get(&context_id).map(|e| e.content_purpose())
                    {
                        notify.on_focus_change(&config, prev_focus, context_id, new_purpose);
                    }
                }
                unim_log!(
                    "ENGINE_WORKER",
                    "[Engine Worker] FocusIn: context_id={}, window_id={}, is_korean={}",
                    context_id,
                    window_id,
                    is_korean
                );
                let _ = response.send(is_korean);
            }

            EngineRequest::FocusOut {
                context_id,
                response,
            } => {
                if let Some(line) = replace_verify.cancel(context_id) {
                    unim_log!("ENGINE_WORKER", "{}", line);
                }
                // AutoTypeFix: 포커스 아웃 시 word_buffer, undo 상태, 재트리거 기록 초기화
                keystroke_buffers.remove(&context_id);
                undo_states.remove(&context_id);
                recent_corrections.remove(&context_id);
                // 실제로 포커스를 가졌던 컨텍스트의 이탈만 멈춤 후보다(짧은 유예 안에 같은 컨텍스트로
                // FocusIn 이 돌아오면 취소 — 창 재activate).
                if focused_now.remove(&context_id) {
                    let win = context_windows.get(&context_id).map(String::as_str).unwrap_or("");
                    voice_interrupt_on_focus_out(&config, context_id, win);
                }
                // 알림 규칙 2(컨텍스트당 1회) 리셋 — 규칙 4(비밀번호 칸 기록)는 건드리지 않는다.
                notify.gate.on_focus_out(context_id);

                // PerApp / Context-local 모드이면 엔진 초기화 후에도 이전 모드를 유지.
                // Global 모드에서는 전역 default_category가 다시 적용되도록 preserve=false.
                let preserve_mode =
                    config.engine.mode_sharing != unim::config::ModeSharingMode::Global;
                // 재생성 후 재적용할 word 게이트 (engine 빌림 전에 산출 — 이중 빌림 회피).
                let desired_word =
                    context_desired_word_mode(&config, &context_windows, context_id);
                let window_id = context_windows
                    .get(&context_id)
                    .map(String::as_str)
                    .unwrap_or("");
                let commit = contexts.get_mut(&context_id).and_then(|engine| {
                    reset_engine_and_capture_commit(
                        engine,
                        &config,
                        preserve_mode,
                        desired_word,
                        window_id,
                    )
                });
                unim_log!(
                    "ENGINE_WORKER",
                    "[Engine Worker] FocusOut: context_id={}, commit={}자",
                    context_id,
                    commit.as_ref().map_or(0, |c| c.chars().count())
                );
                let _ = response.send(commit);
            }

            EngineRequest::Reset {
                context_id,
                response,
            } => {
                // Reset은 사용자가 명시적으로 요청한 리셋 — 현재 입력 모드는 항상 유지.
                // 재생성 후 word 게이트 재적용(마우스 클릭 유발 GTK im reset 등에서 터미널/XIM/
                // 모아치기 강등이 무력화되지 않도록 — engine 빌림 전에 desired 산출).
                let desired_word =
                    context_desired_word_mode(&config, &context_windows, context_id);
                let window_id = context_windows
                    .get(&context_id)
                    .map(String::as_str)
                    .unwrap_or("");
                let commit = contexts.get_mut(&context_id).and_then(|engine| {
                    reset_engine_and_capture_commit(engine, &config, true, desired_word, window_id)
                });
                let _ = response.send(commit);
            }

            EngineRequest::PrepareExternalCommit {
                context_id,
                response,
            } => {
                // 대상: 서비스가 기억한 last_active 가 지금 포커스 중이면 그것, 아니면 마지막으로
                // FocusIn 한 컨텍스트(아직 포커스 중일 때만). GTK4 는 포커스 없는 입력칸도
                // set_cursor_location → ReportCursorRect 를 보내 last_active 를 덮어쓴다(L3 실측).
                // 대체 대상은 네이티브 컨텍스트(NoteFrontend 를 보낸 것)만 — 경로를
                // `INPUT_CONTEXT_PATH_PREFIX` 로 다시 만들기 때문이다(IBus 호환 경로는 다르다).
                let context_id = if focused_now.contains(&context_id) {
                    context_id
                } else {
                    last_focused_context_id
                        .filter(|id| focused_now.contains(id) && context_frontends.contains_key(id))
                        .unwrap_or(context_id)
                };
                let desired_word =
                    context_desired_word_mode(&config, &context_windows, context_id);
                let window_id = context_windows
                    .get(&context_id)
                    .map(String::as_str)
                    .unwrap_or("");
                let prep = match contexts.get_mut(&context_id) {
                    None => ExternalCommitPrep::NoContext,
                    Some(_) if !focused_now.contains(&context_id) => ExternalCommitPrep::NotFocused,
                    Some(engine) if external_commit_blocked(engine.content_purpose()) => {
                        ExternalCommitPrep::Blocked
                    }
                    // Reset 과 같은 flush — 현재 입력 모드 유지, word 게이트 재적용.
                    Some(engine) => {
                        let before_cursor = engine.char_before_cursor();
                        let flushed = reset_engine_and_capture_commit(
                            engine,
                            &config,
                            true,
                            desired_word,
                            window_id,
                        );
                        // 받아쓴 글이 문서에 들어간다 — surrounding 낡음 표시(대상③ 신선도).
                        engine.note_surrounding_commit();
                        // 글이 비어 있으면 서비스가 이 요청을 보내지 않는다(`commit_external_text`).
                        // 위 flush(엔진 재생성)가 내린 "낱말 안 앞 글자 있음" 표시를 되살린다.
                        engine.note_text_committed();
                        let before = flushed.as_deref().and_then(|f| f.chars().last()).or(before_cursor);
                        ExternalCommitPrep::Ready { context_id, flushed, before }
                    }
                };
                if matches!(prep, ExternalCommitPrep::Ready { .. }) {
                    // 음성 앞의 타이핑이 남긴 ATF 상태를 버린다 — 이어 친 글자의 교정이나
                    // Ctrl+Z 되돌리기가 받아쓴 글을 건너 지우지 않게(SetContentType 비번 진입 선례).
                    keystroke_buffers.remove(&context_id);
                    undo_states.remove(&context_id);
                    recent_corrections.remove(&context_id);
                }
                let _ = response.send(prep);
            }

            EngineRequest::SetGlobalMode { is_korean } => {
                let category = if is_korean {
                    unim::config::InputCategory::Korean
                } else {
                    unim::config::InputCategory::English
                };

                // config의 기본 카테고리는 항상 업데이트 (새 컨텍스트 생성/리셋 시 적용)
                config.engine.default_category = category;

                // Global 모드에서만 모든 컨텍스트의 입력 카테고리 변경
                if config.engine.mode_sharing == unim::config::ModeSharingMode::Global {
                    // 상태 파일은 컨텍스트마다가 아니라 한 번만 쓴다(`sync_input_category` 문서 참조).
                    let mut changed = false;
                    for engine in contexts.values_mut() {
                        changed |= engine.sync_input_category(category);
                    }
                    if changed {
                        let _ = unim::status::set_status(if is_korean {
                            unim::status::InputCategory::Korean
                        } else {
                            unim::status::InputCategory::English
                        });
                    }
                    unim_log!(
                        "ENGINE_WORKER",
                        "[Engine Worker] 전역 모드 변경: {:?}",
                        category
                    );
                    // [비프 ②SetGlobalMode — Global 분기] 라이브 컨텍스트가 실제로 전환되는
                    // 경로다(GNOME 확장 트레이 토글 indicator.js·unim-indicator 가 실사용).
                    // 접근성 옵션(기본 false).
                    if config.engine.toggle_announce_beep {
                        crate::beep::announce_mode(is_korean);
                    }
                    // 상황 알림 mode_changed: 응답 채널·context_id 가 없는 단방향 요청이라
                    // `context_id=0`(전역 표지)으로 만들되, 게이트(규칙 1·5)를 거친다.
                    notify.dispatch(
                        vec![NotifyEvent::mode_changed(0, is_korean)],
                        ContentPurpose::Normal,
                        &config,
                    );
                } else {
                    // [비프 ②SetGlobalMode — PerApp 분기 무음] PerApp 에서는 default_category
                    // 만 갱신되고 현재 포커스 컨텍스트의 입력 모드는 불변이다. 여기서 비프를
                    // 울리면 "현재 창의 모드가 바뀌었다"는 잘못된 신호를 주므로(상태 오보 방지)
                    // 의도적으로 무음으로 둔다.
                    unim_log!(
                        "ENGINE_WORKER",
                        "[Engine Worker] PerApp 모드 - 전역 동기화 생략"
                    );
                }
            }

            // =========================================
            // 한자 변환 요청 처리
            // =========================================
            EngineRequest::GetHanjaCandidates {
                context_id,
                response,
            } => {
                // 활성 영문 키맵의 top_row를 응답에 포함시켜 frontend의 9x9 컬럼 헤더가
                // 키맵 변경에 동기화되도록 한다 (특수문자 응답과 동일 source).
                let top_row =
                    unim::config::english_layout_top_row_labels(&config.engine.english.layout)
                        .to_string();
                let (resp, closed_popup) = if let Some(engine) = contexts.get_mut(&context_id) {
                    // 먼저 한자 변환을 시작하여 후보를 생성
                    let closed = start_hanja_pull(engine);
                    // Pull 방식 요청이므로 Push용 popup_pending_action 소비하여 제거
                    // (이후 ProcessKeyEvent에서 stale 시그널이 발행되지 않도록)
                    engine.take_popup_action();

                    let render_state = build_render_state(engine);
                    (
                        crate::service::HanjaCandidateResponse {
                            target: engine.get_hanja_target().to_string(),
                            candidates: engine.get_hanja_candidates(),
                            top_row,
                            render_state,
                        },
                        closed,
                    )
                } else {
                    (
                        crate::service::HanjaCandidateResponse {
                            target: String::new(),
                            candidates: Vec::new(),
                            top_row,
                            render_state: None,
                        },
                        false,
                    )
                };
                let _ = response.send((resp, closed_popup));
            }

            EngineRequest::SelectHanja {
                context_id,
                index,
                response,
            } => {
                // popup-owner 라우팅 (ToggleHanjaBookmark 와 동일 사유 — 마우스 클릭이
                // GNOME extension 자체 context 로 들어와도 popup 은 GTK4_IM 등 다른
                // context 에 살아있을 수 있다).
                let target_id = resolve_popup_owner(&contexts, context_id);
                let outcome = if let Some(engine) = contexts.get_mut(&target_id) {
                    let (outcome, replaced) = select_hanja_outcome(engine, index);
                    // 팝업 선택은 확정 글이 꼬리 밖으로 문서에 들어간다 — 상용구 꼬리를 비운다
                    // (선택이 실제로 일어났을 때만: 한자 모드가 아닌데 온 요청이 꼬리를 지우지 않게).
                    if !matches!(outcome, crate::service::SelectHanjaOutcome::None) {
                        engine.snippet_reset();
                    }
                    // 대상③ 마우스 확정 — 교체 검증 스냅샷(시그널은 popup-owner path 로 나간다).
                    if let crate::service::SelectHanjaOutcome::ReplaceSurrounding(rs) = &outcome {
                        let (st, sc, _) = engine.surrounding_text();
                        if let Some(line) = replace_verify.issue(
                            target_id,
                            context_frontends
                                .get(&target_id)
                                .map(String::as_str)
                                .unwrap_or(""),
                            st,
                            sc,
                            rs.delete_before,
                            rs.delete_after,
                            &rs.commit_text,
                            Instant::now(),
                        ) {
                            unim_log!("ENGINE_WORKER", "{}", line);
                        }
                    }
                    if replaced {
                        // 교체 채널 확정 후 ATF 키스트로크 버퍼는 문서와 어긋나므로 폐기(§4.1).
                        keystroke_buffers.remove(&target_id);
                    }
                    outcome
                } else {
                    crate::service::SelectHanjaOutcome::None
                };
                let _ = response.send(outcome);
            }

            EngineRequest::CancelHanja {
                context_id,
                response,
            } => {
                let target_id = resolve_popup_owner(&contexts, context_id);
                let target = match contexts.get_mut(&target_id) {
                    // cancel 전에 팝업 진입 당시 preedit 전체를 저장해 즉시 커밋할 수 있도록
                    // 반환한다(단어 모드·다음절 preedit 포함 — 종전 `get_hanja_target()` 은
                    // 앞 preedit 을 흘렸다). 대상②(선택 영역)는 "" — 커밋 없이 팝업만 닫는다.
                    // 한자 모드였으면 빈 문자열이라도 Some 으로 돌려 HidePopup 을 보장한다.
                    Some(engine) => {
                        let target = cancel_hanja_if_active(engine);
                        if target.is_some() {
                            engine.snippet_reset(); // 취소가 돌려주는 글이 꼬리 밖으로 문서에 들어간다
                        }
                        target
                    }
                    None => None,
                };
                let _ = response.send(target);
            }

            EngineRequest::GetHanjaBookmarkStates {
                context_id,
                response,
            } => {
                let target_id = resolve_popup_owner(&contexts, context_id);
                let states = contexts
                    .get(&target_id)
                    .map(|engine| engine.hanja_bookmark_states())
                    .unwrap_or_default();
                let _ = response.send(states);
            }

            EngineRequest::ToggleHanjaBookmark {
                context_id,
                index,
                response,
            } => {
                // popup-owner 로 라우팅: 호출 context (예: GNOME extension 자체 context)
                // 에 popup 이 없을 수 있다. 그 경우 popup_state 가 활성인 다른 context 로
                // fallback 한다. 구독은 모든 context의 시그널을 글로벌로 받는데,
                // RPC 만 호출 context 로 가는 비대칭을 보정.
                let target_id = resolve_popup_owner(&contexts, context_id);
                let result = if let Some(engine) = contexts.get_mut(&target_id) {
                    let toggled = engine.toggle_hanja_bookmark(index);
                    // 토글이 자체 emit한 PopupAction(HanjaCandidatesReordered)을
                    // 함께 빼내 RPC 호출자가 시그널로 발행하도록 한다.
                    let action = engine.take_popup_action();
                    let render = build_render_state(engine);
                    toggled.map(|(idx, b, _was)| (idx, b, action, render))
                } else {
                    None
                };
                let _ = response.send(result);
            }

            EngineRequest::PopupChangePage {
                context_id,
                direction,
                response,
            } => {
                // popup-owner 로 라우팅 (ToggleHanjaBookmark 와 동일 사유).
                let target_id = resolve_popup_owner(&contexts, context_id);
                let payload: Option<PopupRenderPayload> =
                    if let Some(engine) = contexts.get_mut(&target_id) {
                        // direction <= 0: Prev, > 0: Next.
                        let dir = if direction <= 0 {
                            PageDirection::Prev
                        } else {
                            PageDirection::Next
                        };
                        let changed = engine.popup_change_page(dir).is_some();
                        // popup_change_page 가 PageJump 액션을 pending 에 넣어둠 — 여기서 비워준다
                        // (시그널로는 PopupNavigate 만 발행하므로 PageJump 는 폐기).
                        let _ = engine.take_popup_action();
                        if changed {
                            build_render_state(engine)
                        } else {
                            None
                        }
                    } else {
                        None
                    };
                let _ = response.send(payload);
            }

            EngineRequest::TogglePopupExpand {
                context_id,
                response,
            } => {
                // popup-owner 로 라우팅 (PopupChangePage 와 동일 사유).
                // GNOME extension·gui-gtk 에서 마우스로 ⊞/⊟ 아이콘 클릭 시 호출 —
                // popup_state 가 Hanja 면 toggle_hanja_expanded() 적용 후 갱신된
                // view_model 을 반환.
                let target_id = resolve_popup_owner(&contexts, context_id);
                let payload: Option<PopupRenderPayload> =
                    if let Some(engine) = contexts.get_mut(&target_id) {
                        let toggled = if let Some(state) = engine.popup_state_mut() {
                            if state.kind() == unim::popup::PopupKind::Hanja {
                                state.toggle_hanja_expanded();
                                true
                            } else {
                                false
                            }
                        } else {
                            false
                        };
                        if toggled {
                            build_render_state(engine)
                        } else {
                            None
                        }
                    } else {
                        None
                    };
                let _ = response.send(payload);
            }

            EngineRequest::CancelEmojiPopup {
                context_id,
                committed,
                response,
            } => {
                // popup-owner 로 라우팅 — popup_state 가 살아있는 context 를 찾아
                // cancel_emoji_popup() 호출. 키보드 엔터 경로 (popup_dispatch 의
                // commit_at_index) 와 동일한 cleanup 을 마우스 클릭 commit 에서도
                // 보장 — popup_state 잔재 race 차단.
                let target_id = resolve_popup_owner(&contexts, context_id);
                let cleaned = if let Some(engine) = contexts.get_mut(&target_id) {
                    if engine.popup_state().is_some() {
                        engine.cancel_emoji_popup();
                        if committed {
                            engine.note_surrounding_commit(); // 이모지가 문서에 들어갔다
                            engine.note_text_committed(); // 낱말 안 앞 글자
                        }
                        Some(target_id)
                    } else {
                        None
                    }
                } else {
                    None
                };
                let _ = response.send(cleaned);
            }

            // =========================================
            // 특수문자 변환 요청 처리
            // =========================================
            EngineRequest::GetSpecialCharCandidates {
                context_id,
                response,
            } => {
                let top_row =
                    unim::config::english_layout_top_row_labels(&config.engine.english.layout)
                        .to_string();
                let resp = if let Some(engine) = contexts.get_mut(&context_id) {
                    // start_hanja_conversion이 이미 특수문자 fallback을 처리하므로
                    // 엔진의 특수문자 모드 상태를 확인
                    if engine.is_special_char_mode() {
                        let render_state = build_render_state(engine);
                        crate::service::SpecialCharResponse {
                            target: engine.get_special_char_target().to_string(),
                            characters: engine
                                .get_special_char_candidates()
                                .iter()
                                .map(|c| c.to_string())
                                .collect(),
                            top_row,
                            render_state,
                        }
                    } else {
                        crate::service::SpecialCharResponse {
                            target: String::new(),
                            characters: Vec::new(),
                            top_row,
                            render_state: None,
                        }
                    }
                } else {
                    crate::service::SpecialCharResponse {
                        target: String::new(),
                        characters: Vec::new(),
                        top_row,
                        render_state: None,
                    }
                };
                let _ = response.send(resp);
            }

            EngineRequest::SelectSpecialChar {
                context_id,
                index,
                response,
            } => {
                let target_id = resolve_popup_owner(&contexts, context_id);
                let result = if let Some(engine) = contexts.get_mut(&target_id) {
                    let picked = engine.select_special_char(index).map(|c| c.to_string());
                    if picked.is_some() {
                        engine.snippet_reset(); // 선택한 글이 꼬리 밖으로 문서에 들어간다
                    }
                    picked
                } else {
                    None
                };
                let _ = response.send(result);
            }

            EngineRequest::CancelSpecialChar {
                context_id,
                response,
            } => {
                let target_id = resolve_popup_owner(&contexts, context_id);
                let target = if let Some(engine) = contexts
                    .get_mut(&target_id)
                    // 특수문자 모드가 아닐 때는 아무것도 건드리지 않는다. `cancel_special_char` 는
                    // 조합 중 글자까지 지우므로, 포커스 이탈마다 이 요청을 먼저 보내는 Wayland
                    // 프런트엔드에서는 바로 뒤 FocusOut 이 확정할 글자가 사라졌다.
                    .filter(|e| e.is_special_char_mode())
                {
                    // cancel 전에 special_char_target(원래 초성)을 저장하여 즉시 커밋할 수 있도록 반환
                    let t = engine.get_special_char_target().to_string();
                    let result = if !t.is_empty() { Some(t) } else { None };
                    engine.cancel_special_char();
                    engine.snippet_reset(); // 되돌려 주는 글이 꼬리 밖으로 문서에 들어간다
                    if result.is_some() {
                        engine.note_text_committed(); // 원문 재커밋 — 낱말 안 앞 글자
                    }
                    result
                } else {
                    None
                };
                let _ = response.send(target);
            }

            EngineRequest::ReportCursorRect { .. } => {
                // 커서 위치는 service.rs의 InputContextHandler에서 직접 처리
                // 엔진 워커는 무시
            }

            EngineRequest::SetContentType {
                context_id,
                purpose,
            } => {
                let prev = contexts.get(&context_id).map(|e| e.content_purpose());
                apply_content_type(
                    &mut contexts,
                    &mut keystroke_buffers,
                    &mut undo_states,
                    &mut recent_corrections,
                    context_id,
                    purpose,
                );
                let new = contexts.get(&context_id).map(|e| e.content_purpose());
                if last_focused_context_id == Some(context_id) {
                    notify.on_content_type(&config, context_id, prev, new);
                } else {
                    notify.on_content_type_unfocused(context_id, prev, new);
                }
            }

            EngineRequest::SetContentTypeWithReply {
                context_id,
                purpose,
                response,
            } => {
                let prev = contexts.get(&context_id).map(|e| e.content_purpose());
                let popup_closed = apply_content_type(
                    &mut contexts,
                    &mut keystroke_buffers,
                    &mut undo_states,
                    &mut recent_corrections,
                    context_id,
                    purpose,
                );
                let _ = response.send(popup_closed);
                let new = contexts.get(&context_id).map(|e| e.content_purpose());
                if last_focused_context_id == Some(context_id) {
                    notify.on_content_type(&config, context_id, prev, new);
                } else {
                    notify.on_content_type_unfocused(context_id, prev, new);
                }
            }

            EngineRequest::NoteFrontend { context_id, name } => {
                if let Some(engine) = contexts.get_mut(&context_id) {
                    // IBus 호환 컨텍스트는 생성 시 "ibus" 로 확정 — 덮어쓰지 않는다.
                    if engine.client_tag() != "ibus" {
                        engine.set_client_tag(client_tag_from_frontend(&name));
                    }
                }
                context_frontends.insert(context_id, name);
            }

            EngineRequest::SetIbusSurroundingCap { context_id, capable } => {
                let wid = context_windows.get(&context_id).cloned().unwrap_or_default();
                if wid.starts_with("ibus-") {
                    set_ibus_surrounding_context(context_id, capable);
                    if let Some(engine) = contexts.get_mut(&context_id) {
                        apply_snippet_host(engine, &config, &wid);
                    }
                }
            }

            EngineRequest::SetClientCapabilities { context_id, caps } => {
                if let Some(engine) = contexts.get_mut(&context_id) {
                    engine.set_surrounding_word_caps(caps);
                }
                unim_log!(
                    "ENGINE_WORKER",
                    "[Engine Worker] SetClientCapabilities: context_id={}, caps=0x{:x}",
                    context_id,
                    caps
                );
            }

            EngineRequest::SurroundingHint {
                context_id,
                kind,
                keyval,
                state,
            } => {
                // 로그는 엔진이 남긴다(키 이름만, 글자 평문 금지).
                if let Some(engine) = contexts.get_mut(&context_id) {
                    engine.set_now_ms(mono_ms());
                    engine.set_voice_active(crate::voice_client::is_active());
                    engine.surrounding_hint(kind, keyval, state);
                    // 프런트가 우회시킨 키(GNOME 의 Ctrl/Alt/Super 조합)·마우스 눌림 = 음성 멈춤.
                    if engine.take_voice_interrupt() {
                        unim_log!("ENGINE_WORKER", "[Engine Worker] 음성 입력 중 우회 키·마우스 힌트 → Voice.Cancel");
                        crate::voice_client::note_stop_requested();
                        crate::voice_client::call_detached_if_running("Cancel");
                    }
                    // GNOME 확장은 필드 포커스 아웃에 FocusOut 을 보내지만, 같은 창 안의
                    // 필드 포커스 인에는 FocusIn 대신 이 FIELD_FOCUS 힌트만 보낸다(창 FocusIn 은
                    // 창이 바뀔 때만). 여기서 다시 포커스로 표시하지 않으면 셸 패널·다른 칸을
                    // 다녀온 뒤 음성 입력 같은 외부 확정이 "포커스 빠짐"으로 거부된다.
                    if kind == unim::input_engine::SURROUNDING_HINT_FIELD_FOCUS {
                        focused_now.insert(context_id);
                        last_focused_context_id = Some(context_id);
                    }
                }
            }

            EngineRequest::SetSurroundingText {
                context_id,
                text,
                cursor_pos,
                anchor_pos,
            } => {
                apply_surrounding_text(
                    &mut contexts,
                    &mut replace_verify,
                    context_id,
                    text,
                    cursor_pos,
                    anchor_pos,
                );
            }

            // 판정 보류 중인 컨텍스트의 F2 — 반영 직후 재판정한다(R9). 서비스는 보류가 있다고 아는
            // 컨텍스트에서만 이 변형을 쓴다(그 밖에는 응답 없는 `SetSurroundingText`).
            EngineRequest::SetSurroundingTextDeferred {
                context_id,
                text,
                cursor_pos,
                anchor_pos,
                response,
            } => {
                apply_surrounding_text(
                    &mut contexts,
                    &mut replace_verify,
                    context_id,
                    text,
                    cursor_pos,
                    anchor_pos,
                );
                let outcome = contexts
                    .get_mut(&context_id)
                    .map_or(DeferOutcome::Idle, |e| defer_poll(e, DeferTrigger::Report));
                let _ = response.send(outcome);
            }

            // 서비스 타이머가 보류 기한에 깨웠다(R9).
            EngineRequest::DeferDue {
                context_id,
                response,
            } => {
                let outcome = contexts.get_mut(&context_id).map_or(DeferOutcome::Idle, defer_due);
                let _ = response.send(outcome);
            }

            EngineRequest::GlobalTypeFix {
                direction,
                response,
            } => {
                let result = if let Some(ctx_id) = last_focused_context_id {
                    if let Some(engine) = contexts.get_mut(&ctx_id) {
                        unim_log!(
                            "ENGINE_WORKER",
                            "[Engine Worker] GlobalTypeFix: context_id={}, direction={}",
                            ctx_id,
                            direction
                        );
                        let r = engine.typefix_convert(direction);
                        if r.is_some() {
                            engine.mark_surrounding_stale(); // 교정이 문서를 바꿨다
                            engine.snippet_reset(); // 꼬리 밖에서 문서가 바뀌었다
                        }
                        r
                    } else {
                        None
                    }
                } else {
                    unim_log!(
                        "ENGINE_WORKER",
                        "[Engine Worker] GlobalTypeFix: 포커스된 컨텍스트 없음"
                    );
                    None
                };
                let _ = response.send(result);
            }

            EngineRequest::SmartBackspace {
                context_id,
                response,
            } => {
                let result = if let Some(engine) = contexts.get_mut(&context_id) {
                    let r = engine.smart_backspace();
                    if r.is_some() {
                        engine.snippet_reset(); // 확정된 글을 지웠다 — 꼬리와 어긋난다
                    }
                    r
                } else {
                    None
                };
                let _ = response.send(result);
            }

            EngineRequest::UserDictAdd {
                word,
                note,
                response,
            } => {
                let note_opt = if note.trim().is_empty() {
                    None
                } else {
                    Some(note)
                };
                let ok = user_dict.add(&word, note_opt);
                if ok {
                    if let Err(e) = user_dict.save_to_default_path() {
                        unim_log!(
                            "ENGINE_WORKER",
                            "[Engine Worker] user-dict 저장 실패: {}",
                            e
                        );
                    } else {
                        unim_log!(
                            "ENGINE_WORKER",
                            "[Engine Worker] user-dict 추가: {}자 (총 {}개)",
                            word.chars().count(),
                            user_dict.len()
                        );
                    }
                }
                let _ = response.send(ok);
            }

            EngineRequest::UserDictRemove { word, response } => {
                let ok = user_dict.remove_by_word(&word);
                if ok {
                    if let Err(e) = user_dict.save_to_default_path() {
                        unim_log!(
                            "ENGINE_WORKER",
                            "[Engine Worker] user-dict 저장 실패: {}",
                            e
                        );
                    } else {
                        unim_log!(
                            "ENGINE_WORKER",
                            "[Engine Worker] user-dict 제거: {}자 (총 {}개)",
                            word.chars().count(),
                            user_dict.len()
                        );
                    }
                }
                let _ = response.send(ok);
            }

            EngineRequest::UserDictList { response } => {
                let list: Vec<(String, String, u64)> = user_dict
                    .reverse_words
                    .iter()
                    .map(|e| {
                        (
                            e.word.clone(),
                            e.note.clone().unwrap_or_default(),
                            e.added_at,
                        )
                    })
                    .collect();
                let _ = response.send(list);
            }

            EngineRequest::UserDictUpdate {
                index,
                word,
                note,
                response,
            } => {
                let note_opt = if note.trim().is_empty() {
                    None
                } else {
                    Some(note)
                };
                let ok = user_dict.update_at(index as usize, &word, note_opt);
                if ok {
                    if let Err(e) = user_dict.save_to_default_path() {
                        unim_log!(
                            "ENGINE_WORKER",
                            "[Engine Worker] user-dict 저장 실패: {}",
                            e
                        );
                    }
                }
                let _ = response.send(ok);
            }

            EngineRequest::RegisterUserDictFromSelection { response } => {
                // 마지막 포커스된 컨텍스트의 surrounding text에서 선택 영역을 추출하여
                // 사용자 사전에 등록한다. TypeFix와 동일한 패턴.
                let word = if let Some(ctx_id) = last_focused_context_id {
                    if let Some(engine) = contexts.get(&ctx_id) {
                        let (text, cursor, anchor) = engine.surrounding_text();
                        let (text_owned, cursor, anchor) =
                            (text.to_string(), cursor as usize, anchor as usize);
                        let chars: Vec<char> = text_owned.chars().collect();
                        // 보고된 위치가 글자 수를 넘으면(단위 불일치·악의적 호출) 등록하지 않는다.
                        // 예전 코드는 end 만 잘라 chars[start..end] 가 panic(=abort)해 데몬이 죽었다.
                        // 자르지 않고 거부하는 것은 selection_span 과 같은 규칙(HANJA_WORD_SPEC §2.4.1).
                        if !text_owned.is_empty()
                            && cursor != anchor
                            && cursor.max(anchor) <= chars.len()
                        {
                            let start = cursor.min(anchor);
                            let end = cursor.max(anchor);
                            let selection: String = chars[start..end].iter().collect();
                            // 한글이면 영문으로 변환, 이미 알파벳이면 그대로
                            let candidate = if selection.chars().all(|c| c.is_ascii_alphabetic()) {
                                selection.clone()
                            } else {
                                unim::typefix::kor_to_eng(
                                    &selection,
                                    &config.engine.korean.layout,
                                    &config.engine.english.layout,
                                )
                            };
                            // 최종 영문 알파벳만인지 확인
                            let trimmed = candidate.trim();
                            if !trimmed.is_empty()
                                && trimmed.chars().all(|c| c.is_ascii_alphabetic())
                            {
                                if user_dict.add(trimmed, None) {
                                    if let Err(e) = user_dict.save_to_default_path() {
                                        unim_log!(
                                            "ENGINE_WORKER",
                                            "[Engine Worker] user-dict 저장 실패: {}",
                                            e
                                        );
                                        String::new()
                                    } else {
                                        unim_log!(
                                            "ENGINE_WORKER",
                                            "[Engine Worker] user-dict 단축키 등록: {}자 (원본: {}자)",
                                            trimmed.chars().count(),
                                            selection.chars().count()
                                        );
                                        trimmed.to_string()
                                    }
                                } else {
                                    unim_log!(
                                        "ENGINE_WORKER",
                                        "[Engine Worker] user-dict 단축키 등록 실패(중복/비유효): {}자",
                                        trimmed.chars().count()
                                    );
                                    String::new()
                                }
                            } else {
                                unim_log!(
                                    "ENGINE_WORKER",
                                    "[Engine Worker] user-dict 단축키: 변환 결과 비유효 {}자",
                                    candidate.chars().count()
                                );
                                String::new()
                            }
                        } else {
                            unim_log!(
                                "ENGINE_WORKER",
                                "[Engine Worker] user-dict 단축키: 선택 영역 없음"
                            );
                            String::new()
                        }
                    } else {
                        String::new()
                    }
                } else {
                    String::new()
                };
                let _ = response.send(word);
            }

            EngineRequest::SetEmojiCategory { idx, response } => {
                // GNOME extension 등 GUI 의 마우스 클릭 탭 전환을 위해 emoji popup
                // 활성 컨텍스트의 popup_state(PopupKind::Emoji) 의 cat_index/items
                // 를 갱신하고 payload 를 응답한다.
                //
                // popup-owner 라우팅: extension 자체 IC 가 popup 을 표시하지만
                // last_focused_context_id 는 다른 frontend(GTK4_IM/Qt/XIM 등) 의
                // context 일 수 있다. 키보드 Tab 은 ProcessKey 가 호출 context_id
                // 로 들어오지만 SetEmojiCategory 는 글로벌 RPC 라 popup_state 가
                // 살아있는 context 를 직접 찾아야 한다.
                let payload: Option<EmojiShowPayload> = (|| {
                    let ctx_id = last_focused_context_id
                        .filter(|id| {
                            contexts
                                .get(id)
                                .map(|e| e.is_emoji_popup_active())
                                .unwrap_or(false)
                        })
                        .or_else(|| {
                            contexts
                                .iter()
                                .find(|(_, e)| e.is_emoji_popup_active())
                                .map(|(id, _)| *id)
                        })?;
                    let engine = contexts.get_mut(&ctx_id)?;
                    // popup_state 가 emoji 인지 재확인 (방어)
                    if !engine.is_emoji_popup_active() {
                        unim_log!(
                            "ENGINE_WORKER",
                            "[Engine Worker] SetEmojiCategory(idx={}): emoji popup 비활성 — skip",
                            idx
                        );
                        return None;
                    }
                    let idx_usize = idx as usize;
                    // 카테고리 인덱스 범위 검증
                    let cat_count = engine
                        .popup_state()
                        .map(|s| s.emoji_categories().len())
                        .unwrap_or(0);
                    if idx_usize >= cat_count {
                        unim_log!(
                            "ENGINE_WORKER",
                            "[Engine Worker] SetEmojiCategory(idx={}): 범위 밖 (cats={}) — skip",
                            idx,
                            cat_count
                        );
                        return None;
                    }
                    // popup_state 갱신 (cat_index/items/페이지 리셋)
                    engine.refresh_emoji_category_items(idx_usize);

                    // 갱신된 popup_state 에서 ShowEmojiPopupV2 payload 추출
                    let state = engine.popup_state()?;
                    if state.kind() != PopupKind::Emoji {
                        return None;
                    }
                    let cats: Vec<(String, String, String, u32)> = state
                        .emoji_categories()
                        .iter()
                        .map(|c| {
                            (
                                c.id.clone(),
                                c.label_ko.clone(),
                                c.label_en.clone(),
                                c.total as u32,
                            )
                        })
                        .collect();
                    let target_cat_id = cats
                        .get(idx_usize)
                        .map(|c| c.0.clone())
                        .unwrap_or_default();
                    let items: Vec<String> = state.emoji_items().to_vec();
                    let recent: Vec<String> = state.emoji_recent().to_vec();
                    let top_row = unim::config::english_layout_top_row_labels(
                        &config.engine.english.layout,
                    )
                    .to_string();
                    let home_row = unim::config::english_layout_home_row_labels(
                        &config.engine.english.layout,
                    )
                    .to_string();
                    unim_log!(
                        "ENGINE_WORKER",
                        "[Engine Worker] SetEmojiCategory(idx={}): cat='{}', items={}, cats={}, home={}자",
                        idx,
                        target_cat_id,
                        items.len(),
                        cats.len(),
                        home_row.chars().count()
                    );
                    Some(EmojiShowPayload {
                        target_cat_id,
                        items,
                        top_row,
                        recent,
                        categories: cats,
                        home_row,
                    })
                })();
                // PopupRenderPayload 도 함께 만들어 ShowEmojiPopupV2 와 함께 발행되도록
                // 한다. 갱신된 popup_state 가 SoT 라 popup-owner engine 에서 build_render_state
                // 호출. payload(None) 인 경우 render 도 None — service.rs 측 skip.
                let render: Option<PopupRenderPayload> = if payload.is_some() {
                    let ctx_id = last_focused_context_id
                        .filter(|id| {
                            contexts
                                .get(id)
                                .map(|e| e.is_emoji_popup_active())
                                .unwrap_or(false)
                        })
                        .or_else(|| {
                            contexts
                                .iter()
                                .find(|(_, e)| e.is_emoji_popup_active())
                                .map(|(id, _)| *id)
                        });
                    ctx_id
                        .and_then(|id| contexts.get(&id))
                        .and_then(build_render_state)
                } else {
                    None
                };
                let _ = response.send(payload.map(|p| (p, render)));
            }

            // =========================================
            // chord idle flush
            // =========================================
            EngineRequest::ChordIdleFlush {
                context_id,
                epoch,
                response,
            } => {
                // epoch 검증: 불일치 시 이미 reset/force_flush/layout-change 등으로
                // chord 가 폐기된 것이므로 무시한다.
                let payload = if let Some(engine) = contexts.get_mut(&context_id) {
                    if engine.chord_epoch_valid(epoch) {
                        unim_log!(
                            "ENGINE_WORKER",
                            "[Engine Worker] ChordIdleFlush: context_id={}, epoch={}",
                            context_id,
                            epoch
                        );
                        // idle 만료: preedit 유지 모드 (사용자 명세 v4 후속 결정).
                        // commit 은 비자모/composer 종결분만, preedit 은 진행 중 음절.
                        Some(engine.chord_idle_flush_pending())
                    } else {
                        unim_log!(
                            "ENGINE_WORKER",
                            "[Engine Worker] ChordIdleFlush 무시: context_id={}, epoch={} (stale)",
                            context_id,
                            epoch
                        );
                        // stale: 선행 timer 가 이미 처리 후 후속 timer 발화 — 시그널 발사 skip.
                        None
                    }
                } else {
                    None
                };
                let _ = response.send(payload);
            }
        }
        // 키 처리 경로의 `continue` 는 여기를 건너뛰지만, 키 처리는 포커스·입력 목적을 바꾸지 않는다.
        let ready = input_target_ready(
            last_focused_context_id,
            &focused_now,
            &context_frontends,
            &contexts,
        );
        input_target().send_if_modified(|v| std::mem::replace(v, ready) != ready);
    }

    unim_log!("ENGINE_WORKER", "[Engine Worker] 종료됨");
}

#[cfg(test)]
mod tests {
    use super::*;
    use unim::config::CommitUnit;

    /// 데몬 런타임과 동일하게 `client_name` 에 window_id 를 그대로 전달하는 테스트 헬퍼.
    fn dwm(cu: CommitUnit, window_id: &str, app_id: &str, apps: &[&str], chord: bool) -> bool {
        let apps: Vec<String> = apps.iter().map(|s| s.to_string()).collect();
        desired_word_mode(cu, window_id, window_id, app_id, &apps, chord)
    }

    /// `dwm` 의 verdict 판(강등 **사유**까지 검증). `dwm` 과 동일하게 window_id 를
    /// client_name 에 그대로 전달한다.
    fn wgv(
        cu: CommitUnit,
        window_id: &str,
        app_id: &str,
        apps: &[&str],
        chord: bool,
    ) -> WordGateVerdict {
        let apps: Vec<String> = apps.iter().map(|s| s.to_string()).collect();
        word_gate_verdict(cu, window_id, window_id, app_id, &apps, chord)
    }

    // === drain_commit: 응답 배출 규칙 ===
    //
    // 설정 리로드가 조합 중에 끼어들면 조합 글자가 commit_buffer 로 flush 되고
    // 그 **다음 키**는 `commit_changed=false` 로 끝난다. 배출을 `commit_changed`
    // 로 게이트하면 그 글자가 통째로 사라진다(2026-09-03 실측). 그래서 판정은
    // 버퍼 자체다 — 아래 시험이 그 계약을 직접 못박는다.
    // (`src/input_engine/tests_composition.rs` 의 시험은 엔진 상태만 못박는다.)

    /// 버퍼가 비어 있으면 `None` 을 돌려주고 아무것도 건드리지 않는다.
    #[test]
    fn drain_commit_empty_buffer_returns_none() {
        let config = Config::default();
        let mut engine = InputEngine::new(&config);
        assert_eq!(drain_commit(&mut engine), None);
        assert_eq!(engine.commit_str(), "");
    }

    /// 버퍼가 비어 있지 않으면 **`commit_changed` 와 무관하게** 배출하고 비운다.
    ///
    /// 리로드 flush 를 `rebuild_korean_context()` 로 그대로 재현한 뒤, 그 다음 키
    /// (Enter — 조합이 없으니 not_consumed)를 처리하고 배출을 확인한다.
    #[test]
    fn drain_commit_after_reload_flush_emits_and_clears() {
        let config = Config::default();
        let mut engine = InputEngine::new(&config);
        let modifier = ModifierState::default();
        engine.set_input_category(unim::config::InputCategory::Korean);
        engine.press_key(KeyCode::R, modifier, &config); // ㄱ
        engine.press_key(KeyCode::K, modifier, &config); // 가
        assert_eq!(engine.preedit_str(), "가");

        // 설정 리로드 경로 — 조합이 commit_buffer 로 flush 된다.
        engine.rebuild_korean_context(&config);
        assert_eq!(engine.commit_str(), "가");

        // 그 다음 키는 commit_changed 가 서지 않는다.
        let result = engine.press_key(KeyCode::Enter, modifier, &config);
        assert!(!result.commit_changed, "이 경로에서는 commit_changed 가 서지 않는다");

        // 그래도 배출된다 — 이것이 이 헬퍼의 존재 이유다.
        assert_eq!(drain_commit(&mut engine).as_deref(), Some("가"));
        // 그리고 비워진다 — 두 번 배출되면 글자가 중복 입력된다.
        assert_eq!(engine.commit_str(), "");
        assert_eq!(drain_commit(&mut engine), None);
    }

    // === korean_context_fingerprint: 재구성 필요 판정 ===

    /// 한국어 컨텍스트와 무관한 설정 변경은 지문을 바꾸지 않는다
    /// (= 리로드가 조합을 끊지 않는다).
    #[test]
    fn fingerprint_ignores_unrelated_config_changes() {
        let base = Config::default();
        let fp = korean_context_fingerprint(&base);

        let mut c = base.clone();
        c.engine.auto_typefix.enabled = !c.engine.auto_typefix.enabled;
        c.engine.toggle_keys = vec!["Hangul".to_string()];
        c.engine.mode_sharing = unim::config::ModeSharingMode::PerApp;
        // GUI 전용 캐시 — 데몬은 읽지 않는다.
        c.engine
            .korean
            .layout_rule_sets
            .insert("ko_2bulstd".to_string(), vec!["x".to_string()]);
        assert_eq!(korean_context_fingerprint(&c), fp);
    }

    /// 한국어 컨텍스트를 실제로 바꾸는 필드는 전부 지문을 바꾼다.
    #[test]
    fn fingerprint_tracks_korean_context_fields() {
        let base = Config::default();
        let fp = korean_context_fingerprint(&base);

        let mut layout = base.clone();
        layout.engine.korean.layout = "ko_3bul390".to_string();
        assert_ne!(korean_context_fingerprint(&layout), fp, "자판");

        let mut rules = base.clone();
        rules.engine.korean.active_rule_sets = Some(vec![]);
        assert_ne!(korean_context_fingerprint(&rules), fp, "active_rule_sets");

        let mut bidir = base.clone();
        bidir.engine.korean.bidirectional_combine = Some(true);
        assert_ne!(korean_context_fingerprint(&bidir), fp, "모아치기");

        let mut chord = base.clone();
        chord.engine.korean.chord_window_ms = Some(60);
        assert_ne!(korean_context_fingerprint(&chord), fp, "chord_window_ms");

        let mut unit = base.clone();
        unit.engine.korean.commit_unit = CommitUnit::Word;
        assert_ne!(korean_context_fingerprint(&unit), fp, "commit_unit");

        let mut apps = base.clone();
        apps.engine.korean.word_mode_apps = vec!["gedit".to_string()];
        assert_ne!(korean_context_fingerprint(&apps), fp, "word_mode_apps");

        let mut pull = base.clone();
        pull.engine.korean.vowel_pull.stretch_cancel = false;
        assert_ne!(korean_context_fingerprint(&pull), fp, "vowel_pull.stretch_cancel");

        let mut unpack = base.clone();
        unpack.engine.korean.unpack_lone_double = unim::config::UnpackLoneDouble::On;
        assert_ne!(korean_context_fingerprint(&unpack), fp, "unpack_lone_double");
        unpack.engine.korean.unpack_lone_double = unim::config::UnpackLoneDouble::Off;
        assert_ne!(korean_context_fingerprint(&unpack), fp, "unpack_lone_double off");

        let mut eng = base.clone();
        eng.engine.english.layout = "dvorak".to_string();
        assert_ne!(korean_context_fingerprint(&eng), fp, "영어 자판");
    }

    /// config.yaml 밖의 입력 — 사용자 자판 프로필 디렉토리 — 도 지문에 실린다.
    ///
    /// 이 항목이 빠지면 프로필 파일을 고쳐도(= `ProfileRegistry` 가 다시 스캔해야
    /// 하는데) 한국어 필드가 그대로인 한 재구성이 돌지 않는다. 디렉토리 지문이
    /// 실제로 파일 추가·편집을 잡는지는
    /// `src/keystroke/profile/registry.rs::fingerprint_tracks_profile_file_add_and_edit`
    /// 가 못박고, 여기서는 **그 값이 지문에 연결돼 있는지**만 본다.
    #[test]
    fn fingerprint_embeds_profile_dir_component() {
        // 실제 홈의 layouts/ 를 두 번 읽어 값 일치를 요구하면 시험 도중 설정 GUI 가
        // 프로필을 저장할 때 플레이키해진다 — 구조(마지막 '|' 뒤에 프로필 항목이
        // 존재)만 단언하고, 값 추적은 registry 의 임시 디렉터리 시험이 맡는다.
        let fp = korean_context_fingerprint(&Config::default());
        let (_, tail) = fp
            .rsplit_once('|')
            .expect("지문은 '|' 로 구분된 항목 열이어야 한다");
        assert!(
            tail.starts_with("Some(") || tail == "None",
            "지문 끝에 프로필 디렉토리 지문(Option<String> 의 Debug 표기)이 붙어야 한다: fp={fp}"
        );
    }

    fn mk_rc(direction: Direction, erasure: bool, switch: bool) -> RecentCorrection {
        RecentCorrection {
            ascii: "speed".to_string(),
            direction,
            korean_layout: "ko_3bul390".to_string(),
            english_layout: "qwerty".to_string(),
            corrected_at: Instant::now(),
            erasure_observed: erasure,
            mode_switch_observed: switch,
        }
    }

    /// ATF 게이트: 비밀번호/PIN 필드에서는 `enabled` 와 무관하게 항상 비활성,
    /// 그 외 목적에서는 `enabled` 를 그대로 따른다(런타임 AND-게이트, config 불변).
    /// 외부 입력원(음성) 커밋은 비밀번호·PIN 필드에서만 막는다.
    #[test]
    fn external_commit_blocks_password_and_pin_only() {
        assert!(external_commit_blocked(ContentPurpose::Password));
        assert!(external_commit_blocked(ContentPurpose::Pin));
        for p in [
            ContentPurpose::Normal,
            ContentPurpose::Email,
            ContentPurpose::Number,
            ContentPurpose::Url,
        ] {
            assert!(!external_commit_blocked(p), "{p:?}");
        }
    }

    #[test]
    fn atf_gate_blocks_password_and_pin_only() {
        // 비번/PIN: enabled 든 아니든 차단.
        assert!(!atf_active_for_field(true, ContentPurpose::Password));
        assert!(!atf_active_for_field(false, ContentPurpose::Password));
        assert!(!atf_active_for_field(true, ContentPurpose::Pin));
        // 일반 필드(및 비-비밀번호 목적): enabled 를 그대로 따름.
        assert!(atf_active_for_field(true, ContentPurpose::Normal));
        assert!(!atf_active_for_field(false, ContentPurpose::Normal));
        assert!(atf_active_for_field(true, ContentPurpose::Email));
        assert!(atf_active_for_field(true, ContentPurpose::Number));
        assert!(atf_active_for_field(true, ContentPurpose::Url));
        assert!(atf_active_for_field(true, ContentPurpose::Terminal));
    }

    #[test]
    fn echo_preedit_only_when_key_consumed_without_touching_composition() {
        // 음성 토글처럼 소비만 하고 조합은 그대로 → 현재 preedit 에코
        assert_eq!(
            echo_preedit_if_untouched(true, None, None, "하"),
            (Some("하".to_string()), None)
        );
        // 조합이 없으면 None 유지, 수식키 단독(미소비)도 None 유지
        assert_eq!(echo_preedit_if_untouched(true, None, None, ""), (None, None));
        assert_eq!(echo_preedit_if_untouched(false, None, None, "하"), (None, None));
        // 엔진이 이미 preedit/commit 을 채웠으면 건드리지 않는다(BS 로 비운 "" 포함)
        assert_eq!(
            echo_preedit_if_untouched(true, Some(String::new()), None, "하"),
            (Some(String::new()), None)
        );
        assert_eq!(
            echo_preedit_if_untouched(true, None, Some("가".into()), "나"),
            (None, Some("가".into()))
        );
    }

    /// ignore_key_repeat 억제 판정: aware 비트 우선(REPEAT 유무로 결정),
    /// unaware 는 inferred 폴백, 대상은 토글키 또는 (한글모드 문자키)뿐, off 면 항상 통과.
    #[test]
    fn should_suppress_repeat_matrix() {
        const AWARE: u32 = UNIM_REPEAT_AWARE_MASK;
        const REPEAT: u32 = UNIM_KEY_REPEAT_MASK;

        // ① config off → 무엇이든 억제 안 함.
        assert!(!should_suppress_repeat(
            false,
            AWARE | REPEAT,
            true,
            true,
            true,
            true
        ));
        // ② aware + repeat + 토글키 → 억제.
        assert!(should_suppress_repeat(
            true,
            AWARE | REPEAT,
            false,
            true,
            false,
            false
        ));
        // ③ aware + repeat + 한글모드 문자키 → 억제.
        assert!(should_suppress_repeat(
            true,
            AWARE | REPEAT,
            false,
            false,
            true,
            true
        ));
        // ④ aware + repeat + 영문모드 문자키 → 통과.
        assert!(!should_suppress_repeat(
            true,
            AWARE | REPEAT,
            false,
            false,
            true,
            false
        ));
        // ⑤ aware 만(REPEAT 비트 없음) → 폴백 무시, is_repeat=false 로 통과.
        assert!(!should_suppress_repeat(true, AWARE, true, true, true, true));
        // ⑥ unaware(AWARE 비트 없음) + inferred + 한글 문자키 → 폴백 억제.
        assert!(should_suppress_repeat(true, 0, true, false, true, true));
        // ⑦ 편집키(비문자·비토글) 반복 → 통과.
        assert!(!should_suppress_repeat(
            true,
            AWARE | REPEAT,
            true,
            false,
            false,
            false
        ));
    }

    /// 음성 단축키 반복 판정: aware 는 비트가 결정(추정 무시), unaware 는 추정값.
    #[test]
    fn voice_key_repeat_aware_bit_wins_unaware_uses_inference() {
        const AWARE: u32 = UNIM_REPEAT_AWARE_MASK;
        const REPEAT: u32 = UNIM_KEY_REPEAT_MASK;
        assert!(voice_key_is_repeat(AWARE | REPEAT, false));
        assert!(!voice_key_is_repeat(AWARE, true));
        assert!(!voice_key_is_repeat(0, false));
        assert!(voice_key_is_repeat(0, true));
    }

    /// 홀드의 첫 반복은 500ms 이상 뒤에 온다 — 음성 창(1초)은 잡고 80ms 창은 놓친다.
    #[test]
    fn voice_repeat_window_covers_first_repeat_delay() {
        let t0 = Instant::now();
        let last = (28u32, t0);
        let first_repeat = t0 + Duration::from_millis(660);
        assert!(infer_repeat_within(Some(&last), 28, first_repeat, VOICE_REPEAT_INFER_WINDOW));
        assert!(!infer_repeat_fallback(Some(&last), 28, first_repeat));
        // 다른 키·창 밖은 새 눌림.
        assert!(!infer_repeat_within(Some(&last), 29, first_repeat, VOICE_REPEAT_INFER_WINDOW));
        let later = t0 + Duration::from_millis(1500);
        assert!(!infer_repeat_within(Some(&last), 28, later, VOICE_REPEAT_INFER_WINDOW));
    }

    /// ignore_key_repeat 시간창 폴백: 동일 keycode 가 80ms 미만이면 반복 추정,
    /// 이상이거나 다른 키·이력 없음이면 통과.
    #[test]
    fn infer_repeat_fallback_window() {
        let now = Instant::now();
        // 동일 키 79ms → 창 안 → true.
        assert!(infer_repeat_fallback(
            Some(&(65, now - Duration::from_millis(79))),
            65,
            now
        ));
        // 동일 키 81ms → 창 밖 → false.
        assert!(!infer_repeat_fallback(
            Some(&(65, now - Duration::from_millis(81))),
            65,
            now
        ));
        // 다른 키 → false.
        assert!(!infer_repeat_fallback(
            Some(&(66, now - Duration::from_millis(10))),
            65,
            now
        ));
        // 이력 없음 → false.
        assert!(!infer_repeat_fallback(None, 65, now));
    }

    #[test]
    fn forward_requires_both_flags() {
        assert!(!rollback_threshold_met(&mk_rc(
            Direction::Forward,
            false,
            false
        )));
        assert!(!rollback_threshold_met(&mk_rc(
            Direction::Forward,
            true,
            false
        )));
        assert!(!rollback_threshold_met(&mk_rc(
            Direction::Forward,
            false,
            true
        )));
        assert!(rollback_threshold_met(&mk_rc(
            Direction::Forward,
            true,
            true
        )));
    }

    #[test]
    fn reverse_allows_either_flag() {
        assert!(!rollback_threshold_met(&mk_rc(
            Direction::Reverse,
            false,
            false
        )));
        // BS는 역방향에서 실제로는 도달하지 못하지만, 논리적으로는 OR의 한 쪽을 구성.
        assert!(rollback_threshold_met(&mk_rc(
            Direction::Reverse,
            true,
            false
        )));
        // 핵심 케이스: 관찰창 내의 수동 모드 전환만으로도 역방향은 관찰 완료.
        assert!(rollback_threshold_met(&mk_rc(
            Direction::Reverse,
            false,
            true
        )));
        assert!(rollback_threshold_met(&mk_rc(
            Direction::Reverse,
            true,
            true
        )));
    }

    #[test]
    fn reverse_delete_guarded_in_word_mode() {
        // word 라이브 조합(replace_composition=true): 문서에 확정문이 없으므로
        // 삭제를 0으로 강제해 조합 이전 텍스트의 오삭제(P0 데이터 손실)를 막는다.
        assert_eq!(effective_reverse_delete(true, 5), 0);
        assert_eq!(effective_reverse_delete(true, 1), 0);
        assert_eq!(effective_reverse_delete(true, 0), 0);
    }

    #[test]
    fn reverse_delete_passthrough_in_syllable_mode() {
        // 음절 모드(replace_composition=false): 확정 텍스트가 실존하므로
        // real_delete 를 그대로 통과 — 기존 경로와 바이트 동일.
        assert_eq!(effective_reverse_delete(false, 5), 5);
        assert_eq!(effective_reverse_delete(false, 1), 1);
        assert_eq!(effective_reverse_delete(false, 0), 0);
    }

    #[test]
    fn undo_delete_guarded_for_live_word_composition() {
        // 순방향 word(corrected 가 라이브 조합): 문서 확정분이 없으므로 삭제 0으로
        // 강제 — Ctrl+Z 가 조합 이전 문서 텍스트를 오삭제(P0)하지 않는다.
        assert_eq!(undo_delete_chars(true, "안녕"), 0);
        assert_eq!(undo_delete_chars(true, ""), 0);
        // 음절 순방향·역방향(corrected 가 실제 확정문): corrected 글자 수 그대로 삭제.
        assert_eq!(undo_delete_chars(false, "안녕"), 2);
        assert_eq!(undo_delete_chars(false, "hello"), 5);
        assert_eq!(undo_delete_chars(false, ""), 0);
    }

    #[test]
    fn desired_word_mode_truth_table() {
        let none: &[&str] = &[];

        // Syllable → 화이트리스트 포함이어도 항상 음절.
        assert!(!dwm(CommitUnit::Syllable, "gedit:gtk3-ctx-1", "gedit", none, false));
        assert!(!dwm(
            CommitUnit::Syllable,
            "soffice:gtk3-ctx-2",
            "soffice",
            &["soffice"],
            false
        ));

        // Word → 제외를 통과하는 일반 앱은 true.
        assert!(dwm(CommitUnit::Word, "gedit:gtk3-ctx-1", "gedit", none, false));
        // 실운영 관측: GNOME 확장이 보내는 wmClass:seq 형태(gedit:19 / google-chrome:15) → 통과.
        assert!(dwm(CommitUnit::Word, "gedit:19", "gedit", none, false));
        assert!(dwm(CommitUnit::Word, "google-chrome:15", "google-chrome", none, false));
        // Word + 터미널(ghostty) → 앱 제외로 false.
        assert!(!dwm(CommitUnit::Word, "ghostty:gtk3-ctx-1", "ghostty", none, false));
        // Word + 터미널(flatpak/reverse-DNS app_id 변형: com.mitchellh.ghostty:1) → 앱 제외로 false.
        // 사용자 실패 재현 케이스(09:44~09:46 journalctl): ghostty 의 실 window_id 형태 가드.
        assert!(!dwm(
            CommitUnit::Word,
            "com.mitchellh.ghostty:1",
            "com.mitchellh.ghostty",
            none,
            false
        ));
        // Word + XIM CreateContext(unim-xim) → 프런트 제외로 false.
        assert!(!dwm(CommitUnit::Word, "unim-xim", "unim-xim", none, false));
        // Word + XIM FocusIn(xim-win-0x…) → 접두 제외로 false (첫 FocusIn 이후에도 음절 유지).
        assert!(!dwm(
            CommitUnit::Word,
            "xim-win-0x1a3",
            "xim-win-0x1a3",
            none,
            false
        ));
        // Smart + XIM FocusIn 이 화이트리스트에 있어도 프런트 제외가 우선 → false.
        assert!(!dwm(
            CommitUnit::Smart,
            "xim-win-0x1a3",
            "xim-win-0x1a3",
            &["xim-win-0x1a3"],
            false
        ));
        // Word + 순수 Wayland → 프런트 제외로 false.
        assert!(!dwm(CommitUnit::Word, "unim-wayland", "unim-wayland", none, false));
        // Word + ibus 접두 → 프런트 제외로 false.
        assert!(!dwm(
            CommitUnit::Word,
            "ibus-firefox-3",
            "ibus-firefox-3",
            none,
            false
        ));

        // Smart + 화이트리스트 미포함 → false (기본값 무회귀).
        assert!(!dwm(CommitUnit::Smart, "gedit:gtk3-ctx-1", "gedit", none, false));
        // Smart + 화이트리스트 포함 → true.
        assert!(dwm(
            CommitUnit::Smart,
            "soffice:gtk3-ctx-2",
            "soffice",
            &["soffice"],
            false
        ));
        // Smart + 대소문자 무시(wm_class 변형 흡수) → true.
        assert!(dwm(
            CommitUnit::Smart,
            "Soffice:gtk3-ctx-2",
            "Soffice",
            &["soffice"],
            false
        ));
        // Smart 라도 터미널은 화이트리스트에 있어도 앱 제외가 우선 → false.
        assert!(!dwm(CommitUnit::Smart, "konsole:qt", "konsole", &["konsole"], false));
    }

    #[test]
    fn desired_word_mode_chord_demotes_to_syllable() {
        // 모아치기 활성 시 Word/Smart 모두 음절로 강등(MASTER_PLAN §3-A 결정 3).
        assert!(!dwm(CommitUnit::Word, "gedit:gtk3-ctx-1", "gedit", &[], true));
        assert!(!dwm(
            CommitUnit::Smart,
            "soffice:gtk3-ctx-2",
            "soffice",
            &["soffice"],
            true
        ));
        // 대조: 동일 케이스가 chord 비활성이면 true.
        assert!(dwm(CommitUnit::Word, "gedit:gtk3-ctx-1", "gedit", &[], false));
        assert!(dwm(
            CommitUnit::Smart,
            "soffice:gtk3-ctx-2",
            "soffice",
            &["soffice"],
            false
        ));
    }

    #[test]
    fn word_gate_verdict_maps_each_reason() {
        use WordGateVerdict::*;
        // 음절 설정 — 사유는 SyllableConfigured(다른 강등보다 우선 표기).
        assert_eq!(wgv(CommitUnit::Syllable, "gedit:1", "gedit", &[], false), SyllableConfigured);
        // 모아치기 활성(Word) — ChordActive.
        assert_eq!(wgv(CommitUnit::Word, "gedit:1", "gedit", &[], true), ChordActive);
        // 프런트 제외: XIM FocusIn 접두.
        assert_eq!(wgv(CommitUnit::Word, "xim-win-0x1a3", "xim-win-0x1a3", &[], false), FrontendExcluded);
        // 프런트 제외: ibus 접두.
        assert_eq!(wgv(CommitUnit::Word, "ibus-firefox-3", "ibus-firefox-3", &[], false), FrontendExcluded);
        // 터미널(reverse-DNS 변형) — TerminalDenied.
        assert_eq!(
            wgv(CommitUnit::Word, "com.mitchellh.ghostty:1", "com.mitchellh.ghostty", &[], false),
            TerminalDenied
        );
        // Smart + 화이트리스트 미포함 — NotInWordModeApps.
        assert_eq!(wgv(CommitUnit::Smart, "gedit:1", "gedit", &[], false), NotInWordModeApps);
        // 일반 앱 Word — Allowed.
        assert_eq!(wgv(CommitUnit::Word, "gedit:19", "gedit", &[], false), Allowed);
        // Smart + 화이트리스트 포함 — Allowed.
        assert_eq!(wgv(CommitUnit::Smart, "soffice:2", "soffice", &["soffice"], false), Allowed);
        // desired_word_mode 는 verdict==Allowed 위임임을 교차 검증(진리표 동치).
        assert_eq!(
            wgv(CommitUnit::Word, "gedit:19", "gedit", &[], false) == Allowed,
            dwm(CommitUnit::Word, "gedit:19", "gedit", &[], false)
        );
        assert_eq!(
            wgv(CommitUnit::Word, "com.mitchellh.ghostty:1", "com.mitchellh.ghostty", &[], false)
                == Allowed,
            dwm(CommitUnit::Word, "com.mitchellh.ghostty:1", "com.mitchellh.ghostty", &[], false)
        );
    }

    #[test]
    fn extract_app_id_splits_on_first_colon() {
        // reverse-DNS app_id 도 첫 콜론 앞부분만 취해 TERMINAL_DENY 정확일치가 가능.
        assert_eq!(extract_app_id("com.mitchellh.ghostty:1"), "com.mitchellh.ghostty");
        assert_eq!(extract_app_id("gedit:19"), "gedit");
        // 콜론 없음 → window_id 전체를 app_id 로.
        assert_eq!(extract_app_id("gedit"), "gedit");
        // 콜론 여러 개 → 첫 콜론 앞부분.
        assert_eq!(extract_app_id("a:b:c"), "a");
    }

    #[test]
    fn find_retrigger_layouts_requires_threshold_met() {
        // 플래그 없으면 매칭 안 됨
        let list = vec![mk_rc(Direction::Reverse, false, false)];
        assert_eq!(
            find_retrigger_layouts(&list, "speed", Direction::Reverse),
            None
        );

        // 역방향: switch만 세팅되어도 매칭 → 레이아웃 반환
        let list = vec![mk_rc(Direction::Reverse, false, true)];
        assert_eq!(
            find_retrigger_layouts(&list, "speed", Direction::Reverse),
            Some(("ko_3bul390".to_string(), "qwerty".to_string()))
        );

        // 순방향: switch만 세팅 → AND 미달 → 매칭 안 됨
        let list = vec![mk_rc(Direction::Forward, false, true)];
        assert_eq!(
            find_retrigger_layouts(&list, "speed", Direction::Forward),
            None
        );

        // 순방향: BS + switch 모두 → 매칭
        let list = vec![mk_rc(Direction::Forward, true, true)];
        assert!(find_retrigger_layouts(&list, "speed", Direction::Forward).is_some());
    }

    #[test]
    fn find_retrigger_layouts_direction_and_ascii_specific() {
        // 역방향 "speed" 엔트리, 역방향 "other"로 질의 → 매칭 안 됨
        let list = vec![mk_rc(Direction::Reverse, false, true)]; // ascii="speed"
        assert_eq!(
            find_retrigger_layouts(&list, "other", Direction::Reverse),
            None
        );
        // 같은 ASCII지만 방향이 다르면 매칭 안 됨
        assert_eq!(
            find_retrigger_layouts(&list, "speed", Direction::Forward),
            None
        );
    }

    #[test]
    fn observe_rollback_event_sets_flags_only() {
        // 회귀 테스트: observation은 플래그만 세팅, blacklist에는 영향 없음.
        let mut recent: HashMap<u32, Vec<RecentCorrection>> = HashMap::new();
        recent.insert(9, vec![mk_rc(Direction::Reverse, false, false)]);

        observe_rollback_event(&mut recent, 9, false, true);
        let list = recent.get(&9).unwrap();
        assert_eq!(list.len(), 1, "관찰은 엔트리를 제거하지 않는다");
        assert!(!list[0].erasure_observed);
        assert!(list[0].mode_switch_observed);

        observe_rollback_event(&mut recent, 9, true, false);
        let list = recent.get(&9).unwrap();
        assert!(list[0].erasure_observed);
        assert!(list[0].mode_switch_observed);
    }

    // 주의: 재트리거 등록 경로의 end-to-end 테스트는 작성하지 않는다.
    // 성공 시 `Blacklist::save_to_default_path()`가 실제 사용자
    // `~/.config/unim/typefix-blacklist.yaml`을 덮어써 기존 엔트리를 파괴하기 때문이다.
    // 로직은 `rollback_threshold_met` + `find_retrigger_layouts` + `observe_rollback_event`의
    // 순수 함수 검증으로 충분히 커버된다.

    // === 한자 단어 배선 (HANJA_WORD_SPEC §2.7·§2.8·§4.1) ===

    /// 두벌식 "대한민국" 11키 (e o g k s a l s r n r).
    const DAEHANMINGUK: [KeyCode; 11] = [
        KeyCode::E,
        KeyCode::O,
        KeyCode::G,
        KeyCode::K,
        KeyCode::S,
        KeyCode::A,
        KeyCode::L,
        KeyCode::S,
        KeyCode::R,
        KeyCode::N,
        KeyCode::R,
    ];

    /// 음절 모드로 "대한민국" 을 치고 확정분("대한민")을 데몬처럼 배출한 뒤 한자키(F9).
    fn daemon_engine_in_word_popup(config: &Config) -> InputEngine {
        let m = ModifierState::default();
        let mut e = new_daemon_engine(config, "gtk4-test");
        e.set_input_category(unim::config::InputCategory::Korean);
        for k in DAEHANMINGUK {
            e.press_key(k, m, config);
        }
        assert_eq!(drain_commit(&mut e).as_deref(), Some("대한민"));
        assert_eq!(e.preedit_str(), "국");
        e.press_key(KeyCode::F9, m, config);
        e.take_popup_action();
        e
    }

    /// 컨텍스트 파괴 시 HidePopup 판정 — 한자 팝업이 열려 있으면 true, 평소 타이핑은 false
    /// (열려 있지 않은데 내면 경로 무관 구독자가 다른 앱의 팝업까지 닫는다).
    #[test]
    fn popup_open_tracks_hanja_popup() {
        let config = Config::default();
        let mut idle = new_daemon_engine(&config, "gtk4-test");
        idle.set_input_category(unim::config::InputCategory::Korean);
        idle.press_key(KeyCode::R, ModifierState::default(), &config);
        assert!(!popup_open(&idle), "조합 중이라도 팝업이 없으면 false");
        let e = daemon_engine_in_word_popup(&config);
        assert!(popup_open(&e));
    }

    #[test]
    fn client_tag_mapping_and_reset_carry() {
        assert_eq!(client_tag_from_frontend("GTK3"), "gtk3");
        assert_eq!(client_tag_from_frontend("GTK4"), "gtk4");
        assert_eq!(client_tag_from_frontend("Qt5"), "qt5");
        assert_eq!(client_tag_from_frontend("Qt6"), "qt6");
        assert_eq!(client_tag_from_frontend("GNOME"), "gnome");
        assert_eq!(client_tag_from_frontend("XIM"), "xim");
        assert_eq!(client_tag_from_frontend("Wayland"), "wayland");
        assert_eq!(client_tag_from_frontend("Unknown"), "unknown");
        assert_eq!(client_tag_from_window_id("ibus-firefox-3"), "ibus");
        assert_eq!(client_tag_from_window_id("gtk4-test"), "unknown");

        // Reset/FocusOut 재생성 경로(reset_engine_and_capture_commit)가 꼬리표를 잃지 않는다.
        let config = Config::default();
        let mut e = new_daemon_engine(&config, "gtk4-test");
        e.set_client_tag("qt6");
        let _ = reset_engine_and_capture_commit(&mut e, &config, true, false, "gtk4-test");
        assert_eq!(e.client_tag(), "qt6");
        let ibus = new_daemon_engine(&config, "ibus-firefox-3");
        assert_eq!(ibus.client_tag(), "ibus");
    }

    /// R10 — FocusOut/Reset 재생성 전에 판정 보류가 취소된다. 보류가 사라지면 타이머가 깨워도 `Idle`.
    #[test]
    fn reset_cancels_deferred_hanja_and_due_is_idle() {
        use unim::input_engine::{
            SURROUNDING_CAP_POINTER_HINTS, SURROUNDING_CAP_REPLACE, SURROUNDING_HINT_POINTER_PLAIN,
        };
        let config = Config::default();
        let mut e = new_daemon_engine(&config, "w");
        e.set_surrounding_word_caps(SURROUNDING_CAP_REPLACE | SURROUNDING_CAP_POINTER_HINTS);
        e.set_now_ms(mono_ms());
        e.set_surrounding_text("국어교육".to_string(), 4, 4);
        e.surrounding_hint(SURROUNDING_HINT_POINTER_PLAIN, 0, 0); // 낡음
        e.press_key(KeyCode::F9, ModifierState::default(), &config);
        assert!(e.deferred_hanja_deadline().is_some(), "낡음 → 보류");
        // 기한 전이면 타이머는 같은 기한으로 계속 대기를 요청한다.
        assert!(matches!(defer_due(&mut e), DeferOutcome::Wait { .. }));
        let _ = reset_engine_and_capture_commit(&mut e, &config, true, false, "w");
        assert!(e.deferred_hanja_deadline().is_none());
        assert!(matches!(defer_due(&mut e), DeferOutcome::Idle));
    }

    /// 데몬 생성 헬퍼는 교체 능력을 켠다 — 확정 접두 "대한민" 을 포함한 다음절 target 과
    /// 마우스 확정(`select_hanja`) 교체 페이로드(delete=3)가 나온다.
    #[test]
    fn new_daemon_engine_enables_hanja_word_replacement() {
        let config = Config::default();
        let mut e = daemon_engine_in_word_popup(&config);
        assert!(e.is_hanja_mode());
        assert_eq!(e.get_hanja_target(), "대한민국");
        assert_eq!(e.hanja_committed_chars(), 3);

        let text = e.select_hanja(0).expect("후보 0 확정");
        let r = e.take_hanja_replacement().expect("대상① 교체 페이로드");
        assert_eq!(r.delete_chars, 3);
        assert_eq!(r.text, text);
        // 교체 채널로 나가므로 commit_buffer 에는 싣지 않는다(이중 삽입 방지).
        assert_eq!(drain_commit(&mut e), None);
    }

    /// FocusOut/Reset 재생성 전 캡처는 팝업 진입 당시 preedit("국")만 되돌린다 —
    /// target("대한민국")을 재커밋하면 이미 앱에 있는 "대한민" 이 중복된다(§2.7 원칙).
    #[test]
    fn reset_capture_recommits_only_preedit_for_word_target() {
        let config = Config::default();
        let mut e = daemon_engine_in_word_popup(&config);
        let captured = reset_engine_and_capture_commit(&mut e, &config, false, false, "gtk4-test");
        assert_eq!(captured.as_deref(), Some("국"));
        assert!(!e.is_hanja_mode());
    }

    /// 재생성(Reset/FocusOut) 뒤에도 비밀번호 칸 판정이 유지된다 — 프런트는 리셋 뒤
    /// 목적을 재전송하지 않으므로, 잃으면 클릭 한 번에 ATF 게이트·영문 강제가 풀린다.
    /// 칸을 벗어나면 영문 강제 이전 모드(한국어)로 복구돼야 한다.
    #[test]
    fn reset_engine_keeps_password_purpose_and_saved_mode() {
        use unim::config::{ContentPurpose, InputCategory};
        let config = Config::default();
        for preserve_mode in [true, false] {
            let mut e = new_daemon_engine(&config, "gtk4-test");
            e.set_input_category(InputCategory::Korean);
            e.set_content_purpose(ContentPurpose::Password);
            assert_eq!(e.input_category(), InputCategory::English);
            let _ = reset_engine_and_capture_commit(&mut e, &config, preserve_mode, false, "gtk4-test");
            assert_eq!(e.content_purpose(), ContentPurpose::Password, "preserve={preserve_mode}");
            assert_eq!(e.input_category(), InputCategory::English, "preserve={preserve_mode}");
            if preserve_mode {
                e.set_content_purpose(ContentPurpose::Normal);
                assert_eq!(e.input_category(), InputCategory::Korean);
            }
        }
    }

    /// 재생성 경로 뒤에도 교체 능력이 유지된다(헬퍼 누락 회귀 방지).
    #[test]
    fn reset_engine_keeps_word_replace_capability() {
        let config = Config::default();
        let m = ModifierState::default();
        let mut e = new_daemon_engine(&config, "gtk4-test");
        let _ = reset_engine_and_capture_commit(&mut e, &config, false, false, "gtk4-test");
        e.set_input_category(unim::config::InputCategory::Korean);
        for k in DAEHANMINGUK {
            e.press_key(k, m, &config);
        }
        let _ = drain_commit(&mut e);
        e.press_key(KeyCode::F9, m, &config);
        assert_eq!(e.get_hanja_target(), "대한민국");
    }

    /// IBus 호환 컨텍스트는 교체 채널(auto_typefix)을 소비하지 않으므로 능력을 끈다 —
    /// target 은 preedit("국")만, 교체 페이로드 없음(단음절 commit 으로 확정).
    #[test]
    fn ibus_context_engine_disables_hanja_word_replacement() {
        let config = Config::default();
        let m = ModifierState::default();
        let mut e = new_daemon_engine(&config, "ibus-firefox-3");
        e.set_input_category(unim::config::InputCategory::Korean);
        for k in DAEHANMINGUK {
            e.press_key(k, m, &config);
        }
        assert_eq!(drain_commit(&mut e).as_deref(), Some("대한민"));
        e.press_key(KeyCode::F9, m, &config);
        assert!(e.is_hanja_mode());
        assert_eq!(e.get_hanja_target(), "국");
        assert!(e.take_hanja_replacement().is_none());
        // 재생성 경로(FocusOut/Reset)도 같은 판정을 따른다.
        let _ = reset_engine_and_capture_commit(&mut e, &config, false, false, "ibus-ctx-3");
        e.set_input_category(unim::config::InputCategory::Korean);
        for k in DAEHANMINGUK {
            e.press_key(k, m, &config);
        }
        let _ = drain_commit(&mut e);
        e.press_key(KeyCode::F9, m, &config);
        assert_eq!(e.get_hanja_target(), "국");
    }

    /// 팝업 중 비밀번호 목적 도착 → 팝업을 재커밋 없이 닫고 true(서비스가 HidePopup 발행).
    /// 이미 비번이면 멱등(false), 없는 컨텍스트도 false.
    #[test]
    fn apply_content_type_password_closes_popup_without_recommit() {
        let config = Config::default();
        let mut contexts = HashMap::new();
        contexts.insert(7, daemon_engine_in_word_popup(&config));
        let mut kb = HashMap::new();
        let mut undo = HashMap::new();
        let mut recent = HashMap::new();
        let pw = ContentPurpose::Password as u32;

        assert!(apply_content_type(&mut contexts, &mut kb, &mut undo, &mut recent, 7, pw));
        let e = contexts.get_mut(&7).unwrap();
        assert!(!e.is_hanja_mode());
        assert_eq!(drain_commit(e), None, "비번 필드에 원문 재커밋 금지");
        assert_eq!(e.preedit_str(), "");
        assert!(e.take_popup_action().is_none(), "HidePopup 은 응답으로 이미 드레인");

        assert!(!apply_content_type(&mut contexts, &mut kb, &mut undo, &mut recent, 7, pw));
        assert!(!apply_content_type(&mut contexts, &mut kb, &mut undo, &mut recent, 99, pw));
    }

    /// 팝업이 없을 때 비번 진입은 false — HidePopup 을 공연히 보내지 않는다.
    #[test]
    fn apply_content_type_without_popup_returns_false() {
        let config = Config::default();
        let mut contexts = HashMap::new();
        contexts.insert(1, new_daemon_engine(&config, "gtk4-test"));
        let mut kb = HashMap::new();
        let mut undo = HashMap::new();
        let mut recent = HashMap::new();
        let pw = ContentPurpose::Password as u32;
        assert!(!apply_content_type(&mut contexts, &mut kb, &mut undo, &mut recent, 1, pw));
    }

    // ───────────── 상황 알림 허브 (NOTIFY_SPEC §2.2·§3.2) ─────────────

    fn hub_with(cap: usize) -> (NotifyHub, mpsc::Receiver<NotifyOut>) {
        let (tx, rx) = mpsc::channel(cap);
        let hub = NotifyHub {
            tx,
            gate: NotifyGate::new(),
            auto_lang: Lang::Ko,
        };
        (hub, rx)
    }

    fn cfg_with_events(events: &[&str]) -> Config {
        let mut c = Config::default();
        c.engine.notify.events = events.iter().map(|e| e.to_string()).collect();
        c
    }

    fn kinds(rx: &mut mpsc::Receiver<NotifyOut>) -> Vec<&'static str> {
        let mut v = Vec::new();
        while let Ok(o) = rx.try_recv() {
            v.push(o.kind);
        }
        v
    }

    #[test]
    fn purpose_transition_event_only_on_block_state_change() {
        use ContentPurpose::*;
        let kind = |p, n| purpose_transition_event(p, n, 1, true).map(|e| e.kind.as_str());
        assert_eq!(kind(Normal, Password), Some("password_enter"));
        assert_eq!(kind(Normal, Pin), Some("password_enter"));
        assert_eq!(kind(Password, Normal), Some("password_leave"));
        assert_eq!(kind(Pin, Normal), Some("password_leave"));
        // 차단 상태 불변: 같은 목적 재설정·차단↔차단·비차단↔비차단은 전이가 아니다
        assert_eq!(kind(Password, Password), None);
        assert_eq!(kind(Password, Pin), None);
        assert_eq!(kind(Normal, Normal), None);
    }

    #[test]
    fn focus_transition_event_enter_on_new_leave_on_previous_context() {
        use ContentPurpose::*;
        let k = |prev, id, new| {
            focus_transition_event(prev, id, new, true).map(|e| (e.kind.as_str(), e.context_id))
        };
        // 첫 포커스·일반 칸 → 비밀번호 칸: 새 컨텍스트의 enter
        assert_eq!(k(None, 7, Password), Some(("password_enter", 7)));
        assert_eq!(k(Some((3, Normal)), 7, Pin), Some(("password_enter", 7)));
        // 비밀번호 칸 → 일반 칸: **떠난** 컨텍스트(3)의 leave
        assert_eq!(k(Some((3, Password)), 7, Normal), Some(("password_leave", 3)));
        // 차단 상태 불변이면 전이 없음
        assert_eq!(k(Some((3, Password)), 7, Pin), None);
        assert_eq!(k(Some((3, Normal)), 7, Normal), None);
        assert_eq!(k(None, 7, Normal), None);
    }

    #[test]
    fn hub_unfocused_content_type_never_notifies_but_focus_in_does() {
        let (mut hub, mut rx) = hub_with(8);
        let cfg = cfg_with_events(&["password_enter", "password_leave"]);
        use ContentPurpose::*;
        // GTK: 포커스 없는 비밀번호 위젯이 미리 목적을 보냄 → 알림 없음
        hub.on_content_type_unfocused(9, Some(Normal), Some(Password));
        assert!(kinds(&mut rx).is_empty());
        // 실제로 그 칸에 포커스가 오면 진입 알림 1회
        hub.on_focus_change(&cfg, Some((3, Normal)), 9, Password);
        assert_eq!(kinds(&mut rx), vec!["password_enter"]);
        // 일반 칸으로 옮기면 떠난 칸(9)의 leave — 진입 기록이 9 번 키라 나간다
        hub.on_focus_change(&cfg, Some((9, Password)), 3, Normal);
        assert_eq!(kinds(&mut rx), vec!["password_leave"]);
        // 같은 칸 재진입은 10분 안엔 침묵
        hub.on_focus_change(&cfg, Some((3, Normal)), 9, Password);
        assert!(kinds(&mut rx).is_empty());
    }

    #[test]
    fn hub_password_enter_once_then_leave_after_filtered_record() {
        let (mut hub, mut rx) = hub_with(8);
        let cfg = cfg_with_events(&["password_enter", "password_leave"]);
        use ContentPurpose::*;
        hub.on_content_type(&cfg, 5, Some(Normal), Some(Password));
        assert_eq!(kinds(&mut rx), vec!["password_enter"]);
        // 같은 칸에서 다시 전이해도(10분 안) 진입 알림은 1회뿐
        hub.on_content_type(&cfg, 5, Some(Password), Some(Normal));
        assert_eq!(kinds(&mut rx), vec!["password_leave"]);
        hub.on_content_type(&cfg, 5, Some(Normal), Some(Password));
        assert!(kinds(&mut rx).is_empty(), "같은 칸 재진입은 10분 안엔 침묵");
    }

    #[test]
    fn hub_password_transition_recorded_even_when_enter_filtered_out() {
        // events 에 password_enter 가 없어도 진입 시각은 기록돼 leave 가 나간다(규칙 4·5)
        let (mut hub, mut rx) = hub_with(8);
        let cfg = cfg_with_events(&["password_leave"]);
        use ContentPurpose::*;
        hub.on_content_type(&cfg, 5, Some(Normal), Some(Password));
        assert!(kinds(&mut rx).is_empty());
        hub.on_content_type(&cfg, 5, Some(Password), Some(Normal));
        assert_eq!(kinds(&mut rx), vec!["password_leave"]);
    }

    #[test]
    fn hub_destroy_context_clears_password_record() {
        let (mut hub, mut rx) = hub_with(8);
        let cfg = cfg_with_events(&["password_enter", "password_leave"]);
        use ContentPurpose::*;
        hub.on_content_type(&cfg, 9, Some(Normal), Some(Password));
        assert_eq!(kinds(&mut rx), vec!["password_enter"]);
        // 컨텍스트 파괴 → 진입 기록이 사라져 이후 leave 는 "들어온 적 없는 칸" 이라 침묵
        hub.gate.on_destroy(9);
        hub.on_content_type(&cfg, 9, Some(Password), Some(Normal));
        assert!(kinds(&mut rx).is_empty(), "파괴 뒤엔 진입 기록이 없어 leave 미발화");
    }

    #[test]
    fn hub_content_type_ignores_missing_context() {
        let (mut hub, mut rx) = hub_with(8);
        let cfg = Config::default();
        hub.on_content_type(&cfg, 1, None, None);
        hub.on_content_type(&cfg, 1, Some(ContentPurpose::Normal), None);
        assert!(kinds(&mut rx).is_empty());
    }

    #[test]
    fn hub_dispatch_applies_rule6_atf_corrected_drops_mode_changed() {
        let (mut hub, mut rx) = hub_with(8);
        let cfg = cfg_with_events(&["atf_corrected", "mode_changed"]);
        let evs = vec![
            NotifyEvent::atf_corrected(Direction::Forward, 1, "rkskek", "가나다"),
            NotifyEvent::mode_changed(1, true),
        ];
        hub.dispatch(evs, ContentPurpose::Normal, &cfg);
        assert_eq!(kinds(&mut rx), vec!["atf_corrected_forward"]);
    }

    #[test]
    fn hub_dispatch_atf_corrected_filtered_lets_mode_changed_through() {
        let (mut hub, mut rx) = hub_with(8);
        let cfg = cfg_with_events(&["mode_changed"]);
        let evs = vec![
            NotifyEvent::atf_corrected(Direction::Forward, 1, "rkskek", "가나다"),
            NotifyEvent::mode_changed(1, true),
        ];
        hub.dispatch(evs, ContentPurpose::Normal, &cfg);
        assert_eq!(kinds(&mut rx), vec!["mode_changed"]);
    }

    #[test]
    fn hub_dispatch_global_mode_goes_through_gate_dedupe() {
        // SetGlobalMode 경로: context_id=0, 게이트(규칙 1·5)를 우회하지 않는다
        let (mut hub, mut rx) = hub_with(8);
        let cfg = cfg_with_events(&["mode_changed"]);
        hub.dispatch(vec![NotifyEvent::mode_changed(0, true)], ContentPurpose::Normal, &cfg);
        hub.dispatch(vec![NotifyEvent::mode_changed(0, true)], ContentPurpose::Normal, &cfg);
        assert_eq!(kinds(&mut rx), vec!["mode_changed"], "3초 안 동일 키는 폐기");
        // 기본 events 에는 mode_changed 가 없다 → 발송 0
        hub.dispatch(
            vec![NotifyEvent::mode_changed(0, false)],
            ContentPurpose::Normal,
            &Config::default(),
        );
        assert!(kinds(&mut rx).is_empty());
    }

    #[test]
    fn hub_dispatch_never_blocks_when_channel_full() {
        // 용량 1 채널에 2건 — 두 번째는 폐기되고 워커는 멈추지 않는다(try_send)
        let (mut hub, mut rx) = hub_with(1);
        let cfg = cfg_with_events(&["mode_changed"]);
        let evs = vec![
            NotifyEvent::mode_changed(1, true),
            NotifyEvent::mode_changed(1, false),
        ];
        hub.dispatch(evs, ContentPurpose::Normal, &cfg);
        assert_eq!(kinds(&mut rx).len(), 1);
    }

    #[test]
    fn hub_dispatch_closed_channel_is_harmless() {
        let (mut hub, rx) = hub_with(1);
        drop(rx);
        let cfg = cfg_with_events(&["mode_changed"]);
        hub.dispatch(vec![NotifyEvent::mode_changed(1, true)], ContentPurpose::Normal, &cfg);
    }

    #[test]
    fn hub_dispatch_disabled_sends_nothing_and_password_discards_text() {
        let (mut hub, mut rx) = hub_with(8);
        let mut cfg = cfg_with_events(&["atf_corrected", "atf_suppressed"]);
        // 비밀번호 상태에서는 텍스트 종류 폐기(§2.3 대책 3)
        hub.dispatch(
            vec![NotifyEvent::atf_suppressed(1, "secret")],
            ContentPurpose::Password,
            &cfg,
        );
        assert!(kinds(&mut rx).is_empty());
        cfg.engine.notify.enabled = false;
        hub.dispatch(
            vec![NotifyEvent::atf_suppressed(2, "word")],
            ContentPurpose::Normal,
            &cfg,
        );
        assert!(kinds(&mut rx).is_empty());
    }

    /// 한/영 전환 차단은 엔진 getter 로 읽는다 — 워커가 `press_key` 직후 읽는 계약 확인.
    #[test]
    fn last_toggle_blocked_read_right_after_press_key_in_password_field() {
        let config = Config::default();
        let mut e = new_daemon_engine(&config, "gtk4-test");
        e.set_content_purpose(ContentPurpose::Password);
        let m = ModifierState::default();
        let toggle = KeyCode::from_evdev_keycode(100); // 오른쪽 Alt (한/영 기본 키)
        assert!(e.is_toggle_key(toggle), "기본 설정에서 이 키가 한/영 토글이어야 한다");
        e.press_key(toggle, m, &config);
        assert!(e.last_toggle_blocked());
        e.press_key(KeyCode::A, m, &config);
        assert!(!e.last_toggle_blocked(), "다음 키에서 false 로 리셋");
    }

    // === 대상③ 커서 주변 단어 배선 (HANJA_WORD_SPEC v1.6 §2.4b·§4.6) ===

    /// 엔진 재생성(FocusOut/Reset)은 대상③ 능력·낡음·선택 표시를 이월한다 — 능력을 잃으면
    /// 대상③ 이 조용히 꺼지고, 낡음을 잃으면 문서가 바뀐 뒤에도 대상③ 이 열린다.
    #[test]
    fn reset_engine_carries_surrounding_word_state() {
        use unim::input_engine::{
            SURROUNDING_CAP_REPLACE, SURROUNDING_CAP_SELECTION_RELIABLE,
            SURROUNDING_HINT_POINTER_SELECT,
        };
        let config = Config::default();
        let mut e = new_daemon_engine(&config, "gtk4-test");
        let caps = SURROUNDING_CAP_REPLACE | SURROUNDING_CAP_SELECTION_RELIABLE;
        e.set_surrounding_word_caps(caps);
        e.set_surrounding_text("국어교육".to_string(), 4, 4);
        assert!(!e.surrounding_stale());
        e.surrounding_hint(SURROUNDING_HINT_POINTER_SELECT, 0, 0);
        assert!(e.surrounding_stale() && e.selection_possible());

        reset_engine_and_capture_commit(&mut e, &config, true, false, "gtk4-test");
        assert_eq!(e.surrounding_word_caps(), caps);
        assert!(e.surrounding_stale());
        assert!(e.selection_possible());

        // 재커밋 텍스트가 있으면(조합 중 Reset) 낡음으로 표시한다.
        let mut e = new_daemon_engine(&config, "gtk4-test");
        e.set_surrounding_word_caps(caps);
        e.set_input_category(unim::config::InputCategory::Korean);
        for k in [KeyCode::R, KeyCode::N, KeyCode::R] {
            e.press_key(k, ModifierState::default(), &config);
        }
        e.set_surrounding_text("국어교육".to_string(), 4, 4);
        assert!(!e.surrounding_stale());
        let captured = reset_engine_and_capture_commit(&mut e, &config, true, false, "gtk4-test");
        assert_eq!(captured.as_deref(), Some("국"));
        assert!(e.surrounding_stale());
    }

    /// 대상③ 마우스 확정(`SelectHanja`)은 `ReplaceSurrounding` 결과(앞 a·뒤 b·expect)로 나가고
    /// 교체 채널로 취급된다(키스트로크 버퍼 폐기 대상).
    #[test]
    fn select_hanja_surrounding_word_outcome_is_replace_surrounding() {
        use crate::service::{ReplaceSurrounding, SelectHanjaOutcome};
        let config = Config::default();
        let mut e = new_daemon_engine(&config, "gtk4-test");
        e.set_surrounding_word_caps(0x3);
        e.set_surrounding_text("국어교육".to_string(), 2, 2);
        e.press_key(KeyCode::F9, ModifierState::default(), &config);
        e.take_popup_action();
        assert_eq!(e.surrounding_word_span(), Some((2, 2)));

        let (outcome, replaced) = select_hanja_outcome(&mut e, 0);
        assert!(replaced);
        assert_eq!(
            outcome,
            SelectHanjaOutcome::ReplaceSurrounding(ReplaceSurrounding {
                delete_before: 2,
                delete_after: 2,
                commit_text: "國語敎育".to_string(),
                expect_text: "국어교육".to_string(),
            })
        );
        assert_eq!(drain_commit(&mut e), None, "CommitText 로는 나가지 않는다");
    }

    /// pull 경로에서 대상③ 후보가 소진되면 `closed_popup` — 서비스가 HidePopup 을 낸다.
    #[test]
    fn get_hanja_candidates_reports_closed_popup_on_exhaust() {
        let config = Config::default();
        let mut e = new_daemon_engine(&config, "gtk4-test");
        e.set_surrounding_word_caps(0x3);
        e.set_surrounding_text("국어교육".to_string(), 4, 4);
        // 후보 3건(국어교육·교육·육) — 열기와 순환은 닫힘이 아니다.
        for _ in 0..3 {
            assert!(!start_hanja_pull(&mut e));
            assert!(e.is_hanja_mode());
        }
        assert!(start_hanja_pull(&mut e), "소진 호출이 팝업을 닫았다");
        assert!(!e.is_hanja_mode());
        // 대상 없음 호출(이미 닫힘)은 닫힘이 아니다.
        assert!(!start_hanja_pull(&mut e));
    }

    /// 한자 모드가 아닐 때 늦게 도착한 CancelHanja 는 이모지 팝업 상태를 지우지 않는다.
    #[test]
    fn late_cancel_hanja_keeps_emoji_popup() {
        let config = Config::default();
        let mut e = new_daemon_engine(&config, "ibus-test");
        e.press_key(KeyCode::F9, ModifierState::default(), &config);
        assert!(!e.is_hanja_mode());
        assert!(e.is_emoji_popup_active());
        assert_eq!(cancel_hanja_if_active(&mut e), None);
        assert!(e.is_emoji_popup_active(), "이모지 팝업 상태가 보존된다");
    }

    /// 한자 모드였다면 종전처럼 정리하고 Some 을 돌려준다.
    #[test]
    fn cancel_hanja_if_active_cleans_hanja_mode() {
        let config = Config::default();
        let mut e = new_daemon_engine(&config, "gtk4-test");
        e.set_surrounding_word_caps(0x3);
        e.set_surrounding_text("국어교육".to_string(), 4, 4);
        assert!(!start_hanja_pull(&mut e));
        assert!(e.is_hanja_mode());
        assert!(cancel_hanja_if_active(&mut e).is_some());
        assert!(!e.is_hanja_mode());
    }

    /// CancelHanja RPC 가 원문을 재확정하면 그 글은 낱말 안 앞 글자다 — 이어 친 쌍자음을 풀지 않는다.
    #[test]
    fn cancel_hanja_recommit_counts_as_text_for_lone_double_unpack() {
        let mut config = Config::default();
        config.engine.korean.layout = "ko_3bul390".into();
        config.engine.korean.unpack_lone_double = unim::config::UnpackLoneDouble::On;
        let mut e = new_daemon_engine(&config, "gtk4-test");
        e.set_input_category(unim::config::InputCategory::Korean);
        let m = ModifierState::default();
        e.press_key(KeyCode::K, m, &config);
        e.press_key(KeyCode::F, m, &config);
        e.start_hanja_conversion();
        assert!(e.is_hanja_mode());
        assert_eq!(cancel_hanja_if_active(&mut e).as_deref(), Some("가"));
        e.clear_commit();
        for k in [KeyCode::K, KeyCode::K, KeyCode::Space] {
            e.press_key(k, m, &config);
        }
        assert_eq!(e.commit_str(), "ㄲ ", "앞 글자가 있으면 풀지 않는다");
        // 비교: 재확정이 없으면(리셋 직후) 풀어쓴다.
        let mut e = new_daemon_engine(&config, "gtk4-test");
        e.set_input_category(unim::config::InputCategory::Korean);
        e.reset();
        for k in [KeyCode::K, KeyCode::K, KeyCode::Space] {
            e.press_key(k, m, &config);
        }
        assert_eq!(e.commit_str(), "ㄱㄱ ");
    }

    /// IBus 호환 컨텍스트는 능력을 선언하지 않는다 → 대상③ 은 꺼져 있다(종전 동작).
    #[test]
    fn ibus_context_has_no_caps() {
        let config = Config::default();
        let mut e = new_daemon_engine(&config, "ibus-test");
        assert_eq!(e.surrounding_word_caps(), 0);
        e.set_surrounding_text("국어교육".to_string(), 4, 4);
        e.press_key(KeyCode::F9, ModifierState::default(), &config);
        assert!(!e.is_hanja_mode());
        assert!(e.is_emoji_popup_active());
    }

    // === 상용구 호스트 배선 ===

    fn snippet_payload(delete_text: &str, insert: &str) -> SnippetReplacement {
        SnippetReplacement {
            kind: unim::input_engine::SnippetReplaceKind::Expand,
            delete_text: delete_text.to_string(),
            delete_chars: delete_text.chars().count() as u32,
            insert: insert.to_string(),
        }
    }

    /// 교체 프레임은 `(글자 수, 넣을 글, "")` 이고, 바이트 수는 Wayland 일 때만 정확히 실린다.
    #[test]
    fn snippet_frame_carries_exact_bytes_only_for_wayland() {
        // "주소." = 한글 2자(6B) + ASCII 1자.
        let r = snippet_payload("주소.", "서울 😀");
        let (frame, bytes) = snippet_frame(&r, false);
        assert_eq!(frame, (3, "서울 😀".to_string(), String::new()));
        assert_eq!(bytes, None);
        let (frame, bytes) = snippet_frame(&r, true);
        assert_eq!(frame.0, 3, "글자 수는 그대로");
        assert_eq!(bytes, Some(7));
    }

    #[test]
    fn wayland_context_detection_uses_frontend_name_then_window_id() {
        let mut fronts = HashMap::new();
        let mut wins = HashMap::new();
        assert!(!is_wayland_context(&fronts, &wins, 1));
        wins.insert(1, "unim-wayland".to_string());
        assert!(is_wayland_context(&fronts, &wins, 1));
        fronts.insert(2, "Wayland".to_string());
        assert!(is_wayland_context(&fronts, &wins, 2));
        fronts.insert(3, "GTK4".to_string());
        wins.insert(3, "app".to_string());
        assert!(!is_wayland_context(&fronts, &wins, 3));
    }

    /// 켜짐 = 설정 켜짐 + 교체 가능 프런트(IBus 호환 제외) + 제외 앱 아님(대소문자 무시).
    #[test]
    fn apply_snippet_host_gates_enabled() {
        let mut config = Config::default();
        config.engine.snippet.exclude_apps = vec!["Blocked-App".to_string()];

        let e = new_daemon_engine(&config, "gtk4-test");
        assert!(e.snippet_enabled(), "일반 컨텍스트는 켜짐");

        let e = new_daemon_engine(&config, "ibus-firefox-3");
        assert!(!e.snippet_enabled(), "IBus 호환은 교체 페이로드를 버리므로 끔");

        let mut e = new_daemon_engine(&config, "blocked-app:win-1");
        assert!(!e.snippet_enabled(), "제외 앱은 끔");

        // 앱 전환(FocusIn 재판정): 같은 엔진이 제외 앱 ↔ 일반 앱을 오간다.
        apply_snippet_host(&mut e, &config, "blocked-app:win-1");
        assert!(!e.snippet_enabled());
        apply_snippet_host(&mut e, &config, "other:win-2");
        assert!(e.snippet_enabled());

        config.engine.snippet.enabled = false;
        apply_snippet_host(&mut e, &config, "other:win-2");
        assert!(!e.snippet_enabled(), "설정 꺼짐");
    }

    /// 엔진이 재생성되는 FocusOut·Reset 경로는 꼬리를 비운다(커서 앞 글을 모른다).
    #[test]
    fn reset_capture_clears_snippet_tail() {
        let config = Config::default();
        let mut e = new_daemon_engine(&config, "gtk4-test");
        e.set_input_category(unim::config::InputCategory::English);
        e.press_key(KeyCode::A, ModifierState::default(), &config);
        assert_eq!(e.snippet_tail(), "a");
        reset_engine_and_capture_commit(&mut e, &config, true, false, "gtk4-test");
        assert_eq!(e.snippet_tail(), "");
    }
}
