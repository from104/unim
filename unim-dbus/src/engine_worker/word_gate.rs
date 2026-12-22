//! 단어 모드 게이트 — 컨텍스트별로 단어 단위 조합을 켤지 정한다.

use std::collections::HashMap;
use unim::config::{CommitUnit, Config};
use unim::input_engine::InputEngine;
use unim::unim_log;

/// `window_id`에서 앱 식별자를 추출합니다.
/// 형식: "`app_name:window_specific_id`" → "`app_name`"
/// ':' 가 없으면 `window_id` 전체를 `app_id`로 사용합니다.
pub(super) fn extract_app_id(window_id: &str) -> &str {
    window_id.split(':').next().unwrap_or(window_id)
}

/// 단어 단위(라이브 조합) 모드를 강제로 제외하는 터미널·멀티플렉서 `app_id` 목록
/// (소문자 정확일치 비교 대상).
///
/// config 가 아니라 **데몬 상수**인 이유: 터미널 preedit 은 미검증/취약하고(보고서 §4.2),
/// 안전장치를 사용자 실수로 풀 수 없게 하기 위함이다. `app_id` 는 `window_id` 의 ':' 앞부분
/// (prgname 또는 `wm_class`)이며, [`word_gate_verdict`] 가 `eq_ignore_ascii_case` 로 비교한다.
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
pub(super) enum WordGateVerdict {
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
///   XIM `FocusIn`(`xim-win-` 접두)는 preedit 미검증/앱 식별 불가라
///   [`WordGateVerdict::FrontendExcluded`].
/// - **앱 제외**: `app_id` 가 [`TERMINAL_DENY`] 에 있으면
///   [`WordGateVerdict::TerminalDenied`](터미널 preedit 취약).
/// - `Smart` 인데 `word_mode_apps` 정확일치(대소문자 무시) 미포함 →
///   [`WordGateVerdict::NotInWordModeApps`].
/// - 위 제외를 모두 통과하면 [`WordGateVerdict::Allowed`].
///
/// `client_name` 은 프런트 종류 식별자다. 데몬 경로에서는 공유
/// `EngineRequest::CreateContext` variant 에 필드를 추가할 수 없어(비소유 `ibus_compat`
/// 호출부가 깨짐 — `MASTER_PLAN` §1 파일 소유권), 컨텍스트별 `context_windows`(`window_id`)를
/// 프런트 식별에 그대로 사용한다. XIM/Wayland 프런트는 `window_id` 를 각 client 상수와 동일하게
/// 보내므로(`unim-frontends/{xim,wayland}`) 배제 결과가 실 `client_name` 사용과 동치다.
/// 순수 함수라 진리표 단위테스트로 검증한다.
pub(super) fn word_gate_verdict(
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
pub(super) fn desired_word_mode(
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
        .is_ok_and(|p| p.moachigi.is_some())
}

/// 컨텍스트의 `window_id·config` 로부터 word 게이트 **판정 사유**를 계산한다.
///
/// `window_id` 미등록 컨텍스트면 `None`(보수적으로 음절 — 로그도 생략).
/// [`context_desired_word_mode`] 와 `[WordGate]` 로깅이 공유하는 단일 판정 지점이다.
/// `client_name` 은 위 설계대로 `window_id` 를 그대로 전달한다.
pub(super) fn context_word_gate_verdict(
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

/// 컨텍스트의 `window_id`(및 config)로부터 word 모드 게이트 `desired` 를 계산한다.
///
/// `window_id` 미등록 컨텍스트면 보수적으로 `false`(음절).
/// [`context_word_gate_verdict`] 의 `== Allowed` 위임(시그니처·호출부 불변).
pub(super) fn context_desired_word_mode(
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
pub(super) fn log_word_gate(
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
pub(super) fn apply_word_gate(engine: &mut InputEngine, desired: bool) {
    if engine.is_word_mode() != desired {
        engine.set_word_mode(desired);
    }
}
