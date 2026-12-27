//! `config set` — 키 하나 바꾸기

use rust_i18n::t;
use unim::config::{
    normalize_english_layout_name,
    normalize_korean_layout_name, CommitUnit, Config as UnimConfig, HanjaOutputFormat,
    InputCategory, KeypadArrangement, KoreanConfig, ModeSharingMode, NotifyCorner, NotifyLanguage, UnpackLoneDouble,
    AUTO_TYPEFIX_ENG_MIN_LENGTH_MAX, AUTO_TYPEFIX_ENG_MIN_LENGTH_MIN,
    AUTO_TYPEFIX_KOR_THRESHOLD_MAX, AUTO_TYPEFIX_KOR_THRESHOLD_MIN,
    AUTO_TYPEFIX_OBSERVATION_TIMEOUT_MAX, AUTO_TYPEFIX_OBSERVATION_TIMEOUT_MIN,
    AUTO_TYPEFIX_TENTATIVE_EXPIRY_MAX, AUTO_TYPEFIX_TENTATIVE_EXPIRY_MIN,
    AUTO_TYPEFIX_TIME_WINDOW_MAX, AUTO_TYPEFIX_TIME_WINDOW_MIN, ENGLISH_LAYOUT_BUILTINS, NOTIFY_DURATION_MAX,
    NOTIFY_DURATION_MIN, NOTIFY_EVENT_NAMES,
};
use unim::keystroke::profile::ProfileRegistry;
use super::args::ConfigKey;
use super::config_show::{commit_unit_display_name_localized, config_show, display_keys, hanja_output_format_display_name_localized, mode_sharing_display_name_localized};
use super::key_checks::{HotkeyRole, SwitchKeyRole, all_keys_invalid, atf_hotkey_warnings, auto_english_key_warnings, first_unparseable_hotkey, hotkey_warnings_impl, switch_key_warnings, voice_hotkey_warnings};

/// `true|on|1|yes` / `false|off|0|no` 를 bool 로 해석한다.
fn parse_bool_value(value: &str) -> Result<bool, String> {
    match value.to_lowercase().as_str() {
        "true" | "on" | "1" | "yes" => Ok(true),
        "false" | "off" | "0" | "no" => Ok(false),
        _ => Err(format!("Invalid bool: {value}")),
    }
}

/// 쉼표로 나눠 앞뒤 공백을 다듬고 빈 항목을 버린다.
pub(super) fn parse_key_list(value: &str) -> Vec<String> {
    value
        .split(',')
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .collect()
}

/// 앱 목록: [`parse_key_list`] 에 더해 대소문자만 다른 중복을 뺀다(제외 판정이 대소문자를 무시한다).
pub(super) fn parse_app_list(value: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for app in parse_key_list(value) {
        if !out.iter().any(|a| a.eq_ignore_ascii_case(&app)) {
            out.push(app);
        }
    }
    out
}

pub(super) fn config_set(key: ConfigKey, value: &str) -> Result<(), String> {
    let mut config = UnimConfig::load_from_default_path();

    match key {
        ConfigKey::KoreanLayout | ConfigKey::EnglishLayout | ConfigKey::KoreanActiveRuleSets => config_set_layout(&mut config, key, value)?,
        ConfigKey::DefaultCategory | ConfigKey::ModeSharing => config_set_mode(&mut config, key, value)?,
        ConfigKey::AutoTypeFix | ConfigKey::AutoTypeFixForward | ConfigKey::AutoTypeFixReverse => config_set_atf_switch(&mut config, key, value)?,
        ConfigKey::AutoTypeFixSkipEnglishWord
        | ConfigKey::AutoTypeFixSkipCompleteSyllable
        | ConfigKey::AutoTypeFixRollbackDetection
        | ConfigKey::AutoTypeFixUserDictEnabled => config_set_atf_guard(&mut config, key, value)?,
        ConfigKey::AutoTypeFixToggleKeys | ConfigKey::AutoTypeFixForwardToggleKeys | ConfigKey::AutoTypeFixReverseToggleKeys => config_set_atf_hotkey(&mut config, key, value),
        ConfigKey::AutoTypeFixKorThreshold
        | ConfigKey::AutoTypeFixEngMinLength
        | ConfigKey::AutoTypeFixForwardTimeWindow
        | ConfigKey::AutoTypeFixReverseTimeWindow
        | ConfigKey::AutoTypeFixTentativeExpiryHours
        | ConfigKey::AutoTypeFixObservationTimeoutSecs => config_set_atf_range(&mut config, key, value)?,
        ConfigKey::VoiceBackend | ConfigKey::VoiceEngine | ConfigKey::VoiceModel => config_set_voice_model(&mut config, key, value)?,
        ConfigKey::VoiceToggleKeys
        | ConfigKey::VoiceBarVisible | ConfigKey::VoiceBeep
        | ConfigKey::VoiceKeyInterrupt
        | ConfigKey::VoiceMicrophone => config_set_voice(&mut config, key, value)?,
        ConfigKey::NotifyEnabled
        | ConfigKey::NotifyDurationMs
        | ConfigKey::NotifyLanguage
        | ConfigKey::NotifyShowText
        | ConfigKey::NotifyCorner
        | ConfigKey::NotifyEvents => config_set_notify(&mut config, key, value)?,
        ConfigKey::SnippetEnabled
        | ConfigKey::SnippetTrigger
        | ConfigKey::SnippetExcludeApps
        | ConfigKey::SnippetRegisterKeys | ConfigKey::SnippetUndoKeys => config_set_snippet(&mut config, key, value)?,
        ConfigKey::ToggleKeys | ConfigKey::HanjaKeys | ConfigKey::HanjaOutputFormat => config_set_hotkey_hanja(&mut config, key, value)?,
        ConfigKey::KoreanBidirectionalCombine
        | ConfigKey::KoreanChordWindowMs
        | ConfigKey::KoreanVowelPullStretchCancel
        | ConfigKey::KoreanUnpackLoneDouble
        | ConfigKey::KoreanKeypadLayout
        | ConfigKey::KoreanKeypadArrangement
        | ConfigKey::KoreanKeypadRepeatTimeoutMs
        | ConfigKey::CommitUnit
        | ConfigKey::WordModeApps => config_set_korean(&mut config, key, value)?,
        ConfigKey::AutoEnglish
        | ConfigKey::AutoEnglishKeys
        | ConfigKey::AppRules
        | ConfigKey::ToggleAnnounceBeep
        | ConfigKey::IgnoreKeyRepeat => config_set_behavior(&mut config, key, value)?,
    }

    config.engine.auto_typefix.clamp_ranges();
    config.engine.notify.clamp_ranges();

    config
        .save_to_default_path()
        .map_err(|e| t!("error_save_failed", error = e.to_string()).to_string())?;
    println!("{}", t!("config_saved"));
    Ok(())
}

