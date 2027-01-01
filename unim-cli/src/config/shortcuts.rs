//! 단축키 목록의 해석과 충돌 안내.
//!
//! 표기는 엔진 함수로만 읽는다 — 여기서 따로 해석하면 엔진이 받는 표기를 거절하거나 그 반대가 된다.
//! 엔진이 못 읽는 이름은 저장하지 않는다(저장하면 단축키가 조용히 안 먹는다).

use super::registry::parse_list;
use crate::output::CliError;
use rust_i18n::t;
use unim::config::Config;
use unim::input_engine::InputEngine;
use unim::keycode::KeyCode;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Role {
    /// 한/영 전환. 키 하나만 받고 조합(`Ctrl+X`)은 안 된다.
    Toggle,
    /// 한자·특수문자. 위와 같다.
    Hanja,
    /// 자동 영문 전환(`key:Escape`, `char:/`).
    AutoEnglish,
    Typefix,
    Voice,
    ScreenKeyboard,
    Keypad,
    SnippetRegister,
    SnippetUndo,
}

pub fn parse(role: Role, value: &str) -> Result<Vec<String>, CliError> {
    let keys = parse_list(value)?;
    let (valid, hint): (fn(&str) -> bool, _) = match role {
        Role::Toggle | Role::Hanja => (|k| InputEngine::parse_switch_key(k).is_some(), "switch_key_hint"),
        Role::AutoEnglish => (InputEngine::is_valid_auto_english_key, "auto_english_key_hint"),
        _ => (|k| InputEngine::parse_atf_hotkey(k).is_some(), "hotkey_hint"),
    };
    if let Some(bad) = keys.iter().find(|k| !valid(k)) {
        return Err(CliError::new("invalid_value", t!("unknown_shortcut", key = bad)).hint(t!(hint)));
    }
    // 비우면 그 기능을 쓸 길이 없어지는 목록이다. 나머지는 비우면 "사용 안 함"이다.
    if keys.is_empty() && matches!(role, Role::Toggle | Role::Hanja | Role::AutoEnglish) {
        return Err(CliError::new("invalid_value", t!("shortcut_required")).hint(t!(hint)));
    }
    Ok(keys)
}

/// `keys` 가 `role` 에 지정됐을 때 알려 줄 점.
pub fn warnings(role: Role, keys: &[String], config: &Config) -> Vec<String> {
    match role {
        // 문자 트리거(`char:/`)가 정상 용법이라 충돌이라는 개념이 없다.
        Role::AutoEnglish => Vec::new(),
        Role::Toggle | Role::Hanja => switch_warnings(role, keys, config),
        _ => hotkey_warnings(role, keys, config),
    }
}

fn hotkeys(config: &Config, role: Role) -> Vec<&String> {
    let e = &config.engine;
    match role {
        Role::Typefix => e
            .auto_typefix
            .toggle_enabled_keys
            .iter()
            .chain(&e.auto_typefix.toggle_forward_keys)
            .chain(&e.auto_typefix.toggle_reverse_keys)
            .collect(),
        Role::Voice => e.voice.toggle_keys.iter().collect(),
        Role::ScreenKeyboard => e.screen_keyboard_keys.iter().collect(),
        Role::Keypad => e.keypad_keys.iter().collect(),
        Role::SnippetRegister => e.snippet.register_keys.iter().collect(),
        Role::SnippetUndo => e.snippet.undo_keys.iter().collect(),
        Role::Toggle => e.toggle_keys.iter().collect(),
        Role::Hanja => e.hanja_keys.iter().collect(),
        Role::AutoEnglish => Vec::new(),
    }
}

/// 지정하면 그 키로 글을 칠 수 없게 되는가.
fn types_text(code: KeyCode) -> bool {
    code.is_character_key() || matches!(code, KeyCode::Enter | KeyCode::Backspace | KeyCode::Tab | KeyCode::Delete)
}

fn hotkey_warnings(role: Role, keys: &[String], config: &Config) -> Vec<String> {
    let others: Vec<_> = [Role::Typefix, Role::Voice, Role::ScreenKeyboard, Role::Keypad, Role::SnippetRegister, Role::SnippetUndo]
        .into_iter()
        .filter(|r| *r != role)
        .flat_map(|r| hotkeys(config, r))
        .filter_map(|k| InputEngine::parse_atf_hotkey(k))
        .collect();
    let switches: Vec<_> = hotkeys(config, Role::Toggle)
        .into_iter()
        .chain(hotkeys(config, Role::Hanja))
        .filter_map(|k| InputEngine::parse_switch_key(k))
        .collect();
    let mut out = Vec::new();
    for name in keys {
        let Some(hotkey) = InputEngine::parse_atf_hotkey(name) else { continue };
        // 수정자가 붙으면 맨 키와 갈린다: `Shift+F9` 는 한자 키 `F9` 와 함께 쓸 수 있다.
        if hotkey.is_bare() && types_text(hotkey.code) {
            out.push(t!("shortcut_warn_input_key", key = name).to_string());
        }
        if others.contains(&hotkey) || (hotkey.is_bare() && switches.contains(&hotkey.code)) {
            out.push(t!("shortcut_warn_duplicate", key = name).to_string());
        }
    }
    out
}

fn switch_warnings(role: Role, keys: &[String], config: &Config) -> Vec<String> {
    let opposite = if role == Role::Toggle { Role::Hanja } else { Role::Toggle };
    let mut taken: Vec<KeyCode> =
        hotkeys(config, opposite).into_iter().filter_map(|k| InputEngine::parse_switch_key(k)).collect();
    taken.extend(
        [Role::Typefix, Role::Voice, Role::ScreenKeyboard, Role::Keypad, Role::SnippetRegister, Role::SnippetUndo]
            .into_iter()
            .flat_map(|r| hotkeys(config, r))
            .filter_map(|k| InputEngine::parse_atf_hotkey(k))
            .filter(unim::input_engine::AtfHotkey::is_bare)
            .map(|h| h.code),
    );
    let mut out = Vec::new();
    for name in keys {
        let Some(code) = InputEngine::parse_switch_key(name) else { continue };
        if types_text(code) {
            out.push(t!("shortcut_warn_input_key", key = name).to_string());
        }
        if taken.contains(&code) {
            out.push(t!("shortcut_warn_duplicate", key = name).to_string());
        }
    }
    out
}
