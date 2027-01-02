//! 상용구 설정 페이지와 등록 창(`--snippet-add`).
//!
//! 규칙(한자 사용자 사전 페이지와 같다):
//! - 화면용 사본(`SnippetPage::store`)은 **표시·검증 전용**이다. 쓰기는 항상 디스크에서
//!   다시 읽어(`SnippetStore::load_from_default_path`) 그 사본에 적용하고 저장한다. CLI·
//!   데몬이 그 사이 바꾼 항목을 덮어쓰지 않는다. 데몬은 `snippets.toml` mtime 으로 다시
//!   읽으므로 별도 통지가 없다.
//! - 읽을 수 없는 파일은 절대 덮어쓰지 않는다(`SnippetStore` 가 저장을 거부한다).
//! - 약어·내용은 로그·표준 출력에 남기지 않는다. 이 모듈은 아무것도 출력하지 않는다.

use std::cell::RefCell;
use std::collections::HashSet;
use std::rc::Rc;
use std::time::{Duration, SystemTime};

use i_slint_backend_winit::{WinitWindowAccessor, winit};
use slint::{ComponentHandle, Model, ModelRc, SharedString, StandardListViewItem, VecModel};
use unim::config::{Config, SnippetConfig};
use unim::input_engine::InputEngine;
use unim::snippet::{
    self, ImportReport, Snippet, SnippetError, SnippetStore, SortKey,
};

use crate::{DeleteSnapshot, SettingsWindow, SnippetAddWindow, SnippetRow, Tr};

/// 가져오기 파일 크기 상한. 상용구 수천 개도 이보다 훨씬 작다.
const IMPORT_MAX_BYTES: u64 = 8 * 1024 * 1024;
/// 등록 창이 읽는 선택 글 상한(문자). 이보다 길면 잘라 약어 칸에 넣는다(어차피 규칙 위반).
const SELECTION_MAX_CHARS: usize = 4096;

// ───────────────────────── 순수 도우미 ─────────────────────────

/// 파일 서명(mtime, 길이). 파일이 없으면 `None`.
type Sig = Option<(SystemTime, u64)>;

fn file_sig() -> Sig {
    let md = std::fs::metadata(SnippetStore::default_path()?).ok()?;
    Some((md.modified().ok()?, md.len()))
}

fn sort_key_from_index(i: i32) -> SortKey {
    match i {
        1 => SortKey::Text,
        2 => SortKey::Created,
        3 => SortKey::Updated,
        _ => SortKey::Abbr,
    }
}

fn sort_key_to_index(k: SortKey) -> i32 {
    match k {
        SortKey::Abbr => 0,
        SortKey::Text => 1,
        SortKey::Created => 2,
        SortKey::Updated => 3,
    }
}

/// 목록 한 줄에 보일 내용: 첫 줄. 줄이 더 있으면 끝에 `…` 를 붙인다.
fn preview_of(text: &str) -> String {
    let mut lines = text.split('\n');
    let first = lines.next().unwrap_or("").trim_end_matches('\r').replace('\t', " ");
    if lines.next().is_some() {
        format!("{first} …")
    } else {
        first
    }
}

fn fmt_date(ts: u64) -> String {
    if ts == 0 {
        return "-".to_string();
    }
    match jiff::Timestamp::from_second(i64::try_from(ts).unwrap_or(i64::MAX)) {
        Ok(at) => at.to_zoned(jiff::tz::TimeZone::system()).strftime("%Y-%m-%d").to_string(),
        Err(_) => "-".to_string(),
    }
}

fn home_dir() -> Option<std::path::PathBuf> {
    #[cfg(windows)]
    let var = "USERPROFILE";
    #[cfg(not(windows))]
    let var = "HOME";
    std::env::var_os(var).map(std::path::PathBuf::from)
}

/// 앞쪽 `~/` 를 홈 폴더로 푼다. 앞뒤 공백은 다듬는다.
fn expand_path(raw: &str) -> Option<std::path::PathBuf> {
    let t = raw.trim();
    if t.is_empty() {
        return None;
    }
    if let Some(rest) = t.strip_prefix("~/").or_else(|| t.strip_prefix("~\\")) {
        return home_dir().map(|h| h.join(rest));
    }
    Some(std::path::PathBuf::from(t))
}

/// 가져오기·내보내기 칸의 처음 값: 홈 폴더의 날짜 붙은 새 파일 이름.
fn default_io_path() -> String {
    let name = format!("unim-snippets-{}.tsv", jiff::Zoned::now().strftime("%Y%m%d"));
    match home_dir() {
        Some(h) => h.join(name).display().to_string(),
        None => name,
    }
}

/// 제외 앱 목록에 넣는다. 빈 값·대소문자 무시 중복이면 `false`.
fn add_exclude(list: &mut Vec<String>, app: &str) -> bool {
    let app = app.trim();
    if app.is_empty() || list.iter().any(|a| a.eq_ignore_ascii_case(app)) {
        return false;
    }
    list.push(app.to_string());
    true
}

/// 엔진 파서가 버릴 단축키 표기만 골라낸다(`parse_atf_hotkey` 가 단일 진실 공급원).
fn invalid_hotkeys(keys: &[String]) -> Vec<String> {
    keys.iter()
        .filter(|k| InputEngine::parse_atf_hotkey(k).is_none())
        .cloned()
        .collect()
}

fn err_text(tr: &Tr, e: &SnippetError) -> SharedString {
    match e {
        SnippetError::AbbrTooShort => tr.get_sn_err_abbr_short(),
        SnippetError::AbbrTooLong => tr.get_sn_err_abbr_long(),
        SnippetError::AbbrHasDot => tr.get_sn_err_abbr_dot(),
        SnippetError::AbbrHasSpace => tr.get_sn_err_abbr_space(),
        SnippetError::AbbrBadChar => tr.get_sn_err_abbr_char(),
        SnippetError::TextEmpty => tr.get_sn_err_text_empty(),
        SnippetError::TextHasNewline => tr.get_sn_err_text_newline(),
        SnippetError::TextTooLong => tr.get_sn_err_text_long(),
        SnippetError::Duplicate => tr.get_sn_err_dup(),
        SnippetError::NotFound => tr.get_sn_err_notfound(),
        SnippetError::TriggerInvalid => tr.get_sn_err_trigger(),
    }
}