/// 한글·영문 자판과 자판 규칙 묶음 키를 저장 전 설정에 반영한다.
fn config_set_layout(config: &mut UnimConfig, key: ConfigKey, value: &str) -> Result<(), String> {
    match key {
        ConfigKey::KoreanLayout => {
            let normalized = normalize_korean_layout_name(value);
            // ProfileRegistry 기반 검증 — `unim layout list`(동일 registry)와 통일.
            // 내장 한글 자판(ko_3bul_anmatae 등)뿐 아니라 사용자 한글 프로필까지 수용하고,
            // 정적 KOREAN_LAYOUT_BUILTINS 화이트리스트의 자기모순(list엔 보이나 set은 거부)을
            // 해소한다. 프로필 language 메타데이터가 "korean"이면 허용.
            let reg = ProfileRegistry::new();
            let is_korean = |name: &str| {
                reg.find_raw(name)
                    .is_some_and(|p| p.language == "korean")
            };
            if !is_korean(&normalized) {
                let allowed: Vec<String> = reg
                    .list_names()
                    .into_iter()
                    .filter(|n| is_korean(n))
                    .collect();
                let kind = t!("korean_layout_label").to_string();
                return Err(t!(
                    "error_invalid_layout",
                    kind = kind,
                    value = value,
                    allowed = allowed.join(", ")
                )
                .to_string());
            }
            let kind = t!("korean_layout_label").to_string();
            println!(
                "{}",
                t!("layout_changed", kind = kind, layout = normalized.as_str())
            );
            // GTK 설정과 동일한 캐시 동작 — 이전 자판의 active_rule_sets 보존,
            // 새 자판의 캐시된 값(있으면) 복원. 사용자가 자판을 왕복해도 룰셋 ON/OFF
            // 의도가 잃지 않는다. (CLI는 프로필 객체가 없어 stale 정리는 생략 — daemon이
            // 다음 로드 시 처리.)
            config.engine.korean.switch_layout(&normalized, None);
        }
        ConfigKey::EnglishLayout => {
            let normalized = normalize_english_layout_name(value);
            if !ENGLISH_LAYOUT_BUILTINS.contains(&normalized.as_str()) {
                let kind = t!("english_layout_label").to_string();
                return Err(t!(
                    "error_invalid_layout",
                    kind = kind,
                    value = value,
                    allowed = ENGLISH_LAYOUT_BUILTINS.join(", ")
                )
                .to_string());
            }
            let kind = t!("english_layout_label").to_string();
            println!(
                "{}",
                t!("layout_changed", kind = kind, layout = normalized.as_str())
            );
            config.engine.english.layout = normalized;
        }
        ConfigKey::KoreanActiveRuleSets => {
            // value 의미 (engine `LayoutProfile.active_rule_sets`와 동치):
            //   "default" sentinel → None, 프로필 기본값 사용
            //   "" (빈 문자열)      → Some(vec![]), 사용자 명시적 All OFF
            //   "a,b,c"           → Some(vec!["a","b","c"]), 명시 활성 목록
            let trimmed = value.trim();
            let (new_value, display) = if trimmed.eq_ignore_ascii_case("default") {
                (None, t!("profile_default").to_string())
            } else {
                let names: Vec<String> = trimmed
                    .split(',')
                    .map(|s| s.trim().to_string())
                    .filter(|s| !s.is_empty())
                    .collect();
                let disp = if names.is_empty() {
                    t!("korean_active_rule_sets_all_off").to_string()
                } else {
                    names.join(", ")
                };
                (Some(names), disp)
            };
            config.engine.korean.active_rule_sets = new_value;
            // 현재 자판의 캐시도 동기화 — 다음 자판 전환 시 이 상태가 보존된다.
            // None일 때 캐시 entry는 제거되어 "프로필 기본값" 의도가 보존된다.
            config.engine.korean.cache_active_rule_sets();
            println!("{}: {}", t!("korean_active_rule_sets_label"), display);
        }
        _ => unreachable!("config_set_layout: 다른 묶음의 갈래"),
    }
    Ok(())
}

/// 한/영 기본 상태와 상태 공유 범위 키를 반영한다.
fn config_set_mode(config: &mut UnimConfig, key: ConfigKey, value: &str) -> Result<(), String> {
    match key {
        ConfigKey::DefaultCategory => {
            let category = match value.to_lowercase().as_str() {
                "korean" | "ko" | "한글" | "한국어" => InputCategory::Korean,
                "english" | "en" | "영어" => InputCategory::English,
                _ => {
                    return Err(t!(
                        "error_invalid_category",
                        value = value,
                        allowed = "korean, english"
                    )
                    .to_string());
                }
            };
            config.engine.default_category = category;
            let category_name = match category {
                InputCategory::Korean => t!("korean_mode"),
                InputCategory::English => t!("english_mode"),
            };
            println!(
                "{}",
                t!("default_category_changed", category = category_name)
            );
        }
        ConfigKey::ModeSharing => {
            let mode = match value.to_lowercase().as_str() {
                "global" | "전역" => ModeSharingMode::Global,
                "per-app" | "perapp" | "앱별" => ModeSharingMode::PerApp,
                _ => {
                    return Err(t!(
                        "error_invalid_mode_sharing",
                        value = value,
                        allowed = "global, per-app"
                    )
                    .to_string());
                }
            };
            config.engine.mode_sharing = mode;
            println!(
                "{}",
                t!(
                    "mode_sharing_changed",
                    mode = mode_sharing_display_name_localized(mode)
                )
            );
        }
        _ => unreachable!("config_set_mode: 다른 묶음의 갈래"),
    }
    Ok(())
}

