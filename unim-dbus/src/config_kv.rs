//! D-Bus `GetConfig`·`SetConfig` 의 (키, 값) 문자열과 [`Config`] 필드를 잇는다.
//!
//! 키 이름과 값 표기는 CLI·GNOME 확장·인디케이터가 함께 쓰는 규약이다.

use crate::service::{all_keys_invalid, warn_invalid_keys};
use unim::config::{Config, InputCategory, KoreanConfig};
use unim::input_engine::InputEngine;
use zbus::fdo::{Error, Result};

fn invalid(msg: impl Into<String>) -> Error {
    Error::InvalidArgs(msg.into())
}

fn parse_bool(value: &str) -> Result<bool> {
    value.parse().map_err(|_| invalid("Invalid bool"))
}

fn parse_number<T: std::str::FromStr>(value: &str) -> Result<T> {
    value
        .parse()
        .map_err(|_| invalid(format!("Invalid number: {value}")))
}

/// 쉼표로 이은 목록을 다듬어 나눈다(빈 항목은 버린다).
fn split_list(value: &str) -> Vec<String> {
    value
        .split(',')
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .collect()
}

/// 비울 수 없는 키 목록: 하나도 없거나 전부 엔진이 버리는 표기면 반려하고, 일부만 그러면 경고한다.
fn required_keys(
    field: &str,
    value: &str,
    is_valid: impl Fn(&str) -> bool + Copy,
) -> Result<Vec<String>> {
    let keys = split_list(value);
    if keys.is_empty() {
        return Err(invalid("At least one key required"));
    }
    if all_keys_invalid(&keys, is_valid) {
        return Err(invalid("At least one valid key required"));
    }
    warn_invalid_keys(field, &keys, is_valid);
    Ok(keys)
}

/// 비워도 되는 단축키 목록(ATF·음성): 빈 값은 단축키 끄기이고, 엔진이 버리는 표기는 경고만 한다.
fn optional_hotkeys(field: &str, value: &str) -> Vec<String> {
    let keys = split_list(value);
    warn_invalid_keys(field, &keys, |k| InputEngine::parse_atf_hotkey(k).is_some());
    keys
}

/// 설정값 하나를 문자열로 읽는다. 모르는 키는 `InvalidArgs`.
pub(crate) fn get(config: &Config, key: &str) -> Result<String> {
    korean_value(config, key)
        .or_else(|| typefix_value(config, key))
        .or_else(|| voice_value(config, key))
        .or_else(|| snippet_value(config, key))
        .or_else(|| notify_value(config, key))
        .or_else(|| general_value(config, key))
        .ok_or_else(|| unknown_key(key))
}

fn unknown_key(key: &str) -> Error {
    invalid(format!("Unknown key: {key}"))
}

/// 한글 자판·규칙 세트·모아치기·끌어오기 읽기. 이 묶음의 키가 아니면 `None`.
fn korean_value(config: &Config, key: &str) -> Option<String> {
    let value = match key {
        // Phase 8: korean_custom_layout 필드 폐지. korean_layout이 이제 프로필 이름
        // 문자열을 직접 담는다. 호환성 — 구 클라이언트가 옛 키로 조회해도 같은 값을 준다.
        "korean_layout" | "korean_custom_layout" => config.engine.korean.layout.clone(),
        "korean_active_rule_sets" => match &config.engine.korean.active_rule_sets {
            // None → "default" sentinel (프로필 기본값 사용)
            None => "default".to_string(),
            // Some(vec![]) → "" (사용자 명시 All OFF)
            // Some(list)   → "a,b,c"
            Some(list) => list.join(","),
        },
        // 모아치기 설정 (supports_moachigi 자판 전용)
        "korean_bidirectional_combine" => match config.engine.korean.bidirectional_combine {
            None => "default".to_string(),
            Some(v) => v.to_string(),
        },
        "korean_chord_window_ms" => match config.engine.korean.chord_window_ms {
            None => "default".to_string(),
            Some(v) => v.to_string(),
        },
        // 끌어오기 늘여쓰기 되돌리기 (supports_vowel_pull 자판 전용, 기본 true)
        "korean_vowel_pull_stretch_cancel" => {
            config.engine.korean.vowel_pull.stretch_cancel.to_string()
        }
        // 홀로 연타 쌍초성 + Space → 낱자음 둘: layout(자판 명세를 따름, 기본)·on·off
        "korean_unpack_lone_double" => config.engine.korean.unpack_lone_double.as_str().to_string(),
        // 숫자패드용 키패드 자판 이름. 빈 글 = 끔(기본)
        "korean_keypad_layout" => config.engine.korean.keypad_layout.clone(),
        "korean_keypad_arrangement" => config.engine.korean.keypad_arrangement.as_str().to_string(),
        "korean_keypad_popup" => config.engine.korean.keypad_popup.to_string(),
        "korean_keypad_popup_opacity" => config.engine.korean.keypad_popup_opacity.to_string(),
        "korean_keypad_repeat_timeout_ms" => config.engine.korean.keypad_repeat_timeout_ms.to_string(),
        _ => return None,
    };
    Some(value)
}

