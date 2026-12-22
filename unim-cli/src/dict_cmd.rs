//! 오타 교정 사전·차단 목록 명령

use dialoguer::{theme::ColorfulTheme, Confirm};
use rust_i18n::t;
use std::io;
use std::process;
use unim::typefix_blacklist::Blacklist;
use unim::typefix_userdict::UserDictionary;
use super::args::BlacklistCommand;

/// 여러 개(2개 이상) 제거 시 확인 게이트 결과.
pub(super) enum MultiRemoveGate {
    /// 1개 제거(확인 불필요) 또는 확인 통과 — 진행.
    Proceed,
    /// 사용자가 확인 프롬프트에서 y/Y 이외 응답 — 아무것도 지우지 않고 중단.
    Cancelled,
    /// stdin 이 TTY 가 아니고 -y 도 없어 프롬프트를 낼 수 없음 — 에러로 중단.
    NeedsYes,
}

/// 2개 이상 대상을 제거하기 전 확인을 받는다. `--yes` 가 있으면 즉시 통과.
/// 대상이 1개면 애초에 호출부에서 확인 없이 진행하도록 `Proceed`.
/// stdin 이 TTY 가 아니면(파이프 등) 조용히 삭제되는 사고를 막기 위해
/// 프롬프트 대신 에러로 중단한다.
pub(super) fn confirm_multi_removal(targets: &[impl std::fmt::Display], yes: bool) -> MultiRemoveGate {
    use std::io::IsTerminal;

    if targets.len() < 2 || yes {
        return MultiRemoveGate::Proceed;
    }
    if !io::stdin().is_terminal() {
        return MultiRemoveGate::NeedsYes;
    }
    println!("{}", t!("dict_multi_remove_list_title"));
    for target in targets {
        println!("  - {target}");
    }
    let theme = ColorfulTheme::default();
    let ok = Confirm::with_theme(&theme)
        .with_prompt(t!("dict_multi_remove_confirm").to_string())
        .default(false)
        .interact()
        .unwrap_or(false);
    if ok {
        MultiRemoveGate::Proceed
    } else {
        println!("{}", t!("exit_canceled"));
        MultiRemoveGate::Cancelled
    }
}

/// 읽을 수 없는(깨진·더 새 버전) 단어 목록 파일 안내. 저장은 코어가 막으므로 파일은 그대로다.
fn dict_file_unreadable_notice(path: Option<std::path::PathBuf>) {
    let p = path.map(|p| p.display().to_string()).unwrap_or_default();
    eprintln!("{}: {}", t!("error_label"), t!("dict_file_unreadable", path = p));
}

/// 깨진 파일을 확인 후 `.broken-날짜` 로 보관하고 빈 목록으로 시작한다(`dict hanja clear` 와 같은 방식).
fn dict_file_quarantine(path: Option<std::path::PathBuf>) -> Result<(), String> {
    let Some(path) = path else {
        return Err(t!("error_path_not_found").to_string());
    };
    let ok = Confirm::with_theme(&ColorfulTheme::default())
        .with_prompt(t!("dict_file_broken_confirm").to_string())
        .default(false)
        .interact()
        .unwrap_or(false);
    if !ok {
        println!("{}", t!("exit_canceled"));
        return Ok(());
    }
    let kept = unim::atomic_io::quarantine(&path)
        .map_err(|e| t!("error_save_failed", error = e.to_string()).to_string())?;
    println!(
        "{}",
        t!("dict_file_quarantined", path = kept.display().to_string())
    );
    Ok(())
}

// ============================================================================
// User Dictionary 서브커맨드 (PR #6)
// ============================================================================

pub(super) fn user_dict_list() {
    let ud = UserDictionary::load_from_default_path();
    if ud.is_unreadable() {
        dict_file_unreadable_notice(UserDictionary::default_path());
        process::exit(1);
    }
    if ud.is_empty() {
        println!("{}", t!("user_dict_empty"));
        if let Some(path) = UserDictionary::default_path() {
            println!("({}: {})", t!("user_dict_path_label"), path.display());
        }
        return;
    }
    println!("{} ({}):", t!("user_dict_list_title"), ud.len());
    println!("{}", "-".repeat(60));
    for (i, e) in ud.reverse_words.iter().enumerate() {
        let note = e.note.as_deref().unwrap_or("");
        if note.is_empty() {
            println!("  {:>3}. {}", i + 1, e.word);
        } else {
            println!("  {:>3}. {:<16}  — {}", i + 1, e.word, note);
        }
    }
}

