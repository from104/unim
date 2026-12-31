//! 설정 키 표. `config` 의 모든 명령이 이 표 하나를 본다 — 키를 더하려면 여기에 한 줄,
//! `locales/app.yml` 에 설명(`key.<이름>`) 하나를 더한다.
//!
//! 약속: `get` 이 돌려준 값을 [`to_argument`] 로 바꿔 `set` 에 넣으면 같은 값이 된다.

use super::shortcuts::{self, Role};
use crate::output::CliError;
use crate::text;
use rust_i18n::t;
use serde_json::{Value, json};
use std::fmt::Display;
use std::ops::RangeInclusive;
use std::str::FromStr;
use unim::config::{
    AUTO_TYPEFIX_ENG_MIN_LENGTH_MAX, AUTO_TYPEFIX_ENG_MIN_LENGTH_MIN, AUTO_TYPEFIX_KOR_THRESHOLD_MAX,
    AUTO_TYPEFIX_KOR_THRESHOLD_MIN, AUTO_TYPEFIX_OBSERVATION_TIMEOUT_MAX, AUTO_TYPEFIX_OBSERVATION_TIMEOUT_MIN,
    AUTO_TYPEFIX_TENTATIVE_EXPIRY_MAX, AUTO_TYPEFIX_TENTATIVE_EXPIRY_MIN, AUTO_TYPEFIX_TIME_WINDOW_MAX,
    AUTO_TYPEFIX_TIME_WINDOW_MIN, AppRule, AtfMethod, CommitUnit, Config, ENGLISH_LAYOUT_BUILTINS, HanjaOutputFormat,
    InputCategory, KeypadArrangement, KoreanConfig, ModeSharingMode, NOTIFY_DURATION_MAX, NOTIFY_DURATION_MIN,
    NOTIFY_EVENT_NAMES, NotifyCorner, NotifyLanguage, UnpackLoneDouble, VoiceBackend, VoiceEngine, VoiceKeyInterrupt,
    VoiceModel, normalize_english_layout_name,
};
use unim::keystroke::profile::{ProfileRegistry, resolve_inherits};
use unim::keystroke::user_english_layouts;
use unim::voice_models;

type Setter = Result<(), CliError>;

pub struct Key {
    pub name: &'static str,
    /// [`GROUPS`] 중 하나.
    pub group: &'static str,
    /// 값의 모양: `bool`·`choice`·`integer`·`list`·`text`·`json`.
    pub kind: &'static str,
    /// 받는 값(범위는 `2-6` 꼴). 자유 형식이면 비어 있다.
    pub allowed: fn() -> Vec<String>,
    pub get: fn(&Config) -> Value,
    pub set: fn(&mut Config, &str) -> Setter,
    /// 저장은 하지만 알려 줄 점.
    pub check: fn(&Config) -> Vec<String>,
}

impl Key {
    const fn new(
        group: &'static str,
        name: &'static str,
        kind: &'static str,
        allowed: fn() -> Vec<String>,
        get: fn(&Config) -> Value,
        set: fn(&mut Config, &str) -> Setter,
    ) -> Self {
        Self { name, group, kind, allowed, get, set, check: |_| Vec::new() }
    }

    const fn check(mut self, check: fn(&Config) -> Vec<String>) -> Self {
        self.check = check;
        self
    }

    pub fn description(&self) -> String {
        t!(format!("key.{}", self.name)).to_string()
    }
}

/// `on`/`off` 키.
macro_rules! flag {
    ($group:literal, $name:literal, $($field:ident).+) => {
        Key::new($group, $name, "bool", || words(&["true", "false"]), |c| json!(c.engine.$($field).+), |c, v| {
            c.engine.$($field).+ = parse_bool(v)?;
            Ok(())
        })
    };
}

/// 범위가 있는 정수 키.
macro_rules! int {
    ($group:literal, $name:literal, $($field:ident).+, $min:expr, $max:expr) => {
        Key::new($group, $name, "integer", || vec![format!("{}-{}", $min, $max)], |c| json!(c.engine.$($field).+), |c, v| {
            c.engine.$($field).+ = parse_int(v, $min..=$max)?;
            Ok(())
        })
    };
}

