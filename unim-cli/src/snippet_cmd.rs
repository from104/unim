//! `unim-cli snippet list|add|remove|edit|import|export|path` — 상용구 관리.
//!
//! 저장·검사·TSV 규칙은 코어 `unim::snippet` 이 맡고, 여기서는 인자 해석·표시·확인만 한다.
//! 입출력과 파일 경로는 [`Env`] 로 주입해 실제 `~/.config/unim` 을 건드리지 않고 시험한다.
//! 상용구 약어·내용은 사용자 터미널 출력(`list`·`export`)에만 쓰고 로그에는 남기지 않는다.

use std::collections::{HashMap, HashSet};
use std::io::{self, IsTerminal, Read, Write};
use std::path::{Path, PathBuf};
use std::process;

use clap::{ArgGroup, Subcommand, ValueEnum};
use dialoguer::{theme::ColorfulTheme, Confirm};
use rust_i18n::t;
use unim::snippet::{
    export_tsv, parse_tsv, validate_abbr, validate_text, Snippet, SnippetError, SnippetStore,
    SortKey, TsvError, MAX_TEXT_CHARS,
};

fn h(key: &str) -> String {
    t!(key).to_string()
}

/// 가져오기 파일·표준 입력 최대 바이트.
const MAX_IMPORT_BYTES: u64 = 16 * 1024 * 1024;
/// 표준 입력으로 받는 상용구 내용 최대 바이트(글자당 최대 4바이트 + 여유).
const MAX_TEXT_BYTES: u64 = (MAX_TEXT_CHARS as u64) * 4 + 8;
/// 목록 표에서 약어 칸 최대 폭(표시 칸 수).
const ABBR_COL_MAX: usize = 32;
/// 목록 표에서 내용 미리보기 최대 폭(표시 칸 수).
const TEXT_COL_MAX: usize = 48;

/// `list --sort` 값.
#[derive(Clone, Copy, Debug, PartialEq, Eq, ValueEnum)]
pub enum SnippetSort {
    /// 약어 순
    Abbr,
    /// 내용 순
    Text,
    /// 등록 시각 순
    Created,
    /// 수정 시각 순
    Updated,
}

impl SnippetSort {
    fn key(self) -> SortKey {
        match self {
            Self::Abbr => SortKey::Abbr,
            Self::Text => SortKey::Text,
            Self::Created => SortKey::Created,
            Self::Updated => SortKey::Updated,
        }
    }
}

#[derive(Subcommand, Debug)]
pub enum SnippetCommand {
    /// List snippets
    #[command(about = h("help_sn_list_about"), long_about = h("help_sn_list_long"))]
    List {
        #[arg(
            long,
            value_enum,
            default_value_t = SnippetSort::Abbr,
            help = h("help_sn_list_sort_short"),
            long_help = h("help_sn_list_sort_long"),
        )]
        sort: SnippetSort,
        #[arg(long, help = h("help_sn_list_desc_short"))]
        desc: bool,
        #[arg(
            long,
            value_name = "QUERY",
            help = h("help_sn_list_search_short"),
            long_help = h("help_sn_list_search_long"),
        )]
        search: Option<String>,
        #[arg(long, help = h("help_sn_list_full_short"), long_help = h("help_sn_list_full_long"))]
        full: bool,
    },
    /// Add a snippet
    #[command(about = h("help_sn_add_about"), long_about = h("help_sn_add_long"))]
    Add {
        #[arg(help = h("help_sn_arg_abbr_short"), long_help = h("help_sn_arg_abbr_long"))]
        abbr: String,
        #[arg(help = h("help_sn_add_text_short"), long_help = h("help_sn_add_text_long"))]
        text: Option<String>,
        #[arg(long, help = h("help_sn_add_force_short"), long_help = h("help_sn_add_force_long"))]
        force: bool,
    },
    /// Remove snippets
    #[command(about = h("help_sn_remove_about"), long_about = h("help_sn_remove_long"))]
    Remove {
        #[arg(
            required = true,
            num_args = 1..,
            help = h("help_sn_remove_abbr_short"),
            long_help = h("help_sn_remove_abbr_long"),
        )]
        abbrs: Vec<String>,
        #[arg(
            short = 'y',
            long = "yes",
            help = h("help_sn_yes_short"),
            long_help = h("help_sn_yes_long"),
        )]
        yes: bool,
    },
    /// Edit a snippet
    #[command(
        about = h("help_sn_edit_about"),
        long_about = h("help_sn_edit_long"),
        group(
            ArgGroup::new("change")
                .required(true)
                .multiple(true)
                .args(["new_abbr", "text", "text_stdin"])
        )
    )]
    Edit {
        #[arg(help = h("help_sn_arg_abbr_short"), long_help = h("help_sn_edit_target_long"))]
        abbr: String,
        #[arg(
            long = "abbr",
            value_name = "NEW_ABBR",
            help = h("help_sn_edit_new_abbr_short"),
            long_help = h("help_sn_edit_new_abbr_long"),
        )]
        new_abbr: Option<String>,
        #[arg(
            long,
            conflicts_with = "text_stdin",
            help = h("help_sn_edit_text_short"),
            long_help = h("help_sn_edit_text_long"),
        )]
        text: Option<String>,
        #[arg(
            long = "text-stdin",
            help = h("help_sn_edit_text_stdin_short"),
            long_help = h("help_sn_edit_text_stdin_long"),
        )]
        text_stdin: bool,
    },
    /// Import snippets from a TSV file
    #[command(about = h("help_sn_import_about"), long_about = h("help_sn_import_long"))]
    Import {
        #[arg(help = h("help_sn_import_file_short"), long_help = h("help_sn_import_file_long"))]
        file: String,
        #[arg(
            long,
            help = h("help_sn_import_overwrite_short"),
            long_help = h("help_sn_import_overwrite_long"),
        )]
        overwrite: bool,
    },
    /// Export snippets as TSV
    #[command(about = h("help_sn_export_about"), long_about = h("help_sn_export_long"))]
    Export {
        #[arg(help = h("help_sn_export_file_short"), long_help = h("help_sn_export_file_long"))]
        file: Option<String>,
    },
    /// Show the snippet file path
    #[command(about = h("help_sn_path_about"), long_about = h("help_sn_path_long"))]
    Path,
}

