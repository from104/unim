//! `config show` 출력

use rust_i18n::t;
use unim::config::{
    english_layout_display_name, korean_layout_display_name,
    normalize_korean_layout_name, CommitUnit, Config as UnimConfig, HanjaOutputFormat,
    InputCategory, ModeSharingMode, KOREAN_LAYOUT_DUBEOLSIK, KOREAN_LAYOUT_DUBEOLSIK_NOSHIFT, KOREAN_LAYOUT_SEBEOLSIK_390,
    KOREAN_LAYOUT_SEBEOLSIK_391, KOREAN_LAYOUT_SEBEOLSIK_NOSHIFT, KOREAN_LAYOUT_SIN3_P2,
};
use unim::typefix_userdict::UserDictionary;

// ─────────────────────────────────────────────────────────────────────────────
// 표시값 로케일 어댑터 (M-16 / UX-LINUX-V01)
//
// `config.rs`의 `*_display_name()` / `display_name()` 계열은 라벨이 아니라
// "값"인데도 한국어 &'static str 리터럴을 반환한다(core 는 로케일 개념이
// 없다). core pub 시그니처는 그대로 두고, 여기서 로케일 키로 다시 매핑해
// `config show`/대화형 선택기에 노출되는 값 자체도 LANG 을 따르게 한다.
// 영어 자판 이름(QWERTY/Dvorak/...)은 고유명사라 번역 대상이 아니므로 제외.
// ─────────────────────────────────────────────────────────────────────────────
pub(super) fn korean_layout_display_name_localized(name: &str) -> String {
    match normalize_korean_layout_name(name).as_str() {
        KOREAN_LAYOUT_DUBEOLSIK => t!("layout_ko_2bulstd").to_string(),
        KOREAN_LAYOUT_DUBEOLSIK_NOSHIFT => t!("layout_ko_2bul_noshift").to_string(),
        KOREAN_LAYOUT_SEBEOLSIK_390 => t!("layout_ko_3bul390").to_string(),
        KOREAN_LAYOUT_SEBEOLSIK_391 => t!("layout_ko_3bul391").to_string(),
        KOREAN_LAYOUT_SEBEOLSIK_NOSHIFT => t!("layout_ko_3bul_noshift").to_string(),
        KOREAN_LAYOUT_SIN3_P2 => t!("layout_ko_3bul_sin3_p2").to_string(),
        // 나머지 내장 자판은 자판 파일의 언어별 이름을 쓴다. 사용자 정의 프로필은
        // core 와 동일하게 빈 문자열(GUI/CLI 가 metadata 의 display_name 을 별도 resolve).
        n if !korean_layout_display_name(n).is_empty() => {
            unim::keystroke::profile::load_builtin_profile(n)
                .ok()
                .and_then(|p| p.metadata.display_name)
                .map_or_else(|| korean_layout_display_name(n).to_string(), |d| d.resolve(&rust_i18n::locale()).to_string())
        }
        _ => String::new(),
    }
}

pub(super) fn mode_sharing_display_name_localized(mode: ModeSharingMode) -> String {
    match mode {
        ModeSharingMode::Global => t!("mode_sharing_global").to_string(),
        ModeSharingMode::PerApp => t!("mode_sharing_perapp").to_string(),
    }
}

pub(super) fn commit_unit_display_name_localized(unit: CommitUnit) -> String {
    match unit {
        CommitUnit::Syllable => t!("commit_unit_syllable").to_string(),
        CommitUnit::Word => t!("commit_unit_word").to_string(),
        CommitUnit::Smart => t!("commit_unit_smart").to_string(),
    }
}

pub(super) fn hanja_output_format_display_name_localized(fmt: HanjaOutputFormat) -> String {
    match fmt {
        HanjaOutputFormat::Hanja => t!("hanja_output_format_hanja").to_string(),
        HanjaOutputFormat::HangulHanja => t!("hanja_output_format_hangul_hanja").to_string(),
        HanjaOutputFormat::HanjaHangul => t!("hanja_output_format_hanja_hangul").to_string(),
    }
}

// ─────────────────────────────────────────────────────────────────────────────
// Config path
// ─────────────────────────────────────────────────────────────────────────────

pub(super) fn config_show() {
    let config = UnimConfig::load_from_default_path();

    show_layout_and_mode(&config);
    show_typefix_summary(&config);
    show_snippet_and_voice(&config);
    show_typefix_detail(&config);
    show_behavior(&config);
    show_korean_compose(&config);
    println!();
    if let Some(path) = UnimConfig::default_config_path() {
        println!("{}: {}", t!("config_file_label"), path.display());
    }
}