/// 이름이 정해진 값 중 하나를 고르는 키. 표는 `(이름, 값, 별칭)`.
macro_rules! choice {
    ($group:literal, $name:literal, $($field:ident).+, $table:expr) => {
        Key::new(
            $group,
            $name,
            "choice",
            || $table.iter().map(|(name, ..)| (*name).to_string()).collect(),
            |c| json!($table.iter().find(|(_, v, _)| *v == c.engine.$($field).+).map(|(name, ..)| *name)),
            |c, v| {
                c.engine.$($field).+ = pick(v, $table)?;
                Ok(())
            },
        )
    };
}

/// 코어에 `parse`·`as_str` 이 있는 열거형 키.
macro_rules! named {
    ($group:literal, $name:literal, $($field:ident).+, $ty:ty, $allowed:expr) => {
        Key::new($group, $name, "choice", || words($allowed), |c| json!(c.engine.$($field).+.as_str()), |c, v| {
            c.engine.$($field).+ = <$ty>::parse(v).ok_or_else(|| invalid(v, words($allowed)))?;
            Ok(())
        })
    };
}

/// 단축키 목록 키.
macro_rules! shortcut {
    ($group:literal, $name:literal, $($field:ident).+, $role:expr) => {
        Key::new($group, $name, "list", Vec::new, |c| json!(c.engine.$($field).+), |c, v| {
            c.engine.$($field).+ = shortcuts::parse($role, v)?;
            Ok(())
        })
        .check(|c| shortcuts::warnings($role, &c.engine.$($field).+, c))
    };
}

/// 형식 검사가 없는 목록 키.
macro_rules! list {
    ($group:literal, $name:literal, $($field:ident).+) => {
        Key::new($group, $name, "list", Vec::new, |c| json!(c.engine.$($field).+), |c, v| {
            c.engine.$($field).+ = parse_app_list(v)?;
            Ok(())
        })
    };
}

pub const GROUPS: &[&str] = &["layout", "mode", "hanja", "typefix", "snippet", "voice", "notify"];

type Choices<T> = &'static [(&'static str, T, &'static [&'static str])];

const CATEGORIES: Choices<InputCategory> = &[
    ("korean", InputCategory::Korean, &["ko", "한글", "한국어"]),
    ("english", InputCategory::English, &["en", "영문", "영어"]),
];
const SHARING: Choices<ModeSharingMode> =
    &[("global", ModeSharingMode::Global, &["전역"]), ("per-app", ModeSharingMode::PerApp, &["perapp", "앱별"])];
const UNITS: Choices<CommitUnit> = &[
    ("syllable", CommitUnit::Syllable, &["음절"]),
    ("word", CommitUnit::Word, &["단어"]),
    ("smart", CommitUnit::Smart, &["스마트"]),
];
const HANJA_FORMATS: Choices<HanjaOutputFormat> = &[
    ("hanja", HanjaOutputFormat::Hanja, &["한자"]),
    ("hangul-hanja", HanjaOutputFormat::HangulHanja, &["한글한자"]),
    ("hanja-hangul", HanjaOutputFormat::HanjaHangul, &["한자한글"]),
];

/// 고급 키에서 "자판이 정한 대로"를 뜻하는 값.
const DEFAULT: &str = "default";

