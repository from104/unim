use clap::Parser;
use unim::config::Config as UnimConfig;
use super::{snippet_cmd, voice_model};
use super::args::{BlacklistCommand, Cli, Commands, ConfigCommands, DictCommands, UserDictCommand, VoiceCommands};
use super::config_set::{parse_app_list, parse_key_list};
use super::key_checks::{HotkeyRole, SwitchKeyRole, all_keys_invalid, atf_hotkey_warnings, auto_english_key_warnings, first_unparseable_hotkey, hotkey_warnings_impl, switch_key_warnings, voice_hotkey_warnings};

fn keys(xs: &[&str]) -> Vec<String> {
    xs.iter().map(std::string::ToString::to_string).collect()
}

#[test]
fn switch_key_warnings_clean_for_defaults() {
    // 출하 기본값은 경고 0 — 신규 설치가 경고를 뱉으면 안 된다.
    // `RightAlt`(수정자 키 자체)가 유효해야 성립한다(ATF 파서 재사용 금지 회귀 가드).
    let config = UnimConfig::default();
    let (w, unknown) = switch_key_warnings(
        &keys(&["Korean", "RightAlt"]),
        SwitchKeyRole::Toggle,
        &config,
    );
    assert!(w.is_empty(), "기본 toggle_keys 경고 없음: {w:?}");
    assert!(!unknown);

    let (w, unknown) =
        switch_key_warnings(&keys(&["Hanja", "F9"]), SwitchKeyRole::Hanja, &config);
    assert!(w.is_empty(), "기본 hanja_keys 경고 없음: {w:?}");
    assert!(!unknown);
}

#[test]
fn switch_key_warnings_flags_unknown_and_suppresses_echo() {
    let config = UnimConfig::default();
    let (w, unknown) =
        switch_key_warnings(&keys(&["RigthAlt"]), SwitchKeyRole::Toggle, &config);
    assert_eq!(w.len(), 1, "오타 키 1건 경고: {w:?}");
    assert!(unknown, "성공 에코 억제 플래그");
}

#[test]
fn switch_key_warnings_flags_combo_notation() {
    // 전환키/한자키는 조합 표기를 지원하지 않는다 — ATF 핫키와 다른 문법.
    let config = UnimConfig::default();
    let (w, unknown) =
        switch_key_warnings(&keys(&["Shift+F9"]), SwitchKeyRole::Hanja, &config);
    assert_eq!(w.len(), 1, "조합 표기는 미지 이름: {w:?}");
    assert!(unknown);
}

#[test]
fn switch_key_warnings_detects_cross_role_duplicate() {
    // 기본 hanja_keys 에 F9 가 있으므로 toggle 로 F9 를 주면 역할 충돌 경고.
    let config = UnimConfig::default();
    let (w, unknown) = switch_key_warnings(&keys(&["F9"]), SwitchKeyRole::Toggle, &config);
    assert_eq!(w.len(), 1, "중복 경고 1건: {w:?}");
    assert!(!unknown, "중복은 유효 표기 — 에코 억제 대상 아님");
}

#[test]
fn switch_key_warnings_ignores_same_role_list() {
    // 같은 역할의 기존 목록은 지금 교체되는 값이므로 중복 판정에서 뺀다.
    let mut config = UnimConfig::default();
    config.engine.toggle_keys = keys(&["Korean"]);
    config.engine.hanja_keys = keys(&["Hanja"]);
    let (w, unknown) = switch_key_warnings(&keys(&["Korean"]), SwitchKeyRole::Toggle, &config);
    assert!(w.is_empty(), "자기 역할 중복은 경고 아님: {w:?}");
    assert!(!unknown);
}

#[test]
fn switch_key_warnings_detects_bare_atf_duplicate() {
    // 수정자 없는 ATF 토글 키와 겹치면 충돌 경고, 조합 표기(Shift+F8)는 아니다.
    let mut config = UnimConfig::default();
    config.engine.auto_typefix.toggle_enabled_keys = keys(&["F10"]);
    config.engine.auto_typefix.toggle_forward_keys = keys(&["Shift+F11"]);
    config.engine.auto_typefix.toggle_reverse_keys = Vec::new();

    let (w, _) = switch_key_warnings(&keys(&["F10"]), SwitchKeyRole::Toggle, &config);
    assert_eq!(w.len(), 1, "맨 F10 은 ATF 토글과 충돌: {w:?}");

    let (w, _) = switch_key_warnings(&keys(&["F11"]), SwitchKeyRole::Toggle, &config);
    assert!(w.is_empty(), "Shift+F11 조합은 맨 F11 과 갈린다: {w:?}");
}