/// 자동 오타 교정(`auto_typefix*`) 읽기. 이 묶음의 키가 아니면 `None`.
fn typefix_value(config: &Config, key: &str) -> Option<String> {
    let value = match key {
        "auto_typefix" => config.engine.auto_typefix.enabled.to_string(),
        "auto_typefix_method" => config.engine.auto_typefix.method.as_str().to_string(),
        "auto_typefix_keyless" => config.engine.auto_typefix.keyless.to_string(),
        "auto_typefix_forward" => config.engine.auto_typefix.forward.to_string(),
        "auto_typefix_reverse" => config.engine.auto_typefix.reverse.to_string(),
        "auto_typefix_kor_threshold" => config
            .engine
            .auto_typefix
            .kor_syllable_threshold
            .to_string(),
        "auto_typefix_eng_min_length" => config.engine.auto_typefix.eng_word_min_length.to_string(),
        "auto_typefix_forward_time_window_ms" => config
            .engine
            .auto_typefix
            .forward_time_window_ms
            .to_string(),
        "auto_typefix_reverse_time_window_ms" => config
            .engine
            .auto_typefix
            .reverse_time_window_ms
            .to_string(),
        "auto_typefix_skip_on_english_word" => {
            config.engine.auto_typefix.suppress.english_word.to_string()
        }
        "auto_typefix_skip_on_complete_syllable" => config
            .engine
            .auto_typefix
            .suppress
            .complete_syllable
            .to_string(),
        "auto_typefix_rollback_detection" => {
            config.engine.auto_typefix.suppress.rollback.to_string()
        }
        "auto_typefix_tentative_expiry_hours" => config
            .engine
            .auto_typefix
            .tentative_expiry_hours
            .to_string(),
        "auto_typefix_observation_timeout_secs" => config
            .engine
            .auto_typefix
            .observation_timeout_secs
            .to_string(),
        "auto_typefix_user_dict_enabled" => {
            config.engine.auto_typefix.user_dict.enabled.to_string()
        }
        // ATF 토글 단축키 3종 (옵트인, 쉼표 구분 KeyCode 이름 — toggle_keys 규약).
        "auto_typefix_toggle_enabled_keys" => {
            config.engine.auto_typefix.toggle_enabled_keys.join(",")
        }
        "auto_typefix_toggle_forward_keys" => {
            config.engine.auto_typefix.toggle_forward_keys.join(",")
        }
        "auto_typefix_toggle_reverse_keys" => {
            config.engine.auto_typefix.toggle_reverse_keys.join(",")
        }
        _ => return None,
    };
    Some(value)
}

