//! 한자 사용자 사전 화면

use std::cell::RefCell;
use super::{SettingsWindow, Tr};
use std::rc::Rc;
use std::time::{Duration, SystemTime};
use slint::{ComponentHandle, Model, SharedString, StandardListViewItem, VecModel};
use unim::hanja::{EntryError, HanjaUserDict, HanjaUserEntry, LoadError};
use unim::input_engine::HANJA_MAX_KEY_CHARS;
use super::DeleteSnapshot;
use super::atf_page::show_undo_toast;

// ───────────────────────── 한자 사용자 사전 ─────────────────────────
//
// 규칙(HANJA_USERDICT_SPEC §6·§8): 화면용 사본(`HanjaPage::dict`)은 **표시·검증 전용**이다.
// 쓰기는 항상 디스크에서 다시 읽어(`load_default`) 그 사본에 적용하고 저장한다. 행은
// 인덱스가 아니라 `(한글, 한자)` 쌍으로 찾는다. 읽을 수 없는 파일은 절대 덮어쓰지 않는다.
// 항목 내용(한글·한자·뜻)은 로그에 남기지 않는다 — 이 모듈은 아무것도 출력하지 않는다.

/// 파일 서명(mtime, 길이). 파일이 없으면 `None`.
pub(super) type HanjaSig = Option<(SystemTime, u64)>;

pub(super) struct HanjaPage {
    /// 마지막으로 읽은 내용(표시·검증용). 읽기 실패 시 빈 사전.
    pub(super) dict: HanjaUserDict,
    /// 폼이 묶여 있는 행의 (표시 위치, 선택 시점 전체 스냅샷). `Some` 이면 [고친 내용 저장] 대상.
    pub(super) editing: Option<(usize, HanjaUserEntry)>,
    pub(super) sig: HanjaSig,
    pub(super) model: Rc<VecModel<StandardListViewItem>>,
}

pub(super) type HanjaState = Rc<RefCell<HanjaPage>>;

/// 화면에 보이던 행(`shown_idx`, 스냅샷 `snap`)이 방금 읽은 사전의 어느 위치인지 찾는다.
/// 같은 (한글, 한자) 가 여럿이어도 **전체 필드(뜻·`added_at` 포함)가 같은** 항목만 인정한다:
/// 표시 위치의 항목이 스냅샷과 완전히 같으면 그것, 아니면 완전히 같은 마지막 항목, 없으면 `None`.
fn hanja_locate(d: &HanjaUserDict, shown_idx: usize, snap: &HanjaUserEntry) -> Option<usize> {
    if d.entries.get(shown_idx) == Some(snap) {
        return Some(shown_idx);
    }
    d.entries.iter().rposition(|e| e == snap)
}

pub(super) fn hanja_file_sig() -> HanjaSig {
    let path = HanjaUserDict::default_path()?;
    let md = std::fs::metadata(path).ok()?;
    Some((md.modified().ok()?, md.len()))
}

fn hanja_err_text(tr: &Tr, e: &EntryError) -> String {
    match e {
        EntryError::HangulEmpty => tr.get_hd_err_hangul_empty().to_string(),
        EntryError::HangulNotSyllable { ch, pos } => tr
            .invoke_hd_err_not_syllable(i32::try_from(*pos).unwrap_or(i32::MAX) + 1, ch.to_string().as_str().into())
            .to_string(),
        EntryError::HangulTooLong { len } => tr
            .invoke_hd_err_too_long(i32::try_from(*len).unwrap_or(i32::MAX), i32::try_from(HANJA_MAX_KEY_CHARS).unwrap_or(i32::MAX))
            .to_string(),
        EntryError::HanjaLenMismatch { hangul, hanja } => tr
            .invoke_hd_err_len_mismatch(i32::try_from(*hangul).unwrap_or(i32::MAX), i32::try_from(*hanja).unwrap_or(i32::MAX))
            .to_string(),
        EntryError::HanjaNotHan { ch, pos } => tr
            .invoke_hd_err_not_han(i32::try_from(*pos).unwrap_or(i32::MAX) + 1, ch.to_string().as_str().into())
            .to_string(),
        EntryError::MeaningTooLong { len } => tr
            .invoke_hd_err_meaning_long(i32::try_from(*len).unwrap_or(i32::MAX), i32::try_from(unim::hanja::user_dict::MEANING_MAX_CHARS).unwrap_or(i32::MAX))
            .to_string(),
        EntryError::MeaningControl => tr.get_hd_err_meaning_control().to_string(),
        EntryError::Duplicate => tr.get_hd_err_dup().to_string(),
        EntryError::NotFound => tr.get_hd_err_notfound().to_string(),
    }
}

