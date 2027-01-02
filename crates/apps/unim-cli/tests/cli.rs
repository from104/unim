//! 실행 파일을 그대로 돌리는 시험. 설정 폴더를 임시 폴더로 바꿔 돌린다.

use serde_json::Value;
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};

struct Home(PathBuf);

impl Home {
    fn new(name: &str) -> Self {
        let dir = std::env::temp_dir().join(format!("unim-cli-test-{}-{name}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        Self(dir)
    }

    fn command(&self, args: &[&str]) -> Command {
        let mut c = Command::new(env!("CARGO_BIN_EXE_unim-cli"));
        c.args(args)
            .current_dir(&self.0)
            .env("HOME", &self.0)
            .env("UNIM_CONFIG_DIR", self.0.join("config"))
            .env("UNIM_DATA_DIR", self.0.join("data"))
            .env("LC_ALL", "en_US.UTF-8")
            .env_remove("DBUS_SESSION_BUS_ADDRESS")
            .env("XDG_RUNTIME_DIR", self.0.join("run"))
            .stdin(Stdio::null());
        c
    }

    fn run(&self, args: &[&str]) -> Output {
        self.command(args).output().unwrap()
    }

    fn feed(&self, args: &[&str], input: &str) -> Output {
        let mut child =
            self.command(args).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn().unwrap();
        // 입력을 읽기 전에 끝나는 명령도 있다.
        let _ = child.stdin.take().unwrap().write_all(input.as_bytes());
        child.wait_with_output().unwrap()
    }

    /// `--json` 으로 돌려 종료 코드와 `ok` 가 맞는지까지 본다.
    fn json(&self, args: &[&str]) -> Value {
        let out = self.command(args).arg("--json").output().unwrap();
        let v: Value = serde_json::from_slice(&out.stdout).unwrap_or_else(|e| panic!("{args:?}: {e}: {out:?}"));
        assert_eq!(v["ok"] == true, out.status.success(), "{args:?}: {v}");
        v
    }

    fn config(&self) -> PathBuf {
        self.0.join("config/unim/config.json")
    }
}

impl Drop for Home {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn stdout(o: &Output) -> String {
    String::from_utf8(o.stdout.clone()).unwrap()
}

fn code(o: &Output) -> Option<i32> {
    o.status.code()
}

/// 같은 파일을 고치는 명령을 한꺼번에 돌린다.
fn all_at_once(home: &Home, commands: &[Vec<String>]) {
    let spawn = |c: &Vec<String>| {
        let args: Vec<&str> = c.iter().map(String::as_str).collect();
        home.command(&args).stdout(Stdio::null()).spawn().unwrap()
    };
    let running: Vec<_> = commands.iter().map(spawn).collect();
    for mut child in running {
        assert!(child.wait().unwrap().success());
    }
}

fn numbered(n: u8, make: impl Fn(String) -> Vec<&'static str>) -> Vec<Vec<String>> {
    (0..n)
        .map(|i| {
            let word: String = format!("w{}{}", char::from(b'a' + i / 5), char::from(b'a' + i % 5));
            make(word.clone()).into_iter().map(|p| if p == "@" { word.clone() } else { p.to_string() }).collect()
        })
        .collect()
}

#[test]
fn parallel_writers_do_not_lose_each_other() {
    let home = Home::new("parallel");
    all_at_once(&home, &numbered(20, |_| vec!["snippet", "add", "@", "text"]));
    assert_eq!(home.json(&["snippet", "list"])["data"]["snippets"].as_array().unwrap().len(), 20);
    all_at_once(&home, &numbered(20, |_| vec!["dict", "user-dict", "add", "@"]));
    assert_eq!(home.json(&["dict", "user-dict", "list"])["data"]["words"].as_array().unwrap().len(), 20);

    let edits = [
        ("auto-typefix-kor-threshold", "5"),
        ("notify-duration-ms", "1234"),
        ("commit-unit", "word"),
        ("mode-sharing", "per-app"),
        ("english-layout", "dvorak"),
        ("snippet-trigger", ",,"),
        ("voice-beep", "false"),
        ("hanja-output-format", "hangul-hanja"),
    ];
    let commands: Vec<Vec<String>> =
        edits.iter().map(|(k, v)| ["config", "set", k, v].map(String::from).to_vec()).collect();
    all_at_once(&home, &commands);
    for (key, value) in edits {
        assert_eq!(stdout(&home.run(&["config", "get", key])).trim_end(), value, "{key}");
    }
}

#[test]
fn conversion_keeps_the_old_interface() {
    let home = Home::new("convert");
    fs::write(home.0.join("keys.txt"), "dkssud\ngksrmf\n").unwrap();
    assert_eq!(stdout(&home.run(&["keys.txt"])), "안녕\n한글\n");
    assert_eq!(stdout(&home.feed(&[], "dkssud")), "안녕\n");
    assert_eq!(stdout(&home.feed(&["-d", "-"], "안녕\n")), "dkssud\n");
    assert_eq!(stdout(&home.feed(&["-k", "390"], "jfs\n")), stdout(&home.run(&["convert", "-k", "ko_3bul390", "-t", "jfs"])));
    assert_eq!(home.json(&["convert", "--text", "dkssud"])["data"]["text"], "안녕");
    // `layout list` 에 나오는 이름도 그대로 받는다.
    let dvorak = stdout(&home.run(&["-d", "-e", "dvorak", "-t", "안녕"]));
    assert_eq!(stdout(&home.run(&["-d", "-e", "en_dvorak", "-t", "안녕"])), dvorak);
    // Dvorak 의 `v` 는 `.` 자리다. 한글로 칠 때처럼 마침표가 되고, 거꾸로도 같은 글쇠로 돌아간다.
    let keys = stdout(&home.run(&["-d", "-e", "dvorak", "-t", "안녕."]));
    assert_eq!(keys.trim(), format!("{}v", dvorak.trim()));
    assert_eq!(stdout(&home.run(&["-e", "dvorak", "-t", keys.trim()])), "안녕.\n");
    // 직접 만든 영문 자판도 설정과 변환에 쓸 수 있다. `en_` 으로 시작하는 이름도 그대로 둔다.
    let layouts = home.0.join("config/unim/layouts");
    fs::create_dir_all(&layouts).unwrap();
    let mine = include_str!("../../../core/unim-hangul/src/keystroke/keymap/en_dvorak.json").replacen("\"dvorak\"", "\"en_mine\"", 1);
    fs::write(layouts.join("en_mine.json"), mine).unwrap();
    assert_eq!(stdout(&home.run(&["-d", "-e", "en_mine", "-t", "안녕"])), dvorak);
    assert_eq!(stdout(&home.run(&["-e", "en_mine", "-t", dvorak.trim()])), "안녕\n");
    assert!(home.run(&["config", "set", "english-layout", "en_mine"]).status.success());
    assert_eq!(home.json(&["config", "get", "english-layout"])["data"]["value"], "en_mine");
    assert_eq!(home.json(&["config", "set", "english-layout", "en_mina"])["error"]["code"], "invalid_value");
    // 입력과 출력이 같은 파일이어도 내용이 남는다.
    assert!(home.run(&["keys.txt", "-o", "keys.txt"]).status.success());
    assert_eq!(fs::read_to_string(home.0.join("keys.txt")).unwrap(), "안녕\n한글\n");
}

#[test]
fn a_mistyped_command_names_the_missing_file_and_the_command() {
    let home = Home::new("typo");
    let e = home.json(&["confg", "show"]);
    assert_eq!(e["error"]["code"], "file_not_found");
    assert!(e["error"]["message"].as_str().unwrap().contains("confg"));
    assert!(e["error"]["hint"].as_str().unwrap().contains("unim-cli config"));
    // 하나라도 없으면 아무것도 바꾸지 않는다.
    fs::write(home.0.join("a"), "dkssud").unwrap();
    assert_eq!(home.run(&["a", "missing"]).stdout, b"");
}

#[test]
fn failures_are_json_with_matching_exit_codes() {
    let home = Home::new("errors");
    for (args, name, exit) in [
        (&["config", "nope"][..], "usage", 2),
        (&["config", "get", "nope"], "unknown_key", 2),
        (&["config", "set", "commit-unit", "wrod"], "invalid_value", 1),
        (&["-k", "nope", "-t", "a"], "invalid_value", 2),
        (&["snippet", "get", "nope"], "not_found", 1),
        (&["snippet", "remove", "nope"], "confirmation_required", 1),
        (&["dict", "user-dict", "add", "한글"], "invalid_value", 1),
        (&["dict", "hanja", "remove", "가"], "not_found", 1),
        (&["layout", "describe", "nope"], "not_found", 1),
        (&["layout", "validate", "nope"], "file_not_found", 2),
        (&["config", "reset"], "confirmation_required", 1),
        (&["config", "interactive"], "needs_terminal", 1),
        (&["voice", "model", "remove", "nope"], "unknown_model", 1),
    ] {
        assert_eq!(home.json(args)["error"]["code"], name, "{args:?}");
        assert_eq!(code(&home.run(args)), Some(exit), "{args:?}");
    }
}

/// 세션 버스가 없는 곳에서.
#[cfg(not(windows))]
#[test]
fn daemon_commands_report_an_absent_daemon() {
    let home = Home::new("daemon");
    assert_eq!(home.json(&["trigger", "bogus"])["error"]["code"], "unknown_action");
    assert_eq!(home.json(&["trigger", "emoji_popup"])["error"]["code"], "daemon_unreachable");
    assert_eq!(home.json(&["daemon", "status"])["data"]["running"], false);
}

#[test]
fn reading_creates_nothing_and_a_broken_file_is_never_overwritten() {
    let home = Home::new("broken");
    assert_eq!(home.json(&["config", "show"])["data"]["exists"], false);
    assert!(!home.config().exists());

    fs::create_dir_all(home.config().parent().unwrap()).unwrap();
    fs::write(home.config(), "{ broken").unwrap();
    for args in [&["config", "show"][..], &["config", "set", "commit-unit", "word"], &["config", "unset", "commit-unit"]] {
        assert_eq!(home.json(args)["error"]["code"], "unreadable_file", "{args:?}");
    }
    assert_eq!(fs::read_to_string(home.config()).unwrap(), "{ broken");

    let kept = home.json(&["config", "reset", "-y"])["data"]["backup"].as_str().unwrap().to_string();
    assert_eq!(fs::read_to_string(kept).unwrap(), "{ broken");
    assert_eq!(home.json(&["config", "show"])["ok"], true);

    for (list, clear) in [(["dict", "user-dict", "list"], ["dict", "user-dict", "clear", "-y"]), (["dict", "hanja", "list"], ["dict", "hanja", "clear", "-y"])] {
        let path = home.json(&[list[0], list[1], "path"])["data"]["path"].as_str().unwrap().to_string();
        fs::create_dir_all(Path::new(&path).parent().unwrap()).unwrap();
        fs::write(&path, "{ broken").unwrap();
        assert_eq!(home.json(&list)["error"]["code"], "unreadable_file");
        let kept = home.json(&clear)["data"]["backup"].as_str().unwrap().to_string();
        assert_eq!(fs::read_to_string(kept).unwrap(), "{ broken");
        assert_eq!(home.json(&list)["ok"], true);
    }
}

#[test]
fn snippets_go_through_their_whole_life() {
    let home = Home::new("snippet");
    assert!(home.run(&["snippet", "add", "mail", "me@example.com"]).status.success());
    assert!(home.feed(&["snippet", "add", "addr"], "서울시\n").status.success());
    assert_eq!(stdout(&home.run(&["snippet", "get", "addr"])), "서울시");
    assert!(!home.feed(&["snippet", "add", "multi"], "첫 줄\n둘째 줄\n").status.success());
    assert_eq!(home.json(&["snippet", "add", "long", &"가".repeat(256)])["error"]["code"], "invalid_value");
    assert_eq!(home.json(&["snippet", "add", "住所", "x"])["error"]["code"], "invalid_value");
    assert_eq!(home.json(&["snippet", "add", "mail", "x"])["error"]["code"], "already_exists");
    assert_eq!(home.json(&["snippet", "add", "mail", "x", "--force"])["data"]["replaced"], true);
    assert!(home.run(&["snippet", "edit", "mail", "--abbr", "ml"]).status.success());
    assert_eq!(home.json(&["snippet", "list", "--search", "ml"])["data"]["snippets"][0]["text"], "x");

    let tsv = stdout(&home.run(&["snippet", "export"]));
    let partial = home.json(&["snippet", "remove", "ml", "nope", "-y"]);
    assert_eq!(partial["error"]["code"], "partial_failure");
    assert_eq!(partial["data"]["results"][0]["ok"], true);
    // 틀린 줄은 줄 번호로 알리고 내용은 드러내지 않는다. 맞는 줄은 저장한다.
    let out = home.feed(&["snippet", "import", "-"], &format!("{tsv}secret-without-tab\n"));
    assert_eq!(code(&out), Some(1));
    assert!(!String::from_utf8(out.stderr).unwrap().contains("secret"));
    assert_eq!(home.json(&["snippet", "list"])["data"]["snippets"].as_array().unwrap().len(), 2);
}

#[test]
fn word_lists_remove_by_name_and_need_confirmation_for_many() {
    let home = Home::new("dict");
    assert!(home.run(&["dict", "user-dict", "add", "git", "rust", "--note", "개발"]).status.success());
    // 옛 자리(`config user-dict`)도 그대로 된다.
    assert_eq!(stdout(&home.run(&["config", "user-dict", "list"])), "git   개발\nrust  개발\n");
    assert_eq!(code(&home.run(&["dict", "user-dict", "remove", "git", "rust"])), Some(1));
    assert!(home.run(&["dict", "user-dict", "remove", "git"]).status.success());
    assert_eq!(code(&home.run(&["dict", "user-dict", "clear"])), Some(1));
    assert_eq!(home.json(&["dict", "user-dict", "clear", "-y"])["data"]["removed"], 1);

    let path = home.json(&["dict", "blacklist", "path"])["data"]["path"].as_str().unwrap().to_string();
    let entry = |ascii: &str| {
        serde_json::json!({ "ascii": ascii, "direction": "forward", "korean_layout": "ko_2bulstd",
            "english_layout": "qwerty", "status": "confirmed", "observed_at": 1, "last_seen_at": 1, "hit_count": 1 })
    };
    fs::create_dir_all(Path::new(&path).parent().unwrap()).unwrap();
    let entries = ["aa", "bb", "cc"].map(entry);
    let list = serde_json::json!({ "version": 1, "entries": entries });
    fs::write(&path, list.to_string()).unwrap();
    // 번호는 지우기 전 목록 기준이다.
    assert!(home.run(&["dict", "blacklist", "remove", "1", "cc", "-y"]).status.success());
    assert_eq!(home.json(&["dict", "blacklist", "list"])["data"]["entries"][0]["ascii"], "bb");

    assert!(home.run(&["dict", "hanja", "add", "기현", "基賢", "--meaning", "이름"]).status.success());
    assert!(home.run(&["dict", "hanja", "edit", "기현", "基賢", "--hanja", "基鉉"]).status.success());
    assert_eq!(home.json(&["dict", "hanja", "list", "기현"])["data"]["entries"][0]["hanja"], "基鉉");
    assert_eq!(home.json(&["dict", "hanja", "add", "가", "佳人"])["error"]["code"], "invalid_value");
    assert!(home.run(&["dict", "hanja", "remove", "기현"]).status.success());
}

#[cfg(target_os = "linux")]
#[test]
fn closed_full_and_special_outputs_do_not_panic() {
    let home = Home::new("pipes");
    let mut child = home.command(&["config", "keys"]).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn().unwrap();
    drop(child.stdout.take());
    let out = child.wait_with_output().unwrap();
    assert_eq!((code(&out), out.stderr.as_slice()), (Some(0), &b""[..]));
    let full = fs::File::options().write(true).open("/dev/full").unwrap();
    assert_eq!(code(&home.command(&["config", "show"]).stdout(full).output().unwrap()), Some(1));
    assert!(home.run(&["-t", "dkssud", "-o", "/dev/null"]).status.success());
}

#[test]
fn clear_leaves_files_of_a_newer_version_alone() {
    let home = Home::new("newer");
    let dir = home.0.join("config/unim");
    fs::create_dir_all(&dir).unwrap();
    for (list, name) in [("user-dict", "typefix-userdict.json"), ("blacklist", "typefix-blacklist.json")] {
        let newer = r#"{"version":9,"reverse_words":[]}"#;
        fs::write(dir.join(name), newer).unwrap();
        assert_eq!(home.json(&["dict", list, "clear", "-y"])["error"]["code"], "newer_version");
        assert_eq!(fs::read_to_string(dir.join(name)).unwrap(), newer);
        fs::write(dir.join(name), "{").unwrap();
        assert!(home.json(&["dict", list, "clear", "-y"])["data"]["backup"].is_string());
    }
}

#[test]
fn a_word_with_several_entries_needs_confirmation() {
    let home = Home::new("several");
    let dir = home.0.join("config/unim");
    fs::create_dir_all(&dir).unwrap();
    let entry = |layout: &str| {
        serde_json::json!({ "ascii": "git", "direction": "forward", "korean_layout": layout,
            "english_layout": "qwerty", "status": "confirmed", "observed_at": 1, "last_seen_at": 1, "hit_count": 1 })
    };
    let body = serde_json::json!({ "version": 1, "entries": [entry("ko_2bulstd"), entry("ko_3bul390")] });
    fs::write(dir.join("typefix-blacklist.json"), body.to_string()).unwrap();
    assert_eq!(home.json(&["dict", "blacklist", "remove", "git"])["error"]["code"], "confirmation_required");
    home.json(&["dict", "blacklist", "remove", "-y", "git"]);
    assert_eq!(home.json(&["dict", "blacklist", "list"])["data"]["entries"].as_array().unwrap().len(), 0);
}

#[test]
fn json_is_a_flag_only_where_it_is_one() {
    let home = Home::new("json-value");
    assert_eq!(stdout(&home.run(&["convert", "-t", "--json"])).trim_start().chars().next().map(|c| c == '{'), Some(false));
    let e = home.json(&["dict"]);
    assert_eq!(e["error"]["code"], "usage");
    assert!(!e["error"]["message"].as_str().unwrap().contains("Usage"));
    let out = home.feed(&["snippet", "import", "-", "--json"], "no tab here\n");
    let v: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(v["error"]["code"], "invalid_value");
    // 이름에 든 터미널 제어 문자는 그대로 나가지 않는다.
    assert!(!String::from_utf8_lossy(&home.run(&["a\u{1b}[31m"]).stderr).contains('\u{1b}'));
}

/// 장치 이름은 새 파일로 바꿔치기할 수 없다.
#[test]
#[cfg(windows)]
fn output_goes_to_windows_devices() {
    let home = Home::new("devices");
    for device in ["NUL", r"\\.\NUL"] {
        let out = home.run(&["-t", "dkssud", "-o", device]);
        assert!(out.status.success(), "{device}: {out:?}");
    }
}

#[test]
fn voice_keywords_round_trip() {
    let home = Home::new("voice-keyword");
    assert!(home.run(&["voice", "keyword", "add", "홍길동, UNIM", "D-Bus"]).status.success());
    // 대소문자만 다른 낱말·모델의 제어 토큰은 넣지 않는다.
    assert!(!home.run(&["voice", "keyword", "add", "unim", "<|im_end|>"]).status.success());
    assert!(home.run(&["voice", "keyword", "remove", "d-bus"]).status.success());
    let data = home.json(&["voice", "keyword", "list"])["data"].clone();
    assert_eq!(data["keywords"], serde_json::json!(["홍길동", "UNIM"]));
    assert!(data["models"].as_array().unwrap().iter().any(|m| m == "qwen3-asr-0.6b"));
    // 모델마다 끌 수 있고, 키워드를 못 받는 모델은 켤 수 없다.
    let off = home.json(&["voice", "model", "option", "qwen3-asr-0.6b", "--keywords", "off"]);
    assert_eq!(off["data"]["options"]["keywords"], "off");
    assert!(!home.run(&["voice", "model", "option", "cohere-transcribe-2.0", "--keywords", "on"]).status.success());
    assert!(home.run(&["voice", "keyword", "clear", "-y"]).status.success());
}