fn path_text(p: Option<std::path::PathBuf>) -> String {
    p.map(|x| x.display().to_string()).unwrap_or_default()
}

/// 모델을 **제자리에서** 맞춘다. 통째로 바꾸면 목록 스크롤이 맨 위로 튀므로 바뀐 행만
/// 고치고 남는 행을 지운다/덧붙인다(삭제·정렬 뒤 위치 유지).
fn sync_rows(model: &VecModel<SnippetRow>, rows: Vec<SnippetRow>) {
    let n = rows.len();
    for (i, row) in rows.into_iter().enumerate() {
        if i < model.row_count() {
            if model.row_data(i).as_ref() != Some(&row) {
                model.set_row_data(i, row);
            }
        } else {
            model.push(row);
        }
    }
    while model.row_count() > n {
        model.remove(model.row_count() - 1);
    }
}

// ───────────────────────── 설정 페이지 상태 ─────────────────────────

/// 되돌리기용 삭제 기록. 삭제 직후 파일이 그대로면 삭제 전 목록 통째로(등록·수정 시각
/// 보존), 그 사이 바뀌었으면 지운 항목만 그대로 다시 넣는다.
pub(crate) struct SnippetUndo {
    before: SnippetStore,
    abbr: String,
    /// 지운 항목 전부. 손으로 고친 파일이면 같은 약어가 여럿일 수 있다.
    entries: Vec<Snippet>,
    sig_after: Sig,
}

pub(crate) struct SnippetPage {
    /// 마지막으로 읽은 내용(표시·검증용).
    store: SnippetStore,
    sig: Sig,
    key: SortKey,
    desc: bool,
    /// 고른 행의 약어. 행 위치가 아니라 약어로 기억해 정렬·검색·외부 변경 뒤에도 따라간다.
    selected: Option<String>,
    /// 폼이 묶인 항목의 (고르던 시점) 약어. `Some` 이면 [고친 내용 저장] 대상.
    editing: Option<String>,
    model: Rc<VecModel<SnippetRow>>,
}

pub(crate) type SnippetState = Rc<RefCell<SnippetPage>>;

/// 디스크에서 다시 읽어 목록·배너·개수·선택을 갱신한다.
fn refresh(ui: &SettingsWindow, st: &SnippetState) {
    let tr = ui.global::<Tr>();
    let fresh = SnippetStore::load_from_default_path();
    let sig = file_sig();
    let query = ui.get_snippet_query().to_string();
    {
        let mut p = st.borrow_mut();
        p.sig = sig;
        p.store = fresh;
        let total = p.store.len();
        let flags = p.store.rejected_flags();
        let rejected: HashSet<*const Snippet> = p
            .store
            .snippets()
            .iter()
            .zip(flags)
            .filter(|(_, f)| *f)
            .map(|(s, _)| std::ptr::from_ref::<Snippet>(s))
            .collect();
        let hits: HashSet<*const Snippet> =
            p.store.search(&query).into_iter().map(std::ptr::from_ref::<Snippet>).collect();
        let shown: Vec<&Snippet> = p
            .store
            .sorted(p.key, p.desc)
            .into_iter()
            .filter(|s| hits.contains(&std::ptr::from_ref::<Snippet>(*s)))
            .collect();
        let rows: Vec<SnippetRow> = shown
            .iter()
            .map(|s| SnippetRow {
                abbr: s.abbr.as_str().into(),
                preview: preview_of(&s.text).into(),
                created: fmt_date(s.created_at).into(),
                updated: fmt_date(s.updated_at).into(),
                rejected: rejected.contains(&std::ptr::from_ref::<Snippet>(*s)),
            })
            .collect();
        let sel_idx = p
            .selected
            .as_ref()
            .and_then(|a| shown.iter().position(|s| &s.abbr == a));
        let shown_n = shown.len();
        let rejected_n = rejected.len();
        sync_rows(&p.model, rows);
        ui.set_snippet_selected(sel_idx.map_or(-1, |i| i32::try_from(i).unwrap_or(i32::MAX)));
        if sel_idx.is_none() && p.selected.is_some() && p.store.get(p.selected.as_deref().unwrap_or("")).is_none() {
            p.selected = None;
        }
        ui.set_snippet_count_text(if query.trim().is_empty() {
            tr.invoke_sn_count(i32::try_from(total).unwrap_or(i32::MAX))
        } else {
            tr.invoke_sn_count_shown(i32::try_from(shown_n).unwrap_or(i32::MAX), i32::try_from(total).unwrap_or(i32::MAX))
        });
        ui.set_snippet_warn_text(if rejected_n > 0 {
            tr.invoke_sn_warn_rejected(i32::try_from(rejected_n).unwrap_or(i32::MAX))
        } else {
            "".into()
        });
        // 파일 상태 배너: 읽을 수 없으면 읽기 전용. 보관(이름 바꿔 치우기)은 "있는 파일" 일 때만.
        let corrupt = p.store.is_unreadable();
        ui.set_snippet_corrupt(corrupt);
        ui.set_snippet_corrupt_text(if corrupt {
            tr.invoke_sn_corrupt_text(path_text(SnippetStore::default_path()).as_str().into())
        } else {
            "".into()
        });
        ui.set_snippet_can_quarantine(
            corrupt && SnippetStore::default_path().is_some_and(|f| f.exists()),
        );
        // 폼이 묶인 항목이 사라졌으면(다른 곳에서 삭제·이름 변경) 묶임만 푼다(입력값은 둔다).
        if let Some(a) = p.editing.clone()
            && p.store.get(&a).is_none() {
                p.editing = None;
            }
        ui.set_snippet_editing(p.editing.is_some());
    }
    validate_form(ui, st);
}

