//! `voice keyword` — 음성 인식 모델에 미리 알려 줄 낱말 목록.

use crate::args::VoiceKeywordCommand;
use crate::output::{Batch, CliResult, Reply};
use crate::prompt::Prompt;
use crate::store::{self, Change};
use crate::text;
use rust_i18n::t;
use serde_json::json;
use unim::config::Config;
use unim::voice_models::CATALOG;
use unim::voice_models::keywords::{MAX_KEYWORDS, clean_keyword, contains, split_keywords};

pub fn run(command: VoiceKeywordCommand, prompt: Prompt) -> CliResult {
    match command {
        VoiceKeywordCommand::List => list(),
        VoiceKeywordCommand::Add { words } => add(&words),
        VoiceKeywordCommand::Remove { words, yes } => remove(&words, yes, prompt),
        VoiceKeywordCommand::Clear { yes } => clear(yes, prompt),
    }
}

fn list() -> CliResult {
    let words = store::read::<Config>()?.engine.voice.keywords;
    let models: Vec<&str> = CATALOG.iter().filter(|e| e.options.keywords).map(|e| e.id).collect();
    let mut out: Vec<String> = words.iter().map(|k| text::sanitize(k, false)).collect();
    if out.is_empty() {
        out.push(t!("list_empty").to_string());
    }
    out.push(format!("({})", t!("voice_keyword_models", models = models.join(", "))));
    Ok(Reply::new(out.join("\n"), json!({ "keywords": words, "models": models })))
}

fn add(words: &[String]) -> CliResult {
    store::update::<Config, _>(|config| {
        let list = &mut config.engine.voice.keywords;
        let mut batch = Batch::default();
        for word in words.iter().flat_map(|w| split_keywords(w)) {
            let shown = text::sanitize(word, false);
            match clean_keyword(word) {
                None => batch.fail(word, "invalid_value", t!("invalid_value", value = shown).to_string()),
                Some(k) if contains(list, &k) => batch.fail(word, "already_exists", t!("already_exists", item = k).to_string()),
                Some(_) if list.len() >= MAX_KEYWORDS => {
                    batch.fail(word, "too_many", t!("voice_keyword_full", max = MAX_KEYWORDS).to_string());
                }
                Some(k) => {
                    batch.ok(word, t!("added", item = k).to_string());
                    list.push(k);
                }
            }
        }
        Ok(if batch.changed() { Change::Save(batch) } else { Change::Keep(batch) })
    })?
    .finish()
}

fn remove(words: &[String], yes: bool, prompt: Prompt) -> CliResult {
    prompt.confirm(yes || words.len() < 2, &t!("remove_confirm", count = words.len()), words)?;
    store::update::<Config, _>(|config| {
        let list = &mut config.engine.voice.keywords;
        let mut batch = Batch::default();
        for word in words.iter().flat_map(|w| split_keywords(w)) {
            let shown = text::sanitize(word, false);
            let before = list.len();
            // 다듬지 못하는 글(손으로 고친 설정)은 적힌 그대로 견준다
            let key = clean_keyword(word).unwrap_or_else(|| word.to_string()).to_lowercase();
            list.retain(|k| k.to_lowercase() != key);
            if list.len() < before {
                batch.ok(word, t!("removed", item = shown).to_string());
            } else {
                batch.fail(word, "not_found", t!("not_found", item = shown).to_string());
            }
        }
        Ok(if batch.changed() { Change::Save(batch) } else { Change::Keep(batch) })
    })?
    .finish()
}

fn clear(yes: bool, prompt: Prompt) -> CliResult {
    let count = store::read::<Config>()?.engine.voice.keywords.len();
    if count > 0 {
        prompt.confirm(yes, &t!("clear_confirm", count = count), &[])?;
    }
    let removed = store::update::<Config, _>(|config| {
        let n = std::mem::take(&mut config.engine.voice.keywords).len();
        Ok(if n == 0 { Change::Keep(0) } else { Change::Save(n) })
    })?;
    let text = if removed == 0 { t!("list_empty") } else { t!("cleared", count = removed) };
    Ok(Reply::new(text, json!({ "removed": removed })))
}