/// 음성 입력(`voice_*`) 읽기. 이 묶음의 키가 아니면 `None`.
fn voice_value(config: &Config, key: &str) -> Option<String> {
    let value = match key {
        // 음성 입력 토글 단축키 (쉼표 구분, ATF 토글키와 같은 표기).
        "voice_toggle_keys" => config.engine.voice.toggle_keys.join(","),
        // 음성 막대·톱니 창이 읽고 쓰는 값 (확장 `voice_bar.js`·popup-service).
        "voice_backend" => config.engine.voice.backend.as_str().to_string(),
        "voice_model" => config.engine.voice.model.as_str().to_string(),
        "voice_engine" => config.engine.voice.engine.as_str().to_string(),
        "voice_bar_visible" => config.engine.voice.bar_visible.to_string(),
        "voice_beep" => config.engine.voice.beep.to_string(),
        "voice_microphone" => config.engine.voice.microphone.clone(),
        "voice_key_interrupt" => config.engine.voice.key_interrupt.as_str().to_string(),
        // 설정이 아니라 런타임 상태: 음성 입력이 듣는 중이면 "true". 프런트가 "조합 없을 때
        // Esc 바이패스"를 데몬 전달로 바꿀지 컨텍스트 생성 때 한 번 읽는 용도(이후는
        // 음성 서비스 `StateChanged` 를 직접 구독).
        "voice_active" => crate::voice_client::is_active().to_string(),
        _ => return None,
    };
    Some(value)
}

/// 상용구(`snippet_*`) 읽기. 이 묶음의 키가 아니면 `None`.
fn snippet_value(config: &Config, key: &str) -> Option<String> {
    let value = match key {
        // 상용구 5키 — 쉼표 구분 목록은 ATF 토글키와 같은 표기.
        "snippet_enabled" => config.engine.snippet.enabled.to_string(),
        "snippet_trigger" => config.engine.snippet.trigger.clone(),
        "snippet_exclude_apps" => config.engine.snippet.exclude_apps.join(","),
        "snippet_register_keys" => config.engine.snippet.register_keys.join(","),
        "snippet_undo_keys" => config.engine.snippet.undo_keys.join(","),
        _ => return None,
    };
    Some(value)
}

/// 상황 알림(`notify_*`) 읽기. 이 묶음의 키가 아니면 `None`.
fn notify_value(config: &Config, key: &str) -> Option<String> {
    let value = match key {
        // 상황 알림(토스트) 6키 — NOTIFY_SPEC §5.
        "notify_enabled" => config.engine.notify.enabled.to_string(),
        "notify_duration_ms" => config.engine.notify.duration_ms.to_string(),
        "notify_language" => config.engine.notify.language.as_str().to_string(),
        "notify_show_text" => config.engine.notify.show_text.to_string(),
        "notify_corner" => config.engine.notify.corner.as_str().to_string(),
        "notify_events" => config.engine.notify.events.join(","),
        _ => return None,
    };
    Some(value)
}

/// 영문 자판·모드·전환키·앱 규칙 등 나머지 읽기. 이 묶음의 키가 아니면 `None`.
fn general_value(config: &Config, key: &str) -> Option<String> {
    let value = match key {
        "english_layout" => config.engine.english.layout.clone(),
        // 영문 모드에서 숫자패드로 영문 치기(휴대폰 배열)
        "english_keypad" => config.engine.english.keypad.to_string(),
        "default_category" => match config.engine.default_category {
            InputCategory::Korean => "Korean".to_string(),
            InputCategory::English => "English".to_string(),
        },
        "mode_sharing" => match config.engine.mode_sharing {
            unim::config::ModeSharingMode::Global => "Global".to_string(),
            unim::config::ModeSharingMode::PerApp => "PerApp".to_string(),
        },
        "toggle_keys" => config.engine.toggle_keys.join(","),
        "hanja_keys" => config.engine.hanja_keys.join(","),
        "screen_keyboard_keys" => config.engine.screen_keyboard_keys.join(","),
        "keypad_enabled" => config.engine.keypad_enabled.to_string(),
        "keypad_keys" => config.engine.keypad_keys.join(","),
        "auto_english" => config.engine.auto_english.enabled.to_string(),
        "auto_english_keys" => config.engine.auto_english.trigger_keys.join(","),
        "toggle_announce_beep" => config.engine.toggle_announce_beep.to_string(),
        "ignore_key_repeat" => config.engine.ignore_key_repeat.to_string(),
        "app_rules" => serde_json::to_string(&config.engine.app_rules).unwrap_or_default(),
        _ => return None,
    };
    Some(value)
}

