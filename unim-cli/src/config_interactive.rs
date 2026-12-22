//! 대화형 설정

use dialoguer::{theme::ColorfulTheme, Confirm, Input, Select};
use rust_i18n::t;
use unim::config::{
    english_layout_display_name, Config as UnimConfig,
    InputCategory, ModeSharingMode, ENGLISH_LAYOUT_BUILTINS,
    KOREAN_LAYOUT_BUILTINS,
};
use super::config_show::{config_show, korean_layout_display_name_localized, mode_sharing_display_name_localized};

pub(super) fn config_interactive() {
    let mut config = UnimConfig::load_from_default_path();
    // 저장 직전 재로드 비교용 스냅샷(GAP-config-05) — 세션 시작 이후 외부에서 파일이
    // 바뀌었는지 판정한다. Config 는 PartialEq 를 파생하지 않으므로 Debug 문자열로 비교.
    let session_start_snapshot = format!("{:?}", config.engine);
    let theme = ColorfulTheme::default();

    loop {
        println!("\x1B[2J\x1B[1;1H");
        config_show();

        let options = vec![
            t!("korean_layout_label").to_string(),
            t!("english_layout_label").to_string(),
            t!("default_category_label").to_string(),
            t!("mode_sharing_label").to_string(),
            t!("toggle_keys_label").to_string(),
            t!("hanja_keys_label").to_string(),
            t!("config_reset_desc").to_string(),
            t!("save_and_exit").to_string(),
            t!("exit_without_save").to_string(),
        ];

        let selection = Select::with_theme(&theme)
            .with_prompt(t!("select_setting").to_string())
            .default(0)
            .items(&options)
            .interact()
            .unwrap();

        match selection {
            0 => {
                pick_korean_layout(&mut config, &theme);
            }
            1 => {
                pick_english_layout(&mut config, &theme);
            }
            2 => {
                pick_default_category(&mut config, &theme);
            }
            3 => {
                pick_mode_sharing(&mut config, &theme);
            }
            4 => {
                edit_key_list(&mut config.engine.toggle_keys, &t!("toggle_keys_label"), &theme);
            }
            5 => {
                edit_key_list(&mut config.engine.hanja_keys, &t!("hanja_keys_label"), &theme);
            }
            6 => {
                if Confirm::with_theme(&theme)
                    .with_prompt(t!("confirm_reset").to_string())
                    .default(false)
                    .interact()
                    .unwrap()
                {
                    config = UnimConfig::default();
                    println!("{}", t!("config_reset_done"));
                }
            }
            7 => {
                // 저장 직전 재로드 + diff 경고(GAP-config-05) — 대화형 세션이 열려 있는
                // 동안 외부(다른 unim-cli 인스턴스, 데몬, 설정 GUI 등)에서 파일이 바뀌면
                // 이 세션의 저장이 그 변경을 그대로 덮어쓴다. 병합은 하지 않고 경고만 한다.
                let latest_on_disk = UnimConfig::load_from_default_path();
                if format!("{:?}", latest_on_disk.engine) != session_start_snapshot {
                    eprintln!("{}", t!("interactive_external_change_warning"));
                }
                if let Err(e) = config.save_to_default_path() {
                    eprintln!("{}", t!("execution_error", error = e.to_string()));
                } else {
                    println!("{}", t!("config_saved"));
                }
                break;
            }
            8 => {
                println!("{}", t!("exit_canceled"));
                break;
            }
            _ => unreachable!(),
        }
    }
}

/// 대화형 설정: 한글 자판을 고른다.
fn pick_korean_layout(config: &mut UnimConfig, theme: &ColorfulTheme) {
    let layouts = KOREAN_LAYOUT_BUILTINS;
    let layout_names: Vec<String> = layouts
        .iter()
        .map(|n| korean_layout_display_name_localized(n))
        .collect();
    let current_idx = layouts
        .iter()
        .position(|n| *n == config.engine.korean.layout.as_str())
        .unwrap_or(0);
    let s = Select::with_theme(theme)
        .with_prompt(t!("select_korean_layout").to_string())
        .items(&layout_names)
        .default(current_idx)
        .interact()
        .unwrap();

    config.engine.korean.layout = layouts[s].to_string();
}

/// 대화형 설정: 영문 자판을 고른다.
fn pick_english_layout(config: &mut UnimConfig, theme: &ColorfulTheme) {
    let layouts = ENGLISH_LAYOUT_BUILTINS;
    let layout_names: Vec<&str> = layouts
        .iter()
        .map(|n| english_layout_display_name(n))
        .collect();
    let current_idx = layouts
        .iter()
        .position(|n| *n == config.engine.english.layout.as_str())
        .unwrap_or(0);
    let s = Select::with_theme(theme)
        .with_prompt(t!("select_english_layout").to_string())
        .items(&layout_names)
        .default(current_idx)
        .interact()
        .unwrap();

    config.engine.english.layout = layouts[s].to_string();
}

/// 대화형 설정: 기본 한/영 상태를 고른다.
fn pick_default_category(config: &mut UnimConfig, theme: &ColorfulTheme) {
    let categories = [InputCategory::Korean, InputCategory::English];
    let category_names: Vec<String> = categories
        .iter()
        .map(|c| match c {
            InputCategory::Korean => t!("korean_mode").to_string(),
            InputCategory::English => t!("english_mode").to_string(),
        })
        .collect();
    let current_idx = categories
        .iter()
        .position(|c| *c == config.engine.default_category)
        .unwrap_or(0);
    let s = Select::with_theme(theme)
        .with_prompt(t!("select_default_category").to_string())
        .items(&category_names)
        .default(current_idx)
        .interact()
        .unwrap();

    config.engine.default_category = categories[s];
}

/// 대화형 설정: 한/영 상태를 공유하는 범위를 고른다.
fn pick_mode_sharing(config: &mut UnimConfig, theme: &ColorfulTheme) {
    let modes = ModeSharingMode::all();
    let mode_names: Vec<String> = modes
        .iter()
        .map(|m| mode_sharing_display_name_localized(*m))
        .collect();
    let current_idx = modes
        .iter()
        .position(|m| *m == config.engine.mode_sharing)
        .unwrap_or(0);
    let s = Select::with_theme(theme)
        .with_prompt(t!("select_mode_sharing").to_string())
        .items(&mode_names)
        .default(current_idx)
        .interact()
        .unwrap();

    config.engine.mode_sharing = modes[s];
}

/// 대화형 설정: 쉼표로 나눈 키 목록을 고친다. 빈 입력이면 그대로 둔다.
fn edit_key_list(target: &mut Vec<String>, prompt: &str, theme: &ColorfulTheme) {
    let current = target.join(",");
    let input: String = Input::with_theme(theme)
        .with_prompt(prompt)
        .default(current)
        .interact_text()
        .unwrap();
    let keys: Vec<String> = input
        .split(',')
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .collect();
    if !keys.is_empty() {
        *target = keys;
    }
}
