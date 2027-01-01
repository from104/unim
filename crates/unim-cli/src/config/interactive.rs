//! `config interactive` — 메뉴로 설정을 고친다. 고를 때마다 바로 저장한다.

use super::registry::{KEYS, Key, to_argument};
use super::{set, shown};
use crate::output::{CliError, CliResult, Reply};
use crate::prompt::Prompt;
use crate::store;
use crate::text;
use dialoguer::console::Term;
use dialoguer::{Input, Select, theme::ColorfulTheme};
use rust_i18n::t;
use serde_json::json;
use unim::config::Config;

pub fn run(prompt: Prompt) -> CliResult {
    if !prompt.interactive() {
        return Err(CliError::new("needs_terminal", t!("interactive_needs_terminal")).hint(t!("interactive_hint")));
    }
    let theme = ColorfulTheme::default();
    let stopped = |_| CliError::new("cancelled", t!("cancelled"));
    let mut at = 0;
    loop {
        let config: Config = store::read()?;
        let rows: Vec<Vec<String>> = KEYS
            .iter()
            .map(|k| vec![k.name.to_string(), text::preview(&shown(&(k.get)(&config)), 28), k.description()])
            .collect();
        // 줄이 접히면 메뉴를 다시 그릴 때 옛 줄이 남는다. 앞에 붙는 표시까지 창 안에 들게 자른다.
        let columns = usize::from(Term::stderr().size().1).saturating_sub(4);
        let mut items: Vec<String> = text::table(&rows).lines().map(|l| text::preview(l, columns)).collect();
        items.push(t!("interactive_quit").to_string());
        let picked = Select::with_theme(&theme)
            .with_prompt(t!("interactive_pick"))
            .items(&items)
            .default(at)
            .max_length(16)
            .interact_opt()
            .map_err(stopped)?;
        let Some(key) = picked.and_then(|i| KEYS.get(i).inspect(|_| at = i)) else {
            return Ok(Reply::new("", json!({})));
        };
        let current = to_argument(&(key.get)(&config));
        let Some(value) = ask(key, &current, &theme).map_err(stopped)? else { continue };
        // 틀린 값은 이유를 보이고 메뉴로 돌아간다.
        match set(key.name, &value) {
            Ok(r) => {
                r.warnings.iter().for_each(|w| eprintln!("{}", t!("warning_label", warning = w)));
                eprintln!("{}", r.text);
            }
            Err(e) => {
                eprintln!("{}: {}", t!("error_label"), e.message);
                e.hint.iter().for_each(|h| eprintln!("  {h}"));
            }
        }
    }
}

fn ask(key: &Key, current: &str, theme: &ColorfulTheme) -> dialoguer::Result<Option<String>> {
    let allowed = (key.allowed)();
    if matches!(key.kind, "bool" | "choice") && !allowed.iter().any(|a| a.contains('<')) {
        let at = allowed.iter().position(|a| a == current).unwrap_or(0);
        let picked =
            Select::with_theme(theme).with_prompt(key.name).items(&allowed).default(at).interact_opt()?;
        return Ok(picked.map(|i| allowed[i].clone()));
    }
    let prompt = if allowed.is_empty() { key.name.to_string() } else { format!("{} ({})", key.name, allowed.join(", ")) };
    Input::with_theme(theme).with_prompt(prompt).with_initial_text(current).allow_empty(true).interact_text().map(Some)
}