/// 자판·한/영 상태·전환키·확정 단위 설정을 보여준다.
fn show_layout_and_mode(config: &UnimConfig) {
    let korean_name = korean_layout_display_name_localized(&config.engine.korean.layout);
    let english_name = english_layout_display_name(&config.engine.english.layout);

    let default_category_name = match config.engine.default_category {
        InputCategory::Korean => t!("korean_mode"),
        InputCategory::English => t!("english_mode"),
    };

    let mode_sharing_name = mode_sharing_display_name_localized(config.engine.mode_sharing);

    println!("{}", t!("settings_title"));
    println!("================");
    println!(
        "{}: {} ({})",
        t!("korean_layout_label"),
        korean_name,
        config.engine.korean.layout
    );
    {
        // None         → 프로필 기본값 사용
        // Some(vec![]) → 사용자가 명시적으로 모두 OFF
        // Some(list)   → 명시 활성 목록
        let display = match &config.engine.korean.active_rule_sets {
            None => t!("profile_default").to_string(),
            Some(list) if list.is_empty() => t!("korean_active_rule_sets_all_off").to_string(),
            Some(list) => list.join(", "),
        };
        println!("{}: {}", t!("korean_active_rule_sets_label"), display);
    }
    println!(
        "{}: {} ({})",
        t!("english_layout_label"),
        english_name,
        config.engine.english.layout
    );
    println!(
        "{}: {}",
        t!("default_category_label"),
        default_category_name
    );
    println!("{}: {}", t!("mode_sharing_label"), mode_sharing_name);
    println!(
        "{}: {}",
        t!("toggle_keys_label"),
        config.engine.toggle_keys.join(", ")
    );
    println!(
        "{}: {}",
        t!("hanja_keys_label"),
        config.engine.hanja_keys.join(", ")
    );
    println!(
        "{}: {} {}",
        t!("commit_unit_label"),
        commit_unit_display_name_localized(config.engine.korean.commit_unit),
        t!("commit_unit_note")
    );
    println!(
        "{}: {} {}",
        t!("hanja_output_format_label"),
        hanja_output_format_display_name_localized(config.engine.korean.hanja_output_format),
        t!("hanja_output_format_note")
    );
    println!(
        "{}: {}",
        t!("word_mode_apps_label"),
        config.engine.korean.word_mode_apps.join(", ")
    );
}

/// 자동 오타 교정이 켜졌는지와 토글 단축키를 보여준다.
fn show_typefix_summary(config: &UnimConfig) {
    let auto_typefix_status = if config.engine.auto_typefix.enabled {
        t!("enabled")
    } else {
        t!("disabled")
    };
    println!("{}: {}", t!("auto_typefix_label"), auto_typefix_status);
    {
        // 토글 단축키 3종 — ATF off 상태에서도 전체 켜기용으로 쓰이므로 항상 표시.
        let atf = &config.engine.auto_typefix;
        println!(
            "{}",
            t!(
                "config_atfix_toggle_keys_line",
                all = display_keys(&atf.toggle_enabled_keys),
                fwd = display_keys(&atf.toggle_forward_keys),
                rev = display_keys(&atf.toggle_reverse_keys)
            )
        );
    }
}

/// 상용구와 음성 입력 설정을 보여준다.
fn show_snippet_and_voice(config: &UnimConfig) {
    println!(
        "{}: {}",
        t!("voice_toggle_keys_label"),
        display_keys(&config.engine.voice.toggle_keys)
    );
    {
        let sn = &config.engine.snippet;
        println!(
            "{}: {}",
            t!("snippet_label"),
            if sn.enabled { t!("enabled") } else { t!("disabled") }
        );
        if sn.enabled {
            println!(
                "{}",
                t!(
                    "config_snippet_line",
                    trigger = sn.trigger.clone(),
                    register = display_keys(&sn.register_keys),
                    undo = display_keys(&sn.undo_keys),
                    count = unim::snippet::SnippetStore::load_from_default_path()
                        .len()
                        .to_string()
                )
            );
            println!(
                "{}",
                t!("config_snippet_exclude_line", apps = display_keys(&sn.exclude_apps))
            );
        }
    }
    println!(
        "{}: {}",
        t!("voice_backend_label"),
        config.engine.voice.backend.as_str()
    );
    println!(
        "{}: {}",
        t!("voice_engine_label"),
        config.engine.voice.engine.as_str()
    );
    println!(
        "{}: {}",
        t!("voice_model_label"),
        config.engine.voice.model.as_str()
    );
    println!(
        "{}: {}",
        t!("voice_bar_visible_label"),
        if config.engine.voice.bar_visible { t!("enabled") } else { t!("disabled") }
    );
    println!(
        "{}: {}",
        t!("voice_beep_label"),
        if config.engine.voice.beep { t!("enabled") } else { t!("disabled") }
    );
    println!(
        "{}: {}",
        t!("voice_microphone_label"),
        if config.engine.voice.microphone.is_empty() {
            t!("voice_microphone_default").to_string()
        } else {
            config.engine.voice.microphone.clone()
        }
    );
    println!(
        "{}: {}",
        t!("voice_key_interrupt_label"),
        config.engine.voice.key_interrupt.as_str()
    );
}