/// 설정값 하나를 검증해 `config` 에 적용한다(저장·신호는 호출한 쪽이 한다).
pub(crate) fn set(config: &mut Config, key: &str, value: &str) -> Result<()> {
    match key {
        k if k.starts_with("korean_") => set_korean(config, key, value),
        k if k.starts_with("auto_typefix") => set_typefix(config, key, value),
        k if k.starts_with("voice_") => set_voice(config, key, value),
        k if k.starts_with("snippet_") => set_snippet(config, key, value),
        k if k.starts_with("notify_") => set_notify(config, key, value),
        _ => set_general(config, key, value),
    }
}

/// 한글 자판·규칙 세트·모아치기·끌어오기 쓰기.
fn set_korean(config: &mut Config, key: &str, value: &str) -> Result<()> {
    match key {
        "korean_layout" => {
            // Phase 8: 프로필 이름 문자열을 직접 수용. 레거시 enum 이름·별칭은
            // normalize_korean_layout_name()이 정식 이름으로 승격.
            let trimmed = value.trim();
            if trimmed.is_empty() {
                return Err(invalid("korean_layout cannot be empty"));
            }
            // GTK/CLI와 동일한 캐시 동작 — 이전 자판의 active_rule_sets 보존,
            // 새 자판의 캐시된 값(있으면) 복원. switch_layout이 자판 정규화도 수행.
            config.engine.korean.switch_layout(trimmed, None);
        }
        "korean_active_rule_sets" => {
            // value 의미 (CLI ConfigKey::KoreanActiveRuleSets와 동치):
            //   "default" → None (프로필 기본값 사용)
            //   ""        → Some(vec![]) (사용자 명시 All OFF)
            //   "a,b,c"   → Some(vec!["a","b","c"])
            let trimmed = value.trim();
            if trimmed.eq_ignore_ascii_case("default") {
                config.engine.korean.active_rule_sets = None;
            } else {
                let names: Vec<String> = trimmed
                    .split(',')
                    .map(|s| s.trim().to_string())
                    .filter(|s| !s.is_empty())
                    .collect();
                config.engine.korean.active_rule_sets = Some(names);
            }
            // 현재 자판의 캐시 동기화 — 다음 자판 전환 시 본 상태가 보존된다.
            config.engine.korean.cache_active_rule_sets();
        }
        "korean_custom_layout" => {
            // Phase 8 호환: custom_layout 필드는 폐지되고 korean_layout이 문자열
            // 이므로 이 키도 korean_layout을 직접 업데이트한다. 빈 문자열은
            // 기본(ko_2bulstd)으로 복귀.
            let trimmed = value.trim();
            let target = if trimmed.is_empty() {
                unim::config::KOREAN_LAYOUT_DUBEOLSIK.to_string()
            } else {
                trimmed.to_string()
            };
            // korean_layout과 동일한 캐시 동작.
            config.engine.korean.switch_layout(&target, None);
        }
        // 모아치기 설정
        "korean_bidirectional_combine" => {
            if value.is_empty() || value == "default" {
                config.engine.korean.bidirectional_combine = None;
            } else {
                let v: bool = parse_bool(value)?;
                config.engine.korean.bidirectional_combine = Some(v);
            }
        }
        "korean_vowel_pull_stretch_cancel" => {
            config.engine.korean.vowel_pull.stretch_cancel = parse_bool(value)?;
        }
        "korean_unpack_lone_double" => {
            config.engine.korean.unpack_lone_double = unim::config::UnpackLoneDouble::parse(value)
                .ok_or_else(|| invalid("Invalid value (layout, on, off)"))?;
        }
        "korean_keypad_layout" => {
            let name = if value.eq_ignore_ascii_case("off") { "" } else { value.trim() };
            if !name.is_empty()
                && unim::keystroke::profile::ProfileRegistry::new().find_keypad(name).is_none()
            {
                return Err(invalid("Unknown keypad layout"));
            }
            config.engine.set_keypad_layout(name);
        }
        "korean_keypad_arrangement" => {
            config.engine.korean.keypad_arrangement = unim::config::KeypadArrangement::parse(value)
                .ok_or_else(|| invalid("Invalid value (position, digit)"))?;
        }
        "korean_keypad_popup" => config.engine.korean.keypad_popup = parse_bool(value)?,
        "korean_keypad_popup_opacity" => {
            let percent: u8 = parse_number(value)?;
            if !(50..=100).contains(&percent) {
                return Err(invalid("Invalid value (50-100)"));
            }
            config.engine.korean.keypad_popup_opacity = percent;
        }
        "korean_keypad_repeat_timeout_ms" => {
            let ms: u16 = parse_number(value)?;
            if !KoreanConfig::is_valid_keypad_timeout(ms) {
                return Err(invalid("Invalid value (0 or 500-3000)"));
            }
            config.engine.korean.keypad_repeat_timeout_ms = ms;
        }
        "korean_chord_window_ms" => {
            if value.is_empty() || value == "default" {
                config.engine.korean.chord_window_ms = None;
            } else {
                let v: u16 = parse_number(value)?;
                KoreanConfig::validate_chord_window_ms(Some(v)).map_err(invalid)?;
                config.engine.korean.chord_window_ms = Some(v);
            }
        }
        _ => return Err(unknown_key(key)),
    }
    Ok(())
}