/// 자동 오타 교정 켜기(전체·순방향·역방향) 키를 반영한다.
fn config_set_atf_switch(config: &mut UnimConfig, key: ConfigKey, value: &str) -> Result<(), String> {
    match key {
        ConfigKey::AutoTypeFix => {
            let enabled = match value.to_lowercase().as_str() {
                "true" | "on" | "1" | "yes" => true,
                "false" | "off" | "0" | "no" => false,
                _ => return Err(format!("Invalid value for auto-typefix: {value}")),
            };
            config.engine.auto_typefix.enabled = enabled;
            let status = if enabled {
                t!("enabled")
            } else {
                t!("disabled")
            };
            println!("{}", t!("auto_typefix_changed", status = status));
        }
        ConfigKey::AutoTypeFixForward => {
            let enabled = match value.to_lowercase().as_str() {
                "true" | "on" | "1" | "yes" => true,
                "false" | "off" | "0" | "no" => false,
                _ => return Err(format!("Invalid bool: {value}")),
            };
            config.engine.auto_typefix.forward = enabled;
            println!(
                "{}",
                t!(
                    "typefix_forward_status",
                    state = if enabled { "ON" } else { "OFF" }
                )
            );
        }
        ConfigKey::AutoTypeFixReverse => {
            let enabled = match value.to_lowercase().as_str() {
                "true" | "on" | "1" | "yes" => true,
                "false" | "off" | "0" | "no" => false,
                _ => return Err(format!("Invalid bool: {value}")),
            };
            config.engine.auto_typefix.reverse = enabled;
            println!(
                "{}",
                t!(
                    "typefix_reverse_status",
                    state = if enabled { "ON" } else { "OFF" }
                )
            );
        }
        _ => unreachable!("config_set_atf_switch: 다른 묶음의 갈래"),
    }
    Ok(())
}

/// 자동 오타 교정을 막거나 되돌리는 조건 키를 반영한다.
fn config_set_atf_guard(config: &mut UnimConfig, key: ConfigKey, value: &str) -> Result<(), String> {
    match key {
        ConfigKey::AutoTypeFixSkipEnglishWord => {
            let enabled = match value.to_lowercase().as_str() {
                "true" | "on" | "1" | "yes" => true,
                "false" | "off" | "0" | "no" => false,
                _ => return Err(format!("Invalid bool: {value}")),
            };
            config.engine.auto_typefix.suppress.english_word = enabled;
            println!(
                "{}: {}",
                t!("auto_typefix_skip_english_word_label"),
                if enabled { "ON" } else { "OFF" }
            );
        }
        ConfigKey::AutoTypeFixSkipCompleteSyllable => {
            let enabled = match value.to_lowercase().as_str() {
                "true" | "on" | "1" | "yes" => true,
                "false" | "off" | "0" | "no" => false,
                _ => return Err(format!("Invalid bool: {value}")),
            };
            config.engine.auto_typefix.suppress.complete_syllable = enabled;
            println!(
                "{}: {}",
                t!("auto_typefix_skip_complete_syllable_label"),
                if enabled { "ON" } else { "OFF" }
            );
        }
        ConfigKey::AutoTypeFixRollbackDetection => {
            let enabled = match value.to_lowercase().as_str() {
                "true" | "on" | "1" | "yes" => true,
                "false" | "off" | "0" | "no" => false,
                _ => return Err(format!("Invalid bool: {value}")),
            };
            config.engine.auto_typefix.suppress.rollback = enabled;
            println!(
                "{}: {}",
                t!("auto_typefix_rollback_detection_label"),
                if enabled { "ON" } else { "OFF" }
            );
        }
        ConfigKey::AutoTypeFixUserDictEnabled => {
            let enabled = match value.to_lowercase().as_str() {
                "true" | "on" | "1" | "yes" => true,
                "false" | "off" | "0" | "no" => false,
                _ => return Err(format!("Invalid bool: {value}")),
            };
            config.engine.auto_typefix.user_dict.enabled = enabled;
            println!(
                "{}: {}",
                t!("auto_typefix_user_dict_enabled_label"),
                if enabled { "ON" } else { "OFF" }
            );
        }
        _ => unreachable!("config_set_atf_guard: 다른 묶음의 갈래"),
    }
    Ok(())
}

