//! 명령줄 구조.
//!
//! 여기에는 모양만 있다. 도움말은 명령 경로로 찾는 번역 키(`help.<명령>.<하위 명령>`, 인자는
//! `help.<명령>.<인자>` 없으면 `help.arg.<인자>`)로 [`localize`] 가 한꺼번에 붙인다.

use clap::{Args, CommandFactory, FromArgMatches, Parser, Subcommand, ValueEnum};
use rust_i18n::t;
use std::ffi::OsString;
use std::path::PathBuf;

#[derive(Parser, Debug)]
#[command(name = "unim-cli", version, subcommand_required = true, arg_required_else_help = true)]
pub struct Cli {
    #[arg(long, global = true)]
    pub json: bool,
    #[command(subcommand)]
    pub command: Command,
}

#[derive(Subcommand, Debug)]
pub enum Command {
    Convert(ConvertArgs),
    Config {
        #[command(subcommand)]
        command: Option<ConfigCommand>,
    },
    Layout {
        #[command(subcommand)]
        command: LayoutCommand,
    },
    Dict {
        #[command(subcommand)]
        command: DictCommand,
    },
    Snippet {
        #[command(subcommand)]
        command: SnippetCommand,
    },
    Voice {
        #[command(subcommand)]
        command: VoiceCommand,
    },
    Daemon {
        #[command(subcommand)]
        command: DaemonCommand,
    },
    Trigger {
        action: String,
    },
    CommitText {
        text: String,
        #[arg(long, default_value_t = 0)]
        delay: u64,
        #[arg(long, default_value = "cli")]
        source: String,
    },
}

#[derive(Args, Debug)]
pub struct ConvertArgs {
    #[arg(value_name = "FILE")]
    pub files: Vec<PathBuf>,
    #[arg(short, long, conflicts_with = "files", allow_hyphen_values = true)]
    pub text: Option<String>,
    #[arg(short, long, value_name = "FILE")]
    pub output: Option<PathBuf>,
    // 기본 동작이라 값은 보지 않는다. 옛 스크립트와 뜻을 분명히 적고 싶은 사람을 위해 받는다.
    #[arg(short, long, conflicts_with = "decompose")]
    pub compose: bool,
    #[arg(short, long)]
    pub decompose: bool,
    #[arg(short, long, value_name = "LAYOUT", default_value = "2bul")]
    pub korean_keyboard: String,
    #[arg(short, long, value_name = "LAYOUT", default_value = "qwerty")]
    pub english_keyboard: String,
}

#[derive(Subcommand, Debug)]
pub enum ConfigCommand {
    Show,
    Get {
        key: String,
    },
    Set {
        key: String,
        value: String,
    },
    Unset {
        #[arg(required = true)]
        keys: Vec<String>,
    },
    Keys {
        key: Option<String>,
    },
    Path,
    Reset {
        #[arg(short, long)]
        yes: bool,
    },
    Interactive,
    // 옛 자리. 지금은 최상위 `layout`·`dict` 에 있다.
    #[command(hide = true)]
    Layout {
        #[command(subcommand)]
        command: LayoutCommand,
    },
    #[command(hide = true)]
    UserDict {
        #[command(subcommand)]
        command: WordsCommand,
    },
    #[command(hide = true)]
    Blacklist {
        #[command(subcommand)]
        command: BlacklistCommand,
    },
}

#[derive(Subcommand, Debug)]
pub enum LayoutCommand {
    List,
    #[command(alias = "show")]
    Describe {
        name: String,
    },
    Validate {
        file: PathBuf,
    },
}

#[derive(Subcommand, Debug)]
pub enum DictCommand {
    UserDict {
        #[command(subcommand)]
        command: WordsCommand,
    },
    Blacklist {
        #[command(subcommand)]
        command: BlacklistCommand,
    },
    Hanja {
        #[command(subcommand)]
        command: HanjaCommand,
    },
}

#[derive(Subcommand, Debug)]
pub enum WordsCommand {
    List,
    Add {
        #[arg(required = true)]
        words: Vec<String>,
        #[arg(long)]
        note: Option<String>,
    },
    Remove {
        #[arg(required = true)]
        words: Vec<String>,
        #[arg(short, long)]
        yes: bool,
    },
    Clear {
        #[arg(short, long)]
        yes: bool,
    },
    Path,
}

#[derive(Subcommand, Debug)]
pub enum BlacklistCommand {
    List,
    Remove {
        #[arg(required = true)]
        entries: Vec<String>,
        #[arg(short, long)]
        yes: bool,
    },
    Clear {
        #[arg(short, long)]
        yes: bool,
    },
    Path,
}

#[derive(Subcommand, Debug)]
pub enum HanjaCommand {
    List {
        hangul: Option<String>,
    },
    Add {
        hangul: String,
        hanja: String,
        #[arg(long)]
        meaning: Option<String>,
    },
    Edit {
        hangul: String,
        hanja: String,
        #[arg(long = "hangul", value_name = "HANGUL")]
        new_hangul: Option<String>,
        #[arg(long = "hanja", value_name = "HANJA")]
        new_hanja: Option<String>,
        #[arg(long)]
        meaning: Option<String>,
    },
    Remove {
        hangul: String,
        hanja: Option<String>,
        #[arg(short, long)]
        yes: bool,
    },
    Clear {
        #[arg(short, long)]
        yes: bool,
    },
    Path,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, ValueEnum)]
pub enum SnippetSort {
    Abbr,
    Text,
    Created,
    Updated,
}

