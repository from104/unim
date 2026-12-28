//! 명령줄 인자 정의

use clap::{Parser, Subcommand, ValueEnum};
use rust_i18n::t;
use std::path::PathBuf;
use unim::config::{KOREAN_LAYOUT_BUILTINS, normalize_korean_layout_name};
use unim::keystroke::profile::{ProfileRegistry, resolve_inherits};
use super::{h, snippet_cmd, voice_engine_help, voice_model};

/// UNIM-cli: Korean/English keyboard converter + settings manager
#[derive(Parser, Debug)]
#[command(
    author,
    version,
    about = h("help_cli_about"),
    long_about = h("help_cli_long_about"),
    args_conflicts_with_subcommands = true
)]
pub(super) struct Cli {
    #[arg(
        name = "FILE",
        help = h("help_cli_files_short"),
        long_help = h("help_cli_files_long"),
    )]
    pub(super) input_files: Vec<String>,

    #[arg(
        short, long, value_name = "FILE",
        help = h("help_cli_output_short"),
        long_help = h("help_cli_output_long"),
    )]
    pub(super) output: Option<String>,

    #[arg(
        short, long, group = "conversion", default_value_t = true,
        help = h("help_cli_compose_short"),
        long_help = h("help_cli_compose_long"),
    )]
    pub(super) compose: bool,

    #[arg(
        short, long, group = "conversion",
        help = h("help_cli_decompose_short"),
        long_help = h("help_cli_decompose_long"),
    )]
    pub(super) decompose: bool,

    #[arg(
        short = 'k', long = "korean-keyboard", value_name = "LAYOUT",
        default_value = "2bul", value_parser = parse_korean_keyboard,
        help = h("help_cli_korean_keyboard_short"),
        long_help = h("help_cli_korean_keyboard_long"),
    )]
    pub(super) korean_keyboard: String,

    #[arg(
        short = 'e', long = "english-keyboard", value_enum,
        default_value_t = EnglishKeyboardMode::Qwerty,
        help = h("help_cli_english_keyboard_short"),
        long_help = h("help_cli_english_keyboard_long"),
    )]
    pub(super) english_keyboard: EnglishKeyboardMode,

    #[command(subcommand)]
    pub(super) command: Option<Commands>,
}

#[derive(Subcommand, Debug)]
pub(super) enum Commands {
    /// Manage settings (placeholder; overridden by command attributes)
    #[command(
        about = h("help_cmd_config_about"),
        long_about = h("help_cmd_config_long"),
    )]
    Config {
        #[command(subcommand)]
        command: Option<ConfigCommands>,
    },
    /// Trigger an action on the daemon (placeholder; overridden)
    #[command(
        about = h("help_cmd_trigger_about"),
        long_about = h("help_cmd_trigger_long"),
    )]
    Trigger {
        #[arg(
            help = h("help_arg_trigger_action_short"),
            long_help = h("help_arg_trigger_action_long"),
        )]
        action: String,
    },
    /// Commit text through the daemon (placeholder; overridden)
    #[command(
        name = "commit-text",
        about = h("help_cmd_commit_text_about"),
        long_about = h("help_cmd_commit_text_long"),
    )]
    CommitText {
        #[arg(help = h("help_arg_commit_text_text"))]
        text: String,
        #[arg(long, default_value_t = 0, help = h("help_arg_commit_text_delay"))]
        delay: u64,
        #[arg(long, default_value = "cli", help = h("help_arg_commit_text_source"))]
        source: String,
    },
    /// Control the voice input service (toggle/start/stop)
    #[command(about = h("help_cmd_voice_about"))]
    Voice {
        #[command(subcommand)]
        command: VoiceCommands,
    },
    /// Query daemon runtime state
    #[command(about = h("help_cmd_daemon_about"))]
    Daemon {
        #[command(subcommand)]
        command: DaemonCommands,
    },
    /// Manage word dictionaries (placeholder; overridden)
    #[command(
        about = h("help_cmd_dict_about"),
        long_about = h("help_cmd_dict_long"),
    )]
    Dict {
        #[command(subcommand)]
        command: Option<DictCommands>,
    },
    /// Manage text snippets (abbreviation expansion)
    #[command(
        about = h("help_cmd_snippet_about"),
        long_about = h("help_cmd_snippet_long"),
    )]
    Snippet {
        #[command(subcommand)]
        command: snippet_cmd::SnippetCommand,
    },
}