/// 현재 폼 값 → (메시지, 종류 0=없음/1=안내/2=오류, 추가 가능, 저장 가능).
fn form_state(ui: &SettingsWindow, p: &SnippetPage) -> (SharedString, i32, bool, bool) {
    let tr = ui.global::<Tr>();
    let none = || (SharedString::new(), 0, false, false);
    if p.store.is_unreadable() {
        return none();
    }
    let abbr = ui.get_snippet_abbr().trim().to_string();
    let text = ui.get_snippet_text().to_string();
    if abbr.is_empty() && text.is_empty() {
        return none();
    }
    if let Err(e) = snippet::validate_abbr(&abbr) {
        // 입력을 시작하기 전(빈 약어)이나 한 글자 쓰는 중은 오류가 아니라 안내다.
        let typing = matches!(e, SnippetError::AbbrTooShort);
        return (err_text(&tr, &e), if typing { 1 } else { 2 }, false, false);
    }
    if let Err(e) = snippet::validate_text(&text) {
        let typing = matches!(e, SnippetError::TextEmpty);
        return (err_text(&tr, &e), if typing { 1 } else { 2 }, false, false);
    }
    let exists = p.store.get(&abbr).is_some();
    let is_self = p.editing.as_deref() == Some(abbr.as_str());
    if exists && !is_self {
        return (tr.get_sn_err_dup(), 2, false, false);
    }
    // [추가] 는 같은 약어가 이미 있으면(편집 중인 자기 자신 포함) 막고,
    // [고친 내용 저장] 은 편집 대상이 있고 다른 항목과 겹치지 않을 때만 연다.
    (SharedString::new(), 0, !exists, p.editing.is_some())
}

fn validate_form(ui: &SettingsWindow, st: &SnippetState) {
    let (msg, kind, can_add, can_save) = form_state(ui, &st.borrow());
    ui.set_snippet_msg(msg);
    ui.set_snippet_msg_kind(kind);
    ui.set_snippet_can_add(can_add);
    ui.set_snippet_can_save(can_save);
}

fn clear_form(ui: &SettingsWindow, st: &SnippetState) {
    st.borrow_mut().editing = None;
    ui.set_snippet_abbr("".into());
    ui.set_snippet_text("".into());
    ui.set_snippet_editing(false);
    validate_form(ui, st);
}

/// 쓰기 전 디스크에서 다시 읽는다. 읽을 수 없는 파일이면 화면을 읽기 전용으로 돌리고 `None`.
fn load_for_write(ui: &SettingsWindow, st: &SnippetState) -> Option<SnippetStore> {
    let fresh = SnippetStore::load_from_default_path();
    if fresh.is_unreadable() {
        refresh(ui, st);
        return None;
    }
    Some(fresh)
}

/// 저장하고 결과를 상태줄에 알린다. 읽을 수 없는 파일 때문에 막히면 배너를 갱신한다.
fn commit(ui: &SettingsWindow, st: &SnippetState, fresh: &mut SnippetStore) -> bool {
    match fresh.save_to_default_path() {
        Ok(()) => true,
        Err(e) => {
            let tr = ui.global::<Tr>();
            if unim::atomic_io::is_unreadable_err(&e) {
                refresh(ui, st);
            } else {
                ui.set_status_text(tr.invoke_save_failed(e.to_string().as_str().into()));
            }
            false
        }
    }
}

fn row_abbr(p: &SnippetPage, idx: i32) -> Option<String> {
    if idx < 0 {
        return None;
    }
    p.model.row_data(usize::try_from(idx).unwrap_or(usize::MAX)).map(|r| r.abbr.to_string())
}

/// 삭제 되돌리기(`DeleteSnapshot::Snippet`). 파일에 쓰지 못했으면 `false`.
pub(crate) fn undo_delete(ui: &SettingsWindow, st: &SnippetState, undo: &SnippetUndo) -> bool {
    let tr = ui.global::<Tr>();
    let Some(mut fresh) = load_for_write(ui, st) else {
        return false;
    };
    if fresh.get(&undo.abbr).is_none() {
        let ok = if file_sig() == undo.sig_after {
            commit(ui, st, &mut undo.before.clone())
        } else {
            match fresh.restore(&undo.entries) {
                Ok(()) => commit(ui, st, &mut fresh),
                Err(e) => {
                    ui.set_status_text(err_text(&tr, &e));
                    false
                }
            }
        };
        if !ok {
            return false;
        }
        st.borrow_mut().selected = Some(undo.abbr.clone());
    }
    refresh(ui, st);
    ui.set_status_text(tr.get_delete_undone());
    true
}

// ───────────────────────── 설정(engine.snippet) ─────────────────────────

fn push_exclude_model(model: &VecModel<StandardListViewItem>, apps: &[String]) {
    let items: Vec<StandardListViewItem> = apps
        .iter()
        .map(|a| StandardListViewItem::from(SharedString::from(a.as_str())))
        .collect();
    model.set_vec(items);
}

/// config → UI 프로퍼티. 시작할 때 한 번.
pub(crate) fn push_config_to_ui(ui: &SettingsWindow, s: &SnippetConfig) {
    ui.set_snippet_enabled(s.enabled);
    ui.set_snippet_trigger(s.trigger.as_str().into());
    ui.set_snippet_register_keys(s.register_keys.join(", ").into());
    ui.set_snippet_undo_keys(s.undo_keys.join(", ").into());
    ui.set_snippet_trigger_error(saved_trigger_note(ui, &s.trigger));
    ui.set_snippet_register_error("".into());
    ui.set_snippet_undo_error("".into());
}

/// 저장된 트리거가 규칙에 어긋나면 엔진은 기본값으로 동작한다 — 칸 아래에 보일 안내. 맞으면 빈 글.
fn saved_trigger_note(ui: &SettingsWindow, saved: &str) -> SharedString {
    if snippet::validate_trigger(saved).is_ok() {
        SharedString::default()
    } else {
        ui.global::<Tr>().get_sn_trigger_fallback()
    }
}

/// 저장하고 결과를 상태줄에 보인다. 성공하면 `true`.
fn save_config(ui: &SettingsWindow, cfg: &Config, own: SharedString) -> bool {
    let tr = ui.global::<Tr>();
    match crate::persist_config(cfg, "snippet") {
        Ok(()) => {
            ui.set_status_text(own);
            true
        }
        Err(err) => {
            ui.set_status_text(tr.invoke_save_failed(err.to_string().into()));
            false
        }
    }
}

/// 트리거 칸을 어떻게 할지.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum TriggerCommit {
    /// 저장값과 같다.
    Keep,
    /// 새 값을 저장한다.
    Save,
    /// 규칙에 어긋난 채 칸을 떠났다 — 칸을 저장값으로 되돌린다(빈 칸은 안내 글자 `..` 때문에
    /// 저장된 것처럼 보인다).
    Revert,
    /// 규칙에 어긋났다 — 이유를 보이고 칸은 둔다.
    Invalid(SnippetError),
}