fn hanja_row_text(tr: &Tr, d: &HanjaUserDict, idx: usize) -> String {
    let e = &d.entries[idx];
    if let Some(err) = d.entry_error(idx) { tr
    .invoke_hd_row_invalid(
        e.hangul.as_str().into(),
        e.hanja.as_str().into(),
        hanja_err_text(tr, &err).as_str().into(),
    )
    .to_string() } else {
        let note = match e.meaning.as_deref() {
            Some(m) if !m.is_empty() => m.to_string(),
            _ => format!("({})", tr.get_hd_meaning_auto()),
        };
        tr.invoke_hd_row(
            e.hangul.as_str().into(),
            e.hanja.as_str().into(),
            note.as_str().into(),
        )
        .to_string()
    }
}

/// 모델을 **제자리에서** 맞춘다. 통째로 바꾸면 목록 스크롤이 맨 위로 튀므로 바뀐 행만
/// 고치고 남는 행을 지운다/덧붙인다(삭제 뒤 스크롤 위치 유지).
fn sync_list_model(model: &VecModel<StandardListViewItem>, rows: Vec<String>) {
    let n = rows.len();
    for (i, text) in rows.into_iter().enumerate() {
        let item = StandardListViewItem::from(SharedString::from(text));
        if i < model.row_count() {
            if model.row_data(i).map(|r| r.text) != Some(item.text.clone()) {
                model.set_row_data(i, item);
            }
        } else {
            model.push(item);
        }
    }
    while model.row_count() > n {
        model.remove(model.row_count() - 1);
    }
}

/// 현재 폼 값 → (메시지, 종류 0/1/2, 추가 가능, 저장 가능). 중복은 화면용 사본으로 본다
/// (실제 쓰기 때 다시 읽어 한 번 더 확인).
fn hanja_form_state(ui: &SettingsWindow, st: &HanjaPage) -> (String, i32, bool, bool) {
    let tr = ui.global::<Tr>();
    let (h, j, m) = (
        ui.get_hanja_hangul().to_string(),
        ui.get_hanja_hanja().to_string(),
        ui.get_hanja_meaning().to_string(),
    );
    if h.trim().is_empty() && j.trim().is_empty() && m.trim().is_empty() {
        return (String::new(), 0, false, false);
    }
    let (h, j, _m) = match HanjaUserDict::validate(&h, &j, Some(&m)) {
        Ok(v) => v,
        // 한글이 비었으면 오류가 아니라 아직 입력 전이다.
        Err(EntryError::HangulEmpty) => {
            return (tr.get_hd_err_hangul_empty().to_string(), 1, false, false)
        }
        // 한자를 한 글자씩 넣는 중 — 모자라기만 하면 진행 안내로 보여 준다.
        Err(EntryError::HanjaLenMismatch { hangul, hanja }) if hanja < hangul => {
            let msg = if hanja == 0 {
                String::new()
            } else {
                tr.invoke_hd_msg_more_hanja(i32::try_from(hangul - hanja).unwrap_or(i32::MAX)).to_string()
            };
            return (msg, 1, false, false);
        }
        Err(e) => return (hanja_err_text(&tr, &e), 2, false, false),
    };
    let editing_idx = st
        .editing
        .as_ref()
        .and_then(|(i, snap)| hanja_locate(&st.dict, *i, snap));
    let same = |e: &HanjaUserEntry| e.hangul == h && e.hanja == j;
    let dup_any = st.dict.entries.iter().any(same);
    let dup_other = st
        .dict
        .entries
        .iter()
        .enumerate()
        .any(|(i, e)| Some(i) != editing_idx && same(e));
    if dup_other {
        return (tr.get_hd_err_dup().to_string(), 2, false, false);
    }
    // [추가] 는 같은 쌍이 이미 있으면(편집 중인 자기 자신 포함) 막고,
    // [고친 내용 저장] 은 편집 대상이 있고 다른 항목과 겹치지 않을 때만 연다.
    (String::new(), 0, !dup_any, editing_idx.is_some())
}

fn hanja_validate(ui: &SettingsWindow, st: &HanjaState) {
    let (msg, kind, can_add, can_save) = hanja_form_state(ui, &st.borrow());
    ui.set_hanja_msg(msg.into());
    ui.set_hanja_msg_kind(kind);
    ui.set_hanja_can_add(can_add);
    ui.set_hanja_can_save(can_save);
}