/// 음성 입력 서비스(`org.atit.unim.Voice`) 제어 — 스크립트·외부 단축키 도구용.
#[derive(Subcommand, Debug)]
pub(super) enum VoiceCommands {
    /// Toggle voice input (start if off, stop if on)
    #[command(about = h("help_voice_toggle_about"))]
    Toggle,
    /// Start voice input
    #[command(about = h("help_voice_start_about"))]
    Start,
    /// Stop voice input
    #[command(about = h("help_voice_stop_about"))]
    Stop,
    /// Download or remove the speech recognition model files
    #[command(about = h("help_voice_model_about"))]
    Model {
        #[command(subcommand)]
        command: voice_model::VoiceModelCommands,
    },
}

#[derive(Subcommand, Debug)]
pub(super) enum DaemonCommands {
    /// List currently registered frontends
    #[command(about = h("help_daemon_frontends_about"))]
    Frontends,
}

#[derive(Subcommand, Debug)]
pub(super) enum ConfigCommands {
    /// Show current settings (placeholder)
    #[command(
        about = h("help_cfg_show_about"),
        long_about = h("help_cfg_show_long"),
    )]
    Show,
    /// Set a config value (placeholder)
    #[command(
        about = h("help_cfg_set_about"),
        long_about = h("help_cfg_set_long"),
    )]
    Set {
        #[arg(
            value_enum,
            help = h("help_cfg_set_key_short"),
            long_help = h("help_cfg_set_key_long"),
        )]
        key: ConfigKey,
        #[arg(
            help = h("help_cfg_set_value_short"),
            long_help = h("help_cfg_set_value_long"),
        )]
        value: String,
    },
    /// Show config file path (placeholder)
    #[command(
        about = h("help_cfg_path_about"),
        long_about = h("help_cfg_path_long"),
    )]
    Path,
    /// Reset settings to defaults (placeholder)
    #[command(
        about = h("help_cfg_reset_about"),
        long_about = h("help_cfg_reset_long"),
    )]
    Reset,
    /// Start interactive editor (placeholder)
    #[command(
        about = h("help_cfg_interactive_about"),
        long_about = h("help_cfg_interactive_long"),
    )]
    Interactive,
    /// Inspect/validate keyboard layout profiles (placeholder)
    #[command(
        about = h("help_cfg_layout_about"),
        long_about = h("help_cfg_layout_long"),
    )]
    Layout {
        #[command(subcommand)]
        action: LayoutAction,
    },
    /// 이동됨: `unim-cli dict user-dict` 사용 (하위 호환용 숨김 별칭)
    #[command(
        hide = true,
        about = h("help_cfg_userdict_about"),
        long_about = h("help_cfg_userdict_long"),
    )]
    UserDict {
        #[command(subcommand)]
        action: UserDictCommand,
    },
    /// 이동됨: `unim-cli dict blacklist` 사용 (하위 호환용 숨김 별칭)
    #[command(
        hide = true,
        about = h("help_cmd_blacklist_about"),
        long_about = h("help_cmd_blacklist_long"),
    )]
    Blacklist {
        #[command(subcommand)]
        action: BlacklistCommand,
    },
}

/// 사전(단어 목록) 관리 서브커맨드. 원래 `config` 아래 있던 `user-dict`·
/// `blacklist` 를 최상위로 옮긴 신설 그룹 (2026-09-07, 기현님 지시).
#[derive(Subcommand, Debug)]
pub(super) enum DictCommands {
    /// Manage reverse auto-correction dictionary (placeholder)
    #[command(
        about = h("help_cfg_userdict_about"),
        long_about = h("help_cfg_userdict_long"),
    )]
    UserDict {
        #[command(subcommand)]
        action: UserDictCommand,
    },
    /// Manage `AutoTypeFix` blacklist (learned correction suppressions)
    #[command(
        about = h("help_cmd_blacklist_about"),
        long_about = h("help_cmd_blacklist_long"),
    )]
    Blacklist {
        #[command(subcommand)]
        action: BlacklistCommand,
    },
    /// Manage the Hanja user dictionary (words missing from the built-in dictionary)
    #[command(
        about = h("help_hd_about"),
        long_about = h("help_hd_long"),
    )]
    Hanja {
        #[command(subcommand)]
        action: HanjaDictCommand,
    },
}