pub(crate) fn trigger_commit(text: &str, saved: &str, leaving: bool) -> TriggerCommit {
    match snippet::validate_trigger(text) {
        Ok(()) if text == saved => TriggerCommit::Keep,
        Ok(()) => TriggerCommit::Save,
        Err(_) if leaving => TriggerCommit::Revert,
        Err(e) => TriggerCommit::Invalid(e),
    }
}

/// 트리거를 치는 동안: 규칙만 알리고 저장하지 않는다.
fn on_trigger_edited(ui: &SettingsWindow) {
    let error = match snippet::validate_trigger(&ui.get_snippet_trigger()) {
        Ok(()) => SharedString::default(),
        Err(e) => err_text(&ui.global::<Tr>(), &e),
    };
    ui.set_snippet_trigger_error(error);
}

/// 트리거 저장. `leaving` 은 칸을 떠났는가(포커스 이동·페이지 이동·창 닫기), 거짓이면 Enter.
pub(crate) fn commit_trigger(ui: &SettingsWindow, config: &Rc<RefCell<Config>>, leaving: bool) {
    let tr = ui.global::<Tr>();
    let mut cfg = config.borrow_mut();
    let text = ui.get_snippet_trigger();
    match trigger_commit(&text, &cfg.engine.snippet.trigger, leaving) {
        TriggerCommit::Keep => ui.set_snippet_trigger_error("".into()),
        TriggerCommit::Save => {
            ui.set_snippet_trigger_error("".into());
            // 저장에 실패하면 메모리 값도 그대로 둔다 — 다음에 칸을 떠날 때 다시 저장한다.
            let mut next = cfg.clone();
            next.engine.snippet.trigger = text.to_string();
            if save_config(ui, &next, tr.get_applied()) {
                *cfg = next;
            } else {
                ui.set_snippet_trigger_error(saved_trigger_note(ui, &cfg.engine.snippet.trigger));
            }
        }
        TriggerCommit::Revert => {
            ui.set_snippet_trigger(cfg.engine.snippet.trigger.as_str().into());
            ui.set_snippet_trigger_error(saved_trigger_note(ui, &cfg.engine.snippet.trigger));
        }
        TriggerCommit::Invalid(e) => ui.set_snippet_trigger_error(err_text(&tr, &e)),
    }
}

/// 켜기·두 단축키 변경 처리. 규칙에 어긋난 칸은 저장하지 않고(마지막 저장값 유지)
/// 칸 아래에 이유를 보인다. 단축키는 비워 두는 것이 정상 옵트아웃이다.
fn on_config_changed(ui: &SettingsWindow, config: &Rc<RefCell<Config>>) {
    let tr = ui.global::<Tr>();
    let mut cfg = config.borrow_mut();
    let mut next = cfg.engine.snippet.clone();
    next.enabled = ui.get_snippet_enabled();

    let reg = crate::key_check::split_keys(&ui.get_snippet_register_keys());
    let bad = invalid_hotkeys(&reg);
    if bad.is_empty() {
        next.register_keys = reg;
        ui.set_snippet_register_error("".into());
    } else {
        ui.set_snippet_register_error(tr.invoke_sn_keys_invalid(bad.join(", ").as_str().into()));
    }

    let undo = crate::key_check::split_keys(&ui.get_snippet_undo_keys());
    let bad = invalid_hotkeys(&undo);
    if bad.is_empty() {
        next.undo_keys = undo;
        ui.set_snippet_undo_error("".into());
    } else {
        ui.set_snippet_undo_error(tr.invoke_sn_keys_invalid(bad.join(", ").as_str().into()));
    }

    if next != cfg.engine.snippet {
        let mut tried = cfg.clone();
        tried.engine.snippet = next;
        if save_config(ui, &tried, tr.get_applied()) {
            *cfg = tried;
        } else {
            // 스위치만 저장값으로 되돌린다. 단축키 칸에 친 글은 남아, 이 카드를 다음에
            // 고칠 때 함께 저장된다.
            ui.set_snippet_enabled(cfg.engine.snippet.enabled);
        }
    }
}

// ───────────────────────── 배선 ─────────────────────────

/// 제외 앱 추가·삭제를 잇는다.
fn wire_exclude(
    ui: &SettingsWindow,
    config: &Rc<RefCell<Config>>,
    exclude: &Rc<VecModel<StandardListViewItem>>,
) {
    // 제외 앱 추가·삭제.
    {
        let (w, config, ex) = (ui.as_weak(), config.clone(), exclude.clone());
        ui.on_snippet_exclude_add(move || {
            let ui = w.unwrap();
            let tr = ui.global::<Tr>();
            let raw = ui.get_snippet_exclude_new().to_string();
            if raw.trim().is_empty() {
                return;
            }
            let mut cfg = config.borrow_mut();
            let mut apps = cfg.engine.snippet.exclude_apps.clone();
            if !add_exclude(&mut apps, &raw) {
                ui.set_status_text(tr.get_sn_exclude_dup());
                return;
            }
            let mut next = cfg.clone();
            next.engine.snippet.exclude_apps = apps;
            if save_config(&ui, &next, tr.get_sn_exclude_added()) {
                *cfg = next;
                push_exclude_model(&ex, &cfg.engine.snippet.exclude_apps);
                ui.set_snippet_exclude_new("".into());
            }
        });
    }
    {
        let (w, config, ex) = (ui.as_weak(), config.clone(), exclude.clone());
        ui.on_snippet_exclude_remove(move |idx| {
            let ui = w.unwrap();
            let tr = ui.global::<Tr>();
            let mut cfg = config.borrow_mut();
            if idx < 0 || usize::try_from(idx).unwrap_or(usize::MAX) >= cfg.engine.snippet.exclude_apps.len() {
                return;
            }
            let mut next = cfg.clone();
            next.engine.snippet.exclude_apps.remove(usize::try_from(idx).unwrap_or(usize::MAX));
            if !save_config(&ui, &next, tr.get_sn_exclude_removed()) {
                return;
            }
            *cfg = next;
            push_exclude_model(&ex, &cfg.engine.snippet.exclude_apps);
            // 삭제한 자리(또는 마지막 항목)에 선택을 남겨 연속 삭제를 쉽게 한다.
            let n = i32::try_from(cfg.engine.snippet.exclude_apps.len()).unwrap_or(i32::MAX);
            ui.set_snippet_exclude_selected(if n == 0 { -1 } else { idx.min(n - 1) });
        });
    }
}