/// 명령 실행에 필요한 외부 요소. 시험에서는 메모리 입출력과 임시 경로를 넣는다.
pub struct Env<'a> {
    /// `snippets.toml` 경로. `None` 이면 경로를 알 수 없는 환경.
    pub path: Option<PathBuf>,
    pub stdin: &'a mut dyn Read,
    pub stdin_tty: bool,
    pub out: &'a mut dyn Write,
    pub err: &'a mut dyn Write,
    /// 제거 확인. 대상 약어 목록을 보여 주고 진행 여부를 돌려준다.
    pub confirm: &'a mut dyn FnMut(&[String]) -> bool,
}

/// 실제 환경으로 실행하고, 실패하면 비영 코드로 종료한다.
pub fn handle(cmd: SnippetCommand) {
    let stdin_tty = io::stdin().is_terminal();
    let mut stdin = io::stdin().lock();
    let mut out = io::stdout().lock();
    let mut err = io::stderr().lock();
    let mut confirm = |abbrs: &[String]| confirm_removal(abbrs);
    let mut env = Env {
        path: SnippetStore::default_path(),
        stdin: &mut stdin,
        stdin_tty,
        out: &mut out,
        err: &mut err,
        confirm: &mut confirm,
    };
    let code = run(cmd, &mut env);
    let _ = env.out.flush();
    drop(env);
    if code != 0 {
        process::exit(code);
    }
}

fn confirm_removal(abbrs: &[String]) -> bool {
    println!("{}", t!("snippet_remove_list_title"));
    for a in abbrs {
        println!("  - {}", sanitize(a, false));
    }
    Confirm::with_theme(&ColorfulTheme::default())
        .with_prompt(t!("snippet_remove_confirm", count = abbrs.len().to_string()).to_string())
        .default(false)
        .interact()
        .unwrap_or(false)
}

/// 명령을 실행하고 종료 코드(0 성공, 1 실패)를 돌려준다.
pub fn run(cmd: SnippetCommand, env: &mut Env) -> i32 {
    let Some(path) = env.path.clone() else {
        error_line(env, &t!("error_path_not_found"));
        return 1;
    };
    match cmd {
        SnippetCommand::Path => {
            let _ = writeln!(env.out, "{}", path.display());
            0
        }
        SnippetCommand::List {
            sort,
            desc,
            search,
            full,
        } => cmd_list(env, &path, sort, desc, search.as_deref(), full),
        SnippetCommand::Add { abbr, text, force } => cmd_add(env, &path, &abbr, text, force),
        SnippetCommand::Remove { abbrs, yes } => cmd_remove(env, &path, abbrs, yes),
        SnippetCommand::Edit {
            abbr,
            new_abbr,
            text,
            text_stdin,
        } => cmd_edit(env, &path, &abbr, new_abbr.as_deref(), text, text_stdin),
        SnippetCommand::Import { file, overwrite } => cmd_import(env, &path, &file, overwrite),
        SnippetCommand::Export { file } => cmd_export(env, &path, file.as_deref()),
    }
}

// =============================================================================
// 공통 도우미
// =============================================================================

fn error_line(env: &mut Env, msg: &str) {
    let _ = writeln!(env.err, "{}: {}", t!("error_label"), msg);
}

/// 코어 오류를 현재 로케일 문구로 바꾼다(코어 `Display` 는 한국어 고정).
fn snippet_error_text(e: &SnippetError) -> String {
    let key = match e {
        SnippetError::AbbrTooShort => "snippet_err_abbr_too_short",
        SnippetError::AbbrTooLong => "snippet_err_abbr_too_long",
        SnippetError::AbbrHasDot => "snippet_err_abbr_has_dot",
        SnippetError::AbbrHasSpace => "snippet_err_abbr_has_space",
        SnippetError::TextEmpty => "snippet_err_text_empty",
        SnippetError::TextTooLong => "snippet_err_text_too_long",
        SnippetError::Duplicate => "snippet_err_duplicate",
        SnippetError::NotFound => "snippet_err_not_found",
        SnippetError::TriggerInvalid => "snippet_err_trigger_invalid",
    };
    t!(key).to_string()
}

fn tsv_error_text(e: &TsvError) -> String {
    match e {
        TsvError::MissingTab => t!("snippet_tsv_missing_tab").to_string(),
        TsvError::Invalid(e) => snippet_error_text(e),
    }
}

/// 파일을 읽어 열었으나 읽을 수 없는 상태면 안내를 내고 `true`.
fn refuse_unreadable(env: &mut Env, store: &SnippetStore, path: &Path) -> bool {
    if !store.is_unreadable() {
        return false;
    }
    unreadable_notice(env, path);
    true
}

fn unreadable_notice(env: &mut Env, path: &Path) {
    error_line(
        env,
        &t!("snippet_file_unreadable", path = path.display().to_string()),
    );
}

/// 저장한다. 실패하면 안내를 내고 `false`.
fn save(env: &mut Env, store: &mut SnippetStore, path: &Path) -> bool {
    match store.save_to_path(path) {
        Ok(()) => true,
        Err(e) if unim::atomic_io::is_unreadable_err(&e) => {
            unreadable_notice(env, path);
            false
        }
        Err(e) => {
            error_line(env, &t!("error_save_failed", error = e.to_string()));
            false
        }
    }
}

/// 표준 입력 전체를 UTF-8 문자열로 읽는다. `limit` 바이트를 넘으면 `None`(너무 김).
fn read_limited(input: &mut dyn Read, limit: u64) -> io::Result<Option<Vec<u8>>> {
    let mut buf = Vec::new();
    input.take(limit + 1).read_to_end(&mut buf)?;
    if buf.len() as u64 > limit {
        return Ok(None);
    }
    Ok(Some(buf))
}

