//! `snippet` — 상용구(약어 → 글) 관리. 규칙은 코어 `unim::snippet` 이 정한다.
//!
//! 상용구 내용은 개인정보일 수 있다. 오류 문구에는 내용을 넣지 않는다.

use crate::args::{SnippetCommand, SnippetSort};
use crate::config::path_reply;
use crate::output::{Batch, CliError, CliResult, Reply};
use crate::prompt::Prompt;
use crate::store::{self, Change};
use crate::text;
use rust_i18n::t;
use serde_json::json;
use std::collections::HashSet;
use std::io::{self, Read};
use std::path::Path;
use unim::snippet::{
    Snippet, SnippetError, SnippetStore, SortKey, TsvError, export_tsv, parse_tsv, validate_abbr, validate_text,
};

/// 표준 입력에서 읽을 상용구 내용의 한도. 글자 수 한도는 코어가 따로 본다.
const MAX_TEXT_BYTES: u64 = 1024 * 1024;
const MAX_IMPORT_BYTES: u64 = 16 * 1024 * 1024;
const PREVIEW_COLUMNS: usize = 60;

pub fn run(command: SnippetCommand, prompt: Prompt) -> CliResult {
    match command {
        SnippetCommand::List { sort, desc, search, full } => list(sort, desc, search.as_deref(), full),
        SnippetCommand::Get { abbr } => get(&abbr),
        SnippetCommand::Add { abbr, text, force } => add(&abbr, text, force, prompt),
        SnippetCommand::Edit { abbr, new_abbr, text, text_stdin } => {
            edit(&abbr, new_abbr.as_deref(), text, text_stdin, prompt)
        }
        SnippetCommand::Remove { abbrs, yes } => remove(&abbrs, yes, prompt),
        SnippetCommand::Import { file, overwrite } => import(&file, overwrite),
        SnippetCommand::Export { file } => export(file.as_deref()),
        SnippetCommand::Path => store::path::<SnippetStore>().map(|p| path_reply(&p)),
    }
}

fn rule_text(e: &SnippetError) -> String {
    let key = match e {
        SnippetError::AbbrTooShort => "snippet_err_abbr_too_short",
        SnippetError::AbbrTooLong => "snippet_err_abbr_too_long",
        SnippetError::AbbrHasDot => "snippet_err_abbr_has_dot",
        SnippetError::AbbrHasSpace => "snippet_err_abbr_has_space",
        SnippetError::AbbrBadChar => "snippet_err_abbr_bad_char",
        SnippetError::TextEmpty => "snippet_err_text_empty",
        SnippetError::TextHasNewline => "snippet_err_text_has_newline",
        SnippetError::TextTooLong => "snippet_err_text_too_long",
        SnippetError::Duplicate => "snippet_err_duplicate",
        SnippetError::NotFound => "snippet_err_not_found",
        SnippetError::TriggerInvalid => "snippet_err_trigger_invalid",
    };
    t!(key).to_string()
}

#[allow(clippy::needless_pass_by_value, reason = "map_err 에 바로 넘긴다")]
fn rule_error(e: SnippetError) -> CliError {
    let code = match e {
        SnippetError::Duplicate => "already_exists",
        SnippetError::NotFound => "not_found",
        _ => "invalid_value",
    };
    CliError::new(code, rule_text(&e))
}

fn missing(abbr: &str) -> CliError {
    CliError::new("not_found", t!("not_found", item = text::sanitize(abbr, false)))
}

fn exists(abbr: &str) -> CliError {
    CliError::new("already_exists", t!("already_exists", item = text::sanitize(abbr, false)))
        .hint(t!("snippet_force_hint"))
}

fn read_limited(input: impl Read, limit: u64) -> io::Result<Option<Vec<u8>>> {
    let mut buf = Vec::new();
    input.take(limit + 1).read_to_end(&mut buf)?;
    Ok((buf.len() as u64 <= limit).then_some(buf))
}

fn utf8(bytes: Vec<u8>) -> Result<String, CliError> {
    String::from_utf8(bytes).map_err(|_| CliError::new("invalid_value", t!("not_utf8")))
}

/// 상용구 내용을 표준 입력에서 읽는다. 끝의 줄바꿈 하나는 뺀다(`echo` 로 넘긴 경우).
fn text_from_stdin(prompt: Prompt) -> Result<String, CliError> {
    if prompt.interactive() {
        eprintln!("{}", t!("snippet_stdin_hint"));
    }
    let bytes = read_limited(io::stdin().lock(), MAX_TEXT_BYTES)
        .map_err(|e| CliError::new("io_error", format!("stdin: {e}")))?
        .ok_or_else(|| rule_error(SnippetError::TextTooLong))?;
    Ok(without_last_newline(utf8(bytes)?))
}

fn without_last_newline(mut s: String) -> String {
    if s.ends_with('\n') {
        s.pop();
        if s.ends_with('\r') {
            s.pop();
        }
    }
    s
}