#[test]
fn switch_key_warnings_flags_character_key_footgun() {
    let config = UnimConfig::default();
    let (w, unknown) = switch_key_warnings(&keys(&["A"]), SwitchKeyRole::Toggle, &config);
    assert_eq!(w.len(), 1, "문자 키는 풋건 경고: {w:?}");
    assert!(!unknown, "유효 표기 — 성공 에코 억제 대상 아님");
}

#[test]
fn switch_key_warnings_flags_space_and_edit_keys() {
    let config = UnimConfig::default();
    for k in ["Space", "Enter", "Backspace", "Tab", "Delete"] {
        let (w, _) = switch_key_warnings(&keys(&[k]), SwitchKeyRole::Toggle, &config);
        assert_eq!(w.len(), 1, "{k} 는 풋건 경고 대상: {w:?}");
    }
}

#[test]
fn switch_key_warnings_no_footgun_for_modifier_or_function_keys() {
    // 수정자 키·기능 키·전용 키는 오탐 금지 (기본값 회귀 가드의 확장판).
    let mut config = UnimConfig::default();
    config.engine.hanja_keys.clear(); // 반대 역할 중복 잡음 제거
    config.engine.auto_typefix.toggle_enabled_keys.clear();
    config.engine.auto_typefix.toggle_forward_keys.clear();
    config.engine.auto_typefix.toggle_reverse_keys.clear();
    let (w, unknown) = switch_key_warnings(
        &keys(&["Korean", "Hanja", "RightAlt", "LeftShift", "F1", "F12"]),
        SwitchKeyRole::Toggle,
        &config,
    );
    assert!(w.is_empty(), "수정자·기능 키 오탐 금지: {w:?}");
    assert!(!unknown);
}

#[test]
fn switch_key_warnings_footgun_and_duplicate_stack() {
    let mut config = UnimConfig::default();
    config.engine.hanja_keys = keys(&["A"]);
    let (w, _) = switch_key_warnings(&keys(&["A"]), SwitchKeyRole::Toggle, &config);
    assert_eq!(w.len(), 2, "풋건 + 역할 충돌 2건: {w:?}");
}

#[test]
fn auto_english_key_warnings_flags_unknown() {
    let (w, unknown) = auto_english_key_warnings(&keys(&["key:Ctrl+"]));
    assert_eq!(w.len(), 1, "무효 트리거 1건: {w:?}");
    assert!(unknown);

    // 출하 기본값은 경고 0.
    let (w, unknown) = auto_english_key_warnings(&keys(&["key:Escape", "char:/"]));
    assert!(w.is_empty(), "기본 트리거 경고 없음: {w:?}");
    assert!(!unknown);
}

#[test]
fn all_keys_invalid_blocks_only_full_invalid_list() {
    use unim::input_engine::InputEngine;
    let valid = |k: &str| InputEngine::parse_switch_key(k).is_some();
    // 전 항목 무효 → 차단 (엔진 파서가 전부 걸러 빈 목록 저장과 동일해지는 케이스).
    assert!(all_keys_invalid(&keys(&["NoSuchKey", "AlsoBad"]), valid));
    // 부분 무효 → warn-not-block 유지.
    assert!(!all_keys_invalid(&keys(&["NoSuchKey", "Korean"]), valid));
    // 전 항목 유효(출하 기본값) → 통과.
    assert!(!all_keys_invalid(&keys(&["Korean", "RightAlt"]), valid));
    // 빈 목록은 별도의 "At least one key required" 경로 담당 — 여기선 false.
    assert!(!all_keys_invalid(&keys(&[]), valid));
}

#[test]
fn atf_hotkey_warnings_unchanged_for_valid_combo() {
    // 기존 계약 회귀 가드 — 수정자 조합은 미지 표기가 아니고 풋건도 아니다.
    let config = UnimConfig::default();
    let (w, unknown) = atf_hotkey_warnings(&keys(&["Shift+F9"]), &config);
    assert!(w.is_empty(), "Shift+F9 는 무경고: {w:?}");
    assert!(!unknown);

    let (w, unknown) = atf_hotkey_warnings(&keys(&["ScrollLock"]), &config);
    assert_eq!(w.len(), 1, "존재하지 않는 키 이름은 미지 경고: {w:?}");
    assert!(unknown);
}