/// 자동 오타 교정을 켜고 끄는 단축키를 반영한다.
fn config_set_atf_hotkey(config: &mut UnimConfig, key: ConfigKey, value: &str) {
    match key {
        // 오타 교정 토글 단축키 3종 — toggle-keys 와 달리 빈 목록 허용(옵트인, 비우면 사용 안 함).
        ConfigKey::AutoTypeFixToggleKeys => {
            let keys: Vec<String> = value
                .split(',')
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty())
                .collect();
            let (warnings, any_unknown) = atf_hotkey_warnings(&keys, config);
            config.engine.auto_typefix.toggle_enabled_keys = keys;
            for w in &warnings {
                eprintln!("{w}");
            }
            // Unknown 키가 있으면 성공 에코를 억제(오타/미지원을 성공으로 오인 방지).
            if !any_unknown {
                println!(
                    "{}: {}",
                    t!("auto_typefix_toggle_keys_label"),
                    display_keys(&config.engine.auto_typefix.toggle_enabled_keys)
                );
            }
        }
        ConfigKey::AutoTypeFixForwardToggleKeys => {
            let keys: Vec<String> = value
                .split(',')
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty())
                .collect();
            let (warnings, any_unknown) = atf_hotkey_warnings(&keys, config);
            config.engine.auto_typefix.toggle_forward_keys = keys;
            for w in &warnings {
                eprintln!("{w}");
            }
            if !any_unknown {
                println!(
                    "{}: {}",
                    t!("auto_typefix_forward_toggle_keys_label"),
                    display_keys(&config.engine.auto_typefix.toggle_forward_keys)
                );
            }
        }
        ConfigKey::AutoTypeFixReverseToggleKeys => {
            let keys: Vec<String> = value
                .split(',')
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty())
                .collect();
            let (warnings, any_unknown) = atf_hotkey_warnings(&keys, config);
            config.engine.auto_typefix.toggle_reverse_keys = keys;
            for w in &warnings {
                eprintln!("{w}");
            }
            if !any_unknown {
                println!(
                    "{}: {}",
                    t!("auto_typefix_reverse_toggle_keys_label"),
                    display_keys(&config.engine.auto_typefix.toggle_reverse_keys)
                );
            }
        }
        _ => unreachable!("config_set_atf_hotkey: 다른 묶음의 갈래"),
    }
}

/// 자동 오타 교정의 수치(임계값·시간) 키를 범위 검사 뒤 반영한다.
fn config_set_atf_range(config: &mut UnimConfig, key: ConfigKey, value: &str) -> Result<(), String> {
    match key {
        ConfigKey::AutoTypeFixKorThreshold => {
            let v: u8 = value
                .parse()
                .map_err(|_| format!("Invalid number: {value}"))?;
            if !(AUTO_TYPEFIX_KOR_THRESHOLD_MIN..=AUTO_TYPEFIX_KOR_THRESHOLD_MAX).contains(&v) {
                return Err(format!(
                    "Range {AUTO_TYPEFIX_KOR_THRESHOLD_MIN}~{AUTO_TYPEFIX_KOR_THRESHOLD_MAX}, got {v}"
                ));
            }
            config.engine.auto_typefix.kor_syllable_threshold = v;
            println!("한글 음절 임계값: {v}");
        }
        ConfigKey::AutoTypeFixEngMinLength => {
            let v: u8 = value
                .parse()
                .map_err(|_| format!("Invalid number: {value}"))?;
            if !(AUTO_TYPEFIX_ENG_MIN_LENGTH_MIN..=AUTO_TYPEFIX_ENG_MIN_LENGTH_MAX).contains(&v) {
                return Err(format!(
                    "Range {AUTO_TYPEFIX_ENG_MIN_LENGTH_MIN}~{AUTO_TYPEFIX_ENG_MIN_LENGTH_MAX}, got {v}"
                ));
            }
            config.engine.auto_typefix.eng_word_min_length = v;
            println!("영문 단어 최소 길이: {v}");
        }
        ConfigKey::AutoTypeFixForwardTimeWindow => {
            let v: u32 = value
                .parse()
                .map_err(|_| format!("Invalid number: {value}"))?;
            if !(AUTO_TYPEFIX_TIME_WINDOW_MIN..=AUTO_TYPEFIX_TIME_WINDOW_MAX).contains(&v) {
                return Err(format!(
                    "Range {AUTO_TYPEFIX_TIME_WINDOW_MIN}~{AUTO_TYPEFIX_TIME_WINDOW_MAX}, got {v}"
                ));
            }
            config.engine.auto_typefix.forward_time_window_ms = v;
            println!("순방향 시간 윈도우: {v}ms");
        }
        ConfigKey::AutoTypeFixReverseTimeWindow => {
            let v: u32 = value
                .parse()
                .map_err(|_| format!("Invalid number: {value}"))?;
            if !(AUTO_TYPEFIX_TIME_WINDOW_MIN..=AUTO_TYPEFIX_TIME_WINDOW_MAX).contains(&v) {
                return Err(format!(
                    "Range {AUTO_TYPEFIX_TIME_WINDOW_MIN}~{AUTO_TYPEFIX_TIME_WINDOW_MAX}, got {v}"
                ));
            }
            config.engine.auto_typefix.reverse_time_window_ms = v;
            println!("역방향 시간 윈도우: {v}ms");
        }
        ConfigKey::AutoTypeFixTentativeExpiryHours => {
            let hours: u16 = value
                .parse()
                .map_err(|_| format!("Invalid number: {value}"))?;
            if !(AUTO_TYPEFIX_TENTATIVE_EXPIRY_MIN..=AUTO_TYPEFIX_TENTATIVE_EXPIRY_MAX)
                .contains(&hours)
            {
                return Err(format!(
                    "Value must be between {AUTO_TYPEFIX_TENTATIVE_EXPIRY_MIN} and {AUTO_TYPEFIX_TENTATIVE_EXPIRY_MAX}"
                ));
            }
            config.engine.auto_typefix.tentative_expiry_hours = hours;
            println!(
                "{}: {} {}",
                t!("auto_typefix_tentative_expiry_hours_label"),
                hours,
                t!("unit_hours")
            );
        }
        ConfigKey::AutoTypeFixObservationTimeoutSecs => {
            let secs: u8 = value
                .parse()
                .map_err(|_| format!("Invalid number: {value}"))?;
            if !(AUTO_TYPEFIX_OBSERVATION_TIMEOUT_MIN..=AUTO_TYPEFIX_OBSERVATION_TIMEOUT_MAX)
                .contains(&secs)
            {
                return Err(format!(
                    "Value must be between {AUTO_TYPEFIX_OBSERVATION_TIMEOUT_MIN} and {AUTO_TYPEFIX_OBSERVATION_TIMEOUT_MAX}"
                ));
            }
            config.engine.auto_typefix.observation_timeout_secs = secs;
            println!(
                "{}: {} {}",
                t!("auto_typefix_observation_timeout_secs_label"),
                secs,
                t!("unit_secs")
            );
        }
        _ => unreachable!("config_set_atf_range: 다른 묶음의 갈래"),
    }
    Ok(())
}