/// 표준 입력에서 상용구 내용을 읽는다. 끝의 줄바꿈 한 개는 지운다(`echo` 로 넘긴 경우).
fn read_text_from_stdin(env: &mut Env) -> Result<String, String> {
    if env.stdin_tty {
        let _ = writeln!(env.err, "{}", t!("snippet_stdin_hint"));
    }
    let bytes = match read_limited(env.stdin, MAX_TEXT_BYTES) {
        Ok(Some(b)) => b,
        Ok(None) => return Err(snippet_error_text(&SnippetError::TextTooLong)),
        Err(e) => return Err(t!("snippet_stdin_read_failed", error = e.to_string()).to_string()),
    };
    let s = String::from_utf8(bytes).map_err(|_| t!("snippet_not_utf8").to_string())?;
    Ok(strip_one_trailing_newline(&s).to_string())
}

/// 끝의 `\n` 또는 `\r\n` 한 개만 지운다.
fn strip_one_trailing_newline(s: &str) -> &str {
    match s.strip_suffix('\n') {
        Some(rest) => rest.strip_suffix('\r').unwrap_or(rest),
        None => s,
    }
}

// =============================================================================
// 표시 도우미 (순수 함수)
// =============================================================================

/// 터미널 표시 칸 수(동아시아 전각 2칸, 결합·제어 0칸). 외부 크레이트 없이 쓰는 근사값.
fn display_width(c: char) -> usize {
    let u = c as u32;
    if c.is_control() || (0x0300..=0x036F).contains(&u) || u == 0x200B || u == 0x200D {
        return 0;
    }
    let wide = matches!(u,
        0x1100..=0x115F
        | 0x2E80..=0x303E
        | 0x3041..=0x33FF
        | 0x3400..=0x4DBF
        | 0x4E00..=0x9FFF
        | 0xA960..=0xA97F
        | 0xAC00..=0xD7A3
        | 0xF900..=0xFAFF
        | 0xFE30..=0xFE6F
        | 0xFF00..=0xFF60
        | 0xFFE0..=0xFFE6
        | 0x1F300..=0x1F64F
        | 0x1F900..=0x1F9FF
        | 0x20000..=0x3FFFD);
    if wide {
        2
    } else {
        1
    }
}

fn str_width(s: &str) -> usize {
    s.chars().map(display_width).sum()
}

/// 제어 문자(터미널 이스케이프 포함)를 무해한 글자로 바꾼다. `keep_tab` 이면 탭은 둔다.
fn sanitize(s: &str, keep_tab: bool) -> String {
    s.chars()
        .map(|c| {
            if c == '\t' && keep_tab {
                c
            } else if c.is_control() {
                '\u{FFFD}'
            } else {
                c
            }
        })
        .collect()
}

/// 내용의 첫 줄을 `max_cols` 칸에 맞춰 줄이고, 여러 줄이면 `…(N줄)` 꼴 표시를 붙인다.
///
/// `lines_suffix` 는 전체 줄 수를 받아 `(N줄)` 같은 문구를 만든다(로케일 분리).
fn preview_cell(text: &str, max_cols: usize, lines_suffix: impl Fn(usize) -> String) -> String {
    let total_lines = text.lines().count();
    let first = text.lines().next().unwrap_or("");
    let first = sanitize(first, false).replace('\u{FFFD}', " ");
    let mut cell = String::new();
    let mut width = 0;
    let mut truncated = false;
    // 말줄임표 한 칸을 남겨 둔다.
    let budget = max_cols.saturating_sub(1);
    for c in first.chars() {
        let w = display_width(c);
        if width + w > budget && str_width(&first) > max_cols {
            truncated = true;
            break;
        }
        width += w;
        cell.push(c);
    }
    if truncated || total_lines > 1 {
        cell.push('…');
    }
    if total_lines > 1 {
        cell.push_str(&lines_suffix(total_lines));
    }
    cell
}

/// 오른쪽을 공백으로 채워 `cols` 칸으로 맞춘다. 넘치면 그대로.
fn pad_to(s: &str, cols: usize) -> String {
    let w = str_width(s);
    let mut out = s.to_string();
    out.extend(std::iter::repeat_n(' ', cols.saturating_sub(w)));
    out
}

/// 매칭에 쓰이지 않는 항목의 사유.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Reject {
    /// 약어·내용이 검사 규칙에 어긋난다.
    Invalid,
    /// 앞 항목과 약어가 겹친다.
    Duplicate,
}

struct Row<'a> {
    snippet: &'a Snippet,
    reject: Option<Reject>,
}

/// 정렬·검색을 거친 목록 행. 매칭에서 빠지는 항목은 사유를 단다.
fn select_rows<'a>(
    store: &'a SnippetStore,
    key: SortKey,
    desc: bool,
    query: Option<&str>,
) -> Vec<Row<'a>> {
    let flags = store.rejected_flags();
    let mut reasons: HashMap<*const Snippet, Reject> = HashMap::new();
    for (s, rejected) in store.snippets().iter().zip(flags) {
        if !rejected {
            continue;
        }
        let r = if validate_abbr(&s.abbr).is_ok() && validate_text(&s.text).is_ok() {
            Reject::Duplicate
        } else {
            Reject::Invalid
        };
        reasons.insert(s as *const Snippet, r);
    }
    let hits: Option<HashSet<*const Snippet>> = query.map(|q| {
        store
            .search(q)
            .into_iter()
            .map(|s| s as *const Snippet)
            .collect()
    });
    store
        .sorted(key, desc)
        .into_iter()
        .filter(|s| {
            hits.as_ref()
                .is_none_or(|h| h.contains(&(*s as *const Snippet)))
        })
        .map(|s| Row {
            snippet: s,
            reject: reasons.get(&(s as *const Snippet)).copied(),
        })
        .collect()
}

fn reject_label(r: Reject) -> String {
    match r {
        Reject::Invalid => t!("snippet_list_mark_invalid").to_string(),
        Reject::Duplicate => t!("snippet_list_mark_duplicate").to_string(),
    }
}

// =============================================================================
// list
// =============================================================================