pub static KEYS: &[Key] = &[
    Key::new("layout", "korean-layout", "choice", korean_layouts, |c| json!(c.engine.korean.layout), set_korean_layout),
    Key::new(
        "layout",
        "korean-active-rule-sets",
        "list",
        || words(&[DEFAULT]),
        |c| json!(c.engine.korean.active_rule_sets),
        set_rule_sets,
    ),
    Key::new("layout", "korean-bidirectional-combine", "choice", || words(&[DEFAULT, "true", "false"]), |c| {
        json!(c.engine.korean.bidirectional_combine)
    }, |c, v| {
        c.engine.korean.bidirectional_combine = if is_default(v) {
            None
        } else {
            Some(parse_bool(v).map_err(|_| invalid(v, words(&[DEFAULT, "true", "false"])))?)
        };
        Ok(())
    }),
    Key::new("layout", "korean-chord-window-ms", "integer", chord_window, |c| {
        json!(c.engine.korean.chord_window_ms)
    }, |c, v| {
        c.engine.korean.chord_window_ms = if is_default(v) {
            None
        } else {
            let ms = v.trim().parse().ok().filter(|ms| KoreanConfig::validate_chord_window_ms(Some(*ms)).is_ok());
            Some(ms.ok_or_else(|| invalid(v, chord_window()))?)
        };
        Ok(())
    }),
    flag!("layout", "korean-vowel-pull-stretch-cancel", korean.vowel_pull.stretch_cancel),
    named!("layout", "korean-unpack-lone-double", korean.unpack_lone_double, UnpackLoneDouble, &["layout", "on", "off"]),
    Key::new("layout", "korean-keypad-layout", "choice", keypad_layouts, |c| {
        let name = &c.engine.korean.keypad_layout;
        json!(if name.is_empty() { "off" } else { name })
    }, |c, v| {
        let name = v.trim();
        let name = if name.eq_ignore_ascii_case("off") { "" } else { name };
        if !name.is_empty() && ProfileRegistry::new().find_keypad(name).is_none() {
            return Err(invalid(v, keypad_layouts()));
        }
        c.engine.set_keypad_layout(name);
        Ok(())
    }),
    named!("layout", "korean-keypad-arrangement", korean.keypad_arrangement, KeypadArrangement, &["position", "digit"]),
    Key::new("layout", "korean-keypad-repeat-timeout-ms", "integer", keypad_timeout, |c| {
        json!(c.engine.korean.keypad_repeat_timeout_ms)
    }, |c, v| {
        let ms = v.trim().parse().ok().filter(|ms| KoreanConfig::is_valid_keypad_timeout(*ms));
        c.engine.korean.keypad_repeat_timeout_ms = ms.ok_or_else(|| invalid(v, keypad_timeout()))?;
        Ok(())
    }),
    flag!("layout", "korean-keypad-popup", korean.keypad_popup),
    int!("layout", "korean-keypad-popup-opacity", korean.keypad_popup_opacity, 50, 100),
    Key::new("layout", "english-keypad", "bool", || words(&["true", "false"]), |c| json!(c.engine.english.keypad), |c, v| {
        c.engine.set_english_keypad(parse_bool(v)?);
        Ok(())
    }),
    Key::new("layout", "english-layout", "choice", english_layouts, |c| {
        json!(c.engine.english.layout)
    }, |c, v| {
        c.engine.english.layout = english_layout(v)?;
        Ok(())
    }),
    shortcut!("mode", "toggle-keys", toggle_keys, Role::Toggle),
    choice!("mode", "default-category", default_category, CATEGORIES),
    choice!("mode", "mode-sharing", mode_sharing, SHARING),
    choice!("mode", "commit-unit", korean.commit_unit, UNITS),
    list!("mode", "word-mode-apps", korean.word_mode_apps),
    Key::new("mode", "app-rules", "json", Vec::new, app_rules, set_app_rules),
    shortcut!("mode", "screen-keyboard-keys", screen_keyboard_keys, Role::ScreenKeyboard),
    flag!("mode", "keypad-enabled", keypad_enabled),
    shortcut!("mode", "keypad-keys", keypad_keys, Role::Keypad),
    flag!("mode", "auto-english", auto_english.enabled),
    shortcut!("mode", "auto-english-keys", auto_english.trigger_keys, Role::AutoEnglish),
    flag!("mode", "toggle-announce-beep", toggle_announce_beep),
    flag!("mode", "ignore-key-repeat", ignore_key_repeat),
    shortcut!("hanja", "hanja-keys", hanja_keys, Role::Hanja),
    choice!("hanja", "hanja-output-format", korean.hanja_output_format, HANJA_FORMATS),
    flag!("typefix", "auto-typefix", auto_typefix.enabled),
    named!(
        "typefix",
        "auto-typefix-method",
        auto_typefix.method,
        AtfMethod,
        &["model", "rules"]
    ),
    flag!("typefix", "auto-typefix-keyless", auto_typefix.keyless),
    flag!("typefix", "auto-typefix-forward", auto_typefix.forward),
    flag!("typefix", "auto-typefix-reverse", auto_typefix.reverse),
    shortcut!("typefix", "auto-typefix-toggle-keys", auto_typefix.toggle_enabled_keys, Role::Typefix),
    shortcut!("typefix", "auto-typefix-forward-toggle-keys", auto_typefix.toggle_forward_keys, Role::Typefix),
    shortcut!("typefix", "auto-typefix-reverse-toggle-keys", auto_typefix.toggle_reverse_keys, Role::Typefix),
    int!(
        "typefix",
        "auto-typefix-kor-threshold",
        auto_typefix.kor_syllable_threshold,
        AUTO_TYPEFIX_KOR_THRESHOLD_MIN,
        AUTO_TYPEFIX_KOR_THRESHOLD_MAX
    ),
    int!(
        "typefix",
        "auto-typefix-eng-min-length",
        auto_typefix.eng_word_min_length,
        AUTO_TYPEFIX_ENG_MIN_LENGTH_MIN,
        AUTO_TYPEFIX_ENG_MIN_LENGTH_MAX
    ),
    int!(
        "typefix",
        "auto-typefix-forward-time-window-ms",
        auto_typefix.forward_time_window_ms,
        AUTO_TYPEFIX_TIME_WINDOW_MIN,
        AUTO_TYPEFIX_TIME_WINDOW_MAX
    ),
    int!(
        "typefix",
        "auto-typefix-reverse-time-window-ms",
        auto_typefix.reverse_time_window_ms,
        AUTO_TYPEFIX_TIME_WINDOW_MIN,
        AUTO_TYPEFIX_TIME_WINDOW_MAX
    ),
    flag!("typefix", "auto-typefix-skip-english-word", auto_typefix.suppress.english_word),
    flag!("typefix", "auto-typefix-skip-complete-syllable", auto_typefix.suppress.complete_syllable),
    flag!("typefix", "auto-typefix-rollback-detection", auto_typefix.suppress.rollback),
    int!(
        "typefix",
        "auto-typefix-observation-timeout-secs",
        auto_typefix.observation_timeout_secs,
        AUTO_TYPEFIX_OBSERVATION_TIMEOUT_MIN,
        AUTO_TYPEFIX_OBSERVATION_TIMEOUT_MAX
    ),
    int!(
        "typefix",
        "auto-typefix-tentative-expiry-hours",
        auto_typefix.tentative_expiry_hours,
        AUTO_TYPEFIX_TENTATIVE_EXPIRY_MIN,
        AUTO_TYPEFIX_TENTATIVE_EXPIRY_MAX
    ),
    flag!("typefix", "auto-typefix-user-dict", auto_typefix.user_dict.enabled),
    flag!("snippet", "snippet-enabled", snippet.enabled),
    Key::new("snippet", "snippet-trigger", "text", Vec::new, |c| json!(c.engine.snippet.trigger), |c, v| {
        let max = unim::snippet::MAX_TRIGGER_CHARS;
        unim::snippet::validate_trigger(v)
            .map_err(|_| CliError::new("invalid_value", t!("snippet_trigger_invalid", max = max)))?;
        c.engine.snippet.trigger = v.to_string();
        Ok(())
    }),
    list!("snippet", "snippet-exclude-apps", snippet.exclude_apps),
    shortcut!("snippet", "snippet-register-keys", snippet.register_keys, Role::SnippetRegister),
    shortcut!("snippet", "snippet-undo-keys", snippet.undo_keys, Role::SnippetUndo),
    shortcut!("voice", "voice-toggle-keys", voice.toggle_keys, Role::Voice),
    Key::new("voice", "voice-engine", "choice", voice_engines, |c| json!(c.engine.voice.engine.as_str()), |c, v| {
        let engine = VoiceEngine::parse_selectable(v).ok_or_else(|| invalid(v, voice_engines()))?;
        let voice = &mut c.engine.voice;
        voice.engine = engine;
        // 다른 엔진의 모델을 골라 두었으면 자동으로 되돌린다(설정 앱과 같은 규칙).
        voice.model = voice_models::model_for_engine(engine, &voice.model);
        Ok(())
    }),
    Key::new("voice", "voice-model", "choice", voice_model_names, |c| json!(c.engine.voice.model.as_str()), |c, v| {
        let model = VoiceModel::parse(v).ok_or_else(|| invalid(v, voice_model_names()))?;
        let voice = &mut c.engine.voice;
        voice.engine = voice_models::engine_for_model(voice.engine, &model);
        voice.model = model;
        Ok(())
    }),
    named!("voice", "voice-backend", voice.backend, VoiceBackend, &["auto", "gpu", "cpu"]).check(|c| {
        let missing = c.engine.voice.backend == VoiceBackend::Gpu
            && unim_gui_common::voice_devices::probe().blocks_setting();
        advise(missing, || t!("voice_backend_no_gpu_warn").to_string())
    }),
    flag!("voice", "voice-bar-visible", voice.bar_visible),
    flag!("voice", "voice-beep", voice.beep),
    Key::new("voice", "voice-microphone", "text", Vec::new, |c| json!(c.engine.voice.microphone), |c, v| {
        let v = v.trim();
        if v.chars().any(char::is_control) || v.chars().count() > 256 {
            return Err(CliError::new("invalid_value", t!("voice_microphone_invalid")));
        }
        c.engine.voice.microphone = v.to_string();
        Ok(())
    })
    .check(|c| {
        let name = &c.engine.voice.microphone;
        let absent = !name.is_empty() && {
            let sources = unim_gui_common::audio_devices::list_sources();
            !sources.is_empty() && !sources.iter().any(|d| d.name == *name)
        };
        advise(absent, || t!("voice_microphone_unknown_warn", value = name).to_string())
    }),
    named!("voice", "voice-key-interrupt", voice.key_interrupt, VoiceKeyInterrupt, &["stop", "continue"]),
    flag!("notify", "notify-enabled", notify.enabled),
    int!("notify", "notify-duration-ms", notify.duration_ms, NOTIFY_DURATION_MIN, NOTIFY_DURATION_MAX),
    named!("notify", "notify-language", notify.language, NotifyLanguage, &["auto", "ko", "en"]),
    flag!("notify", "notify-show-text", notify.show_text)
        .check(|c| advise(c.engine.notify.show_text, || t!("notify_show_text_warning").to_string())),
    named!("notify", "notify-corner", notify.corner, NotifyCorner, &[
        "auto",
        "top_right",
        "bottom_right",
        "top_left",
        "bottom_left"
    ]),
    Key::new("notify", "notify-events", "list", || words(&NOTIFY_EVENT_NAMES), |c| json!(c.engine.notify.events), |c, v| {
        let mut events = parse_list(v)?;
        if let Some(bad) = events.iter().find(|e| !NOTIFY_EVENT_NAMES.contains(&e.as_str())) {
            return Err(invalid(bad, words(&NOTIFY_EVENT_NAMES)));
        }
        let mut seen = std::collections::HashSet::new();
        events.retain(|e| seen.insert(e.clone()));
        c.engine.notify.events = events;
        Ok(())
    }),
];