/// 음성 입력 엔진·장치·모델 키를 반영한다.
fn config_set_voice_model(config: &mut UnimConfig, key: ConfigKey, value: &str) -> Result<(), String> {
    match key {
        // 음성 입력 연산 장치 — 값 검증 후 저장. GPU 를 골랐는데 이 컴퓨터에서 GPU 가 확인되지
        // 않으면 경고만 한다(막지 않음 — 서비스가 CPU 로 내려간다).
        ConfigKey::VoiceBackend => {
            let backend = unim::config::VoiceBackend::parse(value)
                .ok_or_else(|| t!("voice_backend_invalid", value = value).to_string())?;
            config.engine.voice.backend = backend;
            if backend == unim::config::VoiceBackend::Gpu
                && unim_gui_common::voice_devices::probe().blocks_setting()
            {
                eprintln!("{}", t!("voice_backend_no_gpu_warn"));
            }
            println!("{}: {}", t!("voice_backend_label"), backend.as_str());
        }
        // 음성 인식 엔진 — 값 검증 후 저장. 모델 자동 선택이 이 엔진의 모델로 좁혀진다.
        ConfigKey::VoiceEngine => {
            let engine = unim::config::VoiceEngine::parse_selectable(value)
                .ok_or_else(|| {
                    let allowed: Vec<&str> =
                        unim::voice_models::selectable_engines().iter().map(unim::config::VoiceEngine::as_str).collect();
                    t!("voice_engine_invalid", value = value, allowed = allowed.join(", "))
                        .to_string()
                })?;
            config.engine.voice.engine = engine;
            println!("{}: {}", t!("voice_engine_label"), engine.as_str());
            // 다른 엔진의 모델을 못 박아 두었으면 자동으로(설정 앱과 같은 규칙).
            let model = unim::voice_models::model_for_engine(engine, &config.engine.voice.model);
            if model != config.engine.voice.model {
                println!("{}: {}", t!("voice_model_label"), model.as_str());
                config.engine.voice.model = model;
            }
        }
        // 음성 인식 모델 — 값 검증 후 저장. 고른 파일이 없으면 음성 서비스가 auto 로 내려간다.
        // 다른 엔진의 모델을 고르면 엔진 설정도 그 엔진으로 맞춘다(설정 앱과 같은 규칙).
        ConfigKey::VoiceModel => {
            let model = unim::config::VoiceModel::parse(value)
                .ok_or_else(|| t!("voice_model_invalid", value = value).to_string())?;
            let e = unim::voice_models::engine_for_model(config.engine.voice.engine, &model);
            if e != config.engine.voice.engine {
                config.engine.voice.engine = e;
                println!("{}: {}", t!("voice_engine_label"), e.as_str());
            }
            println!("{}: {}", t!("voice_model_label"), model.as_str());
            config.engine.voice.model = model;
        }
        _ => unreachable!("config_set_voice_model: 다른 묶음의 갈래"),
    }
    Ok(())
}

/// 음성 입력 단축키·막대·마이크 키를 반영한다.
fn config_set_voice(config: &mut UnimConfig, key: ConfigKey, value: &str) -> Result<(), String> {
    match key {
        // 음성 입력 토글 단축키 — ATF 토글 단축키와 같은 표기·검증, 빈 목록 허용(사용 안 함).
        ConfigKey::VoiceToggleKeys => {
            let keys: Vec<String> = value
                .split(',')
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty())
                .collect();
            let (warnings, any_unknown) = voice_hotkey_warnings(&keys, config);
            config.engine.voice.toggle_keys = keys;
            for w in &warnings {
                eprintln!("{w}");
            }
            if !any_unknown {
                println!(
                    "{}: {}",
                    t!("voice_toggle_keys_label"),
                    display_keys(&config.engine.voice.toggle_keys)
                );
            }
        }
        ConfigKey::VoiceBarVisible | ConfigKey::VoiceBeep => {
            let enabled = match value.to_lowercase().as_str() {
                "true" | "on" | "1" | "yes" => true,
                "false" | "off" | "0" | "no" => false,
                _ => return Err(format!("Invalid bool: {value}")),
            };
            let label = if matches!(key, ConfigKey::VoiceBeep) {
                config.engine.voice.beep = enabled;
                t!("voice_beep_label")
            } else {
                config.engine.voice.bar_visible = enabled;
                t!("voice_bar_visible_label")
            };
            println!("{}: {}", label, if enabled { t!("enabled") } else { t!("disabled") });
        }
        ConfigKey::VoiceKeyInterrupt => {
            let k = unim::config::VoiceKeyInterrupt::parse(value)
                .ok_or_else(|| t!("voice_key_interrupt_invalid", value = value).to_string())?;
            config.engine.voice.key_interrupt = k;
            println!("{}: {}", t!("voice_key_interrupt_label"), k.as_str());
        }
        // 마이크 장치 이름 — 빈 값 = 시스템 기본. 목록에 없으면 경고만(저장은 한다: 꽂기 전에 미리 쓸 수 있고,
        // 듣기 시작 때 없으면 서비스가 기본으로 내려간다).
        ConfigKey::VoiceMicrophone => {
            let v = value.trim();
            if v.chars().any(char::is_control) || v.len() > 256 {
                return Err(t!("voice_microphone_invalid").to_string());
            }
            if !v.is_empty() {
                let list = unim_gui_common::audio_devices::list_sources();
                if !list.is_empty() && !list.iter().any(|d| d.name == v) {
                    eprintln!("{}", t!("voice_microphone_unknown_warn", value = v));
                }
            }
            config.engine.voice.microphone = v.to_string();
            println!(
                "{}: {}",
                t!("voice_microphone_label"),
                if v.is_empty() { t!("voice_microphone_default").to_string() } else { v.to_string() }
            );
        }
        _ => unreachable!("config_set_voice: 다른 묶음의 갈래"),
    }
    Ok(())
}