fn cmd_list(
    env: &mut Env,
    path: &Path,
    sort: SnippetSort,
    desc: bool,
    query: Option<&str>,
    full: bool,
) -> i32 {
    let store = SnippetStore::load_from_path(path);
    if refuse_unreadable(env, &store, path) {
        return 1;
    }
    if store.is_empty() {
        let _ = writeln!(env.out, "{}", t!("snippet_list_empty"));
        let _ = writeln!(
            env.out,
            "({}: {})",
            t!("snippet_path_label"),
            path.display()
        );
        return 0;
    }
    let rows = select_rows(&store, sort.key(), desc, query);
    if rows.is_empty() {
        let _ = writeln!(env.out, "{}", t!("snippet_list_no_match"));
        return 0;
    }
    if full {
        for row in &rows {
            print_full_row(env, row);
        }
    } else {
        print_table(env, &rows);
    }
    let rejected = rows.iter().filter(|r| r.reject.is_some()).count();
    if rejected > 0 {
        let _ = writeln!(
            env.err,
            "{}",
            t!("snippet_list_rejected_warn", count = rejected.to_string())
        );
    }
    0
}

fn print_table(env: &mut Env, rows: &[Row]) {
    let abbrs: Vec<String> = rows.iter().map(|r| sanitize(&r.snippet.abbr, false)).collect();
    let col = abbrs
        .iter()
        .map(|a| str_width(a))
        .max()
        .unwrap_or(0)
        .min(ABBR_COL_MAX);
    for (row, abbr) in rows.iter().zip(&abbrs) {
        let cell = preview_cell(&row.snippet.text, TEXT_COL_MAX, |n| {
            t!("snippet_list_lines_suffix", n = n.to_string()).to_string()
        });
        let mut line = format!("{}  {}", pad_to(abbr, col), cell);
        if let Some(r) = row.reject {
            line.push_str("  ");
            line.push_str(&reject_label(r));
        }
        let _ = writeln!(env.out, "{line}");
    }
}

fn print_full_row(env: &mut Env, row: &Row) {
    let mut head = sanitize(&row.snippet.abbr, false);
    if let Some(r) = row.reject {
        head.push_str("  ");
        head.push_str(&reject_label(r));
    }
    let _ = writeln!(env.out, "{head}");
    for line in row.snippet.text.lines() {
        let _ = writeln!(env.out, "    {}", sanitize(line, true));
    }
}

// =============================================================================
// add / remove / edit
// =============================================================================

fn cmd_add(env: &mut Env, path: &Path, abbr: &str, text: Option<String>, force: bool) -> i32 {
    // 입력을 기다리기 전에 약어부터 거른다.
    if let Err(e) = validate_abbr(abbr) {
        error_line(env, &snippet_error_text(&e));
        return 1;
    }
    let store = SnippetStore::load_from_path(path);
    if refuse_unreadable(env, &store, path) {
        return 1;
    }
    if store.get(abbr).is_some() && !force {
        error_line(env, &t!("snippet_add_exists", abbr = sanitize(abbr, false)));
        return 1;
    }
    let text = match text {
        Some(t) if t != "-" => t,
        _ => match read_text_from_stdin(env) {
            Ok(t) => t,
            Err(msg) => {
                error_line(env, &msg);
                return 1;
            }
        },
    };
    // 입력을 기다리는 사이 설정 앱·등록 창이 파일을 바꿨을 수 있다 — 다시 읽고 다시 따진다.
    let mut store = SnippetStore::load_from_path(path);
    if refuse_unreadable(env, &store, path) {
        return 1;
    }
    let exists = store.get(abbr).is_some();
    if exists && !force {
        error_line(env, &t!("snippet_add_exists", abbr = sanitize(abbr, false)));
        return 1;
    }
    let result = if exists {
        store.edit(abbr, None, Some(&text))
    } else {
        store.add(abbr, &text)
    };
    if let Err(e) = result {
        error_line(env, &snippet_error_text(&e));
        return 1;
    }
    if !save(env, &mut store, path) {
        return 1;
    }
    let key = if exists {
        "snippet_add_overwritten"
    } else {
        "snippet_added"
    };
    let _ = writeln!(env.out, "{}", t!(key, abbr = sanitize(abbr, false)));
    0
}

fn cmd_remove(env: &mut Env, path: &Path, abbrs: Vec<String>, yes: bool) -> i32 {
    let mut store = SnippetStore::load_from_path(path);
    if refuse_unreadable(env, &store, path) {
        return 1;
    }
    // 같은 약어를 두 번 적어도 한 번만 지운다.
    let mut seen = HashSet::new();
    let abbrs: Vec<String> = abbrs.into_iter().filter(|a| seen.insert(a.clone())).collect();
    if !yes {
        if !env.stdin_tty {
            error_line(env, &t!("snippet_remove_needs_yes"));
            return 1;
        }
        if !(env.confirm)(&abbrs) {
            let _ = writeln!(env.out, "{}", t!("snippet_canceled"));
            return 1;
        }
        // 확인을 기다리는 사이 바뀐 파일을 덮어쓰지 않게 다시 읽는다.
        store = SnippetStore::load_from_path(path);
        if refuse_unreadable(env, &store, path) {
            return 1;
        }
    }
    let mut changed = false;
    let mut all_ok = true;
    for abbr in &abbrs {
        let shown = sanitize(abbr, false);
        match store.remove(abbr) {
            Ok(()) => {
                let _ = writeln!(env.out, "{}", t!("snippet_removed", abbr = shown));
                changed = true;
            }
            Err(_) => {
                let _ = writeln!(env.out, "{}", t!("snippet_not_found", abbr = shown));
                all_ok = false;
            }
        }
    }
    if changed && !save(env, &mut store, path) {
        return 1;
    }
    if all_ok {
        0
    } else {
        1
    }
}