/// 이름으로 찾는다. `_` 와 `-`, 대소문자는 가리지 않는다.
pub fn find(name: &str) -> Result<&'static Key, CliError> {
    let wanted = name.trim().to_lowercase().replace('_', "-");
    KEYS.iter().find(|k| k.name == wanted).ok_or_else(|| {
        let e = CliError::new("unknown_key", t!("config_unknown_key", key = name)).exit(2);
        match text::closest(&wanted, KEYS.iter().map(|k| k.name)) {
            Some(near) => e.hint(t!("did_you_mean", name = near)),
            None => e.hint(t!("config_keys_hint")),
        }
    })
}

/// `config set` 에 그대로 넣을 수 있는 글로 바꾼다.
pub fn to_argument(value: &Value) -> String {
    match value {
        Value::Null => DEFAULT.to_string(),
        Value::String(s) => s.clone(),
        Value::Array(items) => {
            let plain: Option<Vec<&str>> = items.iter().map(Value::as_str).collect();
            match plain {
                // 쉼표가 든 항목(`char:,`)은 쉼표 목록으로 적을 수 없다.
                Some(p) if p.iter().all(|s| !s.contains(',') && !s.trim_start().starts_with('[')) => p.join(","),
                _ => value.to_string(),
            }
        }
        other => other.to_string(),
    }
}