/// 상황 알림 키를 반영한다.
fn config_set_notify(config: &mut UnimConfig, key: ConfigKey, value: &str) -> Result<(), String> {
    match key {
        ConfigKey::NotifyEnabled => {
            let enabled = parse_bool_value(value)?;
            config.engine.notify.enabled = enabled;
            println!(
                "{}: {}",
                t!("notify_label"),
                if enabled {
                    t!("enabled")
                } else {
                    t!("disabled")
                }
            );
        }
        ConfigKey::NotifyDurationMs => {
            let v: u32 = value
                .parse()
                .map_err(|_| format!("Invalid number: {value}"))?;
            if !(NOTIFY_DURATION_MIN..=NOTIFY_DURATION_MAX).contains(&v) {
                return Err(format!(
                    "Range {NOTIFY_DURATION_MIN}~{NOTIFY_DURATION_MAX}, got {v}"
                ));
            }
            config.engine.notify.duration_ms = v;
            println!("{}: {}ms", t!("notify_duration_label"), v);
        }
        ConfigKey::NotifyLanguage => {
            let lang = NotifyLanguage::parse(value).ok_or_else(|| {
                t!(
                    "error_invalid_notify_value",
                    value = value,
                    allowed = "auto, ko, en"
                )
                .to_string()
            })?;
            config.engine.notify.language = lang;
            println!("{}: {}", t!("notify_language_label"), lang.as_str());
        }
        ConfigKey::NotifyShowText => {
            let enabled = parse_bool_value(value)?;
            config.engine.notify.show_text = enabled;
            println!(
                "{}: {}",
                t!("notify_show_text_label"),
                if enabled {
                    t!("enabled")
                } else {
                    t!("disabled")
                }
            );
            if enabled {
                println!("{}", t!("notify_show_text_warning"));
            }
        }
        ConfigKey::NotifyCorner => {
            let corner = NotifyCorner::parse(value).ok_or_else(|| {
                t!(
                    "error_invalid_notify_value",
                    value = value,
                    allowed = "auto, top_right, bottom_right, top_left, bottom_left"
                )
                .to_string()
            })?;
            config.engine.notify.corner = corner;
            println!("{}: {}", t!("notify_corner_label"), corner.as_str());
        }
        ConfigKey::NotifyEvents => {
            // 빈 문자열은 유효(= 모든 이벤트 끔). 알 수 없는 이름은 거부(오타 방지).
            let mut events: Vec<String> = Vec::new();
            for name in value.split(',').map(str::trim).filter(|s| !s.is_empty()) {
                if !NOTIFY_EVENT_NAMES.contains(&name) {
                    return Err(t!(
                        "error_invalid_notify_value",
                        value = name,
                        allowed = NOTIFY_EVENT_NAMES.join(", ")
                    )
                    .to_string());
                }
                if !events.iter().any(|e| e == name) {
                    events.push(name.to_string());
                }
            }
            config.engine.notify.events = events;
            println!(
                "{}: {}",
                t!("notify_events_label"),
                display_keys(&config.engine.notify.events)
            );
        }
        _ => unreachable!("config_set_notify: 다른 묶음의 갈래"),
    }
    Ok(())
}

/// 상용구 키를 반영한다.
fn config_set_snippet(config: &mut UnimConfig, key: ConfigKey, value: &str) -> Result<(), String> {
    match key {
        ConfigKey::SnippetEnabled => {
            let enabled = parse_bool_value(value)?;
            config.engine.snippet.enabled = enabled;
            println!(
                "{}: {}",
                t!("snippet_label"),
                if enabled { t!("enabled") } else { t!("disabled") }
            );
        }
        // 트리거 규칙은 코어 `validate_trigger` 가 단일 진실 공급원이다(설정 앱과 같은 함수).
        ConfigKey::SnippetTrigger => {
            unim::snippet::validate_trigger(value).map_err(|_| {
                t!(
                    "snippet_trigger_invalid",
                    max = unim::snippet::MAX_TRIGGER_CHARS.to_string()
                )
                .to_string()
            })?;
            config.engine.snippet.trigger = value.to_string();
            println!("{}: {}", t!("snippet_trigger_label"), value);
        }
        ConfigKey::SnippetExcludeApps => {
            config.engine.snippet.exclude_apps = parse_app_list(value);
            println!(
                "{}: {}",
                t!("snippet_exclude_apps_label"),
                display_keys(&config.engine.snippet.exclude_apps)
            );
        }
        ConfigKey::SnippetRegisterKeys | ConfigKey::SnippetUndoKeys => {
            let keys = parse_key_list(value);
            // 읽을 수 없는 표기는 저장하지 않는다 — 엔진이 그 항목을 버리면 단축키가 조용히 안 먹는다.
            if let Some(bad) = first_unparseable_hotkey(&keys) {
                return Err(t!("snippet_hotkey_invalid", key = bad.clone()).to_string());
            }
            let register = matches!(key, ConfigKey::SnippetRegisterKeys);
            let role = if register {
                HotkeyRole::SnippetRegister
            } else {
                HotkeyRole::SnippetUndo
            };
            let (warnings, _) = hotkey_warnings_impl(&keys, config, role);
            for w in &warnings {
                eprintln!("{w}");
            }
            let label = if register {
                config.engine.snippet.register_keys = keys;
                t!("snippet_register_keys_label")
            } else {
                config.engine.snippet.undo_keys = keys;
                t!("snippet_undo_keys_label")
            };
            let shown = if register {
                &config.engine.snippet.register_keys
            } else {
                &config.engine.snippet.undo_keys
            };
            println!("{}: {}", label, display_keys(shown));
        }
        _ => unreachable!("config_set_snippet: 다른 묶음의 갈래"),
    }
    Ok(())
}