fn cmd_edit(
    env: &mut Env,
    path: &Path,
    abbr: &str,
    new_abbr: Option<&str>,
    text: Option<String>,
    text_stdin: bool,
) -> i32 {
    let store = SnippetStore::load_from_path(path);
    if refuse_unreadable(env, &store, path) {
        return 1;
    }
    if store.get(abbr).is_none() {
        error_line(env, &t!("snippet_not_found", abbr = sanitize(abbr, false)));
        return 1;
    }
    let text = if text_stdin {
        match read_text_from_stdin(env) {
            Ok(t) => Some(t),
            Err(msg) => {
                error_line(env, &msg);
                return 1;
            }
        }
    } else {
        text
    };
    // 입력을 기다리는 사이 바뀐 파일을 덮어쓰지 않게 다시 읽는다.
    let mut store = SnippetStore::load_from_path(path);
    if refuse_unreadable(env, &store, path) {
        return 1;
    }
    if store.get(abbr).is_none() {
        error_line(env, &t!("snippet_not_found", abbr = sanitize(abbr, false)));
        return 1;
    }
    if let Err(e) = store.edit(abbr, new_abbr, text.as_deref()) {
        error_line(env, &snippet_error_text(&e));
        return 1;
    }
    if !save(env, &mut store, path) {
        return 1;
    }
    let shown = sanitize(new_abbr.unwrap_or(abbr), false);
    let _ = writeln!(env.out, "{}", t!("snippet_edited", abbr = shown));
    0
}

// =============================================================================
// import / export
// =============================================================================

fn cmd_import(env: &mut Env, path: &Path, file: &str, overwrite: bool) -> i32 {
    let store = SnippetStore::load_from_path(path);
    if refuse_unreadable(env, &store, path) {
        return 1;
    }
    let bytes = if file == "-" {
        read_limited(env.stdin, MAX_IMPORT_BYTES)
    } else {
        std::fs::File::open(file).and_then(|mut f| read_limited(&mut f, MAX_IMPORT_BYTES))
    };
    let bytes = match bytes {
        Ok(Some(b)) => b,
        Ok(None) => {
            error_line(env, &t!("snippet_import_too_large"));
            return 1;
        }
        Err(e) => {
            error_line(
                env,
                &t!(
                    "snippet_import_read_failed",
                    file = file.to_string(),
                    error = e.to_string()
                ),
            );
            return 1;
        }
    };
    let Ok(input) = String::from_utf8(bytes) else {
        error_line(env, &t!("snippet_not_utf8"));
        return 1;
    };
    // 입력을 읽는 사이(표준 입력) 바뀐 파일을 덮어쓰지 않게 다시 읽는다.
    let mut store = SnippetStore::load_from_path(path);
    if refuse_unreadable(env, &store, path) {
        return 1;
    }
    let (entries, line_errors) = parse_tsv(&input);
    // 줄 번호와 사유만 보인다. 줄 내용(약어·본문)은 출력하지 않는다.
    for e in &line_errors {
        let _ = writeln!(
            env.err,
            "{}",
            t!(
                "snippet_import_line_error",
                line = e.line.to_string(),
                reason = tsv_error_text(&e.error)
            )
        );
    }
    let report = store.import(&entries, overwrite);
    if (report.added > 0 || report.updated > 0) && !save(env, &mut store, path) {
        return 1;
    }
    let rejected = report.invalid + line_errors.len();
    let _ = writeln!(
        env.out,
        "{}",
        t!(
            "snippet_import_report",
            added = report.added.to_string(),
            updated = report.updated.to_string(),
            skipped = report.skipped.to_string(),
            unchanged = report.unchanged.to_string(),
            rejected = rejected.to_string()
        )
    );
    if report.skipped > 0 && !overwrite {
        let _ = writeln!(env.out, "{}", t!("snippet_import_skipped_hint"));
    }
    if rejected > 0 {
        1
    } else {
        0
    }
}

fn cmd_export(env: &mut Env, path: &Path, file: Option<&str>) -> i32 {
    let store = SnippetStore::load_from_path(path);
    if refuse_unreadable(env, &store, path) {
        return 1;
    }
    let tsv = export_tsv(store.snippets());
    match file {
        None | Some("-") => {
            let _ = env.out.write_all(tsv.as_bytes());
            0
        }
        Some(dest) => match unim::atomic_io::atomic_write(Path::new(dest), tsv.as_bytes()) {
            Ok(()) => {
                let _ = writeln!(
                    env.out,
                    "{}",
                    t!(
                        "snippet_export_done",
                        count = store.len().to_string(),
                        file = dest.to_string()
                    )
                );
                0
            }
            Err(e) => {
                error_line(
                    env,
                    &t!(
                        "snippet_export_failed",
                        file = dest.to_string(),
                        error = e.to_string()
                    ),
                );
                1
            }
        },
    }
}