pub fn invalid(value: &str, allowed: Vec<String>) -> CliError {
    let e = CliError::new("invalid_value", t!("invalid_value", value = value));
    match text::closest(value, allowed.iter().map(String::as_str)) {
        Some(near) => {
            let hint = t!("did_you_mean", name = near).to_string();
            e.allowed(allowed).hint(hint)
        }
        None => e.allowed(allowed),
    }
}

fn words(items: &[&str]) -> Vec<String> {
    items.iter().map(ToString::to_string).collect()
}

fn advise(on: bool, message: impl FnOnce() -> String) -> Vec<String> {
    if on { vec![message()] } else { Vec::new() }
}

fn is_default(v: &str) -> bool {
    v.trim().is_empty() || v.trim().eq_ignore_ascii_case(DEFAULT)
}

fn parse_bool(v: &str) -> Result<bool, CliError> {
    match v.trim().to_lowercase().as_str() {
        "true" | "on" | "1" | "yes" => Ok(true),
        "false" | "off" | "0" | "no" => Ok(false),
        _ => Err(invalid(v, words(&["true", "false"]))),
    }
}

fn parse_int<T: FromStr + PartialOrd + Display>(v: &str, range: RangeInclusive<T>) -> Result<T, CliError> {
    v.trim()
        .parse()
        .ok()
        .filter(|n| range.contains(n))
        .ok_or_else(|| invalid(v, vec![format!("{}-{}", range.start(), range.end())]))
}