/// 검색·정렬·행 선택과 입력 폼을 잇는다.
fn wire_list_and_form(ui: &SettingsWindow, st: &SnippetState) {
    // 검색·정렬.
    {
        let (w, st) = (ui.as_weak(), st.clone());
        ui.on_snippet_query_edited(move || refresh(&w.unwrap(), &st));
    }
    {
        let (w, st) = (ui.as_weak(), st.clone());
        ui.on_snippet_sort_header(move |k| {
            let ui = w.unwrap();
            {
                let mut p = st.borrow_mut();
                let key = sort_key_from_index(k);
                if p.key == key {
                    p.desc = !p.desc;
                } else {
                    p.key = key;
                    // 날짜는 최근 것이 위로 오는 쪽이 자연스럽다.
                    p.desc = matches!(key, SortKey::Created | SortKey::Updated);
                }
                ui.set_snippet_sort_key(sort_key_to_index(p.key));
                ui.set_snippet_sort_desc(p.desc);
            }
            refresh(&ui, &st);
        });
    }
    {
        let (w, st) = (ui.as_weak(), st.clone());
        ui.on_snippet_sort_changed(move || {
            let ui = w.unwrap();
            {
                let mut p = st.borrow_mut();
                p.key = sort_key_from_index(ui.get_snippet_sort_key());
                p.desc = ui.get_snippet_sort_desc();
            }
            refresh(&ui, &st);
        });
    }
    // 행 선택 → 폼에 묶는다(-1 은 묶임 해제).
    {
        let (w, st) = (ui.as_weak(), st.clone());
        ui.on_snippet_select(move |idx| {
            let ui = w.unwrap();
            let tr = ui.global::<Tr>();
            let abbr = row_abbr(&st.borrow(), idx);
            let Some(abbr) = abbr else {
                st.borrow_mut().selected = None;
                ui.set_snippet_selected(-1);
                return;
            };
            let found = st.borrow().store.get(&abbr).cloned();
            let Some(sn) = found else {
                refresh(&ui, &st);
                ui.set_status_text(tr.get_sn_gone());
                return;
            };
            {
                let mut p = st.borrow_mut();
                p.selected = Some(abbr.clone());
                p.editing = Some(abbr);
            }
            ui.set_snippet_selected(idx);
            ui.set_snippet_abbr(sn.abbr.as_str().into());
            ui.set_snippet_text(sn.text.as_str().into());
            ui.set_snippet_editing(true);
            validate_form(&ui, &st);
        });
    }
    {
        let (w, st) = (ui.as_weak(), st.clone());
        ui.on_snippet_form_edited(move || validate_form(&w.unwrap(), &st));
    }
    {
        let (w, st) = (ui.as_weak(), st.clone());
        ui.on_snippet_new_form(move || {
            let ui = w.unwrap();
            st.borrow_mut().selected = None;
            ui.set_snippet_selected(-1);
            clear_form(&ui, &st);
        });
    }
}

/// 상용구 추가와 고친 내용 저장을 잇는다.
fn wire_write(ui: &SettingsWindow, st: &SnippetState) {
    // 추가.
    {
        let (w, st) = (ui.as_weak(), st.clone());
        ui.on_snippet_add(move || {
            let ui = w.unwrap();
            let tr = ui.global::<Tr>();
            let abbr = ui.get_snippet_abbr().trim().to_string();
            let text = ui.get_snippet_text().to_string();
            let Some(mut fresh) = load_for_write(&ui, &st) else {
                return;
            };
            match fresh.add(&abbr, &text) {
                Ok(()) => {
                    if commit(&ui, &st, &mut fresh) {
                        st.borrow_mut().selected = Some(abbr);
                        clear_form(&ui, &st);
                        refresh(&ui, &st);
                        ui.set_status_text(tr.get_sn_added());
                    }
                }
                Err(e) => {
                    refresh(&ui, &st);
                    ui.set_snippet_msg(err_text(&tr, &e));
                    ui.set_snippet_msg_kind(2);
                }
            }
        });
    }
    // 고친 내용 저장.
    {
        let (w, st) = (ui.as_weak(), st.clone());
        ui.on_snippet_save_edit(move || {
            let ui = w.unwrap();
            let tr = ui.global::<Tr>();
            let Some(orig) = st.borrow().editing.clone() else {
                return;
            };
            let abbr = ui.get_snippet_abbr().trim().to_string();
            let text = ui.get_snippet_text().to_string();
            let Some(mut fresh) = load_for_write(&ui, &st) else {
                return;
            };
            match fresh.edit(&orig, Some(&abbr), Some(&text)) {
                Ok(()) => {
                    if commit(&ui, &st, &mut fresh) {
                        {
                            let mut p = st.borrow_mut();
                            p.selected = Some(abbr.clone());
                            p.editing = Some(abbr);
                        }
                        refresh(&ui, &st);
                        ui.set_status_text(tr.get_sn_saved());
                    }
                }
                Err(SnippetError::NotFound) => {
                    refresh(&ui, &st);
                    ui.set_status_text(tr.get_sn_gone());
                }
                Err(e) => {
                    refresh(&ui, &st);
                    ui.set_snippet_msg(err_text(&tr, &e));
                    ui.set_snippet_msg_kind(2);
                }
            }
        });
    }
}