fn hanja_clear_form(ui: &SettingsWindow, st: &HanjaState) {
    st.borrow_mut().editing = None;
    ui.set_hanja_hangul("".into());
    ui.set_hanja_hanja("".into());
    ui.set_hanja_meaning("".into());
    ui.set_hanja_editing(false);
    hanja_validate(ui, st);
}

/// 디스크에서 다시 읽어 목록·깨짐 상태·개수·편집 대상을 갱신한다. 선택 인덱스는 범위만
/// 보정한다(호출부가 필요하면 덮어쓴다).
pub(super) fn hanja_refresh(ui: &SettingsWindow, st: &HanjaState) {
    let tr = ui.global::<Tr>();
    let sig = hanja_file_sig();
    let loaded = HanjaUserDict::load_default();
    {
        let mut p = st.borrow_mut();
        p.sig = sig;
        match &loaded {
            Ok(d) => {
                p.dict = d.clone();
                ui.set_hanja_corrupt(false);
                ui.set_hanja_corrupt_text("".into());
                ui.set_hanja_can_quarantine(false);
            }
            Err(e) => {
                p.dict = HanjaUserDict::default();
                let path = HanjaUserDict::default_path()
                    .map(|x| x.display().to_string())
                    .unwrap_or_default();
                let text = match e {
                    LoadError::NewerVersion(v) => {
                        tr.invoke_hd_corrupt_newer(i32::from(*v), path.as_str().into())
                    }
                    other => tr.invoke_hd_corrupt_parse(
                        other.to_string().as_str().into(),
                        path.as_str().into(),
                    ),
                };
                ui.set_hanja_corrupt(true);
                ui.set_hanja_corrupt_text(text);
                // 이름 바꿔 보관은 "파싱 실패" 에만(SPEC §8). 새 버전·IO 오류는 읽기 전용 안내.
                ui.set_hanja_can_quarantine(matches!(e, LoadError::Parse { .. }));
            }
        }
        let rows: Vec<String> = (0..p.dict.entries.len())
            .map(|i| hanja_row_text(&tr, &p.dict, i))
            .collect();
        let n = rows.len();
        sync_list_model(&p.model, rows);
        ui.set_hanja_count_text(tr.invoke_hd_count(i32::try_from(n).unwrap_or(i32::MAX)));
        // 편집 대상이 사라졌으면(다른 곳에서 삭제·이름 변경) 폼의 묶임만 푼다(입력값은 둔다).
        let located = p
            .editing
            .as_ref()
            .and_then(|(i, snap)| hanja_locate(&p.dict, *i, snap));
        match (located, p.editing.as_mut()) {
            (Some(i), Some(e)) => e.0 = i,
            _ => p.editing = None,
        }
        ui.set_hanja_editing(p.editing.is_some());
        let sel = ui.get_hanja_selected();
        if sel >= i32::try_from(n).unwrap_or(i32::MAX) {
            ui.set_hanja_selected(i32::try_from(n).unwrap_or(i32::MAX) - 1);
        }
    }
    hanja_validate(ui, st);
}

fn hanja_meaning_arg(ui: &SettingsWindow) -> Option<String> {
    let m = ui.get_hanja_meaning().to_string();
    let m = m.trim();
    (!m.is_empty()).then(|| m.to_string())
}

/// 읽기 실패(깨짐 등) 시 호출부가 쓰기를 중단하고 화면을 깨짐 상태로 돌린다.
pub(super) fn hanja_load_for_write(ui: &SettingsWindow, st: &HanjaState) -> Option<HanjaUserDict> {
    if let Ok(d) = HanjaUserDict::load_default() { Some(d) } else {
        hanja_refresh(ui, st);
        None
    }
}