/// 자동 오타 교정이 켜져 있을 때 세부 값을 보여준다.
fn show_typefix_detail(config: &UnimConfig) {
    if config.engine.auto_typefix.enabled {
        let atf = &config.engine.auto_typefix;
        println!(
            "{}",
            t!(
                "config_atfix_status_line",
                fwd = if atf.forward { "ON" } else { "OFF" },
                rev = if atf.reverse { "ON" } else { "OFF" }
            )
        );
        println!(
            "{}",
            t!(
                "config_atfix_threshold_line",
                kor = atf.kor_syllable_threshold.to_string(),
                eng = atf.eng_word_min_length.to_string()
            )
        );
        println!(
            "{}",
            t!(
                "config_atfix_window_line",
                fwd_ms = atf.forward_time_window_ms.to_string(),
                rev_ms = atf.reverse_time_window_ms.to_string()
            )
        );
        println!(
            "{}",
            t!(
                "config_atfix_retrigger_line",
                rb = if atf.suppress.rollback { "ON" } else { "OFF" },
                obs = atf.observation_timeout_secs.to_string(),
                exp = atf.tentative_expiry_hours.to_string()
            )
        );
        let ud = UserDictionary::load_from_default_path();
        println!(
            "{}",
            t!(
                "config_atfix_userdict_line",
                state = if atf.user_dict.enabled { "ON" } else { "OFF" },
                count = ud.len().to_string()
            )
        );
    }
}

/// 영문 자동 전환·접근성·상황 알림·앱별 규칙 설정을 보여준다.
fn show_behavior(config: &UnimConfig) {
    let auto_english_status = if config.engine.auto_english.enabled {
        t!("enabled")
    } else {
        t!("disabled")
    };
    println!("{}: {}", t!("auto_english_label"), auto_english_status);
    if config.engine.auto_english.enabled {
        println!(
            "  - {}: {}",
            t!("auto_english_keys_label"),
            config.engine.auto_english.trigger_keys.join(", ")
        );
    }
    let toggle_beep_status = if config.engine.toggle_announce_beep {
        t!("enabled")
    } else {
        t!("disabled")
    };
    println!(
        "{}: {}",
        t!("toggle_announce_beep_label"),
        toggle_beep_status
    );
    let ignore_repeat_status = if config.engine.ignore_key_repeat {
        t!("enabled")
    } else {
        t!("disabled")
    };
    println!(
        "{}: {}",
        t!("ignore_key_repeat_label"),
        ignore_repeat_status
    );
    {
        let n = &config.engine.notify;
        println!(
            "{}: {}",
            t!("notify_label"),
            if n.enabled {
                t!("enabled")
            } else {
                t!("disabled")
            }
        );
        if n.enabled {
            println!(
                "{}",
                t!(
                    "config_notify_line",
                    ms = n.duration_ms.to_string(),
                    lang = n.language.as_str(),
                    show = if n.show_text { "ON" } else { "OFF" },
                    corner = n.corner.as_str()
                )
            );
            println!(
                "{}",
                t!(
                    "config_notify_events_line",
                    events = display_keys(&n.events)
                )
            );
        }
    }
    println!(
        "{}: {}",
        t!("app_rules_label"),
        if config.engine.app_rules.is_empty() {
            t!("not_set").to_string()
        } else {
            format!("{} rules", config.engine.app_rules.len())
        }
    );
}

/// 모아치기·모음 끌어오기·쌍자음 풀어쓰기 설정을 보여준다.
fn show_korean_compose(config: &UnimConfig) {
    // 모아치기 설정 (supports_moachigi 자판에서만 유효)
    if config.engine.korean.bidirectional_combine.is_some()
        || config.engine.korean.chord_window_ms.is_some()
    {
        println!("-- 모아치기 (moachigi) --");
        match config.engine.korean.bidirectional_combine {
            Some(v) => println!("  korean-bidirectional-combine: {v}"),
            None => println!("  korean-bidirectional-combine: 자판 기본값"),
        }
        match config.engine.korean.chord_window_ms {
            Some(v) => println!("  korean-chord-window-ms: {v}ms"),
            None => println!("  korean-chord-window-ms: 자판 기본값"),
        }
    }
    // 끌어오기 설정 (supports_vowel_pull 자판에서만 유효, 기본 true)
    println!("-- 끌어오기 (vowel pull) --");
    println!(
        "  korean-vowel-pull-stretch-cancel: {}",
        config.engine.korean.vowel_pull.stretch_cancel
    );
    println!("-- 쌍자음 풀어쓰기 --");
    println!(
        "  korean-unpack-lone-double: {}",
        config.engine.korean.unpack_lone_double.as_str()
    );
    println!("-- 키패드 자판 (숫자패드) --");
    let pad = config.engine.korean.keypad_layout.as_str();
    println!("  korean-keypad-layout: {}", if pad.is_empty() { "off" } else { pad });
    println!("  korean-keypad-arrangement: {}", config.engine.korean.keypad_arrangement.as_str());
    println!("  korean-keypad-repeat-timeout-ms: {}", config.engine.korean.keypad_repeat_timeout_ms);
}

/// 단축키 목록 표시용 — 비어 있으면 "(사용 안 함)" 라벨로 노출한다(옵트인 키 3종 공통).
pub(super) fn display_keys(keys: &[String]) -> String {
    if keys.is_empty() {
        t!("keys_unset").to_string()
    } else {
        keys.join(", ")
    }
}
