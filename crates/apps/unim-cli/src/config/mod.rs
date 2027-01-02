//! `config` — 설정 조회와 변경. 키 하나하나의 규칙은 [`registry`] 에 있다.

mod interactive;
mod registry;
mod shortcuts;
#[cfg(test)]
mod tests;

use crate::args::ConfigCommand;
use crate::output::{CliError, CliResult, Reply};
use crate::prompt::Prompt;
use crate::store::{self, Change, Store};
use crate::text;
use crate::{dict, layout};
pub use registry::english_layout;
use registry::{GROUPS, KEYS, Key};
use rust_i18n::t;
use serde_json::{Map, Value, json};
use std::path::{Path, PathBuf};
use std::time::SystemTime;
use unim::config::Config;

pub fn run(command: ConfigCommand, prompt: Prompt) -> CliResult {
    match command {
        ConfigCommand::Show => show(),
        ConfigCommand::Get { key } => get(&key),
        ConfigCommand::Set { key, value } => set(&key, &value),
        ConfigCommand::Unset { keys } => unset(&keys),
        ConfigCommand::Keys { key } => keys(key.as_deref()),
        ConfigCommand::Path => store::path::<Config>().map(|p| path_reply(&p)),
        ConfigCommand::Reset { yes } => reset(yes, prompt),
        ConfigCommand::Interactive => interactive::run(prompt),
        ConfigCommand::Layout { command } => layout::run(command),
        ConfigCommand::UserDict { command } => dict::words::run(command, prompt),
        ConfigCommand::Blacklist { command } => dict::blacklist::run(command, prompt),
    }
}

/// 파일 경로 하나를 돌려주는 `path` 명령들의 답.
pub fn path_reply(path: &Path) -> Reply {
    Reply::new(path.display().to_string(), json!({ "path": path, "exists": path.exists() }))
}

fn show() -> CliResult {
    let path = store::path::<Config>()?;
    let config = Config::load(&path)?;
    let mut settings = Map::new();
    let mut sections = Vec::new();
    for group in GROUPS {
        let rows: Vec<Vec<String>> = KEYS
            .iter()
            .filter(|k| k.group == *group)
            .map(|k| {
                let value = (k.get)(&config);
                let row = vec![format!("  {}", k.name), text::preview(&shown(&value), 40), k.description()];
                settings.insert(k.name.into(), value);
                row
            })
            .collect();
        sections.push(format!("[{}]\n{}", t!(format!("group.{group}")), text::table(&rows)));
    }
    let note = if path.exists() { String::new() } else { format!(" {}", t!("config_file_absent")) };
    let text = format!("{}: {}{note}\n\n{}", t!("config_file_label"), path.display(), sections.join("\n\n"));
    Ok(Reply::new(text, json!({ "path": path, "exists": path.exists(), "settings": settings })))
}

fn get(key: &str) -> CliResult {
    let key = registry::find(key)?;
    let value = (key.get)(&store::read()?);
    Ok(Reply::new(registry::to_argument(&value), json!({ "key": key.name, "value": value })))
}

fn set(key: &str, value: &str) -> CliResult {
    let key = registry::find(key)?;
    let (changes, warnings, current) = store::update::<Config, _>(|config| {
        let (changes, warnings) = apply(config, &[(key, value.to_string())])?;
        let unchanged = changes.is_empty();
        let result = (changes, warnings, (key.get)(config));
        Ok(if unchanged { Change::Keep(result) } else { Change::Save(result) })
    })?;
    let text = if changes.is_empty() {
        t!("config_unchanged", key = key.name, value = value).to_string()
    } else {
        changes_text(&changes)
    };
    Ok(Reply::new(text, json!({ "key": key.name, "value": current, "changed": changes_json(&changes) })).warn(warnings))
}

fn unset(names: &[String]) -> CliResult {
    let keys = names.iter().map(|n| registry::find(n)).collect::<Result<Vec<_>, _>>()?;
    let defaults = Config::default();
    let edits: Vec<_> = keys.iter().map(|k| (*k, registry::to_argument(&(k.get)(&defaults)))).collect();
    let (changes, warnings) = store::update::<Config, _>(|config| {
        let (changes, warnings) = apply(config, &edits)?;
        Ok(if changes.is_empty() { Change::Keep((changes, warnings)) } else { Change::Save((changes, warnings)) })
    })?;
    let text = if changes.is_empty() { t!("config_already_default").to_string() } else { changes_text(&changes) };
    Ok(Reply::new(text, json!({ "changed": changes_json(&changes) })).warn(warnings))
}

/// 바뀐 키 하나. 한 키를 바꾸면 따라 바뀌는 키가 있다(음성 엔진 → 모델, 한글 자판 → 규칙 묶음).
struct Changed {
    key: &'static str,
    old: Value,
    new: Value,
}

