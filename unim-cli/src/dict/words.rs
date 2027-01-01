//! `dict user-dict` — 한글로 잘못 친 영단어를 되돌릴 때 쓰는 단어 목록.

use super::{Clear, clear, empty_text};
use crate::args::WordsCommand;
use crate::config::path_reply;
use crate::output::{Batch, CliResult, Reply};
use crate::prompt::Prompt;
use crate::store::{self, Change};
use crate::text;
use rust_i18n::t;
use serde_json::json;
use unim::typefix_userdict::UserDictionary;

pub fn run(command: WordsCommand, prompt: Prompt) -> CliResult {
    match command {
        WordsCommand::List => list(),
        WordsCommand::Add { words, note } => add(&words, note.as_deref()),
        WordsCommand::Remove { words, yes } => remove(&words, yes, prompt),
        WordsCommand::Clear { yes } => clear::<UserDictionary>(
            &Clear { count: UserDictionary::len, empty: UserDictionary::clear, set_aside: UserDictionary::quarantine },
            yes,
            prompt,
        ),
        WordsCommand::Path => store::path::<UserDictionary>().map(|p| path_reply(&p)),
    }
}

fn list() -> CliResult {
    let dict: UserDictionary = store::read()?;
    let rows: Vec<Vec<String>> = dict
        .reverse_words
        .iter()
        .map(|e| vec![text::sanitize(&e.word, false), text::sanitize(e.note.as_deref().unwrap_or(""), false)])
        .collect();
    let words: Vec<_> = dict.reverse_words.iter().map(|e| json!({ "word": e.word, "note": e.note })).collect();
    let text = if rows.is_empty() { empty_text(&store::path::<UserDictionary>()?) } else { text::table(&rows) };
    Ok(Reply::new(text, json!({ "words": words })))
}

fn add(words: &[String], note: Option<&str>) -> CliResult {
    store::update::<UserDictionary, _>(|dict| {
        let mut batch = Batch::default();
        for word in words {
            let trimmed = word.trim();
            if trimmed.is_empty() || !trimmed.chars().all(|c| c.is_ascii_alphabetic()) {
                batch.fail(word, "invalid_value", t!("words_invalid", word = text::sanitize(word, false)).to_string());
            } else if dict.contains_reverse(&trimmed.to_lowercase()) {
                batch.fail(word, "already_exists", t!("words_duplicate", word = trimmed).to_string());
            } else {
                dict.add(trimmed, note.map(String::from));
                batch.ok(word, t!("added", item = trimmed).to_string());
            }
        }
        Ok(if batch.changed() { Change::Save(batch) } else { Change::Keep(batch) })
    })?
    .finish()
}

fn remove(words: &[String], yes: bool, prompt: Prompt) -> CliResult {
    store::read::<UserDictionary>()?;
    // 하나는 묻지 않는다. 여럿이면 한 번 확인한다.
    prompt.confirm(yes || words.len() < 2, &t!("remove_confirm", count = words.len()), words)?;
    store::update::<UserDictionary, _>(|dict| {
        let mut batch = Batch::default();
        for word in words {
            let shown = text::sanitize(word, false);
            if dict.remove_by_word(word) {
                batch.ok(word, t!("removed", item = shown).to_string());
            } else {
                batch.fail(word, "not_found", t!("not_found", item = shown).to_string());
            }
        }
        Ok(if batch.changed() { Change::Save(batch) } else { Change::Keep(batch) })
    })?
    .finish()
}
