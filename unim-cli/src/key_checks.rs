//! 단축키·전환키 설정값 점검

use rust_i18n::t;
use unim::config::Config as UnimConfig;

/// ATF 토글 핫키 값(키 이름 목록)을 검증해 경고 목록과 `Unknown` 포함 여부를 돌려준다.
///
/// 차단하지 않고 경고만 낸다(`toggle_keys` 규약과 정합 — 저장은 호출부에서 그대로 수행).
/// * 파싱 불가 표기 → 오타/미지원 경고. 호출부는 이 경우 성공 에코를 억제한다.
/// * 수정자 없는 문자·편집키(A~Z, Space/Enter/Backspace/Tab/Delete) → 그 키로 입력이
///   불가능해지는 풋건 경고. 수정자 조합(`Ctrl+A` 등)은 맨 키 입력을 막지 않으므로 제외.
/// * 기존 한/영(`toggle_keys`)·한자(`hanja_keys`) 키와 중복 → 역할 충돌 경고.
///   수정자가 붙으면 맨 키와 갈리므로(`Shift+F9` vs `F9`) 충돌이 아니다.
///
/// 표기 해석은 엔진의 `parse_atf_hotkey` 를 그대로 쓴다 — CLI 가 자체 파싱하면
/// 엔진이 받아들이는 표기를 CLI 가 오탐하는 어긋남이 생긴다(실제로 `Shift+F9` 가
/// Unknown 으로 보고되던 버그의 원인).
pub(super) fn atf_hotkey_warnings(keys: &[String], config: &UnimConfig) -> (Vec<String>, bool) {
    // 오타 교정 키를 지정할 때: 음성 입력 토글 단축키와의 충돌을 본다(ATF 3목록끼리는 종전대로 안 본다).
    hotkey_warnings_impl(keys, config, HotkeyRole::Atf)
}

/// 음성 입력 토글 단축키 값을 검증한다 — `atf_hotkey_warnings` 와 같은 표기·풋건·중복 규칙에
/// 더해, 오타 교정 토글 단축키 3종과 같은 조합이면 충돌 경고를 낸다.
pub(super) fn voice_hotkey_warnings(keys: &[String], config: &UnimConfig) -> (Vec<String>, bool) {
    hotkey_warnings_impl(keys, config, HotkeyRole::Voice)
}

/// 토글형 단축키(오타 교정·음성 입력)가 지정될 역할 — 충돌 대상 선택에 쓴다.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum HotkeyRole {
    Atf,
    Voice,
    SnippetRegister,
    SnippetUndo,
}

