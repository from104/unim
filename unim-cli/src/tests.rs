use clap::Parser;
use unim::config::Config as UnimConfig;
use super::args::{Cli, Commands};
use super::config_set::{parse_app_list, parse_key_list};
use super::key_checks::{HotkeyRole, SwitchKeyRole, all_keys_invalid, atf_hotkey_warnings, auto_english_key_warnings, first_unparseable_hotkey, hotkey_warnings_impl, switch_key_warnings, voice_hotkey_warnings};

fn keys(xs: &[&str]) -> Vec<String> {
    xs.iter().map(std::string::ToString::to_string).collect()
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
fn switch_key_warnings_flags_space_and_edit_keys() {
    let config = UnimConfig::default();
    for k in ["Space", "Enter", "Backspace", "Tab", "Delete"] {
        let (w, _) = switch_key_warnings(&keys(&[k]), SwitchKeyRole::Toggle, &config);
        assert_eq!(w.len(), 1, "{k} 는 풋건 경고 대상: {w:?}");
    }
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

// ── snippet 서브커맨드 파싱·설정 키 (상용구) ──────────────────────────────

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

/// 변환 옵션 `-k` 는 짧은 이름과 설정에서 고를 수 있는 모든 한글 자판을 받는다.
#[test]
fn korean_keyboard_option_accepts_every_korean_layout() {
    use clap::Parser;
    let parse = |k: &str| super::args::Cli::try_parse_from(["unim-cli", "-k", k]).map(|c| c.korean_keyboard);
    for (short, name) in [("2bul", "ko_2bulstd"), ("390", "ko_3bul390"), ("noshift", "ko_3bul_noshift"), ("anmatae", "ko_3bul_anmatae")] {
        assert_eq!(parse(short).ok().as_deref(), Some(name));
    }
    for name in unim::config::KOREAN_LAYOUT_BUILTINS {
        assert_eq!(parse(name).ok().as_deref(), Some(*name));
    }
    for bad in ["ko_nope", "en_qwerty", ""] {
        assert!(parse(bad).is_err(), "{bad}");
    }
}