#[test]
fn voice_toggle_keys_default_clean_and_return_is_unknown() {
    // 음성 입력 토글 단축키는 ATF 와 같은 검증을 쓴다 — 기본값은 무경고,
    // 정식 이름이 아닌 `Return` 은 미지 경고(성공 에코 억제 대상).
    let config = UnimConfig::default();
    let (w, unknown) = voice_hotkey_warnings(&config.engine.voice.toggle_keys, &config);
    assert!(w.is_empty() && !unknown, "기본 Ctrl+Shift+Insert 는 무경고: {w:?}");
    let (w, unknown) = voice_hotkey_warnings(&keys(&["Ctrl+Alt+Return"]), &config);
    assert_eq!(w.len(), 1, "{w:?}");
    assert!(unknown);
}

#[test]
fn voice_and_atf_hotkeys_warn_on_collision_but_not_on_different_combo() {
    let mut config = UnimConfig::default();
    // 음성 키를 ATF 기본(Shift+F8)과 같게 → 충돌 경고.
    let (w, unknown) = voice_hotkey_warnings(&keys(&["Shift+F8"]), &config);
    assert!(!unknown);
    assert_eq!(w.len(), 1, "ATF 키와 같은 조합: {w:?}");
    // 수정자가 다르면 충돌 아님(Ctrl+Shift+F8 은 상용구 등록 기본이라 다른 조합을 쓴다).
    let (w, _) = voice_hotkey_warnings(&keys(&["Alt+Shift+F8"]), &config);
    assert!(w.is_empty(), "{w:?}");
    // 반대 방향: ATF 키를 음성 기본(Ctrl+Shift+Insert)과 같게 → 충돌 경고.
    let (w, _) = atf_hotkey_warnings(&keys(&["Ctrl+Shift+Insert"]), &config);
    assert_eq!(w.len(), 1, "음성 키와 같은 조합: {w:?}");
    // 맨 한자키(F9)를 음성 키로 → Han/Eng·Hanja 중복 경고, 그 한자키 쪽에서도 음성 키 중복을 본다.
    let (w, _) = voice_hotkey_warnings(&keys(&["F9"]), &config);
    assert!(!w.is_empty(), "한자키와 중복: {w:?}");
    config.engine.voice.toggle_keys = keys(&["F10"]);
    let (w, _) = switch_key_warnings(&keys(&["F10"]), SwitchKeyRole::Hanja, &config);
    assert!(!w.is_empty(), "한자키가 음성 키와 중복: {w:?}");
}

// ── dict user-dict / dict blacklist 다건 add/remove 파싱 (2026-09-07) ──────

fn parse_dict(args: &[&str]) -> Option<DictCommands> {
    let mut full = vec!["unim-cli", "dict"];
    full.extend_from_slice(args);
    let cli = Cli::try_parse_from(full).expect("파싱 성공해야 함");
    match cli.command {
        Some(Commands::Dict { command }) => command,
        other => panic!("dict 서브커맨드 기대, 실제: {other:?}"),
    }
}

#[test]
fn user_dict_add_accepts_multiple_words() {
    match parse_dict(&["user-dict", "add", "git", "rust", "python"]) {
        Some(DictCommands::UserDict {
            action: UserDictCommand::Add { words, note },
        }) => {
            assert_eq!(words, vec!["git", "rust", "python"]);
            assert_eq!(note, None);
        }
        other => panic!("UserDict Add 기대, 실제: {other:?}"),
    }
}

#[test]
fn user_dict_add_requires_at_least_one_word() {
    let err = Cli::try_parse_from(["unim-cli", "dict", "user-dict", "add"]).unwrap_err();
    assert_eq!(err.kind(), clap::error::ErrorKind::MissingRequiredArgument);
}