#[derive(Subcommand, Debug)]
pub enum SnippetCommand {
    List {
        #[arg(long, value_enum, default_value_t = SnippetSort::Abbr)]
        sort: SnippetSort,
        #[arg(long)]
        desc: bool,
        #[arg(long, value_name = "QUERY")]
        search: Option<String>,
        #[arg(long)]
        full: bool,
    },
    Get {
        abbr: String,
    },
    Add {
        abbr: String,
        text: Option<String>,
        #[arg(long)]
        force: bool,
    },
    Edit {
        abbr: String,
        #[arg(long = "abbr", value_name = "NEW_ABBR", required_unless_present_any = ["text", "text_stdin"])]
        new_abbr: Option<String>,
        #[arg(long, conflicts_with = "text_stdin")]
        text: Option<String>,
        #[arg(long)]
        text_stdin: bool,
    },
    Remove {
        #[arg(required = true)]
        abbrs: Vec<String>,
        #[arg(short, long)]
        yes: bool,
    },
    Import {
        file: String,
        #[arg(long)]
        overwrite: bool,
    },
    Export {
        file: Option<PathBuf>,
    },
    Path,
}

#[derive(Subcommand, Debug)]
pub enum VoiceCommand {
    Toggle,
    Start,
    Stop,
    Model {
        #[command(subcommand)]
        command: VoiceModelCommand,
    },
    Keyword {
        #[command(subcommand)]
        command: VoiceKeywordCommand,
    },
}

#[derive(Subcommand, Debug)]
pub enum VoiceKeywordCommand {
    List,
    Add {
        #[arg(required = true)]
        words: Vec<String>,
    },
    Remove {
        #[arg(required = true)]
        words: Vec<String>,
        #[arg(short, long)]
        yes: bool,
    },
    Clear {
        #[arg(short, long)]
        yes: bool,
    },
}

#[derive(Subcommand, Debug)]
pub enum VoiceModelCommand {
    List,
    Download {
        id: String,
        #[arg(short, long)]
        yes: bool,
    },
    Remove {
        id: String,
        #[arg(short, long)]
        yes: bool,
    },
    Option {
        id: String,
        #[arg(long)]
        punctuation: Option<String>,
        #[arg(long)]
        language: Option<String>,
        #[arg(long)]
        itn: Option<String>,
        #[arg(long)]
        keywords: Option<String>,
    },
}

#[derive(Subcommand, Debug)]
pub enum DaemonCommand {
    Status,
    Frontends,
}

/// 해석이 실패해도 오류를 JSON 으로 내려면 먼저 알아야 한다. `--` 뒤는 값이다.
pub fn wants_json(argv: &[OsString]) -> bool {
    argv.iter().skip(1).take_while(|a| *a != "--").any(|a| a == "--json")
}

pub fn parse(mut argv: Vec<OsString>) -> Result<Cli, clap::Error> {
    if let Some(at) = implicit_convert(&argv) {
        argv.insert(at.min(argv.len()), "convert".into());
    }
    Cli::from_arg_matches(&command().try_get_matches_from(argv)?)
}

/// 명령 이름 없이 부르면 `convert` 다(`echo gksrmf | unim-cli`, `unim-cli -d 글.txt`). 끼워 넣을 자리.
fn implicit_convert(argv: &[OsString]) -> Option<usize> {
    let at = 1 + argv.iter().skip(1).take_while(|a| *a == "--json").count();
    let Some(first) = argv.get(at) else {
        // 터미널에서 그냥 부르면 입력을 기다리며 멈추지 말고 도움말을 보인다.
        return (!std::io::IsTerminal::is_terminal(&std::io::stdin())).then_some(at);
    };
    let first = first.to_string_lossy();
    let known = matches!(&*first, "-h" | "--help" | "-V" | "--version" | "help")
        || Cli::command().get_subcommands().any(|c| c.get_name() == first);
    (!known).then_some(at)
}

/// 최상위 명령 이름(오타 안내용).
pub fn command_names() -> Vec<String> {
    Cli::command().get_subcommands().map(|c| c.get_name().to_string()).collect()
}

/// 번역된 도움말이 붙은 명령.
pub fn command() -> clap::Command {
    localize(Cli::command(), "help")
}

/// 있으면 번역, 없으면 `None`.
pub fn tr(key: &str) -> Option<String> {
    let text = t!(key);
    (text != key && !text.ends_with(&format!(".{key}"))).then(|| text.to_string())
}

fn localize(cmd: clap::Command, path: &str) -> clap::Command {
    let names: Vec<String> = cmd.get_subcommands().map(|c| c.get_name().to_string()).collect();
    let mut cmd = cmd.mut_args(|a| {
        let id = a.get_id().to_string();
        match tr(&format!("{path}.{id}")).or_else(|| tr(&format!("help.arg.{id}"))) {
            Some(help) => a.help(help),
            None => a,
        }
    });
    if let Some(about) = tr(path) {
        cmd = cmd.about(about);
    }
    if let Some(more) = tr(&format!("{path}.more")) {
        cmd = cmd.after_help(more);
    }
    for name in names {
        // 옛 자리의 명령은 새 자리의 도움말을 쓴다.
        let child = match (path, name.as_str()) {
            ("help.config", "layout") => "help.layout".to_string(),
            ("help.config", "user-dict" | "blacklist") => format!("help.dict.{name}"),
            _ => format!("{path}.{name}"),
        };
        cmd = cmd.mut_subcommand(name, |c| localize(c, &child));
    }
    cmd
}