/// 한자 사용자 사전(`hanja-userdict.json`) 관리 서브커맨드.
/// 위치 인자(현재 쌍)와 옵션(새 값 `--hangul`/`--hanja`)은 필드 id 가 달라 충돌하지 않는다.
#[derive(Subcommand, Debug)]
pub(super) enum HanjaDictCommand {
    /// List entries (optionally only one Hangul reading)
    #[command(
        about = h("help_hd_list_about"),
        long_about = h("help_hd_list_long"),
    )]
    List {
        #[arg(
            help = h("help_hd_arg_hangul_short"),
            long_help = h("help_hd_arg_hangul_long"),
        )]
        hangul: Option<String>,
    },
    /// Add an entry
    #[command(
        about = h("help_hd_add_about"),
        long_about = h("help_hd_add_long"),
    )]
    Add {
        #[arg(
            help = h("help_hd_arg_hangul_short"),
            long_help = h("help_hd_arg_hangul_long"),
        )]
        hangul: String,
        #[arg(
            help = h("help_hd_arg_hanja_short"),
            long_help = h("help_hd_arg_hanja_long"),
        )]
        hanja: String,
        #[arg(
            long,
            help = h("help_hd_arg_meaning_short"),
            long_help = h("help_hd_arg_meaning_long"),
        )]
        meaning: Option<String>,
    },
    /// Edit an entry
    #[command(
        about = h("help_hd_edit_about"),
        long_about = h("help_hd_edit_long"),
    )]
    Edit {
        #[arg(
            help = h("help_hd_arg_hangul_short"),
            long_help = h("help_hd_arg_hangul_long"),
        )]
        hangul: String,
        #[arg(
            help = h("help_hd_arg_hanja_short"),
            long_help = h("help_hd_arg_hanja_long"),
        )]
        hanja: String,
        #[arg(
            long = "hangul",
            help = h("help_hd_arg_new_hangul_short"),
            long_help = h("help_hd_arg_new_hangul_long"),
        )]
        new_hangul: Option<String>,
        #[arg(
            long = "hanja",
            help = h("help_hd_arg_new_hanja_short"),
            long_help = h("help_hd_arg_new_hanja_long"),
        )]
        new_hanja: Option<String>,
        #[arg(
            long,
            help = h("help_hd_arg_meaning_short"),
            long_help = h("help_hd_arg_meaning_edit_long"),
        )]
        meaning: Option<String>,
    },
    /// Remove one entry, or every entry of a Hangul reading
    #[command(
        about = h("help_hd_remove_about"),
        long_about = h("help_hd_remove_long"),
    )]
    Remove {
        #[arg(
            help = h("help_hd_arg_hangul_short"),
            long_help = h("help_hd_arg_hangul_long"),
        )]
        hangul: String,
        #[arg(
            help = h("help_hd_arg_hanja_opt_short"),
            long_help = h("help_hd_arg_hanja_opt_long"),
        )]
        hanja: Option<String>,
        #[arg(
            short = 'y',
            long = "yes",
            help = h("help_dict_yes_short"),
            long_help = h("help_dict_yes_long"),
        )]
        yes: bool,
    },
    /// Delete all entries (or set aside an unreadable file)
    #[command(
        about = h("help_hd_clear_about"),
        long_about = h("help_hd_clear_long"),
    )]
    Clear {
        #[arg(
            short = 'y',
            long = "yes",
            help = h("help_hd_clear_yes_short"),
            long_help = h("help_hd_clear_yes_long"),
        )]
        yes: bool,
    },
    /// Show the dictionary file path
    #[command(
        about = h("help_hd_path_about"),
        long_about = h("help_hd_path_long"),
    )]
    Path,
}