/// 값을 차례로 넣고, 실제로 바뀐 키 전부와 주의할 점을 돌려준다. 저장은 하지 않는다.
fn apply(config: &mut Config, edits: &[(&Key, String)]) -> Result<(Vec<Changed>, Vec<String>), CliError> {
    let before: Vec<Value> = KEYS.iter().map(|k| (k.get)(config)).collect();
    for (key, value) in edits {
        (key.set)(config, value).map_err(|mut e| {
            e.message = format!("{}: {}", key.name, e.message);
            e.hint.get_or_insert_with(|| t!("config_set_hint", key = key.name).to_string());
            e
        })?;
    }
    let changes = KEYS
        .iter()
        .zip(before)
        .filter_map(|(k, old)| {
            let new = (k.get)(config);
            (new != old).then_some(Changed { key: k.name, old, new })
        })
        .collect();
    let warnings = edits.iter().flat_map(|(k, _)| (k.check)(config)).collect();
    Ok((changes, warnings))
}

fn changes_text(changes: &[Changed]) -> String {
    let line = |c: &Changed| t!("config_changed", key = c.key, old = shown(&c.old), new = shown(&c.new)).to_string();
    changes.iter().map(line).collect::<Vec<_>>().join("\n")
}

fn changes_json(changes: &[Changed]) -> Vec<Value> {
    changes.iter().map(|c| json!({ "key": c.key, "old": c.old, "new": c.new })).collect()
}

/// 사람에게 보일 값. 빈 값은 비어 있다고 적는다.
fn shown(value: &Value) -> String {
    let s = registry::to_argument(value);
    if s.is_empty() { t!("value_empty").to_string() } else { text::sanitize(&s, false) }
}

fn keys(only: Option<&str>) -> CliResult {
    let selected: Vec<&Key> = match only {
        Some(name) => vec![registry::find(name)?],
        None => KEYS.iter().collect(),
    };
    let defaults = Config::default();
    let data: Vec<Value> = selected
        .iter()
        .map(|k| {
            json!({
                "key": k.name,
                "group": k.group,
                "type": k.kind,
                "allowed": (k.allowed)(),
                "default": (k.get)(&defaults),
                "description": k.description(),
            })
        })
        .collect();
    let text = if only.is_some() {
        let k = selected[0];
        let allowed = (k.allowed)();
        let mut rows = vec![
            vec![t!("keys_type").to_string(), k.kind.to_string()],
            vec![t!("keys_default").to_string(), shown(&(k.get)(&defaults))],
        ];
        if !allowed.is_empty() {
            rows.insert(1, vec![t!("allowed_label").to_string(), allowed.join(", ")]);
        }
        format!("{}: {}\n{}", k.name, k.description(), text::table(&rows))
    } else {
        // 자판 이름처럼 긴 목록은 줄인다. 전체는 `config keys <키>` 로 본다.
        let row = |k: &&Key| {
            let allowed = (k.allowed)().join("|");
            let allowed = if allowed.is_empty() { k.kind.to_string() } else { text::preview(&allowed, 34) };
            vec![k.name.to_string(), allowed, k.description()]
        };
        text::table(&selected.iter().map(row).collect::<Vec<_>>())
    };
    Ok(Reply::new(text, Value::Array(data)))
}

/// 기본값으로 되돌린다. 있던 파일은 옆에 복사해 둔다. 깨진 설정 파일을 고치는 길이기도 하다.
fn reset(yes: bool, prompt: Prompt) -> CliResult {
    let path = store::path::<Config>()?;
    prompt.confirm(yes, &t!("config_reset_confirm", path = path.display()), &[])?;
    let backup = store::locked(&path, || {
        let backup = if path.exists() { Some(back_up(&path).map_err(|e| store::save_error(&e, &path))?) } else { None };
        Config::default().save(&path).map_err(|e| store::save_error(&e, &path))?;
        Ok(backup)
    })?;
    let mut text = t!("config_reset_done").to_string();
    if let Some(b) = &backup {
        text.push('\n');
        text.push_str(&t!("backup_kept", path = b.display()));
    }
    Ok(Reply::new(text, json!({ "path": path, "backup": backup })))
}

fn back_up(path: &Path) -> std::io::Result<PathBuf> {
    let stamp = SystemTime::now().duration_since(SystemTime::UNIX_EPOCH).map_or(0, |d| d.as_nanos());
    let mut name = path.as_os_str().to_owned();
    name.push(format!(".backup-{stamp}"));
    let backup = PathBuf::from(name);
    std::fs::copy(path, &backup)?;
    Ok(backup)
}
