//! `unim-cli` — 한/영 변환과 UNIM 관리 명령.
//!
//! 명령 함수는 아무것도 찍지 않고 [`output::CliResult`] 를 돌려준다. 사람용·JSON 출력과 종료 코드는
//! [`output`] 이 한곳에서 정한다. 파일을 고치는 명령은 모두 [`store::update`] 를 거친다.

rust_i18n::i18n!("locales", fallback = "en");

mod args;
mod config;
mod convert;
mod daemon;
mod dict;
mod layout;
mod output;
mod prompt;
mod snippet;
mod store;
#[cfg(test)]
mod tests;
mod text;
mod voice_keyword;
mod voice_model;

use args::{Command, ConfigCommand, DictCommand, VoiceCommand};
use output::CliResult;
use prompt::Prompt;
use std::process::ExitCode;

/// 프로그램의 본체. 실행 파일(`main.rs`)이 부른다.
pub fn main() -> ExitCode {
    rust_i18n::set_locale(&detect_locale());
    let argv: Vec<_> = std::env::args_os().collect();
    let wants_json = args::wants_json(&argv);
    match args::parse(argv) {
        Ok(cli) => output::emit(&run(cli.command, Prompt::new(cli.json)), cli.json),
        Err(e) => output::emit_usage(&e, wants_json),
    }
}

fn run(command: Command, prompt: Prompt) -> CliResult {
    match command {
        Command::Convert(a) => convert::run(&a, prompt.json),
        Command::Config { command } => config::run(command.unwrap_or(ConfigCommand::Show), prompt),
        Command::Layout { command } => layout::run(command),
        Command::Dict { command } => match command {
            DictCommand::UserDict { command } => dict::words::run(command, prompt),
            DictCommand::Blacklist { command } => dict::blacklist::run(command, prompt),
            DictCommand::Hanja { command } => dict::hanja::run(command, prompt),
        },
        Command::Snippet { command } => snippet::run(command, prompt),
        Command::Voice { command } => match command {
            VoiceCommand::Model { command } => voice_model::run(command, prompt),
            VoiceCommand::Keyword { command } => voice_keyword::run(command, prompt),
            VoiceCommand::Toggle => daemon::voice("toggle"),
            VoiceCommand::Start => daemon::voice("start"),
            VoiceCommand::Stop => daemon::voice("stop"),
        },
        Command::Daemon { command } => daemon::query(&command),
        Command::Trigger { action } => daemon::trigger(&action),
        Command::CommitText { text, delay, source } => daemon::commit_text(&text, delay, &source),
    }
}

/// 출력 언어(`ko`·`en`). `LC_ALL`·`LANG`(빈 값 제외) 순으로 따르고, 없으면 Windows 는 OS 표시 언어,
/// 그 밖은 영어.
fn detect_locale() -> String {
    let env = |k: &str| std::env::var(k).ok().filter(|v| !v.trim().is_empty());
    if let Some(v) = env("LC_ALL").or_else(|| env("LANG")) {
        return v.split(['_', '-', '.', '@']).next().unwrap_or("en").to_string();
    }
    #[cfg(windows)]
    if unim_windows_common::help::ui_language_is_korean() {
        return "ko".to_string();
    }
    "en".to_string()
}