/// 한자 사용자 사전의 폼 검증·행 선택·추가를 잇는다.
pub(super) fn wire_hanja_form(ui: &SettingsWindow, hanja: &HanjaState) {
    // ── 한자 사용자 사전: 폼 입력 → 실시간 검증 ──
    {
        let ui_weak = ui.as_weak();
        let hanja = hanja.clone();
        ui.on_hanja_form_edited(move || {
            hanja_validate(&ui_weak.unwrap(), &hanja);
        });
    }

    // ── 한자 사용자 사전: 행 선택(-1 = 새로 입력) → 폼에 채움 ──
    {
        let ui_weak = ui.as_weak();
        let hanja = hanja.clone();
        ui.on_hanja_select(move |idx| {
            let ui = ui_weak.unwrap();
            if idx < 0 {
                ui.set_hanja_selected(-1);
                hanja_clear_form(&ui, &hanja);
                return;
            }
            // 선택 시점에 디스크를 다시 읽어, 그 시점의 행 내용으로 폼을 채운다.
            hanja_refresh(&ui, &hanja);
            let entry = hanja.borrow().dict.entries.get(usize::try_from(idx).unwrap_or(usize::MAX)).cloned();
            match entry {
                Some(e) => {
                    ui.set_hanja_hangul(e.hangul.as_str().into());
                    ui.set_hanja_hanja(e.hanja.as_str().into());
                    ui.set_hanja_meaning(e.meaning.clone().unwrap_or_default().as_str().into());
                    hanja.borrow_mut().editing = Some((usize::try_from(idx).unwrap_or(usize::MAX), e));
                    ui.set_hanja_editing(true);
                    hanja_validate(&ui, &hanja);
                }
                None => hanja_clear_form(&ui, &hanja),
            }
        });
    }

    // ── 한자 사용자 사전: 추가 ──
    {
        let ui_weak = ui.as_weak();
        let hanja = hanja.clone();
        ui.on_hanja_add(move || {
            let ui = ui_weak.unwrap();
            let tr = ui.global::<Tr>();
            let Some(mut d) = hanja_load_for_write(&ui, &hanja) else {
                return;
            };
            let (h, j) = (
                ui.get_hanja_hangul().to_string(),
                ui.get_hanja_hanja().to_string(),
            );
            match d.add(&h, &j, hanja_meaning_arg(&ui).as_deref()) {
                Ok(_) => match d.save_default() {
                    Ok(()) => {
                        hanja_refresh(&ui, &hanja);
                        hanja_clear_form(&ui, &hanja);
                        ui.set_hanja_selected(-1);
                        ui.set_status_text(tr.get_hd_added());
                    }
                    Err(e) => ui.set_status_text(tr.invoke_save_failed(e.to_string().as_str().into())),
                },
                Err(e) => {
                    ui.set_status_text(hanja_err_text(&tr, &e).as_str().into());
                    hanja_refresh(&ui, &hanja);
                }
            }
        });
    }
}

/// 읽을 수 없는 한자 사용자 사전 파일을 보관하고 새로 시작하는 단추를 잇는다.
pub(super) fn wire_hanja_quarantine(ui: &SettingsWindow, hanja: &HanjaState) {
    // ── 한자 사용자 사전: 읽을 수 없는 파일 보관(이름만 바꿈) 후 새로 시작 ──
    let ui_weak = ui.as_weak();
    let hanja = hanja.clone();
    ui.on_hanja_quarantine(move || {
        let ui = ui_weak.unwrap();
        let tr = ui.global::<Tr>();
        let Some(path) = HanjaUserDict::default_path() else {
            return;
        };
        // 보관 직전에 다시 확인: 그 사이 고쳐져 읽을 수 있게 됐다면 건드리지 않는다.
        if HanjaUserDict::load(&path).is_ok() {
            hanja_refresh(&ui, &hanja);
            return;
        }
        match HanjaUserDict::quarantine(&path) {
            Ok(_) => {
                hanja_refresh(&ui, &hanja);
                ui.set_status_text(tr.get_hd_quarantined());
            }
            Err(e) => ui.set_status_text(tr.invoke_save_failed(e.to_string().as_str().into())),
        }
    });
}