/// 상용구 삭제를 잇는다.
fn wire_remove(
    ui: &SettingsWindow,
    st: &SnippetState,
    snapshot: &Rc<RefCell<Option<DeleteSnapshot>>>,
) {
    // 삭제 — 확인 없이 되돌리기 토스트. 삭제 뒤 선택은 같은 자리(마지막이면 그 앞)에 남긴다.
    let (w, st, snapshot) = (ui.as_weak(), st.clone(), snapshot.clone());
    ui.on_snippet_remove(move |idx| {
        let ui = w.unwrap();
        let tr = ui.global::<Tr>();
        let (abbr, next) = {
            let p = st.borrow();
            let Some(abbr) = row_abbr(&p, idx) else {
                return;
            };
            let n = p.model.row_count();
            let next_idx = if usize::try_from(idx).unwrap_or(usize::MAX) + 1 < n { usize::try_from(idx).unwrap_or(usize::MAX) + 1 } else { usize::try_from(idx).unwrap_or(usize::MAX).wrapping_sub(1) };
            let next = p.model.row_data(next_idx).map(|r| r.abbr.to_string());
            (abbr, next)
        };
        let Some(mut fresh) = load_for_write(&ui, &st) else {
            return;
        };
        let entries: Vec<Snippet> = fresh.snippets().iter().filter(|s| s.abbr == abbr).cloned().collect();
        if entries.is_empty() {
            refresh(&ui, &st);
            ui.set_status_text(tr.get_sn_gone());
            return;
        }
        let before = fresh.clone();
        if fresh.remove(&abbr).is_err() || !commit(&ui, &st, &mut fresh) {
            return;
        }
        *snapshot.borrow_mut() = Some(DeleteSnapshot::Snippet(SnippetUndo {
            before,
            abbr: abbr.clone(),
            entries,
            sig_after: file_sig(),
        }));
        {
            let mut p = st.borrow_mut();
            p.selected = next;
            if p.editing.as_deref() == Some(abbr.as_str()) {
                p.editing = None;
            }
        }
        refresh(&ui, &st);
        // 방금 지운 항목이 폼에 있었다면 폼도 비운다.
        if !ui.get_snippet_editing() && ui.get_snippet_abbr().trim() == abbr {
            clear_form(&ui, &st);
        }
        ui.set_status_text(tr.get_sn_removed());
        crate::atf_page::show_undo_toast(&ui, tr.get_sn_removed());
    });
}

/// 페이지 콜백을 모두 잇는다. 반환한 상태는 되돌리기 처리에, 타이머는 창이 사는 동안 쥐고
/// 있어야 한다(2초 mtime 폴링 — CLI·데몬·다른 창의 변경 반영).
pub(crate) fn wire(
    ui: &SettingsWindow,
    config: &Rc<RefCell<Config>>,
    snapshot: &Rc<RefCell<Option<DeleteSnapshot>>>,
) -> (SnippetState, slint::Timer) {
    let model: Rc<VecModel<SnippetRow>> = Rc::new(VecModel::default());
    let exclude: Rc<VecModel<StandardListViewItem>> = Rc::new(VecModel::default());
    ui.set_snippet_rows(ModelRc::from(model.clone()));
    ui.set_snippet_exclude_model(ModelRc::from(exclude.clone()));
    let st: SnippetState = Rc::new(RefCell::new(SnippetPage {
        store: SnippetStore::default(),
        sig: None,
        key: SortKey::Abbr,
        desc: false,
        selected: None,
        editing: None,
        model,
    }));
    {
        let cfg = config.borrow();
        push_config_to_ui(ui, &cfg.engine.snippet);
        push_exclude_model(&exclude, &cfg.engine.snippet.exclude_apps);
    }
    ui.set_snippet_sort_key(sort_key_to_index(SortKey::Abbr));
    ui.set_snippet_io_path(default_io_path().into());
    refresh(ui, &st);

    // 트리거.
    {
        let w = ui.as_weak();
        ui.on_snippet_trigger_edited(move || on_trigger_edited(&w.unwrap()));
        let (w, config) = (ui.as_weak(), config.clone());
        ui.on_snippet_trigger_commit(move |leaving| {
            let ui = w.unwrap();
            // 다른 창으로 갔을 때도 칸은 포커스를 잃는다 — 고치던 값을 저장하거나 되돌리지 않는다.
            // 창으로 돌아오면 포커스도 돌아오고, 창을 닫으면 `main` 이 마저 저장한다.
            let window_active = ui.window().with_winit_window(winit::window::Window::has_focus).unwrap_or(true);
            if !leaving || window_active {
                commit_trigger(&ui, &config, leaving);
            }
        });
    }
    // 켜기·단축키.
    {
        let (w, config) = (ui.as_weak(), config.clone());
        ui.on_snippet_config_changed(move || on_config_changed(&w.unwrap(), &config));
    }
    wire_exclude(ui, config, &exclude);
    wire_list_and_form(ui, &st);
    wire_write(ui, &st);
    wire_remove(ui, &st, snapshot);
    // 읽을 수 없는 파일 보관.
    {
        let (w, st) = (ui.as_weak(), st.clone());
        ui.on_snippet_quarantine(move || {
            let ui = w.unwrap();
            let tr = ui.global::<Tr>();
            if let Some(path) = SnippetStore::default_path()
                && SnippetStore::quarantine(&path).is_err() {
                    refresh(&ui, &st);
                    return;
                }
            refresh(&ui, &st);
            ui.set_status_text(tr.get_sn_quarantined());
        });
    }
    // 가져오기·내보내기.
    {
        let (w, st) = (ui.as_weak(), st.clone());
        ui.on_snippet_import(move || do_import(&w.unwrap(), &st));
    }
    {
        let (w, st) = (ui.as_weak(), st.clone());
        ui.on_snippet_export(move || do_export(&w.unwrap(), &st));
    }
    // 2초 mtime 폴링.
    let timer = slint::Timer::default();
    {
        let (w, st) = (ui.as_weak(), st.clone());
        timer.start(slint::TimerMode::Repeated, Duration::from_secs(2), move || {
            let Some(ui) = w.upgrade() else {
                return;
            };
            if file_sig() != st.borrow().sig {
                refresh(&ui, &st);
            }
        });
    }
    (st, timer)
}

fn io_result(ui: &SettingsWindow, text: SharedString) {
    ui.set_snippet_io_result(text.clone());
    ui.set_status_text(text);
}