#[test]
fn user_dict_remove_accepts_multiple_words_and_yes_flag() {
    match parse_dict(&["user-dict", "remove", "git", "rust", "-y"]) {
        Some(DictCommands::UserDict {
            action: UserDictCommand::Remove { words, yes },
        }) => {
            assert_eq!(words, vec!["git", "rust"]);
            assert!(yes);
        }
        other => panic!("UserDict Remove 기대, 실제: {other:?}"),
    }

    // --yes 장형도 동일하게 동작해야 한다.
    match parse_dict(&["user-dict", "remove", "git", "--yes"]) {
        Some(DictCommands::UserDict {
            action: UserDictCommand::Remove { words, yes },
        }) => {
            assert_eq!(words, vec!["git"]);
            assert!(yes);
        }
        other => panic!("UserDict Remove(--yes) 기대, 실제: {other:?}"),
    }

    // 기본값은 false — 확인 프롬프트를 생략하지 않는다.
    match parse_dict(&["user-dict", "remove", "git"]) {
        Some(DictCommands::UserDict {
            action: UserDictCommand::Remove { yes, .. },
        }) => assert!(!yes, "플래그 없으면 기본 false"),
        other => panic!("UserDict Remove 기대, 실제: {other:?}"),
    }
}

#[test]
fn blacklist_remove_accepts_multiple_indices_and_yes_flag() {
    match parse_dict(&["blacklist", "remove", "1", "3", "5", "-y"]) {
        Some(DictCommands::Blacklist {
            action: BlacklistCommand::Remove { indices, yes },
        }) => {
            assert_eq!(indices, vec![1, 3, 5]);
            assert!(yes);
        }
        other => panic!("Blacklist Remove 기대, 실제: {other:?}"),
    }
}

#[test]
fn blacklist_remove_requires_at_least_one_index() {
    let err = Cli::try_parse_from(["unim-cli", "dict", "blacklist", "remove"]).unwrap_err();
    assert_eq!(err.kind(), clap::error::ErrorKind::MissingRequiredArgument);
}

#[test]
fn legacy_config_alias_shares_same_multi_word_definition() {
    // `config user-dict` 는 숨김 별칭이지만 동일한 UserDictCommand 정의를 공유해야
    // 다건 add/remove 가 자동으로 따라온다.
    let cli = Cli::try_parse_from([
        "unim-cli",
        "config",
        "user-dict",
        "add",
        "alpha",
        "beta",
    ])
    .expect("숨김 별칭도 파싱 성공해야 함");
    match cli.command {
        Some(Commands::Config { command }) => match command {
            Some(ConfigCommands::UserDict {
                action: UserDictCommand::Add { words, .. },
            }) => assert_eq!(words, vec!["alpha", "beta"]),
            other => panic!("ConfigCommands::UserDict Add 기대, 실제: {other:?}"),
        },
        other => panic!("Config 서브커맨드 기대, 실제: {other:?}"),
    }
}

#[test]
fn voice_model_subcommands_parse() {
    use clap::Parser;
    let cli = Cli::try_parse_from(["unim-cli", "voice", "model", "download", "cohere-transcribe-2.0", "--yes"]).unwrap();
    match cli.command {
        Some(Commands::Voice {
            command: VoiceCommands::Model { command: voice_model::VoiceModelCommands::Download { id, yes } },
        }) => assert!(id == "cohere-transcribe-2.0" && yes),
        other => panic!("{other:?}"),
    }
    assert!(Cli::try_parse_from(["unim-cli", "voice", "model", "list"]).is_ok());
    assert!(Cli::try_parse_from(["unim-cli", "voice", "model", "remove", "cohere-transcribe-2.0-nano"]).is_ok());
    assert!(Cli::try_parse_from(["unim-cli", "voice", "model", "download"]).is_err());
    let cli = Cli::try_parse_from([
        "unim-cli", "voice", "model", "option", "qwen3-asr-0.6b", "--punctuation", "strip_end", "--language", "auto",
    ])
    .unwrap();
    match cli.command {
        Some(Commands::Voice {
            command:
                VoiceCommands::Model {
                    command: voice_model::VoiceModelCommands::Option { id, punctuation, language, itn },
                },
        }) => assert!(
            id == "qwen3-asr-0.6b"
                && punctuation.as_deref() == Some("strip_end")
                && language.as_deref() == Some("auto")
                && itn.is_none()
        ),
        other => panic!("{other:?}"),
    }
}
// ── snippet 서브커맨드 파싱·설정 키 (상용구) ──────────────────────────────

fn parse_snippet(args: &[&str]) -> snippet_cmd::SnippetCommand {
    let mut full = vec!["unim-cli", "snippet"];
    full.extend_from_slice(args);
    let cli = Cli::try_parse_from(full).expect("파싱 성공해야 함");
    match cli.command {
        Some(Commands::Snippet { command }) => command,
        other => panic!("snippet 서브커맨드 기대, 실제: {other:?}"),
    }
}