// =============================================================================
// 시험
// =============================================================================

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    static SEQ: AtomicUsize = AtomicUsize::new(0);

    /// 시험마다 따로 쓰는 임시 폴더. 지울 때 자기 폴더만 지운다.
    struct TempDir(PathBuf);

    impl TempDir {
        fn new() -> Self {
            let n = SEQ.fetch_add(1, Ordering::Relaxed);
            let dir = std::env::temp_dir().join(format!(
                "unim-cli-snippet-{}-{}",
                std::process::id(),
                n
            ));
            std::fs::create_dir_all(&dir).unwrap();
            Self(dir)
        }
        fn file(&self, name: &str) -> PathBuf {
            self.0.join(name)
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    struct Outcome {
        code: i32,
        out: String,
        err: String,
    }

    fn exec(path: &Path, cmd: SnippetCommand, stdin: &str, tty: bool, confirm_yes: bool) -> Outcome {
        let mut input = stdin.as_bytes();
        let mut out: Vec<u8> = Vec::new();
        let mut err: Vec<u8> = Vec::new();
        let mut confirm = move |_: &[String]| confirm_yes;
        let code = {
            let mut env = Env {
                path: Some(path.to_path_buf()),
                stdin: &mut input,
                stdin_tty: tty,
                out: &mut out,
                err: &mut err,
                confirm: &mut confirm,
            };
            run(cmd, &mut env)
        };
        Outcome {
            code,
            out: String::from_utf8(out).unwrap(),
            err: String::from_utf8(err).unwrap(),
        }
    }

    fn add_cmd(abbr: &str, text: Option<&str>, force: bool) -> SnippetCommand {
        SnippetCommand::Add {
            abbr: abbr.to_string(),
            text: text.map(str::to_string),
            force,
        }
    }

    fn list_cmd(full: bool) -> SnippetCommand {
        SnippetCommand::List {
            sort: SnippetSort::Abbr,
            desc: false,
            search: None,
            full,
        }
    }

    fn suffix(n: usize) -> String {
        format!("({n}L)")
    }

    // ---- 순수 도우미 ----

    #[test]
    fn display_width_counts_hangul_as_two() {
        assert_eq!(str_width("abc"), 3);
        assert_eq!(str_width("한글"), 4);
        assert_eq!(str_width("a한"), 3);
        assert_eq!(display_width('\u{1b}'), 0);
    }

    #[test]
    fn preview_cell_short_single_line_is_unchanged() {
        assert_eq!(preview_cell("안녕", 20, suffix), "안녕");
    }

    #[test]
    fn preview_cell_truncates_by_display_width() {
        // 폭 10: 말줄임표 1칸을 남기고 9칸까지만 담는다(한글 4자 = 8칸).
        let cell = preview_cell("가나다라마바사", 10, suffix);
        assert_eq!(cell, "가나다라…");
        assert!(str_width(&cell) <= 10);
        let ascii = preview_cell("abcdefghijklmnop", 8, suffix);
        assert_eq!(ascii, "abcdefg…");
    }

    #[test]
    fn preview_cell_exact_fit_is_not_truncated() {
        assert_eq!(preview_cell("abcdefgh", 8, suffix), "abcdefgh");
    }

    #[test]
    fn preview_cell_marks_multiline_with_line_count() {
        assert_eq!(preview_cell("첫 줄\n둘째\n셋째", 40, suffix), "첫 줄…(3L)");
        // 끝 줄바꿈 하나는 줄 수에 넣지 않는다.
        assert_eq!(preview_cell("한 줄\n", 40, suffix), "한 줄");
    }

    #[test]
    fn preview_cell_truncated_multiline_has_single_ellipsis() {
        let cell = preview_cell("abcdefghijklmnop\nx", 8, suffix);
        assert_eq!(cell, "abcdefg…(2L)");
    }

    #[test]
    fn preview_cell_neutralizes_control_characters() {
        let cell = preview_cell("a\u{1b}[31mb", 40, suffix);
        assert!(!cell.contains('\u{1b}'));
    }

    #[test]
    fn pad_to_pads_by_display_width() {
        assert_eq!(pad_to("한", 4), "한  ");
        assert_eq!(pad_to("abcdef", 3), "abcdef");
    }

    #[test]
    fn sanitize_replaces_controls_but_can_keep_tab() {
        assert_eq!(sanitize("a\tb\u{7}c", false), "a\u{FFFD}b\u{FFFD}c");
        assert_eq!(sanitize("a\tb", true), "a\tb");
    }

    #[test]
    fn strip_one_trailing_newline_strips_only_one() {
        assert_eq!(strip_one_trailing_newline("a\n"), "a");
        assert_eq!(strip_one_trailing_newline("a\r\n"), "a");
        assert_eq!(strip_one_trailing_newline("a\n\n"), "a\n");
        assert_eq!(strip_one_trailing_newline("a"), "a");
    }

    #[test]
    fn select_rows_sorts_searches_and_marks_rejected() {
        let dir = TempDir::new();
        let path = dir.file("snippets.toml");
        std::fs::write(
            &path,
            "version = 1\n\
             [[snippet]]\nabbr = \"mail\"\ntext = \"a@example.com\"\n\
             [[snippet]]\nabbr = \"addr\"\ntext = \"서울시\"\n\
             [[snippet]]\nabbr = \"mail\"\ntext = \"중복\"\n\
             [[snippet]]\nabbr = \"x\"\ntext = \"짧은 약어\"\n",
        )
        .unwrap();
        let store = SnippetStore::load_from_path(&path);
        let rows = select_rows(&store, SortKey::Abbr, false, None);
        let abbrs: Vec<&str> = rows.iter().map(|r| r.snippet.abbr.as_str()).collect();
        assert_eq!(abbrs, ["addr", "mail", "mail", "x"]);
        let marks: Vec<Option<Reject>> = rows.iter().map(|r| r.reject).collect();
        assert_eq!(
            marks,
            [None, None, Some(Reject::Duplicate), Some(Reject::Invalid)]
        );
        let desc = select_rows(&store, SortKey::Abbr, true, None);
        assert_eq!(desc[0].snippet.abbr, "x");
        let hit = select_rows(&store, SortKey::Abbr, false, Some("서울"));
        assert_eq!(hit.len(), 1);
        assert_eq!(hit[0].snippet.abbr, "addr");
        assert!(select_rows(&store, SortKey::Abbr, false, Some("없는말")).is_empty());
    }

    // ---- 명령 흐름 ----

    #[test]
    fn add_list_remove_roundtrip() {
        let dir = TempDir::new();
        let p = dir.file("snippets.toml");
        let r = exec(&p, add_cmd("mail", Some("me@example.com"), false), "", false, false);
        assert_eq!(r.code, 0, "{}", r.err);
        let r = exec(&p, list_cmd(false), "", false, false);
        assert_eq!(r.code, 0);
        assert!(r.out.contains("mail") && r.out.contains("me@example.com"), "{}", r.out);
        let r = exec(
            &p,
            SnippetCommand::Remove {
                abbrs: vec!["mail".into()],
                yes: true,
            },
            "",
            false,
            false,
        );
        assert_eq!(r.code, 0, "{}", r.err);
        let r = exec(&p, list_cmd(false), "", false, false);
        assert!(!r.out.contains("me@example.com"));
        assert!(SnippetStore::load_from_path(&p).is_empty());
    }

    #[test]
    fn add_validates_abbr_before_reading_stdin() {
        let dir = TempDir::new();
        let p = dir.file("snippets.toml");
        let r = exec(&p, add_cmd("a.b", Some("x"), false), "", false, false);
        assert_eq!(r.code, 1);
        assert!(!p.exists());
        let r = exec(&p, add_cmd("a", Some("x"), false), "", false, false);
        assert_eq!(r.code, 1);
    }

    #[test]
    fn add_reads_multiline_text_from_stdin() {
        let dir = TempDir::new();
        let p = dir.file("snippets.toml");
        let r = exec(&p, add_cmd("sig", None, false), "첫 줄\n둘째 줄\n", false, false);
        assert_eq!(r.code, 0, "{}", r.err);
        let store = SnippetStore::load_from_path(&p);
        assert_eq!(store.get("sig").unwrap().text, "첫 줄\n둘째 줄");
        // `-` 도 표준 입력.
        let r = exec(&p, add_cmd("sig2", Some("-"), false), "x\r\ny\r\n", false, false);
        assert_eq!(r.code, 0, "{}", r.err);
        assert_eq!(
            SnippetStore::load_from_path(&p).get("sig2").unwrap().text,
            "x\r\ny"
        );
    }

    #[test]
    fn add_empty_stdin_is_rejected() {
        let dir = TempDir::new();
        let p = dir.file("snippets.toml");
        let r = exec(&p, add_cmd("sig", None, false), "", false, false);
        assert_eq!(r.code, 1);
        assert!(SnippetStore::load_from_path(&p).is_empty());
    }

    #[test]
    fn add_duplicate_needs_force() {
        let dir = TempDir::new();
        let p = dir.file("snippets.toml");
        assert_eq!(exec(&p, add_cmd("mail", Some("one"), false), "", false, false).code, 0);
        let r = exec(&p, add_cmd("mail", Some("two"), false), "", false, false);
        assert_eq!(r.code, 1);
        assert_eq!(SnippetStore::load_from_path(&p).get("mail").unwrap().text, "one");
        let r = exec(&p, add_cmd("mail", Some("two"), true), "", false, false);
        assert_eq!(r.code, 0, "{}", r.err);
        assert_eq!(SnippetStore::load_from_path(&p).get("mail").unwrap().text, "two");
    }

    #[test]
    fn remove_requires_yes_without_terminal() {
        let dir = TempDir::new();
        let p = dir.file("snippets.toml");
        exec(&p, add_cmd("mail", Some("one"), false), "", false, false);
        let cmd = || SnippetCommand::Remove {
            abbrs: vec!["mail".into()],
            yes: false,
        };
        let r = exec(&p, cmd(), "", false, true);
        assert_eq!(r.code, 1);
        assert!(SnippetStore::load_from_path(&p).get("mail").is_some());
        // 터미널이면 확인 결과를 따른다.
        let r = exec(&p, cmd(), "", true, false);
        assert_eq!(r.code, 1);
        assert!(SnippetStore::load_from_path(&p).get("mail").is_some());
        let r = exec(&p, cmd(), "", true, true);
        assert_eq!(r.code, 0, "{}", r.err);
        assert!(SnippetStore::load_from_path(&p).get("mail").is_none());
    }

    #[test]
    fn remove_unknown_abbr_fails_but_keeps_others_removed() {
        let dir = TempDir::new();
        let p = dir.file("snippets.toml");
        exec(&p, add_cmd("mail", Some("one"), false), "", false, false);
        let r = exec(
            &p,
            SnippetCommand::Remove {
                abbrs: vec!["mail".into(), "nope".into(), "mail".into()],
                yes: true,
            },
            "",
            false,
            false,
        );
        assert_eq!(r.code, 1);
        assert!(SnippetStore::load_from_path(&p).is_empty());
    }

    #[test]
    fn edit_changes_abbr_and_text() {
        let dir = TempDir::new();
        let p = dir.file("snippets.toml");
        exec(&p, add_cmd("mail", Some("one"), false), "", false, false);
        let r = exec(
            &p,
            SnippetCommand::Edit {
                abbr: "mail".into(),
                new_abbr: Some("email".into()),
                text: Some("two".into()),
                text_stdin: false,
            },
            "",
            false,
            false,
        );
        assert_eq!(r.code, 0, "{}", r.err);
        let store = SnippetStore::load_from_path(&p);
        assert!(store.get("mail").is_none());
        assert_eq!(store.get("email").unwrap().text, "two");
        let r = exec(
            &p,
            SnippetCommand::Edit {
                abbr: "email".into(),
                new_abbr: None,
                text: None,
                text_stdin: true,
            },
            "a\nb\n",
            false,
            false,
        );
        assert_eq!(r.code, 0, "{}", r.err);
        assert_eq!(SnippetStore::load_from_path(&p).get("email").unwrap().text, "a\nb");
    }

    #[test]
    fn edit_missing_or_conflicting_abbr_fails() {
        let dir = TempDir::new();
        let p = dir.file("snippets.toml");
        exec(&p, add_cmd("mail", Some("one"), false), "", false, false);
        exec(&p, add_cmd("addr", Some("two"), false), "", false, false);
        let edit = |abbr: &str, new: Option<&str>| SnippetCommand::Edit {
            abbr: abbr.into(),
            new_abbr: new.map(str::to_string),
            text: None,
            text_stdin: false,
        };
        assert_eq!(exec(&p, edit("none", Some("zzzz")), "", false, false).code, 1);
        assert_eq!(exec(&p, edit("mail", Some("addr")), "", false, false).code, 1);
        assert_eq!(exec(&p, edit("mail", Some("a.b")), "", false, false).code, 1);
        assert!(SnippetStore::load_from_path(&p).get("mail").is_some());
    }

    #[test]
    fn import_reports_counts_and_line_errors_without_content() {
        let dir = TempDir::new();
        let p = dir.file("snippets.toml");
        exec(&p, add_cmd("mail", Some("old"), false), "", false, false);
        let tsv_path = dir.file("in.tsv");
        std::fs::write(
            &tsv_path,
            "# 주석\nsig\t첫\\n둘\nmail\tnew\nSECRETNOTAB\nx\t짧음\n",
        )
        .unwrap();
        let cmd = |overwrite| SnippetCommand::Import {
            file: tsv_path.display().to_string(),
            overwrite,
        };
        let r = exec(&p, cmd(false), "", false, false);
        // 줄 오류가 있어 종료 코드는 1, 나머지는 반영한다.
        assert_eq!(r.code, 1);
        assert!(r.err.contains('4') && r.err.contains('5'), "{}", r.err);
        assert!(!r.err.contains("SECRETNOTAB"), "{}", r.err);
        let store = SnippetStore::load_from_path(&p);
        assert_eq!(store.get("sig").unwrap().text, "첫\n둘");
        assert_eq!(store.get("mail").unwrap().text, "old");
        let r = exec(&p, cmd(true), "", false, false);
        assert_eq!(r.code, 1);
        assert_eq!(SnippetStore::load_from_path(&p).get("mail").unwrap().text, "new");
    }

    #[test]
    fn import_clean_file_exits_zero_and_reads_stdin() {
        let dir = TempDir::new();
        let p = dir.file("snippets.toml");
        let r = exec(
            &p,
            SnippetCommand::Import {
                file: "-".into(),
                overwrite: false,
            },
            "mail\tme@example.com\n",
            false,
            false,
        );
        assert_eq!(r.code, 0, "{}", r.err);
        assert_eq!(
            SnippetStore::load_from_path(&p).get("mail").unwrap().text,
            "me@example.com"
        );
    }

    #[test]
    fn import_missing_file_fails() {
        let dir = TempDir::new();
        let p = dir.file("snippets.toml");
        let r = exec(
            &p,
            SnippetCommand::Import {
                file: dir.file("none.tsv").display().to_string(),
                overwrite: false,
            },
            "",
            false,
            false,
        );
        assert_eq!(r.code, 1);
        assert!(!p.exists());
    }

    #[test]
    fn export_roundtrips_through_import() {
        let dir = TempDir::new();
        let p = dir.file("snippets.toml");
        exec(&p, add_cmd("sig", None, false), "a\tb\nc\\d\n", false, false);
        let r = exec(&p, SnippetCommand::Export { file: None }, "", false, false);
        assert_eq!(r.code, 0);
        assert_eq!(r.out, "sig\ta\\tb\\nc\\\\d\n");
        let out_file = dir.file("out.tsv");
        let r = exec(
            &p,
            SnippetCommand::Export {
                file: Some(out_file.display().to_string()),
            },
            "",
            false,
            false,
        );
        assert_eq!(r.code, 0, "{}", r.err);
        let other = dir.file("other.toml");
        let r = exec(
            &other,
            SnippetCommand::Import {
                file: out_file.display().to_string(),
                overwrite: false,
            },
            "",
            false,
            false,
        );
        assert_eq!(r.code, 0, "{}", r.err);
        assert_eq!(
            SnippetStore::load_from_path(&other).get("sig").unwrap().text,
            "a\tb\nc\\d"
        );
    }

    #[test]
    fn path_prints_the_injected_path() {
        let dir = TempDir::new();
        let p = dir.file("snippets.toml");
        let r = exec(&p, SnippetCommand::Path, "", false, false);
        assert_eq!(r.out.trim(), p.display().to_string());
    }

    #[test]
    fn unreadable_file_refuses_every_command_and_stays_untouched() {
        let dir = TempDir::new();
        let p = dir.file("snippets.toml");
        let broken = "version = 1\n[[snippet]\nabbr = \"mail\"";
        std::fs::write(&p, broken).unwrap();
        let cmds = [
            list_cmd(false),
            add_cmd("mail", Some("x"), false),
            SnippetCommand::Remove {
                abbrs: vec!["mail".into()],
                yes: true,
            },
            SnippetCommand::Edit {
                abbr: "mail".into(),
                new_abbr: None,
                text: Some("y".into()),
                text_stdin: false,
            },
            SnippetCommand::Import {
                file: "-".into(),
                overwrite: true,
            },
            SnippetCommand::Export { file: None },
        ];
        for cmd in cmds {
            let r = exec(&p, cmd, "mail\tz\n", false, true);
            assert_eq!(r.code, 1, "{}", r.out);
            assert!(r.err.contains(&p.display().to_string()), "{}", r.err);
        }
        assert_eq!(std::fs::read_to_string(&p).unwrap(), broken);
    }

    #[test]
    fn list_empty_and_no_match_exit_zero() {
        let dir = TempDir::new();
        let p = dir.file("snippets.toml");
        assert_eq!(exec(&p, list_cmd(false), "", false, false).code, 0);
        exec(&p, add_cmd("mail", Some("one"), false), "", false, false);
        let r = exec(
            &p,
            SnippetCommand::List {
                sort: SnippetSort::Updated,
                desc: true,
                search: Some("없음".into()),
                full: false,
            },
            "",
            false,
            false,
        );
        assert_eq!(r.code, 0);
        assert!(!r.out.contains("mail"));
    }

    #[test]
    fn list_full_prints_every_line_indented() {
        let dir = TempDir::new();
        let p = dir.file("snippets.toml");
        exec(&p, add_cmd("sig", None, false), "첫째\n둘째\n", false, false);
        let r = exec(&p, list_cmd(true), "", false, false);
        assert!(r.out.contains("sig\n    첫째\n    둘째\n"), "{:?}", r.out);
        let r = exec(&p, list_cmd(false), "", false, false);
        assert!(r.out.contains("첫째…"), "{:?}", r.out);
        assert!(!r.out.contains("둘째"), "{:?}", r.out);
    }

    #[test]
    fn list_marks_rejected_entries_and_warns() {
        let dir = TempDir::new();
        let p = dir.file("snippets.toml");
        std::fs::write(
            &p,
            "version = 1\n[[snippet]]\nabbr = \"mail\"\ntext = \"a\"\n[[snippet]]\nabbr = \"mail\"\ntext = \"b\"\n",
        )
        .unwrap();
        let r = exec(&p, list_cmd(false), "", false, false);
        assert_eq!(r.code, 0);
        let lines: Vec<&str> = r.out.lines().collect();
        assert_eq!(lines.len(), 2);
        assert!(!lines[0].contains(&reject_label(Reject::Duplicate)));
        assert!(lines[1].contains(&reject_label(Reject::Duplicate)));
        assert!(!r.err.is_empty());
    }
}