fn do_import(ui: &SettingsWindow, st: &SnippetState) {
    let tr = ui.global::<Tr>();
    let Some(path) = expand_path(&ui.get_snippet_io_path()) else {
        io_result(ui, tr.get_sn_path_empty());
        return;
    };
    let md = match std::fs::metadata(&path) {
        Ok(m) => m,
        Err(e) => {
            io_result(ui, tr.invoke_sn_io_error(e.to_string().as_str().into()));
            return;
        }
    };
    if md.len() > IMPORT_MAX_BYTES {
        io_result(ui, tr.get_sn_import_too_big());
        return;
    }
    let bytes = match std::fs::read(&path) {
        Ok(b) => b,
        Err(e) => {
            io_result(ui, tr.invoke_sn_io_error(e.to_string().as_str().into()));
            return;
        }
    };
    let Ok(text) = String::from_utf8(bytes) else {
        io_result(ui, tr.get_sn_import_not_utf8());
        return;
    };
    let (entries, line_errors) = snippet::parse_tsv(&text);
    let Some(mut fresh) = load_for_write(ui, st) else {
        return;
    };
    let rep: ImportReport = fresh.import(&entries, ui.get_snippet_import_overwrite());
    if rep.added + rep.updated > 0 && !commit(ui, st, &mut fresh) {
        return;
    }
    refresh(ui, st);
    io_result(
        ui,
        tr.invoke_sn_import_result(
            i32::try_from(rep.added).unwrap_or(i32::MAX),
            i32::try_from(rep.updated).unwrap_or(i32::MAX),
            i32::try_from(rep.skipped).unwrap_or(i32::MAX),
            i32::try_from(rep.unchanged).unwrap_or(i32::MAX),
            i32::try_from(rep.invalid).unwrap_or(i32::MAX),
            i32::try_from(line_errors.len()).unwrap_or(i32::MAX),
        ),
    );
}

fn do_export(ui: &SettingsWindow, _st: &SnippetState) {
    use std::io::Write;
    let tr = ui.global::<Tr>();
    let Some(path) = expand_path(&ui.get_snippet_io_path()) else {
        io_result(ui, tr.get_sn_path_empty());
        return;
    };
    let store = SnippetStore::load_from_default_path();
    let tsv = snippet::export_tsv(store.sorted(SortKey::Abbr, false));
    // 이미 있는 파일은 덮어쓰지 않는다(create_new). 내용이 비밀일 수 있어 소유자만 읽게 한다.
    let mut opts = std::fs::OpenOptions::new();
    opts.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600);
    }
    match opts.open(&path) {
        Ok(mut f) => match f.write_all(tsv.as_bytes()) {
            Ok(()) => io_result(
                ui,
                tr.invoke_sn_export_done(
                    i32::try_from(store.len()).unwrap_or(i32::MAX),
                    path.display().to_string().as_str().into(),
                ),
            ),
            Err(e) => io_result(ui, tr.invoke_sn_io_error(e.to_string().as_str().into())),
        },
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {
            io_result(ui, tr.get_sn_export_exists());
        }
        Err(e) => io_result(ui, tr.invoke_sn_io_error(e.to_string().as_str().into())),
    }
}

// ───────────────────────── 등록 창(--snippet-add) ─────────────────────────

/// 표준 입력 전체(UTF-8). 터미널이거나 아무것도 안 오면 빈 문자열. 호스트가 입력을 열어 둔
/// 채 닫지 않아도 창이 영영 안 뜨지 않도록 2초만 기다린다.
fn read_stdin_selection() -> String {
    use std::io::{IsTerminal, Read};
    if std::io::stdin().is_terminal() {
        return String::new();
    }
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let mut buf = Vec::new();
        // 상한은 문자 수 상한의 넉넉한 바이트 환산(한글 3바이트 + 여유).
        let _ = std::io::stdin()
            .take((SELECTION_MAX_CHARS as u64) * 8)
            .read_to_end(&mut buf);
        let _ = tx.send(buf);
    });
    match rx.recv_timeout(Duration::from_secs(2)) {
        Ok(buf) => String::from_utf8_lossy(&buf).into_owned(),
        Err(_) => String::new(),
    }
}

/// 자식 프로세스를 `timeout` 안에 끝내고 표준 출력을 돌려준다. 실패·시간 초과·비정상 종료는 `None`.
#[cfg(target_os = "linux")]
fn run_with_timeout(cmd: &str, args: &[&str], timeout: Duration) -> Option<String> {
    use std::io::Read;
    use std::process::{Command, Stdio};
    let mut child = Command::new(cmd)
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .ok()?;
    let mut out = child.stdout.take()?;
    let reader = std::thread::spawn(move || {
        let mut buf = Vec::new();
        let _ = out.read_to_end(&mut buf);
        buf
    });
    let start = std::time::Instant::now();
    let status = loop {
        match child.try_wait() {
            Ok(Some(s)) => break Some(s),
            Ok(None) if start.elapsed() < timeout => std::thread::sleep(Duration::from_millis(10)),
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                break None;
            }
        }
    };
    let buf = reader.join().ok()?;
    status.filter(std::process::ExitStatus::success)?;
    String::from_utf8(buf).ok()
}

/// PRIMARY 선택(마우스로 긁은 글). 도구가 없거나 비어 있으면 빈 문자열.
/// CLIPBOARD 는 읽지 않는다 — 비밀번호 등 무관한 복사본이 화면에 나올 수 있다.
#[cfg(target_os = "linux")]
fn read_primary_selection() -> String {
    const TOOLS: [(&str, &[&str]); 3] = [
        ("wl-paste", &["--primary", "--no-newline"]),
        ("xclip", &["-o", "-selection", "primary"]),
        ("xsel", &["-p", "-o"]),
    ];
    for (cmd, args) in TOOLS {
        if let Some(s) = run_with_timeout(cmd, args, Duration::from_millis(500))
            && !s.trim().is_empty() {
                return s;
            }
    }
    String::new()
}

#[cfg(not(target_os = "linux"))]
fn read_primary_selection() -> String {
    String::new()
}

/// 선택 글 → 약어 칸 초기값: 앞뒤 공백을 다듬고 너무 긴 것은 자른다.
fn selection_for_abbr(raw: &str) -> String {
    raw.trim().chars().take(SELECTION_MAX_CHARS).collect()
}