fn pick<T: Copy>(v: &str, table: Choices<T>) -> Result<T, CliError> {
    let wanted = v.trim().to_lowercase();
    table
        .iter()
        .find(|(name, _, aliases)| *name == wanted || aliases.contains(&wanted.as_str()))
        .map(|(_, value, _)| *value)
        .ok_or_else(|| invalid(v, table.iter().map(|(name, ..)| (*name).to_string()).collect()))
}

/// 쉼표 목록, 또는 `[` 로 시작하면 JSON 문자열 배열. 빈 항목은 버린다.
pub fn parse_list(v: &str) -> Result<Vec<String>, CliError> {
    if v.trim_start().starts_with('[') {
        let items: Vec<String> =
            serde_json::from_str(v).map_err(|e| CliError::new("invalid_value", t!("invalid_json", error = e)))?;
        return Ok(items.into_iter().filter(|s| !s.trim().is_empty()).collect());
    }
    Ok(v.split(',').map(str::trim).filter(|s| !s.is_empty()).map(String::from).collect())
}

/// 앱 목록. 대소문자만 다른 중복은 뺀다(판정이 대소문자를 가리지 않는다).
fn parse_app_list(v: &str) -> Result<Vec<String>, CliError> {
    let mut apps: Vec<String> = Vec::new();
    for app in parse_list(v)? {
        if !apps.iter().any(|a| a.eq_ignore_ascii_case(&app)) {
            apps.push(app);
        }
    }
    Ok(apps)
}

fn chord_window() -> Vec<String> {
    words(&[DEFAULT, "0", "10-200"])
}