/// 자동 오타 교정(`auto_typefix*`) 쓰기.
fn set_typefix(config: &mut Config, key: &str, value: &str) -> Result<()> {
    match key {
        "auto_typefix" => {
            config.engine.auto_typefix.enabled = parse_bool(value)?;
        }
        "auto_typefix_method" => {
            config.engine.auto_typefix.method = unim::config::AtfMethod::parse(value)
                .ok_or_else(|| Error::InvalidArgs(format!("model 또는 rules: {value}")))?;
        }
        "auto_typefix_keyless" => {
            config.engine.auto_typefix.keyless = parse_bool(value)?;
        }
        "auto_typefix_forward" => {
            config.engine.auto_typefix.forward = parse_bool(value)?;
        }
        "auto_typefix_reverse" => {
            config.engine.auto_typefix.reverse = parse_bool(value)?;
        }
        "auto_typefix_kor_threshold" => {
            config.engine.auto_typefix.kor_syllable_threshold = parse_number(value)?;
            config.engine.auto_typefix.clamp_ranges();
        }
        "auto_typefix_eng_min_length" => {
            config.engine.auto_typefix.eng_word_min_length = parse_number(value)?;
            config.engine.auto_typefix.clamp_ranges();
        }
        "auto_typefix_forward_time_window_ms" => {
            config.engine.auto_typefix.forward_time_window_ms = parse_number(value)?;
            config.engine.auto_typefix.clamp_ranges();
        }
        "auto_typefix_reverse_time_window_ms" => {
            config.engine.auto_typefix.reverse_time_window_ms = parse_number(value)?;
            config.engine.auto_typefix.clamp_ranges();
        }
        "auto_typefix_skip_on_english_word" => {
            config.engine.auto_typefix.suppress.english_word = parse_bool(value)?;
        }
        "auto_typefix_skip_on_complete_syllable" => {
            config.engine.auto_typefix.suppress.complete_syllable = parse_bool(value)?;
        }
        "auto_typefix_rollback_detection" => {
            config.engine.auto_typefix.suppress.rollback = parse_bool(value)?;
        }
        "auto_typefix_tentative_expiry_hours" => {
            config.engine.auto_typefix.tentative_expiry_hours = parse_number(value)?;
            config.engine.auto_typefix.clamp_ranges();
        }
        "auto_typefix_observation_timeout_secs" => {
            config.engine.auto_typefix.observation_timeout_secs = parse_number(value)?;
            config.engine.auto_typefix.clamp_ranges();
        }
        "auto_typefix_user_dict_enabled" => {
            config.engine.auto_typefix.user_dict.enabled = parse_bool(value)?;
        }
        // ATF 토글 단축키 3종: 빈 값이 유효하다(옵트인 해제 = 아무 키도 소비 안 함).
        // toggle_keys 와 달리 "최소 1개" 검증을 두지 않아 사용자가 키를 비울 수 있다.
        "auto_typefix_toggle_enabled_keys" => {
            config.engine.auto_typefix.toggle_enabled_keys = optional_hotkeys(key, value);
        }
        "auto_typefix_toggle_forward_keys" => {
            config.engine.auto_typefix.toggle_forward_keys = optional_hotkeys(key, value);
        }
        "auto_typefix_toggle_reverse_keys" => {
            config.engine.auto_typefix.toggle_reverse_keys = optional_hotkeys(key, value);
        }
        _ => return Err(unknown_key(key)),
    }
    Ok(())
}