/// 입력기가 쓰지 않는 항목(규칙에 안 맞거나 약어가 겹침)의 까닭: JSON 에 담을 이름과 화면에 보일 글.
fn problem_of(snippet: &Snippet, rejected: bool) -> Option<(&'static str, String)> {
    rejected.then(|| match validate_abbr(&snippet.abbr).and_then(|()| validate_text(&snippet.text)) {
        Ok(()) => ("duplicate", t!("snippet_mark_duplicate").to_string()),
        Err(e) => ("invalid", format!("[{}]", rule_text(&e))),
    })
}

fn list(sort: SnippetSort, desc: bool, search: Option<&str>, full: bool) -> CliResult {
    let store: SnippetStore = store::read()?;
    let key = match sort {
        SnippetSort::Abbr => SortKey::Abbr,
        SnippetSort::Text => SortKey::Text,
        SnippetSort::Created => SortKey::Created,
        SnippetSort::Updated => SortKey::Updated,
    };
    // 약어가 겹치는 항목도 있어 자리(포인터)로 가린다.
    let address = |s: &Snippet| std::ptr::from_ref(s);
    let rejected: HashSet<_> =
        store.snippets().iter().zip(store.rejected_flags()).filter(|(_, r)| *r).map(|(s, _)| address(s)).collect();
    let hits: Option<HashSet<_>> = search.map(|q| store.search(q).into_iter().map(address).collect());

    let mut rows = Vec::new();
    let mut blocks = Vec::new();
    let mut data = Vec::new();
    let mut ignored = 0;
    for s in store.sorted(key, desc) {
        if hits.as_ref().is_some_and(|h| !h.contains(&address(s))) {
            continue;
        }
        let problem = problem_of(s, rejected.contains(&address(s)));
        ignored += usize::from(problem.is_some());
        let (problem, mark) = problem.map_or((None, String::new()), |(name, mark)| (Some(name), mark));
        let abbr = text::sanitize(&s.abbr, false);
        if full {
            let lines = s.text.lines().map(|l| format!("    {}", text::sanitize(l, true)));
            blocks.push(std::iter::once(format!("{abbr}  {mark}").trim_end().to_string()).chain(lines).collect::<Vec<_>>().join("\n"));
        } else {
            rows.push(vec![abbr, text::preview(&s.text, PREVIEW_COLUMNS), mark]);
        }
        data.push(json!({
            "abbr": s.abbr, "text": s.text, "created_at": s.created_at, "updated_at": s.updated_at, "problem": problem,
        }));
    }
    let text = if store.is_empty() {
        format!("{}\n({}: {})", t!("list_empty"), t!("path_label"), store::path::<SnippetStore>()?.display())
    } else if data.is_empty() {
        t!("snippet_no_match").to_string()
    } else if full {
        blocks.join("\n")
    } else {
        text::table(&rows)
    };
    let warnings = if ignored > 0 { vec![t!("snippet_ignored_warn", count = ignored).to_string()] } else { Vec::new() };
    Ok(Reply::new(text, json!({ "snippets": data })).warn(warnings))
}

/// 내용을 그대로 내보낸다. `unim-cli snippet get 약어 > 파일` 이 한 글자도 바꾸지 않게 줄바꿈도 더하지 않는다.
fn get(abbr: &str) -> CliResult {
    let store: SnippetStore = store::read()?;
    let s = store.get(abbr).ok_or_else(|| missing(abbr))?;
    Ok(Reply::raw(
        s.text.clone(),
        json!({ "abbr": s.abbr, "text": s.text, "created_at": s.created_at, "updated_at": s.updated_at }),
    ))
}

fn add(abbr: &str, text: Option<String>, force: bool, prompt: Prompt) -> CliResult {
    validate_abbr(abbr).map_err(rule_error)?;
    // 긴 내용을 다 받은 뒤에야 이미 있다고 하지 않게 먼저 본다. 표준 입력을 기다리는 동안은 잠그지 않는다.
    if !force && store::read::<SnippetStore>()?.get(abbr).is_some() {
        return Err(exists(abbr));
    }
    let content = match text {
        Some(t) if t != "-" => t,
        _ => text_from_stdin(prompt)?,
    };
    let replaced = store::update::<SnippetStore, _>(|store| {
        let present = store.get(abbr).is_some();
        if present && !force {
            return Err(exists(abbr));
        }
        if present { store.edit(abbr, None, Some(&content)) } else { store.add(abbr, &content) }.map_err(rule_error)?;
        Ok(Change::Save(present))
    })?;
    let item = text::sanitize(abbr, false);
    let text = if replaced { t!("edited", item = item) } else { t!("added", item = item) };
    Ok(Reply::new(text, json!({ "abbr": abbr, "replaced": replaced })))
}