pub(super) fn hotkey_warnings_impl(
    keys: &[String],
    config: &UnimConfig,
    role: HotkeyRole,
) -> (Vec<String>, bool) {
    use unim::input_engine::InputEngine;
    use unim::keycode::KeyCode;
    // 같은 조합(수정자까지 정확 일치)이 이미 지정된 **다른 기능**의 토글 단축키 목록.
    // 지금 교체되는 같은 역할의 목록은 제외한다(호출부는 대입 **전**에 부른다).
    let atf = &config.engine.auto_typefix;
    let snippet = &config.engine.snippet;
    let other_hotkeys: Vec<_> = match role {
        HotkeyRole::Atf => config
            .engine
            .voice
            .toggle_keys
            .iter()
            .chain(snippet.register_keys.iter())
            .chain(snippet.undo_keys.iter())
            .collect::<Vec<_>>(),
        HotkeyRole::Voice => atf
            .toggle_enabled_keys
            .iter()
            .chain(atf.toggle_forward_keys.iter())
            .chain(atf.toggle_reverse_keys.iter())
            .chain(snippet.register_keys.iter())
            .chain(snippet.undo_keys.iter())
            .collect(),
        HotkeyRole::SnippetRegister => atf
            .toggle_enabled_keys
            .iter()
            .chain(atf.toggle_forward_keys.iter())
            .chain(atf.toggle_reverse_keys.iter())
            .chain(config.engine.voice.toggle_keys.iter())
            .chain(snippet.undo_keys.iter())
            .collect(),
        HotkeyRole::SnippetUndo => atf
            .toggle_enabled_keys
            .iter()
            .chain(atf.toggle_forward_keys.iter())
            .chain(atf.toggle_reverse_keys.iter())
            .chain(config.engine.voice.toggle_keys.iter())
            .chain(snippet.register_keys.iter())
            .collect(),
    }
    .into_iter()
    .filter_map(|k| InputEngine::parse_atf_hotkey(k))
    .collect();
    let mut warnings = Vec::new();
    let mut any_unknown = false;
    for name in keys {
        let Some(hotkey) = InputEngine::parse_atf_hotkey(name) else {
            any_unknown = true;
            warnings.push(t!("atf_hotkey_warn_unknown", key = name.clone()).to_string());
            continue;
        };
        let has_modifier = !hotkey.is_bare();
        let kc = hotkey.code;
        let is_input_key = kc.is_character_key()
            || matches!(
                kc,
                KeyCode::Enter | KeyCode::Backspace | KeyCode::Tab | KeyCode::Delete
            );
        if is_input_key && !has_modifier {
            warnings.push(t!("atf_hotkey_warn_input_key", key = name.clone()).to_string());
        }
        // 중복 판정도 수정자까지 본다 — `Shift+F9` 같은 조합은 한자키 `F9` 와 공존한다.
        let dup = !has_modifier
            && config
                .engine
                .toggle_keys
                .iter()
                .chain(config.engine.hanja_keys.iter())
                .any(|k| KeyCode::from_name(k) == kc);
        if dup {
            warnings.push(t!("atf_hotkey_warn_duplicate", key = name.clone()).to_string());
        }
        if other_hotkeys.contains(&hotkey) {
            warnings.push(t!("hotkey_warn_duplicate_toggle", key = name.clone()).to_string());
        }
    }
    (warnings, any_unknown)
}

/// 한/영 전환키·한자키가 지정될 역할 — 경고 문구 선택과 중복 판정 대상 결정에 쓴다.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum SwitchKeyRole {
    Toggle,
    Hanja,
}

/// 한/영 전환키(`toggle_keys`)·한자키(`hanja_keys`) 목록을 검증해 경고 목록과
/// `Unknown` 포함 여부를 돌려준다.
///
/// 정책은 `atf_hotkey_warnings` 와 동일 — 차단하지 않고 경고만 내며, 호출부는
/// `any_unknown` 이면 성공 에코를 억제한다. 표기 해석은 엔진 `parse_switch_key` 를
/// 그대로 쓴다(CLI 자체 파싱 금지 — 엔진과 어긋나면 오탐이 난다).
///
/// * 파싱 불가 → `switch_key_warn_unknown`. 이 두 필드는 ATF 핫키와 달리 조합 표기
///   (`Ctrl+X`)를 지원하지 않으므로 문구도 전용이다.
/// * **다른 역할**(반대편 전환키 + 수정자 없는 ATF 토글 키)과 중복 →
///   `switch_key_warn_duplicate`. 같은 역할의 기존 목록은 지금 교체되는 값이므로
///   비교 대상에서 뺀다(호출부는 대입 **전**에 이 함수를 부른다).
pub(super) fn switch_key_warnings(
    keys: &[String],
    role: SwitchKeyRole,
    config: &UnimConfig,
) -> (Vec<String>, bool) {
    use unim::input_engine::InputEngine;
    use unim::keycode::KeyCode;
    let mut warnings = Vec::new();
    let mut any_unknown = false;

    // 반대편 역할의 전환키 목록 (같은 역할은 지금 교체되므로 제외).
    let other_switch: &[String] = match role {
        SwitchKeyRole::Toggle => &config.engine.hanja_keys,
        SwitchKeyRole::Hanja => &config.engine.toggle_keys,
    };

    for name in keys {
        let Some(code) = InputEngine::parse_switch_key(name) else {
            any_unknown = true;
            warnings.push(t!("switch_key_warn_unknown", key = name.clone()).to_string());
            continue;
        };
        // 문자·편집 키 풋건 — ATF 의 `is_input_key` 와 동일 판정식.
        // ATF 와 달리 `has_modifier` 항이 없다: 전환키/한자키는 조합 표기를 지원하지 않아
        // (`parse_switch_key`) 애초에 수정자가 붙은 표기는 위에서 unknown 으로 걸러진다.
        // 수정자 키 자체(RightAlt/LeftShift 등)는 `is_character_key()` 가 false 이고
        // 편집 키 목록에도 없어 오탐되지 않는다 — 출하 기본값 `["Korean", "RightAlt"]`,
        // `["Hanja", "F9"]` 는 경고 0 (기존 회귀 가드 테스트가 고정).
        let is_input_key = code.is_character_key()
            || matches!(
                code,
                KeyCode::Enter | KeyCode::Backspace | KeyCode::Tab | KeyCode::Delete
            );
        if is_input_key {
            warnings.push(t!("switch_key_warn_input_key", key = name.clone()).to_string());
        }
        // 반대편 전환키와의 중복.
        let dup_switch = other_switch
            .iter()
            .any(|k| InputEngine::parse_switch_key(k) == Some(code));
        // ATF·음성 입력 토글 핫키와의 중복 — 수정자가 붙은 조합(`Shift+F9`)은 맨 키와 갈리므로 제외.
        let dup_atf = config
            .engine
            .auto_typefix
            .toggle_enabled_keys
            .iter()
            .chain(config.engine.auto_typefix.toggle_forward_keys.iter())
            .chain(config.engine.auto_typefix.toggle_reverse_keys.iter())
            .chain(config.engine.voice.toggle_keys.iter())
            .filter_map(|k| InputEngine::parse_atf_hotkey(k))
            .any(|h| {
                h.code == code && h.is_bare()
            });
        if dup_switch || dup_atf {
            warnings.push(t!("switch_key_warn_duplicate", key = name.clone()).to_string());
        }
    }
    (warnings, any_unknown)
}