/// 한/영·한자 키와 한자 출력 형식 키를 반영한다.
fn config_set_hotkey_hanja(config: &mut UnimConfig, key: ConfigKey, value: &str) -> Result<(), String> {
    match key {
        ConfigKey::ToggleKeys => {
            let keys: Vec<String> = value
                .split(',')
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty())
                .collect();
            if keys.is_empty() {
                return Err("At least one key required".to_string());
            }
            if all_keys_invalid(&keys, |k| {
                unim::input_engine::InputEngine::parse_switch_key(k).is_some()
            }) {
                return Err(t!("error_no_valid_key").to_string());
            }
            // 경고 계산은 대입 **전** — 반대편 역할(한자키) 비교가 구값 기준으로 성립한다.
            let (warnings, any_unknown) =
                switch_key_warnings(&keys, SwitchKeyRole::Toggle, config);
            config.engine.toggle_keys = keys;
            for w in &warnings {
                eprintln!("{w}");
            }
            // 미지 키가 있으면 성공 에코를 억제(오타를 성공으로 오인 방지 — ATF 3키와 동일 정책).
            if !any_unknown {
                println!(
                    "{}: {}",
                    t!("toggle_keys_label"),
                    config.engine.toggle_keys.join(", ")
                );
            }
        }
        ConfigKey::HanjaKeys => {
            let keys: Vec<String> = value
                .split(',')
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty())
                .collect();
            if keys.is_empty() {
                return Err("At least one key required".to_string());
            }
            if all_keys_invalid(&keys, |k| {
                unim::input_engine::InputEngine::parse_switch_key(k).is_some()
            }) {
                return Err(t!("error_no_valid_key").to_string());
            }
            let (warnings, any_unknown) = switch_key_warnings(&keys, SwitchKeyRole::Hanja, config);
            config.engine.hanja_keys = keys;
            for w in &warnings {
                eprintln!("{w}");
            }
            if !any_unknown {
                println!(
                    "{}: {}",
                    t!("hanja_keys_label"),
                    config.engine.hanja_keys.join(", ")
                );
            }
        }
        ConfigKey::HanjaOutputFormat => {
            let fmt = match value.to_lowercase().as_str() {
                "hanja" | "한자" => HanjaOutputFormat::Hanja,
                "hangul-hanja" | "한글한자" => HanjaOutputFormat::HangulHanja,
                "hanja-hangul" | "한자한글" => HanjaOutputFormat::HanjaHangul,
                _ => {
                    return Err(t!(
                        "error_invalid_hanja_output_format",
                        value = value,
                        allowed = "hanja, hangul-hanja, hanja-hangul"
                    )
                    .to_string());
                }
            };
            config.engine.korean.hanja_output_format = fmt;
            println!(
                "{}",
                t!(
                    "hanja_output_format_changed",
                    fmt = hanja_output_format_display_name_localized(fmt)
                )
            );
        }
        _ => unreachable!("config_set_hotkey_hanja: 다른 묶음의 갈래"),
    }
    Ok(())
}

/// 한글 조합과 확정 단위 키를 반영한다.
#[allow(clippy::too_many_lines)] // 설정 키마다 한 갈래
fn config_set_korean(config: &mut UnimConfig, key: ConfigKey, value: &str) -> Result<(), String> {
    match key {
        ConfigKey::KoreanBidirectionalCombine => {
            if value.is_empty() {
                config.engine.korean.bidirectional_combine = None;
                println!("korean.bidirectional_combine: 미설정 (OFF)");
            } else {
                let enabled: bool = value
                    .parse()
                    .map_err(|_| "Invalid value, use true/false (or empty to reset)".to_string())?;
                config.engine.korean.bidirectional_combine = Some(enabled);
                let status = if enabled { "활성화" } else { "비활성화" };
                println!("korean.bidirectional_combine: {status}");
            }
        }
        ConfigKey::KoreanChordWindowMs => {
            if value.is_empty() {
                config.engine.korean.chord_window_ms = None;
                println!("korean.chord_window_ms: 미설정 (모아치기 OFF)");
            } else {
                let ms: u16 = value
                    .parse()
                    .map_err(|_| "Invalid value, use 0 (OFF) or 10-200 ms (or empty to reset)".to_string())?;
                KoreanConfig::validate_chord_window_ms(Some(ms))?;
                config.engine.korean.chord_window_ms = Some(ms);
                println!("korean.chord_window_ms: {ms}ms (범위 10-200, 0=OFF)");
            }
        }
        ConfigKey::KoreanVowelPullStretchCancel => {
            let enabled = parse_bool_value(value)?;
            config.engine.korean.vowel_pull.stretch_cancel = enabled;
            let status = if enabled { "활성화" } else { "비활성화" };
            println!("korean.vowel_pull.stretch_cancel: {status}");
        }
        ConfigKey::KoreanUnpackLoneDouble => {
            let mode = UnpackLoneDouble::parse(value).ok_or_else(|| {
                t!(
                    "error_invalid_unpack_lone_double",
                    value = value,
                    allowed = "layout, on, off"
                )
                .to_string()
            })?;
            config.engine.korean.unpack_lone_double = mode;
            println!("korean.unpack_lone_double: {}", mode.as_str());
        }
        ConfigKey::KoreanKeypadLayout => {
            let name = if value.eq_ignore_ascii_case("off") { "" } else { value.trim() };
            let registry = unim::keystroke::profile::ProfileRegistry::new();
            if !name.is_empty() && registry.find_keypad(name).is_none() {
                return Err(t!(
                    "error_invalid_keypad_layout",
                    value = value,
                    allowed = format!("off, {}", registry.keypad_names().join(", "))
                )
                .to_string());
            }
            config.engine.korean.keypad_layout = name.to_string();
            println!("korean.keypad_layout: {}", if name.is_empty() { "off" } else { name });
        }
        ConfigKey::KoreanKeypadArrangement => {
            let a = KeypadArrangement::parse(value).ok_or_else(|| {
                t!(
                    "error_invalid_keypad_arrangement",
                    value = value,
                    allowed = "position, digit"
                )
                .to_string()
            })?;
            config.engine.korean.keypad_arrangement = a;
            println!("korean.keypad_arrangement: {}", a.as_str());
        }
        ConfigKey::KoreanKeypadRepeatTimeoutMs => {
            let ms = value
                .parse::<u16>()
                .ok()
                .filter(|ms| KoreanConfig::is_valid_keypad_timeout(*ms))
                .ok_or_else(|| {
                    t!("error_invalid_keypad_timeout", value = value, allowed = "0, 500-3000").to_string()
                })?;
            config.engine.korean.keypad_repeat_timeout_ms = ms;
            println!("korean.keypad_repeat_timeout_ms: {ms}");
        }
        ConfigKey::CommitUnit => {
            // ModeSharing 패턴 미러 — 영문 키워드 + 한국어 별칭 수용.
            let unit = match value.to_lowercase().as_str() {
                "syllable" | "음절" => CommitUnit::Syllable,
                "word" | "단어" => CommitUnit::Word,
                "smart" | "스마트" => CommitUnit::Smart,
                _ => {
                    return Err(t!(
                        "error_invalid_commit_unit",
                        value = value,
                        allowed = "syllable, word, smart"
                    )
                    .to_string());
                }
            };
            config.engine.korean.commit_unit = unit;
            println!(
                "{}",
                t!(
                    "commit_unit_changed",
                    unit = commit_unit_display_name_localized(unit)
                )
            );
        }
        ConfigKey::WordModeApps => {
            // 실행 파일명 정확일치 목록. 빈 문자열/빈 목록도 유효(= Smart 게이트가 어떤
            // 앱도 단어 모드로 켜지 않음). toggle-keys 와 달리 최소 1개 강제 없음.
            let apps: Vec<String> = value
                .split(',')
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty())
                .collect();
            config.engine.korean.word_mode_apps = apps;
            println!(
                "{}: {}",
                t!("word_mode_apps_label"),
                config.engine.korean.word_mode_apps.join(", ")
            );
        }
        _ => unreachable!("config_set_korean: 다른 묶음의 갈래"),
    }
    Ok(())
}

