use super::registry::{KEYS, find, invalid, to_argument};
use super::shortcuts::{Role, parse, warnings};
use super::{apply, shown};
use crate::args::tr;
use serde_json::json;
use unim::config::{Config, KOREAN_LAYOUT_BUILTINS};

fn keys(xs: &[&str]) -> Vec<String> {
    xs.iter().map(ToString::to_string).collect()
}

fn set(config: &mut Config, key: &str, value: &str) -> Result<Vec<&'static str>, String> {
    let edits = [(find(key).unwrap(), value.to_string())];
    apply(config, &edits).map(|(c, _)| c.iter().map(|c| c.key).collect()).map_err(|e| e.message.clone())
}

/// `get` 으로 읽은 값은 `set` 이 그대로 받아야 한다. 기본값과, 기본값이 아닌 값 모두.
#[test]
fn every_value_round_trips_through_set() {
    let mut changed = Config::default();
    for (key, value) in [
        ("korean-layout", "3bul390"),
        ("korean-active-rule-sets", ""),
        ("korean-bidirectional-combine", "false"),
        ("korean-chord-window-ms", "50"),
        ("korean-keypad-layout", "ko_pad_sky"),
        ("app-rules", r#"[{"app_pattern":"kitty","default_category":"english"}]"#),
        ("auto-english-keys", r#"["char:,","key:Escape"]"#),
        ("voice-engine", "auto"),
        ("notify-events", ""),
        ("snippet-trigger", ",,"),
        ("voice-toggle-keys", ""),
    ] {
        set(&mut changed, key, value).unwrap_or_else(|e| panic!("{key}: {e}"));
    }
    for source in [Config::default(), changed] {
        let mut copy = source.clone();
        for key in KEYS {
            let before = (key.get)(&source);
            (key.set)(&mut copy, &to_argument(&before)).unwrap_or_else(|e| panic!("{}: {}", key.name, e.message));
            assert_eq!((key.get)(&copy), before, "{}", key.name);
        }
    }
}

#[test]
fn every_key_is_described_and_rejects_or_accepts_consistently() {
    for key in KEYS {
        assert!(tr(&format!("key.{}", key.name)).is_some(), "{}", key.name);
        assert!(tr(&format!("group.{}", key.group)).is_some(), "{}", key.group);
        // 고르는 값은 적힌 그대로 받는다(범위와 `<…>` 자리표시는 빼고).
        for value in (key.allowed)().iter().filter(|v| key.kind == "choice" && !v.contains('<')) {
            (key.set)(&mut Config::default(), value).unwrap_or_else(|e| panic!("{} {value}: {}", key.name, e.message));
        }
        if matches!(key.kind, "bool" | "choice" | "integer" | "json") {
            assert!((key.set)(&mut Config::default(), "no such value").is_err(), "{}", key.name);
        }
    }
}

#[test]
fn invalid_values_leave_the_config_untouched() {
    let mut c = Config::default();
    for (key, value) in [
        ("toggle-keys", "Korean,NoSuchKey"),
        ("toggle-keys", ""),
        ("hanja-keys", "Ctrl+F9"),
        ("auto-english-keys", "key:Ctrl+"),
        ("voice-toggle-keys", "Ctrl+Alt+Return"),
        ("screen-keyboard-keys", "Ctrl+Nonsense"),
        ("korean-keypad-popup-opacity", "49"),
        ("snippet-register-keys", "Ctrl+Nonsense"),
        ("korean-active-rule-sets", "nope"),
        ("korean-chord-window-ms", "5"),
        ("korean-keypad-repeat-timeout-ms", "100"),
        ("auto-typefix-kor-threshold", "9"),
        ("snippet-trigger", "ab"),
        ("notify-events", "mode_changed,nope"),
        ("app-rules", r#"[{"app_pattern":"x","default_category":"french"}]"#),
    ] {
        assert!(set(&mut c, key, value).is_err(), "{key}={value}");
    }
    assert_eq!(json!(c), json!(Config::default()));
}

#[test]
fn unknown_key_suggests_a_near_one() {
    assert_eq!(find("Toggle_Keys").unwrap().name, "toggle-keys");
    let hint = |k| find(k).err().and_then(|e| e.hint.clone()).unwrap();
    assert!(hint("togle-keys").contains("toggle-keys"));
    assert!(invalid("wrod", keys(&["syllable", "word"])).hint.as_deref().unwrap().contains("word"));
}

/// 한 키가 다른 키를 따라 바꾸면 그것도 알린다. 자판을 되돌리면 켜 둔 규칙 묶음도 돌아온다.
#[test]
fn switching_the_layout_reports_and_restores_its_rule_sets() {
    let mut c = Config::default();
    set(&mut c, "korean-layout", "ko_3bul_p3").unwrap();
    assert_eq!(set(&mut c, "korean-active-rule-sets", "double_final_ext").unwrap(), ["korean-active-rule-sets"]);
    let both = ["korean-layout", "korean-active-rule-sets"];
    assert_eq!(set(&mut c, "korean-layout", "2bul").unwrap(), both);
    assert_eq!(set(&mut c, "korean-layout", "ko_3bul_p3").unwrap(), both);
    assert_eq!(c.engine.korean.active_rule_sets, Some(keys(&["double_final_ext"])));
}

#[test]
fn lists_accept_commas_or_json_and_drop_repeated_apps() {
    let mut c = Config::default();
    set(&mut c, "word-mode-apps", " soffice , Code,,CODE ,kitty").unwrap();
    assert_eq!(c.engine.korean.word_mode_apps, keys(&["soffice", "Code", "kitty"]));
    assert_eq!(to_argument(&json!(["a", "b,c"])), r#"["a","b,c"]"#);
    assert_ne!(shown(&json!("")), "");
}

#[test]
fn short_and_full_names_of_every_builtin_layout_resolve() {
    let resolve = |v: &str| crate::layout::resolve_korean(v).ok();
    for (short, name) in
        [("2bul", "ko_2bulstd"), ("390", "ko_3bul390"), ("noshift", "ko_3bul_noshift"), ("anmatae", "ko_3bul_anmatae")]
    {
        assert_eq!(resolve(short).as_deref(), Some(name));
    }
    for name in KOREAN_LAYOUT_BUILTINS {
        assert_eq!(resolve(name).as_deref(), Some(*name));
    }
    for bad in ["ko_nope", "en_qwerty", ""] {
        assert_eq!(resolve(bad), None, "{bad}");
    }
}

#[test]
fn default_shortcuts_have_no_warnings() {
    let c = Config::default();
    let e = &c.engine;
    for (role, list) in [
        (Role::Toggle, &e.toggle_keys),
        (Role::Hanja, &e.hanja_keys),
        (Role::AutoEnglish, &e.auto_english.trigger_keys),
        (Role::Typefix, &e.auto_typefix.toggle_enabled_keys),
        (Role::Voice, &e.voice.toggle_keys),
        (Role::ScreenKeyboard, &e.screen_keyboard_keys),
        (Role::Keypad, &e.keypad_keys),
        (Role::SnippetRegister, &e.snippet.register_keys),
        (Role::SnippetUndo, &e.snippet.undo_keys),
    ] {
        assert_eq!(parse(role, &list.join(",")).unwrap(), *list, "{role:?}");
        assert_eq!(warnings(role, list, &c), Vec::<String>::new(), "{role:?}");
    }
}

#[test]
fn shortcuts_warn_about_typing_keys_and_collisions() {
    let mut c = Config::default();
    let count = |role, key: &str, c: &Config| warnings(role, &keys(&[key]), c).len();
    for k in ["Space", "Enter", "Backspace", "Tab", "Delete"] {
        assert_eq!(count(Role::Toggle, k, &c), 1, "{k}");
    }
    assert_eq!(count(Role::Voice, "Shift+F8", &c), 1, "오타 교정 기본값과 같다");
    assert_eq!(count(Role::Voice, "Alt+Shift+F8", &c), 0, "수정자가 다르면 다른 조합이다");
    assert_eq!(count(Role::Typefix, "Ctrl+Shift+Insert", &c), 1, "음성 기본값과 같다");
    assert_eq!(count(Role::Voice, "F9", &c), 1, "한자 키와 같다");
    assert_eq!(count(Role::Voice, "Shift+F9", &c), 0, "맨 키와 조합은 함께 쓸 수 있다");
    c.engine.voice.toggle_keys = keys(&["F10"]);
    assert_eq!(count(Role::Hanja, "F10", &c), 1, "반대쪽에서도 겹침을 본다");
}