#[test]
fn snippet_list_parses_defaults_and_options() {
    use snippet_cmd::{SnippetCommand, SnippetSort};
    match parse_snippet(&["list"]) {
        SnippetCommand::List {
            sort,
            desc,
            search,
            full,
        } => {
            assert_eq!(sort, SnippetSort::Abbr);
            assert!(!desc && !full);
            assert_eq!(search, None);
        }
        other => panic!("List 기대, 실제: {other:?}"),
    }
    match parse_snippet(&["list", "--sort", "updated", "--desc", "--search", "메일", "--full"]) {
        SnippetCommand::List {
            sort,
            desc,
            search,
            full,
        } => {
            assert_eq!(sort, SnippetSort::Updated);
            assert!(desc && full);
            assert_eq!(search.as_deref(), Some("메일"));
        }
        other => panic!("List 기대, 실제: {other:?}"),
    }
    for v in ["abbr", "text", "created", "updated"] {
        assert!(Cli::try_parse_from(["unim-cli", "snippet", "list", "--sort", v]).is_ok());
    }
    assert!(Cli::try_parse_from(["unim-cli", "snippet", "list", "--sort", "size"]).is_err());
}

#[test]
fn snippet_add_parses_text_forms() {
    use snippet_cmd::SnippetCommand;
    match parse_snippet(&["add", "mail", "me@example.com", "--force"]) {
        SnippetCommand::Add { abbr, text, force } => {
            assert_eq!(abbr, "mail");
            assert_eq!(text.as_deref(), Some("me@example.com"));
            assert!(force);
        }
        other => panic!("Add 기대, 실제: {other:?}"),
    }
    match parse_snippet(&["add", "sig"]) {
        SnippetCommand::Add { text, force, .. } => assert!(text.is_none() && !force),
        other => panic!("Add 기대, 실제: {other:?}"),
    }
    match parse_snippet(&["add", "sig", "-"]) {
        SnippetCommand::Add { text, .. } => assert_eq!(text.as_deref(), Some("-")),
        other => panic!("Add 기대, 실제: {other:?}"),
    }
    assert!(Cli::try_parse_from(["unim-cli", "snippet", "add"]).is_err());
}

#[test]
fn snippet_remove_accepts_multiple_abbrs_and_yes() {
    use snippet_cmd::SnippetCommand;
    match parse_snippet(&["remove", "mail", "sig", "-y"]) {
        SnippetCommand::Remove { abbrs, yes } => {
            assert_eq!(abbrs, vec!["mail", "sig"]);
            assert!(yes);
        }
        other => panic!("Remove 기대, 실제: {other:?}"),
    }
    match parse_snippet(&["remove", "mail", "--yes"]) {
        SnippetCommand::Remove { yes, .. } => assert!(yes),
        other => panic!("Remove 기대, 실제: {other:?}"),
    }
    match parse_snippet(&["remove", "mail"]) {
        SnippetCommand::Remove { yes, .. } => assert!(!yes),
        other => panic!("Remove 기대, 실제: {other:?}"),
    }
    let err = Cli::try_parse_from(["unim-cli", "snippet", "remove"]).unwrap_err();
    assert_eq!(err.kind(), clap::error::ErrorKind::MissingRequiredArgument);
}

#[test]
fn snippet_edit_needs_a_change_and_text_options_conflict() {
    use snippet_cmd::SnippetCommand;
    let err = Cli::try_parse_from(["unim-cli", "snippet", "edit", "mail"]).unwrap_err();
    assert_eq!(err.kind(), clap::error::ErrorKind::MissingRequiredArgument);
    match parse_snippet(&["edit", "mail", "--abbr", "email", "--text", "x"]) {
        SnippetCommand::Edit {
            abbr,
            new_abbr,
            text,
            text_stdin,
        } => {
            assert_eq!(abbr, "mail");
            assert_eq!(new_abbr.as_deref(), Some("email"));
            assert_eq!(text.as_deref(), Some("x"));
            assert!(!text_stdin);
        }
        other => panic!("Edit 기대, 실제: {other:?}"),
    }
    match parse_snippet(&["edit", "mail", "--text-stdin"]) {
        SnippetCommand::Edit { text_stdin, .. } => assert!(text_stdin),
        other => panic!("Edit 기대, 실제: {other:?}"),
    }
    let err = Cli::try_parse_from([
        "unim-cli", "snippet", "edit", "mail", "--text", "x", "--text-stdin",
    ])
    .unwrap_err();
    assert_eq!(err.kind(), clap::error::ErrorKind::ArgumentConflict);
}

