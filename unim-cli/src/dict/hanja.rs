//! `dict hanja` — 내장 사전에 없는 한자를 직접 등록하는 사전.

use super::{Clear, clear, empty_text};
use crate::args::HanjaCommand;
use crate::config::path_reply;
use crate::output::{CliError, CliResult, Reply};
use crate::prompt::Prompt;
use crate::store::{self, Change};
use crate::text;
use rust_i18n::t;
use serde_json::json;
use unim::input_engine::HANJA_MAX_KEY_CHARS;
use unim::hanja::user_dict::{EntryError, HanjaUserDict, MEANING_MAX_CHARS};

pub fn run(command: HanjaCommand, prompt: Prompt) -> CliResult {
    match command {
        HanjaCommand::List { hangul } => list(hangul.as_deref()),
        HanjaCommand::Add { hangul, hanja, meaning } => add(&hangul, &hanja, meaning.as_deref()),
        HanjaCommand::Edit { hangul, hanja, new_hangul, new_hanja, meaning } => {
            edit(&hangul, &hanja, new_hangul, new_hanja, meaning)
        }
        HanjaCommand::Remove { hangul, hanja, yes } => remove(&hangul, hanja.as_deref(), yes, prompt),
        HanjaCommand::Clear { yes } => clear::<HanjaUserDict>(
            &Clear { count: |d| d.entries.len(), empty: |d| d.entries.clear(), set_aside: HanjaUserDict::quarantine },
            yes,
            prompt,
        ),
        HanjaCommand::Path => store::path::<HanjaUserDict>().map(|p| path_reply(&p)),
    }
}

fn safe(s: &str) -> String {
    text::sanitize(s, false)
}

fn pair(hangul: &str, hanja: &str) -> String {
    format!("{} → {}", safe(hangul.trim()), safe(hanja.trim()))
}

fn entry_error_text(err: &EntryError, hangul: &str, hanja: &str) -> String {
    let max = HANJA_MAX_KEY_CHARS;
    match err {
        EntryError::HangulEmpty => t!("hanja_err_hangul_empty", max = max),
        EntryError::HangulNotSyllable { ch, pos } => {
            t!("hanja_err_hangul_not_syllable", text = safe(hangul), ch = safe(&ch.to_string()), pos = pos + 1, max = max)
        }
        EntryError::HangulTooLong { len } => t!("hanja_err_hangul_too_long", text = safe(hangul), len = len, max = max),
        EntryError::HanjaLenMismatch { hangul: want, hanja: got } => {
            t!("hanja_err_hanja_len", text = safe(hanja), hanja_len = got, hangul_len = want)
        }
        EntryError::HanjaNotHan { ch, pos } => t!(
            "hanja_err_hanja_not_han",
            text = safe(hanja),
            ch = safe(&ch.to_string()),
            code = format!("{:04X}", *ch as u32),
            pos = pos + 1
        ),
        EntryError::MeaningTooLong { len } => t!("hanja_err_meaning_too_long", len = len, max = MEANING_MAX_CHARS),
        EntryError::MeaningControl => t!("hanja_err_meaning_control", max = MEANING_MAX_CHARS),
        EntryError::Duplicate => t!("already_exists", item = pair(hangul, hanja)),
        EntryError::NotFound => t!("not_found", item = pair(hangul, hanja)),
    }
    .to_string()
}

fn entry_error(err: &EntryError, hangul: &str, hanja: &str) -> CliError {
    let code = match err {
        EntryError::Duplicate => "already_exists",
        EntryError::NotFound => "not_found",
        _ => "invalid_value",
    };
    CliError::new(code, entry_error_text(err, hangul.trim(), hanja.trim()))
}