/// 역방향 자동 교정 사전 (`AutoTypeFix` reverse 전용 whitelist) 관리 서브커맨드.
#[derive(Subcommand, Debug)]
pub(super) enum UserDictCommand {
    /// List dictionary words (placeholder)
    #[command(
        about = h("help_ud_list_about"),
        long_about = h("help_ud_list_long"),
    )]
    List,
    /// Add a word (placeholder)
    #[command(
        about = h("help_ud_add_about"),
        long_about = h("help_ud_add_long"),
    )]
    Add {
        #[arg(
            required = true,
            num_args = 1..,
            help = h("help_ud_add_word_short"),
            long_help = h("help_ud_add_word_long"),
        )]
        words: Vec<String>,
        #[arg(
            long,
            help = h("help_ud_add_note_short"),
            long_help = h("help_ud_add_note_long"),
        )]
        note: Option<String>,
    },
    /// Remove a word (placeholder)
    #[command(
        about = h("help_ud_remove_about"),
        long_about = h("help_ud_remove_long"),
    )]
    Remove {
        #[arg(
            required = true,
            num_args = 1..,
            help = h("help_ud_remove_word_short"),
            long_help = h("help_ud_remove_word_long"),
        )]
        words: Vec<String>,
        #[arg(
            short = 'y',
            long = "yes",
            help = h("help_dict_yes_short"),
            long_help = h("help_dict_yes_long"),
        )]
        yes: bool,
    },
    /// Clear the dictionary (placeholder)
    #[command(
        about = h("help_ud_clear_about"),
        long_about = h("help_ud_clear_long"),
    )]
    Clear,
    /// Show dictionary file path (placeholder)
    #[command(
        about = h("help_ud_path_about"),
        long_about = h("help_ud_path_long"),
    )]
    Path,
}

/// `AutoTypeFix` 블랙리스트 관리 서브커맨드.
#[derive(Subcommand, Debug)]
pub(super) enum BlacklistCommand {
    /// List blacklist entries (placeholder)
    #[command(
        about = h("help_bl_list_about"),
        long_about = h("help_bl_list_long"),
    )]
    List,
    /// Remove a blacklist entry by index (placeholder)
    #[command(
        about = h("help_bl_remove_about"),
        long_about = h("help_bl_remove_long"),
    )]
    Remove {
        #[arg(
            required = true,
            num_args = 1..,
            help = h("help_bl_remove_idx_short"),
            long_help = h("help_bl_remove_idx_long"),
        )]
        indices: Vec<usize>,
        #[arg(
            short = 'y',
            long = "yes",
            help = h("help_dict_yes_short"),
            long_help = h("help_dict_yes_long"),
        )]
        yes: bool,
    },
    /// Clear all blacklist entries (placeholder)
    #[command(
        about = h("help_bl_clear_about"),
        long_about = h("help_bl_clear_long"),
    )]
    Clear,
    /// Show blacklist file path (placeholder)
    #[command(
        about = h("help_bl_path_about"),
        long_about = h("help_bl_path_long"),
    )]
    Path,
}

#[derive(Subcommand, Debug)]
pub(super) enum LayoutAction {
    /// List builtin and user profiles (placeholder)
    #[command(
        about = h("help_layout_list_about"),
        long_about = h("help_layout_list_long"),
    )]
    List,
    /// Describe a profile (placeholder)
    #[command(
        about = h("help_layout_describe_about"),
        long_about = h("help_layout_describe_long"),
    )]
    Describe {
        #[arg(
            help = h("help_layout_describe_name_short"),
            long_help = h("help_layout_describe_name_long"),
        )]
        name: String,
    },
    /// Validate a profile file (placeholder)
    #[command(
        about = h("help_layout_validate_about"),
        long_about = h("help_layout_validate_long"),
    )]
    Validate {
        #[arg(
            help = h("help_layout_validate_file_short"),
            long_help = h("help_layout_validate_file_long"),
        )]
        file: PathBuf,
    },
}