#[test]
fn snippet_import_export_path_parse() {
    use snippet_cmd::SnippetCommand;
    match parse_snippet(&["import", "a.tsv", "--overwrite"]) {
        SnippetCommand::Import { file, overwrite } => {
            assert_eq!(file, "a.tsv");
            assert!(overwrite);
        }
        other => panic!("Import 기대, 실제: {other:?}"),
    }
    match parse_snippet(&["import", "-"]) {
        SnippetCommand::Import { file, overwrite } => assert!(file == "-" && !overwrite),
        other => panic!("Import 기대, 실제: {other:?}"),
    }
    assert!(Cli::try_parse_from(["unim-cli", "snippet", "import"]).is_err());
    match parse_snippet(&["export"]) {
        SnippetCommand::Export { file } => assert!(file.is_none()),
        other => panic!("Export 기대, 실제: {other:?}"),
    }
    match parse_snippet(&["export", "out.tsv"]) {
        SnippetCommand::Export { file } => assert_eq!(file.as_deref(), Some("out.tsv")),
        other => panic!("Export 기대, 실제: {other:?}"),
    }
    assert!(matches!(parse_snippet(&["path"]), SnippetCommand::Path));
    assert!(Cli::try_parse_from(["unim-cli", "snippet"]).is_err());
}

#[test]
fn snippet_config_keys_parse() {
    for key in [
        "snippet-enabled",
        "snippet-trigger",
        "snippet-exclude-apps",
        "snippet-register-keys",
        "snippet-undo-keys",
    ] {
        let cli = Cli::try_parse_from(["unim-cli", "config", "set", key, ".."])
            .unwrap_or_else(|e| panic!("{key}: {e}"));
        assert!(matches!(cli.command, Some(Commands::Config { .. })));
    }
}

#[test]
fn first_unparseable_hotkey_finds_bad_entries() {
    assert_eq!(first_unparseable_hotkey(&keys(&["Ctrl+Alt+S", "Shift+Backspace"])), None);
    assert_eq!(first_unparseable_hotkey(&[]), None);
    let bad = keys(&["Ctrl+Alt+S", "Ctrl+Nonsense"]);
    assert_eq!(first_unparseable_hotkey(&bad), Some(&bad[1]));
}

#[test]
fn parse_app_list_trims_and_dedups_case_insensitively() {
    assert_eq!(parse_app_list(" soffice , Code,,CODE ,kitty"), keys(&["soffice", "Code", "kitty"]));
    assert_eq!(parse_app_list(""), [] as [std::string::String; 0]);
    assert_eq!(parse_key_list("a, b,,c"), keys(&["a", "b", "c"]));
}

#[test]
fn snippet_default_hotkeys_have_no_warnings() {
    let config = UnimConfig::default();
    let (w, unknown) = hotkey_warnings_impl(
        &config.engine.snippet.register_keys,
        &config,
        HotkeyRole::SnippetRegister,
    );
    assert!(w.is_empty() && !unknown, "{w:?}");
    let (w, unknown) = hotkey_warnings_impl(
        &config.engine.snippet.undo_keys,
        &config,
        HotkeyRole::SnippetUndo,
    );
    assert!(w.is_empty() && !unknown, "{w:?}");
}

#[test]
fn snippet_hotkeys_warn_on_clash_with_other_shortcuts() {
    let config = UnimConfig::default();
    // 음성 입력 기본 키와 같은 조합.
    let (w, _) = hotkey_warnings_impl(
        &keys(&["Ctrl+Shift+Insert"]),
        &config,
        HotkeyRole::SnippetRegister,
    );
    assert_eq!(w.len(), 1, "{w:?}");
    // 등록 키와 되돌리기 키가 같은 조합.
    let (w, _) = hotkey_warnings_impl(
        &keys(&["Ctrl+Shift+F8"]),
        &config,
        HotkeyRole::SnippetUndo,
    );
    assert_eq!(w.len(), 1, "{w:?}");
    // 반대 방향: 오타 교정 키를 상용구 등록 키와 같게.
    let (w, _) = atf_hotkey_warnings(&keys(&["Ctrl+Shift+F8"]), &config);
    assert_eq!(w.len(), 1, "{w:?}");
}
