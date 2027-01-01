//! `dict blacklist` — 자동 교정이 되돌려진 적이 있어 다시 고치지 않는 단어 목록.

use super::{Clear, clear, empty_text};
use crate::args::BlacklistCommand;
use crate::config::path_reply;
use crate::output::{Batch, CliResult, Reply};
use crate::prompt::Prompt;
use crate::store::{self, Change};
use crate::text;
use rust_i18n::t;
use serde_json::{Value, json};
use std::collections::BTreeSet;
use unim::typefix_blacklist::Blacklist;

pub fn run(command: BlacklistCommand, prompt: Prompt) -> CliResult {
    match command {
        BlacklistCommand::List => list(),
        BlacklistCommand::Remove { entries, yes } => remove(&entries, yes, prompt),
        BlacklistCommand::Clear { yes } => clear::<Blacklist>(
            &Clear { count: |b| b.entries.len(), empty: |b| b.entries.clear(), set_aside: Blacklist::quarantine },
            yes,
            prompt,
        ),
        BlacklistCommand::Path => store::path::<Blacklist>().map(|p| path_reply(&p)),
    }
}

fn list() -> CliResult {
    let list: Blacklist = store::read()?;
    let entries: Vec<Value> = list
        .entries
        .iter()
        .enumerate()
        .map(|(i, e)| {
            let mut v = json!(e);
            v["index"] = json!(i + 1);
            v
        })
        .collect();
    let cell = |v: &Value| v.as_str().map_or_else(|| v.to_string(), |s| text::sanitize(s, false));
    let columns = ["index", "ascii", "direction", "status", "korean_layout", "english_layout", "hit_count"];
    let mut rows = vec![columns.map(|c| t!(format!("blacklist_col.{c}")).to_string()).to_vec()];
    rows.extend(entries.iter().map(|e| columns.map(|c| cell(&e[c])).to_vec()));
    let text = if entries.is_empty() { empty_text(&store::path::<Blacklist>()?) } else { text::table(&rows) };
    Ok(Reply::new(text, json!({ "entries": entries })))
}

/// 번호나 단어에 맞는 항목의 자리.
fn matching(list: &Blacklist, item: &str) -> Vec<usize> {
    let wanted = item.trim().trim_start_matches('#');
    if let Ok(n) = wanted.parse::<usize>() {
        return n.checked_sub(1).filter(|i| *i < list.entries.len()).into_iter().collect();
    }
    let same = |i: &usize| list.entries[*i].ascii.eq_ignore_ascii_case(wanted);
    (0..list.entries.len()).filter(same).collect()
}

/// `entries` 는 목록의 번호 또는 단어다. 번호는 지우기 전 목록을 가리킨다.
fn remove(entries: &[String], yes: bool, prompt: Prompt) -> CliResult {
    // 한 단어에 항목이 여럿(자판·방향마다 하나)일 수 있어, 인자 수가 아니라 지울 항목 수로 묻는다.
    let list: Blacklist = store::read()?;
    let count = entries.iter().flat_map(|e| matching(&list, e)).collect::<BTreeSet<_>>().len();
    prompt.confirm(yes || count < 2, &t!("remove_confirm", count = count), entries)?;
    store::update::<Blacklist, _>(|list| {
        let mut batch = Batch::default();
        let mut doomed = BTreeSet::new();
        for item in entries {
            let found = matching(list, item);
            let shown = text::sanitize(item, false);
            if found.is_empty() {
                batch.fail(item, "not_found", t!("not_found", item = shown).to_string());
            } else {
                doomed.extend(found);
                batch.ok(item, t!("removed", item = shown).to_string());
            }
        }
        for i in doomed.iter().rev() {
            list.remove(*i);
        }
        Ok(if batch.changed() { Change::Save(batch) } else { Change::Keep(batch) })
    })?
    .finish()
}
