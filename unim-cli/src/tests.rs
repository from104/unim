//! 명령줄 모양과 번역 점검. 파일을 고치는 명령은 `tests/cli.rs` 가 실제 실행 파일로 시험한다.

use crate::args::{self, Command, tr};
use crate::text;
use std::ffi::OsString;

const LOCALES: &str = include_str!("../locales/app.yml");

fn argv(words: &[&str]) -> Vec<OsString> {
    std::iter::once(&"unim-cli").chain(words).map(OsString::from).collect()
}

#[test]
fn command_tree_is_valid() {
    args::command().debug_assert();
}

/// 이름만 적고 도움말을 빠뜨린 명령·인자가 없다.
#[test]
fn every_command_and_argument_has_help() {
    fn walk(cmd: &clap::Command, path: &str, missing: &mut Vec<String>) {
        if cmd.get_about().is_none() {
            missing.push(path.to_string());
        }
        let undocumented = cmd.get_arguments().filter(|a| a.get_help().is_none());
        missing.extend(undocumented.map(|a| format!("{path} <{}>", a.get_id())));
        cmd.get_subcommands().for_each(|c| walk(c, &format!("{path} {}", c.get_name()), missing));
    }
    let mut missing = Vec::new();
    walk(&args::command(), "unim-cli", &mut missing);
    assert!(missing.is_empty(), "{missing:?}");
}

#[test]
fn every_message_has_both_languages() {
    let mut blocks: Vec<(&str, String)> = Vec::new();
    for line in LOCALES.lines().filter(|l| !l.starts_with('#') && !l.starts_with("_version")) {
        match line.strip_suffix(':') {
            Some(key) if !line.starts_with(' ') => blocks.push((key, String::new())),
            _ => {
                if let Some((_, body)) = blocks.last_mut() {
                    body.push('\n');
                    body.push_str(line);
                }
            }
        }
    }
    assert!(blocks.len() > 200);
    for (key, body) in blocks {
        assert!(body.contains("\n  ko: ") && body.contains("\n  en: "), "{key}");
    }
}

#[test]
fn missing_translation_is_reported_as_none() {
    assert!(tr("help.config").is_some());
    assert_eq!(tr("help.no-such-command"), None);
}

/// 명령 이름 없이 부르던 옛 방식은 그대로 변환이다.
#[test]
fn calls_without_a_command_convert() {
    for words in [&["-d", "a.txt"][..], &["a.txt", "b.txt"], &["-k", "390", "-e", "dvorak", "-"], &["-o", "out"], &["--json", "a.txt"]] {
        assert!(matches!(args::parse(argv(words)).unwrap().command, Command::Convert(_)), "{words:?}");
    }
    for words in [&["config"][..], &["--json", "config", "show"], &["config", "--json", "show"], &["config", "layout", "list"]] {
        assert!(!matches!(args::parse(argv(words)).unwrap().command, Command::Convert(_)), "{words:?}");
    }
}

#[test]
fn json_flag_is_found_before_parsing_but_not_after_dashes() {
    assert!(args::wants_json(&argv(&["config", "nope", "--json"])));
    assert!(!args::wants_json(&argv(&["snippet", "add", "ab", "--", "--json"])));
}

#[test]
fn table_aligns_wide_characters_and_preview_cuts_by_columns() {
    let rows = [vec!["한글".to_string(), "x".into()], vec!["ab".to_string(), "y".into()]];
    assert_eq!(text::table(&rows), "한글  x\nab    y");
    assert_eq!(text::preview("가나다라", 5), "가나…");
    assert_eq!(text::preview("가나", 4), "가나");
    assert_eq!(text::preview("첫 줄\n둘째", 20), "첫 줄…");
    assert_eq!(text::sanitize("a\x1b[31m\tb", true), "a\u{FFFD}[31m\tb");
}