/// 한자 사용자 사전의 고치기·삭제를 잇는다.
pub(super) fn wire_hanja_edit(
    ui: &SettingsWindow,
    hanja: &HanjaState,
    delete_snapshot: &Rc<RefCell<Option<DeleteSnapshot>>>,
) {
    // ── 한자 사용자 사전: 고친 내용 저장(편집 대상 쌍으로 찾아서) ──
    {
        let ui_weak = ui.as_weak();
        let hanja = hanja.clone();
        ui.on_hanja_save_edit(move || {
            let ui = ui_weak.unwrap();
            let tr = ui.global::<Tr>();
            let Some((shown_idx, snap)) = hanja.borrow().editing.clone() else {
                return;
            };
            let Some(mut d) = hanja_load_for_write(&ui, &hanja) else {
                return;
            };
            let Some(idx) = hanja_locate(&d, shown_idx, &snap) else {
                hanja_refresh(&ui, &hanja);
                ui.set_status_text(tr.get_hd_gone());
                return;
            };
            let (h, j) = (
                ui.get_hanja_hangul().to_string(),
                ui.get_hanja_hanja().to_string(),
            );
            match d.update_at(idx, &h, &j, hanja_meaning_arg(&ui).as_deref()) {
                Ok(()) => match d.save_default() {
                    Ok(()) => {
                        // 저장된 값(다듬은 값)으로 편집 대상을 갱신하고 폼도 그 값으로 맞춘다.
                        let e = d.entries[idx].clone();
                        ui.set_hanja_hangul(e.hangul.as_str().into());
                        ui.set_hanja_hanja(e.hanja.as_str().into());
                        ui.set_hanja_meaning(e.meaning.clone().unwrap_or_default().as_str().into());
                        hanja.borrow_mut().editing = Some((idx, e));
                        hanja_refresh(&ui, &hanja);
                        ui.set_hanja_selected(i32::try_from(idx).unwrap_or(i32::MAX));
                        ui.set_status_text(tr.get_hd_saved());
                    }
                    Err(e) => ui.set_status_text(tr.invoke_save_failed(e.to_string().as_str().into())),
                },
                Err(e) => {
                    ui.set_status_text(hanja_err_text(&tr, &e).as_str().into());
                    hanja_refresh(&ui, &hanja);
                }
            }
        });
    }

    // ── 한자 사용자 사전: 삭제 — 확인 없이, 되돌리기 토스트. 같은 자리 행으로 선택 이동 ──
    {
        let ui_weak = ui.as_weak();
        let hanja = hanja.clone();
        let delete_snapshot = delete_snapshot.clone();
        ui.on_hanja_remove(move |idx| {
            let ui = ui_weak.unwrap();
            let tr = ui.global::<Tr>();
            // 화면에 보이던 행(위치 + 전체 스냅샷)을 잡아 두고, 디스크를 다시 읽어
            // 그 행과 완전히 같은 항목만 지운다(같은 쌍의 다른 항목을 건드리지 않는다).
            let shown_idx = usize::try_from(idx).unwrap_or(usize::MAX);
            let shown = hanja.borrow().dict.entries.get(shown_idx).cloned();
            let Some(shown) = shown else {
                return;
            };
            let Some(mut d) = hanja_load_for_write(&ui, &hanja) else {
                return;
            };
            let Some(pos) = hanja_locate(&d, shown_idx, &shown) else {
                hanja_refresh(&ui, &hanja);
                ui.set_status_text(tr.get_hd_gone());
                return;
            };
            let Some(removed) = d.remove_at(pos) else {
                return;
            };
            match d.save_default() {
                Ok(()) => {
                    // 되돌리기 판단용: 삭제 직후 파일 서명(그 뒤 바뀌었는지 본다).
                    *delete_snapshot.borrow_mut() =
                        Some(DeleteSnapshot::HanjaDict(removed, pos, hanja_file_sig()));
                    hanja_refresh(&ui, &hanja);
                    hanja_clear_form(&ui, &hanja);
                    // 목록 위치 유지: 지운 자리의 다음 행(마지막이었으면 앞 행)을 선택해 둔다.
                    let n = i32::try_from(hanja.borrow().dict.entries.len()).unwrap_or(i32::MAX);
                    ui.set_hanja_selected(if n == 0 { -1 } else { (i32::try_from(pos).unwrap_or(i32::MAX)).min(n - 1) });
                    ui.set_status_text(tr.get_hd_removed());
                    show_undo_toast(&ui, tr.get_hd_removed());
                }
                Err(e) => ui.set_status_text(tr.invoke_save_failed(e.to_string().as_str().into())),
            }
        });
    }

}

/// 한자 사용자 사전 파일을 2초마다 살펴 바깥 변경을 반영하는 타이머. 창이 사는 동안 쥐고 있어야 한다.
pub(super) fn start_hanja_poll(ui: &SettingsWindow, hanja: &HanjaState) -> slint::Timer {
    let hanja_timer = slint::Timer::default();
    {
        let ui_weak = ui.as_weak();
        let hanja = hanja.clone();
        hanja_timer.start(slint::TimerMode::Repeated, Duration::from_secs(2), move || {
            let Some(ui) = ui_weak.upgrade() else {
                return;
            };
            if hanja_file_sig() != hanja.borrow().sig {
                hanja_refresh(&ui, &hanja);
            }
        });
    }
    hanja_timer
}