/// 여러 단어를 한 번에 추가. 단어별로 한 줄씩 결과를 출력하고, 저장은
/// 하나라도 성공했을 때 한 번만 수행한다. 반환값은 전부 성공했는지 여부
/// (하나라도 실패 — 형식 오류·중복 — 하면 false, 호출부는 이때 비영 종료).
pub(super) fn user_dict_add_many(words: &[String], note: Option<&str>) -> bool {
    let mut ud = UserDictionary::load_from_default_path();
    if ud.is_unreadable() {
        dict_file_unreadable_notice(UserDictionary::default_path());
        return false;
    }
    let mut changed = false;
    let mut all_ok = true;
    for word in words {
        let trimmed = word.trim();
        let is_valid = !trimmed.is_empty() && trimmed.chars().all(|c| c.is_ascii_alphabetic());
        if !is_valid {
            println!("{}", t!("user_dict_add_invalid", word = word.clone()));
            all_ok = false;
            continue;
        }
        if ud.contains_reverse(&trimmed.to_lowercase()) {
            println!("{}", t!("user_dict_add_duplicate", word = word.clone()));
            all_ok = false;
            continue;
        }
        ud.add(word, note.map(String::from));
        println!("{}", t!("user_dict_added", word = word.clone()));
        changed = true;
    }
    if changed
        && let Err(e) = ud.save_to_default_path() {
            eprintln!(
                "{}: {}",
                t!("error_label"),
                t!("error_save_failed", error = e.to_string())
            );
            return false;
        }
    all_ok
}

/// 여러 단어를 한 번에 제거. 단어별로 한 줄씩 결과를 출력하고, 저장은
/// 하나라도 성공했을 때 한 번만 수행한다. 반환값은 전부 성공했는지 여부.
pub(super) fn user_dict_remove_many(words: &[String]) -> bool {
    let mut ud = UserDictionary::load_from_default_path();
    if ud.is_unreadable() {
        dict_file_unreadable_notice(UserDictionary::default_path());
        return false;
    }
    let mut changed = false;
    let mut all_ok = true;
    for word in words {
        if ud.remove_by_word(word) {
            println!("{}", t!("user_dict_removed", word = word.clone()));
            changed = true;
        } else {
            println!("{}", t!("user_dict_not_found", word = word.clone()));
            all_ok = false;
        }
    }
    if changed
        && let Err(e) = ud.save_to_default_path() {
            eprintln!(
                "{}: {}",
                t!("error_label"),
                t!("error_save_failed", error = e.to_string())
            );
            return false;
        }
    all_ok
}

pub(super) fn user_dict_clear() -> Result<(), String> {
    let mut ud = UserDictionary::load_from_default_path();
    if ud.is_unreadable() {
        return dict_file_quarantine(UserDictionary::default_path());
    }
    if ud.is_empty() {
        println!("{}", t!("user_dict_empty"));
        return Ok(());
    }
    let count = ud.len();
    let theme = ColorfulTheme::default();
    let ok = Confirm::with_theme(&theme)
        .with_prompt(t!("user_dict_clear_confirm", count = count.to_string()).to_string())
        .default(false)
        .interact()
        .unwrap_or(false);
    if !ok {
        println!("{}", t!("exit_canceled"));
        return Ok(());
    }
    ud.clear();
    ud.save_to_default_path()
        .map_err(|e| t!("error_save_failed", error = e.to_string()).to_string())?;
    println!("{}", t!("user_dict_cleared", count = count.to_string()));
    Ok(())
}

pub(super) fn user_dict_path() {
    if let Some(path) = UserDictionary::default_path() {
        println!("{}", path.display());
    } else {
        eprintln!("{}", t!("error_path_not_found"));
    }
}

// ============================================================================
// Blacklist 서브커맨드 (AutoTypeFix 학습형 오탐 억제 목록)
// ============================================================================

pub(super) fn handle_blacklist(action: BlacklistCommand) {
    match action {
        BlacklistCommand::List => blacklist_list(),
        BlacklistCommand::Remove { indices, yes } => {
            let labels: Vec<String> = indices.iter().map(|i| format!("#{i}")).collect();
            match confirm_multi_removal(&labels, yes) {
                MultiRemoveGate::Proceed => {
                    if !blacklist_remove_many(&indices) {
                        process::exit(1);
                    }
                }
                MultiRemoveGate::Cancelled => process::exit(1),
                MultiRemoveGate::NeedsYes => {
                    eprintln!(
                        "{}: {}",
                        t!("error_label"),
                        t!("dict_multi_remove_needs_yes")
                    );
                    process::exit(1);
                }
            }
        }
        BlacklistCommand::Clear => {
            if let Err(e) = blacklist_clear() {
                eprintln!("{}: {}", t!("error_label"), e);
                process::exit(1);
            }
        }
        BlacklistCommand::Path => blacklist_path(),
    }
}