/// 음성 입력(`voice_*`) 쓰기.
fn set_voice(config: &mut Config, key: &str, value: &str) -> Result<()> {
    match key {
        // 음성 입력 토글 단축키: 빈 값 유효(단축키 끄기). 표기·검증은 ATF 토글키와 동일.
        "voice_toggle_keys" => {
            config.engine.voice.toggle_keys = optional_hotkeys(key, value);
        }
        "voice_backend" => {
            config.engine.voice.backend = unim::config::VoiceBackend::parse(value)
                .ok_or_else(|| invalid("Invalid voice backend"))?;
        }
        // 엔진·모델은 서로 맞춘다(설정 앱·CLI 와 같은 규칙): 엔진을 바꾸면 다른 엔진의 고정
        // 모델은 자동으로, 다른 엔진의 모델을 고르면 엔진을 그 모델의 엔진으로.
        "voice_engine" => {
            let engine = unim::config::VoiceEngine::parse_selectable(value)
                .ok_or_else(|| invalid("Invalid voice engine"))?;
            config.engine.voice.engine = engine;
            config.engine.voice.model =
                unim::voice_models::model_for_engine(engine, &config.engine.voice.model);
        }
        "voice_model" => {
            let model = unim::config::VoiceModel::parse(value)
                .ok_or_else(|| invalid("Invalid voice model"))?;
            config.engine.voice.engine =
                unim::voice_models::engine_for_model(config.engine.voice.engine, &model);
            config.engine.voice.model = model;
        }
        "voice_key_interrupt" => {
            config.engine.voice.key_interrupt = unim::config::VoiceKeyInterrupt::parse(value)
                .ok_or_else(|| invalid("Invalid voice key interrupt"))?;
        }
        "voice_bar_visible" => {
            config.engine.voice.bar_visible = parse_bool(value)?;
        }
        "voice_beep" => {
            config.engine.voice.beep = parse_bool(value)?;
        }
        // 마이크 장치 이름. 빈 값 = 시스템 기본. 제어 문자는 거른다(녹음 프로그램 인자로 넘어감).
        "voice_microphone" => {
            let v = value.trim();
            if v.chars().any(char::is_control) || v.len() > 256 {
                return Err(invalid("Invalid microphone name"));
            }
            config.engine.voice.microphone = v.to_string();
        }
        _ => return Err(unknown_key(key)),
    }
    Ok(())
}

/// 상용구(`snippet_*`) 쓰기.
fn set_snippet(config: &mut Config, key: &str, value: &str) -> Result<()> {
    match key {
        // 상용구: 트리거는 `snippet::validate_trigger`, 단축키 목록은 ATF 토글키와 같은
        // `parse_atf_hotkey` 문법. 빈 단축키 목록은 정상 옵트아웃이지만, 항목 하나라도
        // 엔진이 버리는 표기면 반려한다(조용히 기능이 꺼지는 것을 막는다).
        "snippet_enabled" => {
            config.engine.snippet.enabled = parse_bool(value)?;
        }
        "snippet_trigger" => {
            unim::snippet::validate_trigger(value)
                .map_err(|_| invalid("Invalid snippet trigger"))?;
            config.engine.snippet.trigger = value.to_string();
        }
        "snippet_exclude_apps" => {
            config.engine.snippet.exclude_apps = split_list(value);
        }
        "snippet_register_keys" | "snippet_undo_keys" => {
            let keys: Vec<String> = split_list(value);
            if keys
                .iter()
                .any(|k| InputEngine::parse_atf_hotkey(k).is_none())
            {
                warn_invalid_keys(key, &keys, |k| InputEngine::parse_atf_hotkey(k).is_some());
                return Err(invalid(format!("Invalid key notation ({key})")));
            }
            if key == "snippet_register_keys" {
                config.engine.snippet.register_keys = keys;
            } else {
                config.engine.snippet.undo_keys = keys;
            }
        }
        _ => return Err(unknown_key(key)),
    }
    Ok(())
}