/// `-k` 값을 자판 이름으로 바꾼다. 짧은 이름 말고도 설정에서 고를 수 있는 한글 자판을 모두 받는다.
fn parse_korean_keyboard(value: &str) -> Result<String, String> {
    let name = match value {
        "anmatae" => "ko_3bul_anmatae".to_string(),
        "3bul_qwerty" => "ko_3bul_qwerty".to_string(),
        other => normalize_korean_layout_name(other),
    };
    // 기본값도 여기를 지난다. 내장 자판이면 사용자 자판 폴더를 읽지 않는다.
    if KOREAN_LAYOUT_BUILTINS.contains(&name.as_str()) {
        return Ok(name);
    }
    let registry = ProfileRegistry::new();
    // 상속을 풀지 못하는 자판은 변환할 때 두벌식으로 바뀌므로 여기서 거절한다.
    let is_korean = |n: &str| {
        registry.find_raw(n).is_some_and(|p| p.language == "korean" && resolve_inherits(&p, &registry).is_ok())
    };
    if is_korean(&name) {
        return Ok(name);
    }
    let allowed: Vec<String> = registry.list_names().into_iter().filter(|n| is_korean(n)).collect();
    Err(t!(
        "error_invalid_layout",
        kind = t!("korean_layout_label"),
        value = value,
        allowed = allowed.join(", ")
    )
    .to_string())
}

/// 영어 자판 모드 (변환용)
#[derive(Clone, Copy, Debug, ValueEnum)]
pub(super) enum EnglishKeyboardMode {
    /// QWERTY 자판
    #[value(name = "qwerty")]
    Qwerty,
    /// Dvorak 자판
    #[value(name = "dvorak")]
    Dvorak,
    /// Colemak 자판
    #[value(name = "colemak")]
    Colemak,
    /// Colemak-DH 자판
    #[value(name = "colemak_dh")]
    ColemakDh,
    /// Workman 자판
    #[value(name = "workman")]
    Workman,
}

/// 변환 모드
#[derive(Clone, Copy, Debug)]
pub(super) enum ConversionMode {
    KoreanToEnglish,
    EnglishToKorean,
}