fn edit(abbr: &str, new_abbr: Option<&str>, text: Option<String>, from_stdin: bool, prompt: Prompt) -> CliResult {
    if store::read::<SnippetStore>()?.get(abbr).is_none() {
        return Err(missing(abbr));
    }
    let content = if from_stdin { Some(text_from_stdin(prompt)?) } else { text };
    store::update::<SnippetStore, _>(|store| {
        if store.get(abbr).is_none() {
            return Err(missing(abbr));
        }
        store.edit(abbr, new_abbr, content.as_deref()).map_err(rule_error)?;
        Ok(Change::Save(()))
    })?;
    let now = new_abbr.unwrap_or(abbr);
    Ok(Reply::new(t!("edited", item = text::sanitize(now, false)), json!({ "abbr": now })))
}

fn remove(abbrs: &[String], yes: bool, prompt: Prompt) -> CliResult {
    let mut seen = HashSet::new();
    let abbrs: Vec<String> = abbrs.iter().filter(|a| seen.insert(*a)).cloned().collect();
    let shown: Vec<String> = abbrs.iter().map(|a| text::sanitize(a, false)).collect();
    // 읽을 수 없는 파일이면 묻기 전에 말한다.
    store::read::<SnippetStore>()?;
    // 내용은 되살릴 수 없으므로 하나여도 묻는다.
    prompt.confirm(yes, &t!("remove_confirm", count = abbrs.len()), &shown)?;
    store::update::<SnippetStore, _>(|store| {
        let mut batch = Batch::default();
        for (abbr, shown) in abbrs.iter().zip(&shown) {
            if store.remove(abbr).is_ok() {
                batch.ok(abbr, t!("removed", item = shown).to_string());
            } else {
                batch.fail(abbr, "not_found", t!("not_found", item = shown).to_string());
            }
        }
        Ok(if batch.changed() { Change::Save(batch) } else { Change::Keep(batch) })
    })?
    .finish()
}

fn import(file: &str, overwrite: bool) -> CliResult {
    let bytes = if file == "-" {
        read_limited(io::stdin().lock(), MAX_IMPORT_BYTES)
    } else {
        std::fs::File::open(file).and_then(|f| read_limited(f, MAX_IMPORT_BYTES))
    };
    let bytes = bytes
        .map_err(|e| CliError::new("io_error", format!("{file}: {e}")))?
        .ok_or_else(|| CliError::new("too_large", t!("snippet_import_too_large")))?;
    let (entries, bad_lines) = parse_tsv(&utf8(bytes)?);
    let report = store::update::<SnippetStore, _>(|store| {
        let r = store.import(&entries, overwrite);
        Ok(if r.added + r.updated > 0 { Change::Save(r) } else { Change::Keep(r) })
    })?;

    let rejected = report.invalid + bad_lines.len();
    let reason = |e: &TsvError| match e {
        TsvError::MissingTab => t!("snippet_tsv_missing_tab").to_string(),
        TsvError::Invalid(e) => rule_text(e),
    };
    let lines: Vec<_> = bad_lines.iter().map(|e| json!({ "line": e.line, "reason": reason(&e.error) })).collect();
    let warnings: Vec<String> = bad_lines
        .iter()
        .map(|e| t!("snippet_import_line_error", line = e.line, reason = reason(&e.error)).to_string())
        .collect();
    let data = json!({
        "added": report.added, "updated": report.updated, "skipped": report.skipped,
        "unchanged": report.unchanged, "rejected": rejected, "rejected_lines": lines,
    });
    let mut text = t!(
        "snippet_import_report",
        added = report.added,
        updated = report.updated,
        skipped = report.skipped,
        unchanged = report.unchanged,
        rejected = rejected
    )
    .to_string();
    if report.skipped > 0 && !overwrite {
        text.push('\n');
        text.push_str(&t!("snippet_import_skipped_hint"));
    }
    if rejected == 0 {
        return Ok(Reply::new(text, data));
    }
    let (code, message) = if report.added + report.updated > 0 {
        ("partial_failure", t!("snippet_import_rejected", count = rejected))
    } else {
        ("invalid_value", t!("snippet_import_all_rejected", count = rejected))
    };
    Err(CliError::new(code, message).data(data).done(text).warnings(warnings))
}

fn export(file: Option<&Path>) -> CliResult {
    let store: SnippetStore = store::read()?;
    let tsv = export_tsv(store.snippets());
    let Some(path) = file.filter(|p| *p != Path::new("-")) else {
        let data = json!({ "count": store.len(), "tsv": tsv });
        return Ok(Reply::raw(tsv, data));
    };
    crate::convert::write_output(path, tsv.as_bytes())
        .map_err(|e| CliError::new("io_error", format!("{}: {e}", path.display())))?;
    Ok(Reply::new(
        t!("snippet_exported", count = store.len(), file = path.display()),
        json!({ "count": store.len(), "file": path }),
    ))
}