/// 영문 자동 전환·앱별 규칙·접근성 키를 반영한다.
fn config_set_behavior(config: &mut UnimConfig, key: ConfigKey, value: &str) -> Result<(), String> {
    match key {
        ConfigKey::AutoEnglish => {
            let enabled = match value.to_lowercase().as_str() {
                "true" | "on" | "1" | "yes" => true,
                "false" | "off" | "0" | "no" => false,
                _ => return Err(format!("Invalid value for auto-english: {value}")),
            };
            config.engine.auto_english.enabled = enabled;
            let status = if enabled {
                t!("enabled")
            } else {
                t!("disabled")
            };
            println!("{}", t!("auto_english_changed", status = status));
        }
        ConfigKey::AutoEnglishKeys => {
            let keys: Vec<String> = value
                .split(',')
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty())
                .collect();
            if keys.is_empty() {
                return Err("At least one key required".to_string());
            }
            if all_keys_invalid(&keys, |k| {
                unim::input_engine::InputEngine::is_valid_auto_english_key(k)
            }) {
                return Err(t!("error_no_valid_key").to_string());
            }
            let (warnings, any_unknown) = auto_english_key_warnings(&keys);
            config.engine.auto_english.trigger_keys = keys;
            for w in &warnings {
                eprintln!("{w}");
            }
            if !any_unknown {
                println!(
                    "{}: {}",
                    t!("auto_english_keys_label"),
                    config.engine.auto_english.trigger_keys.join(", ")
                );
            }
        }
        ConfigKey::AppRules => {
            let rules: Vec<unim::config::AppRule> =
                serde_json::from_str(value).map_err(|e| format!("Invalid JSON: {e}"))?;
            config.engine.app_rules = rules;
            println!(
                "{}: {} rules",
                t!("app_rules_label"),
                config.engine.app_rules.len()
            );
        }
        ConfigKey::ToggleAnnounceBeep => {
            let enabled = match value.to_lowercase().as_str() {
                "true" | "on" | "1" | "yes" => true,
                "false" | "off" | "0" | "no" => false,
                _ => return Err(format!("Invalid bool: {value}")),
            };
            config.engine.toggle_announce_beep = enabled;
            println!(
                "{}: {}",
                t!("toggle_announce_beep_label"),
                if enabled { t!("enabled") } else { t!("disabled") }
            );
        }
        ConfigKey::IgnoreKeyRepeat => {
            let enabled = match value.to_lowercase().as_str() {
                "true" | "on" | "1" | "yes" => true,
                "false" | "off" | "0" | "no" => false,
                _ => return Err(format!("Invalid bool: {value}")),
            };
            config.engine.ignore_key_repeat = enabled;
            println!(
                "{}: {}",
                t!("ignore_key_repeat_label"),
                if enabled { t!("enabled") } else { t!("disabled") }
            );
        }
        _ => unreachable!("config_set_behavior: 다른 묶음의 갈래"),
    }
    Ok(())
}

pub(super) fn config_path() {
    if let Some(path) = UnimConfig::default_config_path() {
        println!("{}", path.display());
    } else {
        eprintln!("{}", t!("error_path_not_found"));
    }
}

pub(super) fn config_reset() -> Result<(), String> {
    let config = UnimConfig::default();
    config
        .save_to_default_path()
        .map_err(|e| t!("error_save_failed", error = e.to_string()).to_string())?;
    println!("{}", t!("config_reset_done"));
    config_show();
    Ok(())
}