fn list(hangul: Option<&str>) -> CliResult {
    let dict: HanjaUserDict = store::read()?;
    let want = hangul.map(str::trim);
    let mut rows = Vec::new();
    let mut entries = Vec::new();
    let mut warnings = Vec::new();
    for (i, e) in dict.entries.iter().enumerate().filter(|(_, e)| want.is_none_or(|w| e.hangul == w)) {
        let problem = dict.entry_error(i).map(|err| entry_error_text(&err, &e.hangul, &e.hanja));
        rows.push(vec![safe(&e.hangul), safe(&e.hanja), safe(e.meaning.as_deref().unwrap_or(""))]);
        entries.push(json!({ "hangul": e.hangul, "hanja": e.hanja, "meaning": e.meaning, "problem": problem }));
        // 파일을 손으로 고쳐 규칙에 안 맞는 항목은 입력기가 쓰지 않는다. 지우지는 않는다.
        warnings.extend(problem.map(|p| t!("hanja_entry_ignored", pair = pair(&e.hangul, &e.hanja), reason = p).to_string()));
    }
    let text = match want {
        _ if !rows.is_empty() => text::table(&rows),
        Some(w) => t!("not_found", item = safe(w)).to_string(),
        None => empty_text(&store::path::<HanjaUserDict>()?),
    };
    Ok(Reply::new(text, json!({ "entries": entries })).warn(warnings))
}

fn add(hangul: &str, hanja: &str, meaning: Option<&str>) -> CliResult {
    store::update::<HanjaUserDict, _>(|d| {
        d.add(hangul, hanja, meaning).map_err(|e| entry_error(&e, hangul, hanja))?;
        Ok(Change::Save(()))
    })?;
    // 코어처럼 앞뒤 공백을 떼고, 비면 없는 것으로 본다.
    let meaning = meaning.map(str::trim).filter(|m| !m.is_empty());
    Ok(Reply::new(
        t!("added", item = pair(hangul, hanja)),
        json!({ "hangul": hangul.trim(), "hanja": hanja.trim(), "meaning": meaning }),
    ))
}

fn edit(
    hangul: &str,
    hanja: &str,
    new_hangul: Option<String>,
    new_hanja: Option<String>,
    meaning: Option<String>,
) -> CliResult {
    if new_hangul.is_none() && new_hanja.is_none() && meaning.is_none() {
        return Err(CliError::new("usage", t!("hanja_edit_nothing")).exit(2));
    }
    let entry = store::update::<HanjaUserDict, _>(|d| {
        let i = d.find(hangul, hanja).ok_or_else(|| entry_error(&EntryError::NotFound, hangul, hanja))?;
        let current = d.entries[i].clone();
        let h = new_hangul.unwrap_or(current.hangul);
        let j = new_hanja.unwrap_or(current.hanja);
        let m = meaning.or(current.meaning);
        d.update_at(i, &h, &j, m.as_deref()).map_err(|e| entry_error(&e, &h, &j))?;
        Ok(Change::Save(d.entries[i].clone()))
    })?;
    Ok(Reply::new(
        t!("edited", item = pair(&entry.hangul, &entry.hanja)),
        json!({ "hangul": entry.hangul, "hanja": entry.hanja, "meaning": entry.meaning }),
    ))
}

fn remove(hangul: &str, hanja: Option<&str>, yes: bool, prompt: Prompt) -> CliResult {
    let (h, j) = (hangul.trim(), hanja.map(str::trim));
    let missing = || {
        let item = j.map_or_else(|| safe(h), |j| pair(h, j));
        CliError::new("not_found", t!("not_found", item = item))
    };
    let targets: Vec<(String, String)> = store::read::<HanjaUserDict>()?
        .entries
        .iter()
        .filter(|e| e.hangul == h && j.is_none_or(|j| e.hanja == j))
        .map(|e| (e.hanja.clone(), pair(&e.hangul, &e.hanja)))
        .collect();
    let shown: Vec<String> = targets.iter().map(|(_, p)| p.clone()).collect();
    if targets.is_empty() {
        return Err(missing());
    }
    prompt.confirm(yes || targets.len() < 2, &t!("remove_confirm", count = targets.len()), &shown)?;
    let removed = store::update::<HanjaUserDict, _>(|d| {
        // 보여 준 것만 지운다. 그사이 다른 프로세스가 더한 항목은 둔다.
        match targets.iter().map(|(hanja, _)| d.remove(h, Some(hanja))).sum() {
            0 => Err(missing()),
            n => Ok(Change::Save(n)),
        }
    })?;
    let text: Vec<String> = shown.iter().map(|p| t!("removed", item = p).to_string()).collect();
    Ok(Reply::new(text.join("\n"), json!({ "removed": removed })))
}