/// 상황 알림(`notify_*`) 쓰기.
fn set_notify(config: &mut Config, key: &str, value: &str) -> Result<()> {
    match key {
        "notify_enabled" => {
            config.engine.notify.enabled = parse_bool(value)?;
        }
        "notify_duration_ms" => {
            config.engine.notify.duration_ms = parse_number(value)?;
            config.engine.notify.clamp_ranges();
        }
        "notify_language" => {
            config.engine.notify.language = unim::config::NotifyLanguage::parse(value)
                .ok_or_else(|| invalid(format!("Invalid notify_language: {value} (auto|ko|en)")))?;
        }
        "notify_show_text" => {
            config.engine.notify.show_text = parse_bool(value)?;
        }
        "notify_corner" => {
            config.engine.notify.corner = unim::config::NotifyCorner::parse(value)
                .ok_or_else(|| invalid(format!("Invalid notify_corner: {value}")))?;
        }
        // 이벤트 목록: 빈 값이 유효하다(모두 끔). 미지 원소는 게이트가 무시하므로 저장한다.
        "notify_events" => {
            config.engine.notify.events = split_list(value);
        }
        _ => return Err(unknown_key(key)),
    }
    Ok(())
}

/// 영문 자판·모드·전환키·앱 규칙 등 나머지 쓰기.
fn set_general(config: &mut Config, key: &str, value: &str) -> Result<()> {
    match key {
        "english_layout" => {
            // Phase 9: 프로필 이름 문자열 직접 수용. 레거시 enum 이름·소문자 별칭
            // 모두 normalize_english_layout_name이 정식 이름으로 승격.
            let trimmed = value.trim();
            if trimmed.is_empty() {
                return Err(invalid("english_layout cannot be empty"));
            }
            config.engine.english.layout = unim::config::normalize_english_layout_name(trimmed);
        }
        "english_keypad" => config.engine.set_english_keypad(parse_bool(value)?),
        "default_category" => {
            config.engine.default_category = match value {
                "Korean" => InputCategory::Korean,
                "English" => InputCategory::English,
                _ => return Err(invalid(format!("Invalid value: {value}"))),
            };
        }
        "mode_sharing" => {
            config.engine.mode_sharing = match value {
                "Global" => unim::config::ModeSharingMode::Global,
                "PerApp" => unim::config::ModeSharingMode::PerApp,
                _ => return Err(invalid(format!("Invalid value: {value}"))),
            };
        }
        "toggle_keys" => {
            config.engine.toggle_keys = required_keys("toggle_keys", value, |k| {
                InputEngine::parse_switch_key(k).is_some()
            })?;
        }
        "hanja_keys" => {
            config.engine.hanja_keys = required_keys("hanja_keys", value, |k| {
                InputEngine::parse_switch_key(k).is_some()
            })?;
        }
        "keypad_enabled" => config.engine.keypad_enabled = parse_bool(value)?,
        "keypad_keys" => config.engine.keypad_keys = optional_hotkeys(key, value),
        "screen_keyboard_keys" => {
            config.engine.screen_keyboard_keys = optional_hotkeys(key, value);
        }
        "auto_english" => {
            config.engine.auto_english.enabled = parse_bool(value)?;
        }
        "auto_english_keys" => {
            config.engine.auto_english.trigger_keys = required_keys(
                "auto_english_keys",
                value,
                InputEngine::is_valid_auto_english_key,
            )?;
        }
        "toggle_announce_beep" => {
            config.engine.toggle_announce_beep = parse_bool(value)?;
        }
        "ignore_key_repeat" => {
            config.engine.ignore_key_repeat = parse_bool(value)?;
        }
        "app_rules" => {
            let rules: Vec<unim::config::AppRule> =
                serde_json::from_str(value).map_err(|e| invalid(format!("Invalid JSON: {e}")))?;
            config.engine.app_rules = rules;
        }
        _ => return Err(unknown_key(key)),
    }
    Ok(())
}
