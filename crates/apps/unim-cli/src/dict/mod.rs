//! `dict` — 사용자가 고치는 단어 목록 세 가지.

pub mod blacklist;
pub mod hanja;
pub mod words;

use crate::output::{CliError, CliResult, Reply};
use crate::prompt::Prompt;
use crate::store::{self, Change, Store};
use rust_i18n::t;
use serde_json::json;
use std::io;
use std::path::{Path, PathBuf};
use unim::atomic_io::resolve_write_target;

/// `clear` 에 필요한 것.
struct Clear<S> {
    count: fn(&S) -> usize,
    empty: fn(&mut S),
    /// 깨진 파일을 이름을 바꿔 치워 둔다.
    set_aside: fn(&Path) -> io::Result<PathBuf>,
}

/// 목록을 비운다. 읽을 수 없는 파일은 지우지 않고 치워 두어 새로 시작할 수 있게 한다.
fn clear<S: Store>(ops: &Clear<S>, yes: bool, prompt: Prompt) -> CliResult {
    let path = store::path::<S>()?;
    let current = match S::load(&path) {
        Err(e) if e.code == "unreadable_file" => {
            prompt.confirm(yes, &t!("clear_broken_confirm", path = path.display()), &[])?;
            // 묻는 사이 다른 프로세스가 되살린 파일은 치우지 않는다.
            let kept = store::locked(&path, || match S::load(&path) {
                Err(e) if e.code == "unreadable_file" => (ops.set_aside)(&resolve_write_target(&path)).map_err(|e| store::save_error(&e, &path)),
                Err(e) => Err(e),
                Ok(_) => Err(CliError::new("busy", t!("error_busy", path = path.display()))),
            })?;
            return Ok(Reply::new(t!("backup_kept", path = kept.display()), json!({ "removed": 0, "backup": kept })));
        }
        other => other?,
    };
    let count = (ops.count)(&current);
    if count > 0 {
        prompt.confirm(yes, &t!("clear_confirm", count = count), &[])?;
    }
    let removed = store::update_at(&path, |s: &mut S| {
        let n = (ops.count)(s);
        if n == 0 {
            return Ok(Change::Keep(0));
        }
        (ops.empty)(s);
        Ok(Change::Save(n))
    })?;
    let text = if removed == 0 { t!("list_empty") } else { t!("cleared", count = removed) };
    Ok(Reply::new(text, json!({ "removed": removed })))
}

/// 빈 목록을 볼 때의 글.
fn empty_text(path: &Path) -> String {
    format!("{}\n({}: {})", t!("list_empty"), t!("path_label"), path.display())
}