#[derive(Clone, Copy, Debug, ValueEnum)]
pub(super) enum ConfigKey {
    /// 한국어 레이아웃 (2bul, 3bul390, 3bul391, `3bul_noshift`, `3bul_qwerty`)
    #[value(name = "korean-layout", help = h("help_ck_korean_layout"))]
    KoreanLayout,
    /// 영어 레이아웃 (qwerty, dvorak, colemak, `colemak_dh`, workman)
    #[value(name = "english-layout", help = h("help_ck_english_layout"))]
    EnglishLayout,
    /// 한국어 자판 활성 규칙 세트 (쉼표 구분, 빈 문자열 = 프로필 기본값 사용)
    #[value(
        name = "korean-active-rule-sets",
        help = h("help_ck_korean_active_rule_sets")
    )]
    KoreanActiveRuleSets,
    /// 초기 입력 모드 (korean, english)
    #[value(name = "default-category", help = h("help_ck_default_category"))]
    DefaultCategory,
    /// 모드 공유 방식 (global, per-app)
    #[value(name = "mode-sharing", help = h("help_ck_mode_sharing"))]
    ModeSharing,
    /// 한/영 전환 키 (예: Korean,RightAlt)
    #[value(name = "toggle-keys", help = h("help_ck_toggle_keys"))]
    ToggleKeys,
    /// 한자/특수문자 키 (예: Hanja,F9)
    #[value(name = "hanja-keys", help = h("help_ck_hanja_keys"))]
    HanjaKeys,
    /// 자동 오타 교정 활성화 (true, false)
    #[value(name = "auto-typefix", help = h("help_ck_auto_typefix"))]
    AutoTypeFix,
    /// 자동 오타 교정: 한글 음절 임계값 (2~6)
    #[value(
        name = "auto-typefix-kor-threshold",
        help = h("help_ck_auto_typefix_kor_threshold")
    )]
    AutoTypeFixKorThreshold,
    /// 자동 오타 교정: 영문 단어 최소 길이 (3~8)
    #[value(
        name = "auto-typefix-eng-min-length",
        help = h("help_ck_auto_typefix_eng_min_length")
    )]
    AutoTypeFixEngMinLength,
    /// 자동 오타 교정: 순방향 시간 윈도우 (500~5000 ms)
    #[value(
        name = "auto-typefix-forward-time-window-ms",
        help = h("help_ck_auto_typefix_forward_time_window_ms")
    )]
    AutoTypeFixForwardTimeWindow,
    /// 자동 오타 교정: 역방향 시간 윈도우 (500~5000 ms)
    #[value(
        name = "auto-typefix-reverse-time-window-ms",
        help = h("help_ck_auto_typefix_reverse_time_window_ms")
    )]
    AutoTypeFixReverseTimeWindow,
    /// 자동 오타 교정: 순방향 (영→한) 교정 (true, false)
    #[value(
        name = "auto-typefix-forward",
        help = h("help_ck_auto_typefix_forward")
    )]
    AutoTypeFixForward,
    /// 자동 오타 교정: 역방향 (한→영) 교정 (true, false)
    #[value(
        name = "auto-typefix-reverse",
        help = h("help_ck_auto_typefix_reverse")
    )]
    AutoTypeFixReverse,
    /// 자동 오타 교정: 영단어 매칭 시 억제 (true, false)
    #[value(
        name = "auto-typefix-skip-english-word",
        help = h("help_ck_auto_typefix_skip_english_word")
    )]
    AutoTypeFixSkipEnglishWord,
    /// 자동 오타 교정: 온전한 음절 매칭 시 억제 (true, false)
    #[value(
        name = "auto-typefix-skip-complete-syllable",
        help = h("help_ck_auto_typefix_skip_complete_syllable")
    )]
    AutoTypeFixSkipCompleteSyllable,
    /// 자동 오타 교정: 재트리거 기반 학습형 억제 (true, false)
    #[value(
        name = "auto-typefix-rollback-detection",
        help = h("help_ck_auto_typefix_rollback_detection")
    )]
    AutoTypeFixRollbackDetection,
    /// 자동 오타 교정: 임시 억제 단어 만료 기간 (1~12 시간)
    #[value(
        name = "auto-typefix-tentative-expiry-hours",
        help = h("help_ck_auto_typefix_tentative_expiry_hours")
    )]
    AutoTypeFixTentativeExpiryHours,
    /// 자동 오타 교정: 재트리거 관찰 창 (5~15 초)
    #[value(
        name = "auto-typefix-observation-timeout-secs",
        help = h("help_ck_auto_typefix_observation_timeout_secs")
    )]
    AutoTypeFixObservationTimeoutSecs,
    /// 자동 오타 교정: 역방향 자동 교정 사전 활성화 (true, false)
    #[value(
        name = "auto-typefix-user-dict",
        help = h("help_ck_auto_typefix_user_dict")
    )]
    AutoTypeFixUserDictEnabled,
    /// 자동 오타 교정: 전체 토글 단축키 (쉼표 구분 단일 키, 비우면 사용 안 함. 예: F10, Shift+F9)
    #[value(
        name = "auto-typefix-toggle-keys",
        help = h("help_ck_auto_typefix_toggle_keys")
    )]
    AutoTypeFixToggleKeys,
    /// 자동 오타 교정: 순방향(영→한) 토글 단축키 (쉼표 구분 단일 키, 비우면 사용 안 함)
    #[value(
        name = "auto-typefix-forward-toggle-keys",
        help = h("help_ck_auto_typefix_forward_toggle_keys")
    )]
    AutoTypeFixForwardToggleKeys,
    /// 자동 오타 교정: 역방향(한→영) 토글 단축키 (쉼표 구분 단일 키, 비우면 사용 안 함)
    #[value(
        name = "auto-typefix-reverse-toggle-keys",
        help = h("help_ck_auto_typefix_reverse_toggle_keys")
    )]
    AutoTypeFixReverseToggleKeys,
    /// 음성 입력 토글 단축키 (쉼표 구분, 비우면 사용 안 함. 기본 Ctrl+Shift+Insert)
    #[value(
        name = "voice-toggle-keys",
        help = h("help_ck_voice_toggle_keys")
    )]
    VoiceToggleKeys,
    /// 음성 입력 연산 장치 (auto, gpu, cpu)
    #[value(name = "voice-backend", help = h("help_ck_voice_backend"))]
    VoiceBackend,
    /// 음성 인식 엔진 (auto, transcribe-cpp)
    #[value(name = "voice-engine", help = voice_engine_help())]
    VoiceEngine,
    /// 음성 인식 모델 (auto, `voice model list` 의 id, local:<파일 이름>)
    #[value(name = "voice-model", help = h("help_ck_voice_model"))]
    VoiceModel,
    /// 화면에 늘 떠 있는 작은 음성 막대 표시 (true, false)
    #[value(name = "voice-bar-visible", help = h("help_ck_voice_bar_visible"))]
    VoiceBarVisible,
    /// 음성 입력 켜고 끌 때 신호음 (true, false)
    #[value(name = "voice-beep", help = h("help_ck_voice_beep"))]
    VoiceBeep,
    /// 음성 입력 마이크 장치 이름 (비우면 시스템 기본)
    #[value(name = "voice-microphone", help = h("help_ck_voice_microphone"))]
    VoiceMicrophone,
    /// 음성 입력 중 키를 쳤을 때 (stop = 멈춤, continue = 계속 듣기)
    #[value(name = "voice-key-interrupt", help = h("help_ck_voice_key_interrupt"))]
    VoiceKeyInterrupt,
    /// 자동 영문 모드 전환 활성화 (true, false)
    #[value(name = "auto-english", help = h("help_ck_auto_english"))]
    AutoEnglish,
    /// 자동 영문 전환 트리거 키 (예: key:Escape,char:/,char:,)
    #[value(name = "auto-english-keys", help = h("help_ck_auto_english_keys"))]
    AutoEnglishKeys,
    /// 앱별 모드 규칙 (JSON 형식)
    #[value(name = "app-rules", help = h("help_ck_app_rules"))]
    AppRules,
    /// 모아치기 양방향 자모 결합 (true, false). `supports_moachigi` 자판 전용.
    #[value(
        name = "korean-bidirectional-combine",
        help = h("help_ck_korean_bidirectional_combine")
    )]
    KoreanBidirectionalCombine,
    /// 모아치기 화음 윈도우 (ms, 0=OFF). `supports_moachigi` 자판 전용. Phase 4 예약.
    #[value(
        name = "korean-chord-window-ms",
        help = h("help_ck_korean_chord_window_ms")
    )]
    KoreanChordWindowMs,
    /// 끌어오기 늘여쓰기 되돌리기 (true, false). `supports_vowel_pull` 자판 전용.
    #[value(
        name = "korean-vowel-pull-stretch-cancel",
        help = h("help_ck_korean_vowel_pull_stretch_cancel")
    )]
    KoreanVowelPullStretchCancel,
    /// 홀로 연타 쌍초성 + Space → 낱자음 둘로 확정 (layout, on, off). 쌍초성 규칙이 있는 자판 전용.
    #[value(
        name = "korean-unpack-lone-double",
        help = h("help_ck_korean_unpack_lone_double")
    )]
    KoreanUnpackLoneDouble,
    /// 숫자패드로 쓰는 키패드 자판 (`off`, `ko_pad_cheonjiin`, `ko_pad_naratgul`, `ko_pad_sky`, 사용자 자판 이름).
    #[value(name = "korean-keypad-layout", help = h("help_ck_korean_keypad_layout"))]
    KoreanKeypadLayout,
    /// 키패드 자판을 숫자패드에 놓는 방법 (position, digit).
    #[value(name = "korean-keypad-arrangement", help = h("help_ck_korean_keypad_arrangement"))]
    KoreanKeypadArrangement,
    /// 이만큼 쉬었다 누르면 새 글자로 봄 (ms, 0=끔, 500-3000).
    #[value(
        name = "korean-keypad-repeat-timeout-ms",
        help = h("help_ck_korean_keypad_repeat_timeout_ms")
    )]
    KoreanKeypadRepeatTimeoutMs,
    /// 조합 확정 단위 (syllable, word, smart). 단어 단위는 터미널·XIM 비대상, 스마트는 word-mode-apps 목록 앱만 단어 조합.
    #[value(name = "commit-unit", help = h("help_ck_commit_unit"))]
    CommitUnit,
    /// 한자 출력 형식 (hanja, hangul-hanja, hanja-hangul). 단음절·단어 변환 공통.
    #[value(
        name = "hanja-output-format",
        help = h("help_ck_hanja_output_format")
    )]
    HanjaOutputFormat,
    /// 단어 모드 앱 목록 (쉼표 구분, 실행 파일명 정확일치). Smart 확정 단위에서 단어 조합할 앱 (Windows: winword.exe, Linux: soffice 등).
    #[value(name = "word-mode-apps", help = h("help_ck_word_mode_apps"))]
    WordModeApps,
    /// 한/영 전환 소리 알림 (true, false). 접근성 — 전환 시 차등 비프음(한글=높은 음 2번, 영문=낮은 음 1번).
    #[value(
        name = "toggle-announce-beep",
        help = h("help_ck_toggle_announce_beep")
    )]
    ToggleAnnounceBeep,
    /// 조합키 자동반복 억제 (true, false). 접근성(지체장애) — 키 홀드 시 연타·토글 진동 방지. Windows·Linux 공통 집행.
    #[value(name = "ignore-key-repeat", help = h("help_ck_ignore_key_repeat"))]
    IgnoreKeyRepeat,
    /// 상황 알림(토스트) 전체 켜기/끄기 (true, false)
    #[value(name = "notify-enabled", help = h("help_ck_notify_enabled"))]
    NotifyEnabled,
    /// 상황 알림 표시 시간 (ms, 500~5000). GNOME 알림 배너에는 적용되지 않음.
    #[value(name = "notify-duration-ms", help = h("help_ck_notify_duration_ms"))]
    NotifyDurationMs,
    /// 상황 알림 문구 언어 (auto, ko, en)
    #[value(name = "notify-language", help = h("help_ck_notify_language"))]
    NotifyLanguage,
    /// 알림에 교정 전후 텍스트·단어 표시 (true, false). 기본 false(가림).
    #[value(name = "notify-show-text", help = h("help_ck_notify_show_text"))]
    NotifyShowText,
    /// 알림 표시 모서리 (auto, `top_right`, `bottom_right`, `top_left`, `bottom_left`). Windows 전용.
    #[value(name = "notify-corner", help = h("help_ck_notify_corner"))]
    NotifyCorner,
    /// 켤 알림 이벤트 목록 (쉼표 구분)
    #[value(name = "notify-events", help = h("help_ck_notify_events"))]
    NotifyEvents,
    /// 상용구 켜기/끄기 (true, false)
    #[value(name = "snippet-enabled", help = h("help_ck_snippet_enabled"))]
    SnippetEnabled,
    /// 상용구 확장 트리거 (공백·글자·숫자가 아닌 1~4자, 기본 ..)
    #[value(name = "snippet-trigger", help = h("help_ck_snippet_trigger"))]
    SnippetTrigger,
    /// 상용구를 쓰지 않을 앱 (쉼표 구분)
    #[value(name = "snippet-exclude-apps", help = h("help_ck_snippet_exclude_apps"))]
    SnippetExcludeApps,
    /// 상용구 등록 창 단축키 (쉼표 구분, 비우면 사용 안 함. 기본 Ctrl+Shift+F8)
    #[value(name = "snippet-register-keys", help = h("help_ck_snippet_register_keys"))]
    SnippetRegisterKeys,
    /// 상용구 확장 직후 되돌리기 단축키 (쉼표 구분, 비우면 사용 안 함. 기본 Shift+Backspace)
    #[value(name = "snippet-undo-keys", help = h("help_ck_snippet_undo_keys"))]
    SnippetUndoKeys,
}