/// 등록 창 저장. `overwrite` 가 참이면 같은 약어의 내용을 바꾼다. 저장하면 창을 닫는다.
fn add_window_save(ui: &SnippetAddWindow, overwrite: bool) {
    let tr = ui.global::<Tr>();
    let abbr = ui.get_abbr().trim().to_string();
    let text = ui.get_content().to_string();
    ui.set_confirm_overwrite(false);
    let fail = |e: &SnippetError| {
        ui.set_msg(err_text(&tr, e));
        ui.set_msg_error(true);
    };
    if let Err(e) = snippet::validate_abbr(&abbr) {
        fail(&e);
        ui.invoke_focus_abbr();
        return;
    }
    if let Err(e) = snippet::validate_text(&text) {
        fail(&e);
        ui.invoke_focus_text();
        return;
    }
    let mut store = SnippetStore::load_from_default_path();
    if store.is_unreadable() {
        ui.set_msg(tr.get_sn_readonly_hint());
        ui.set_msg_error(true);
        ui.set_read_only(true);
        return;
    }
    let result = match store.add(&abbr, &text) {
        Err(SnippetError::Duplicate) if overwrite => store.edit(&abbr, None, Some(&text)),
        Err(SnippetError::Duplicate) => {
            ui.set_confirm_overwrite(true);
            return;
        }
        other => other,
    };
    if let Err(e) = result {
        fail(&e);
        return;
    }
    match store.save_to_default_path() {
        Ok(()) => {
            let _ = ui.hide();
        }
        Err(e) => {
            ui.set_msg(tr.invoke_save_failed(e.to_string().as_str().into()));
            ui.set_msg_error(true);
        }
    }
}

/// `unim-settings --snippet-add`: 등록 창만 띄운다. 설정 창의 단일 인스턴스 잠금과 무관하게
/// 뜬다(설정 창이 열려 있어도 등록 단축키가 동작해야 한다).
pub(crate) fn run_add_window() -> Result<(), Box<dyn std::error::Error>> {
    // 선택 글: 표준 입력 → (Linux) PRIMARY 선택. 창을 만들기 전에 읽는다.
    let mut selection = selection_for_abbr(&read_stdin_selection());
    if selection.is_empty() {
        selection = selection_for_abbr(&read_primary_selection());
    }

    crate::init_slint_backend();
    let ui = SnippetAddWindow::new()?;
    #[cfg(target_os = "linux")]
    ui.set_ui_font_family(
        crate::linux_korean_font_family()
            .unwrap_or_else(|| "Noto Sans CJK KR".to_string())
            .into(),
    );
    let _ = slint::select_bundled_translation(if crate::platform::ui_language_is_korean() {
        ""
    } else {
        "en"
    });

    let has_selection = !selection.is_empty();
    ui.set_abbr(selection.into());
    {
        let w = ui.as_weak();
        ui.on_edited(move || {
            let ui = w.unwrap();
            ui.set_msg("".into());
            ui.set_msg_error(false);
        });
    }
    {
        let w = ui.as_weak();
        ui.on_save(move || add_window_save(&w.unwrap(), false));
    }
    {
        let w = ui.as_weak();
        ui.on_overwrite(move || add_window_save(&w.unwrap(), true));
    }
    {
        let w = ui.as_weak();
        ui.on_cancel_confirm(move || w.unwrap().set_confirm_overwrite(false));
    }
    {
        let w = ui.as_weak();
        ui.on_close_window(move || {
            let _ = w.unwrap().hide();
        });
    }
    ui.show()?;
    // 포커스는 창이 뜬 뒤에야 먹는다. 선택이 있으면 내용 칸, 없으면 약어 칸.
    {
        let w = ui.as_weak();
        slint::Timer::single_shot(Duration::from_millis(60), move || {
            if let Some(ui) = w.upgrade() {
                if has_selection {
                    ui.invoke_focus_text();
                } else {
                    ui.invoke_focus_abbr();
                }
            }
        });
    }
    slint::run_event_loop()?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn preview_takes_first_line_and_marks_more() {
        assert_eq!(preview_of("한 줄"), "한 줄");
        assert_eq!(preview_of("첫째\n둘째"), "첫째 …");
        assert_eq!(preview_of("첫째\r\n둘째"), "첫째 …");
        assert_eq!(preview_of("가\t나"), "가 나");
        assert_eq!(preview_of(""), "");
    }

    #[test]
    fn sort_key_index_roundtrip() {
        for i in 0..4 {
            assert_eq!(sort_key_to_index(sort_key_from_index(i)), i);
        }
        assert_eq!(sort_key_from_index(99), SortKey::Abbr);
    }

    #[test]
    fn exclude_list_rejects_blank_and_case_duplicates() {
        let mut l = vec!["Firefox".to_string()];
        assert!(!add_exclude(&mut l, "  "));
        assert!(!add_exclude(&mut l, "firefox"));
        assert!(add_exclude(&mut l, " gnome-terminal "));
        assert_eq!(l, ["Firefox", "gnome-terminal"]);
    }

    #[test]
    fn hotkey_validation_uses_engine_parser() {
        let ok = vec!["Ctrl+Alt+S".to_string(), "Shift+Backspace".to_string()];
        assert_eq!(invalid_hotkeys(&ok), [] as [std::string::String; 0]);
        let mixed = vec!["Ctrl+Alt+S".to_string(), "Ctrl+Bogus+".to_string()];
        assert_eq!(invalid_hotkeys(&mixed), ["Ctrl+Bogus+"]);
        // 비운 목록은 옵트아웃이라 오류가 아니다.
        assert_eq!(invalid_hotkeys(&[]), [] as [std::string::String; 0]);
    }

    #[test]
    fn expand_path_handles_home_and_blank() {
        assert!(expand_path("   ").is_none());
        assert_eq!(expand_path(" /tmp/a.tsv ").unwrap(), std::path::PathBuf::from("/tmp/a.tsv"));
        if let Some(h) = home_dir() {
            assert_eq!(expand_path("~/x.tsv").unwrap(), h.join("x.tsv"));
        }
    }

    #[test]
    fn selection_is_trimmed_and_capped() {
        assert_eq!(selection_for_abbr("  주소 \n"), "주소");
        assert_eq!(selection_for_abbr("").len(), 0);
        let long = "가".repeat(SELECTION_MAX_CHARS + 10);
        assert_eq!(selection_for_abbr(&long).chars().count(), SELECTION_MAX_CHARS);
    }

    #[test]
    fn date_zero_is_dash() {
        assert_eq!(fmt_date(0), "-");
        assert_eq!(fmt_date(1_700_000_000).len(), 10);
    }
}