fn keypad_timeout() -> Vec<String> {
    words(&["0", "500-3000"])
}

fn korean_layouts() -> Vec<String> {
    crate::layout::korean_names(&ProfileRegistry::new())
}

fn keypad_layouts() -> Vec<String> {
    std::iter::once("off".to_string()).chain(ProfileRegistry::new().keypad_names()).collect()
}

fn voice_engines() -> Vec<String> {
    voice_models::selectable_engines().iter().map(|e| e.as_str().to_string()).collect()
}

fn voice_model_names() -> Vec<String> {
    let mut names = vec!["auto".to_string()];
    names.extend(voice_models::CATALOG.iter().map(|e| e.id.to_string()));
    names.push("local:<file>".to_string());
    names
}

fn set_korean_layout(c: &mut Config, v: &str) -> Setter {
    let name = crate::layout::resolve_korean(v)?;
    // 자판마다 켜 둔 규칙 묶음을 기억했다가 되돌린다(설정 앱과 같은 동작).
    c.engine.korean.switch_layout(&name, None);
    Ok(())
}

fn english_layouts() -> Vec<String> {
    let mut names = words(ENGLISH_LAYOUT_BUILTINS);
    names.extend(user_english_layouts(&ProfileRegistry::new()).into_iter().map(|p| p.name));
    names
}

/// `layout list` 에 나오는 이름(`en_dvorak`, 직접 만든 영문 자판)도 받는다.
pub fn english_layout(v: &str) -> Result<String, CliError> {
    let v = v.trim();
    let name = normalize_english_layout_name(v.strip_prefix("en_").unwrap_or(v));
    if ENGLISH_LAYOUT_BUILTINS.contains(&name.as_str()) {
        return Ok(name);
    }
    let allowed = english_layouts();
    if allowed.iter().any(|n| n == v) { Ok(v.to_string()) } else { Err(invalid(v, allowed)) }
}

/// `default` 는 자판이 정한 대로, 빈 값은 모두 끔, 그 밖은 켤 묶음 이름 목록.
fn set_rule_sets(c: &mut Config, v: &str) -> Setter {
    c.engine.korean.active_rule_sets = if v.trim().eq_ignore_ascii_case(DEFAULT) {
        None
    } else {
        let names = parse_list(v)?;
        let known = rule_sets_of(&c.engine.korean.effective_layout_name());
        if let Some(bad) = names.iter().find(|n| !known.contains(n)) {
            return Err(invalid(bad, known.clone()).message(t!("unknown_rule_set", name = bad)));
        }
        Some(names)
    };
    c.engine.korean.cache_active_rule_sets();
    Ok(())
}

fn rule_sets_of(layout: &str) -> Vec<String> {
    let registry = ProfileRegistry::new();
    let Some(raw) = registry.find_raw(layout) else { return Vec::new() };
    let profile = resolve_inherits(&raw, &registry).unwrap_or(raw);
    profile.rule_sets.into_keys().collect()
}

fn app_rules(c: &Config) -> Value {
    json!(c.engine.app_rules)
}

/// `[{"app_pattern":"kitty","default_category":"english"}]`
fn set_app_rules(c: &mut Config, v: &str) -> Setter {
    let bad = |e: serde_json::Error| {
        CliError::new("invalid_value", t!("invalid_json", error = e)).hint(t!("app_rules_hint"))
    };
    let mut rules: Vec<serde_json::Map<String, Value>> =
        if v.trim().is_empty() { Vec::new() } else { serde_json::from_str(v).map_err(bad)? };
    for rule in &mut rules {
        if let Some(Value::String(category)) = rule.get_mut("default_category") {
            let parsed = pick(category, CATEGORIES)?;
            *category = if parsed == InputCategory::Korean { "Korean" } else { "English" }.to_string();
        }
    }
    let rules = rules.into_iter().map(|r| serde_json::from_value::<AppRule>(r.into()));
    c.engine.app_rules = rules.collect::<Result<_, _>>().map_err(bad)?;
    Ok(())
}