/// 자동 영문 전환 트리거 표기를 검증해 경고 목록과 무효 표기 포함 여부를 돌려준다.
///
/// 표기 체계(`key:`/`char:`/legacy)가 달라 전용 문구를 쓴다 — ATF 문구를 재활용하면
/// 사용자를 오도한다. 판정은 엔진 `is_valid_auto_english_key` 단일 진실 공급원.
/// 중복·풋건 판정은 하지 않는다(문자 트리거 `char:/` 가 정상 용법이므로 풋건 개념이
/// 성립하지 않는다).
pub(super) fn auto_english_key_warnings(keys: &[String]) -> (Vec<String>, bool) {
    use unim::input_engine::InputEngine;
    let mut warnings = Vec::new();
    let mut any_unknown = false;
    for name in keys {
        if !InputEngine::is_valid_auto_english_key(name) {
            any_unknown = true;
            warnings.push(t!("auto_english_key_warn_unknown", key = name.clone()).to_string());
        }
    }
    (warnings, any_unknown)
}

/// 목록의 **모든** 항목이 파서에서 거부되는지 — 필수 키 목록이 통째로 비는 저장을 차단.
///
/// 부분 무효는 경고 후 저장(warn-not-block)하지만, 전 항목 무효는 엔진 파서가 전부
/// 걸러 빈 목록 저장과 결과가 같아진다(예: `toggle_keys` 전무효 → 한/영 전환 불능).
/// 명시적 빈 목록이 "At least one key required" 하드 에러인 것과 동일하게 반려한다.
/// ATF 토글 3종은 빈 목록이 정상 옵트아웃이므로 이 검사를 적용하지 않는다.
pub(super) fn all_keys_invalid(keys: &[String], is_valid: impl Fn(&str) -> bool) -> bool {
    !keys.is_empty() && keys.iter().all(|k| !is_valid(k))
}

/// 엔진 단축키 표기(`parse_atf_hotkey`)로 읽을 수 없는 첫 항목.
pub(super) fn first_unparseable_hotkey(keys: &[String]) -> Option<&String> {
    keys.iter()
        .find(|k| unim::input_engine::InputEngine::parse_atf_hotkey(k).is_none())
}