fn blacklist_list() {
    let bl = Blacklist::load_from_default_path();
    if bl.is_unreadable() {
        dict_file_unreadable_notice(Blacklist::default_path());
        process::exit(1);
    }
    if bl.entries.is_empty() {
        println!("{}", t!("blacklist_empty"));
        if let Some(path) = Blacklist::default_path() {
            println!("({}: {})", t!("blacklist_path_label"), path.display());
        }
        return;
    }
    println!("{} ({}):", t!("blacklist_list_title"), bl.entries.len());
    println!("{}", "-".repeat(80));
    for (i, e) in bl.entries.iter().enumerate() {
        println!(
            "  {:>3}. [{:?}] [{:?}] {} | {} / {} | hits:{}",
            i + 1,
            e.status,
            e.direction,
            e.ascii,
            e.korean_layout,
            e.english_layout,
            e.hit_count
        );
    }
}

/// 여러 1-based 인덱스를 한 번에 제거. 인덱스별로 한 줄씩 결과를 출력하고,
/// 저장은 하나라도 성공했을 때 한 번만 수행한다. 같은 배치 안의 인덱스는
/// 삭제로 인한 뒤 인덱스 밀림을 피하기 위해 내부적으로 내림차순 처리한다.
/// 반환값은 전부 성공했는지 여부.
fn blacklist_remove_many(indices: &[usize]) -> bool {
    let mut bl = Blacklist::load_from_default_path();
    if bl.is_unreadable() {
        dict_file_unreadable_notice(Blacklist::default_path());
        return false;
    }
    let original_len = bl.entries.len();
    let mut all_ok = true;
    let mut to_remove: Vec<usize> = Vec::new();
    for &index in indices {
        if index == 0 {
            println!(
                "{}: {}",
                t!("error_label"),
                t!("blacklist_index_one_based", index = index.to_string())
            );
            all_ok = false;
            continue;
        }
        let idx0 = index - 1;
        if idx0 >= original_len {
            println!(
                "{}",
                t!(
                    "blacklist_index_out_of_range",
                    index = index.to_string(),
                    max = original_len.to_string()
                )
            );
            all_ok = false;
            continue;
        }
        if to_remove.contains(&idx0) {
            // 같은 배치에서 중복 요청된 인덱스 — 이미 처리 예정이므로 건너뜀.
            continue;
        }
        to_remove.push(idx0);
        println!("{}", t!("blacklist_removed", index = index.to_string()));
    }
    let changed = !to_remove.is_empty();
    if changed {
        to_remove.sort_unstable_by(|a, b| b.cmp(a));
        for idx0 in to_remove {
            bl.remove(idx0);
        }
        if let Err(e) = bl.save_to_default_path() {
            eprintln!(
                "{}: {}",
                t!("error_label"),
                t!("error_save_failed", error = e.to_string())
            );
            return false;
        }
    }
    all_ok
}

fn blacklist_clear() -> Result<(), String> {
    let mut bl = Blacklist::load_from_default_path();
    if bl.is_unreadable() {
        return dict_file_quarantine(Blacklist::default_path());
    }
    if bl.entries.is_empty() {
        println!("{}", t!("blacklist_empty"));
        return Ok(());
    }
    let count = bl.entries.len();
    let theme = ColorfulTheme::default();
    let ok = Confirm::with_theme(&theme)
        .with_prompt(t!("blacklist_clear_confirm", count = count.to_string()).to_string())
        .default(false)
        .interact()
        .unwrap_or(false);
    if !ok {
        println!("{}", t!("exit_canceled"));
        return Ok(());
    }
    bl.entries.clear();
    bl.save_to_default_path()
        .map_err(|e| t!("error_save_failed", error = e.to_string()).to_string())?;
    println!("{}", t!("blacklist_cleared", count = count.to_string()));
    Ok(())
}

fn blacklist_path() {
    if let Some(path) = Blacklist::default_path() {
        println!("{}", path.display());
    } else {
        eprintln!("{}", t!("error_path_not_found"));
    }
}
