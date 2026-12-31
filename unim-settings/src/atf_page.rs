//! 오타 교정 사전·억제 단어 화면

use std::cell::RefCell;
use super::{SettingsWindow, Tr};
use std::rc::Rc;
use slint::{ComponentHandle, ModelRc, SharedString, StandardListViewItem, VecModel};
use unim::config::{
    AtfMethod, AutoTypeFixConfig, Config,
    AUTO_TYPEFIX_ENG_MIN_LENGTH_MAX, AUTO_TYPEFIX_ENG_MIN_LENGTH_MIN,
    AUTO_TYPEFIX_KOR_THRESHOLD_MAX, AUTO_TYPEFIX_KOR_THRESHOLD_MIN,
    AUTO_TYPEFIX_OBSERVATION_TIMEOUT_MAX, AUTO_TYPEFIX_OBSERVATION_TIMEOUT_MIN,
    AUTO_TYPEFIX_TENTATIVE_EXPIRY_MAX, AUTO_TYPEFIX_TENTATIVE_EXPIRY_MIN,
    AUTO_TYPEFIX_TIME_WINDOW_MAX, AUTO_TYPEFIX_TIME_WINDOW_MIN,
};
use unim::typefix_blacklist::{Blacklist, BlacklistEntry, Direction, EntryStatus};
use unim::typefix_userdict::{ReverseWord, UserDictionary};
use super::{DeleteSnapshot, UNDO_WINDOW_MS};
use super::key_check::split_keys;
use super::persist::{SaveOutcome, persist_and_report};
use super::presets::apply_atf_preset;

fn fmt_blacklist(tr: &Tr, e: &BlacklistEntry) -> String {
    let dir = match e.direction {
        Direction::Forward => tr.get_dir_forward(),
        Direction::Reverse => tr.get_dir_reverse(),
    };
    let st = match e.status {
        EntryStatus::Tentative => tr.get_st_tentative(),
        EntryStatus::Confirmed => tr.get_st_confirmed(),
        EntryStatus::Inactive => tr.get_st_inactive(),
    };
    // 리눅스 GUI 미러링: 교정 결과(한글형)를 계산해 "원본 → 변환" 병기(단어 저장 안 함).
    // Forward(영→한): 입력 영문 ascii → 교정 한글 / Reverse(한→영): 입력 한글 → 교정 영문.
    let korean = unim::typefix::eng_to_kor(&e.ascii, &e.korean_layout, &e.english_layout);
    let pair = match e.direction {
        Direction::Forward => format!("{} → {}", e.ascii, korean),
        Direction::Reverse => format!("{} → {}", korean, e.ascii),
    };
    tr.invoke_blacklist_entry(pair.as_str().into(), dir, st, i32::try_from(e.hit_count).unwrap_or(i32::MAX))
        .to_string()
}

fn fmt_userdict(w: &ReverseWord) -> String {
    match &w.note {
        Some(n) if !n.is_empty() => format!("{} — {n}", w.word),
        _ => w.word.clone(),
    }
}

/// `AutoTypeFix` 설정 → UI 프로퍼티 일괄 반영. 초기 주입·프리셋 적용·기본값
/// 복원·되돌리기 네 경로에서 공통 사용(중복 제거, 값 동기화 누락 방지).
pub(super) fn push_atf_to_ui(ui: &SettingsWindow, a: &AutoTypeFixConfig) {
    push_atf_controls_to_ui(ui, a);
    // 토글 단축키 3종 (옵트인) — 빈 목록이면 빈 문자열로 노출.
    ui.set_atf_toggle_enabled_keys(a.toggle_enabled_keys.join(", ").into());
    ui.set_atf_toggle_forward_keys(a.toggle_forward_keys.join(", ").into());
    ui.set_atf_toggle_reverse_keys(a.toggle_reverse_keys.join(", ").into());
}

/// [`push_atf_to_ui`] 에서 글 칸(단축키)을 뺀 스위치·슬라이더만 채운다.
pub(super) fn push_atf_controls_to_ui(ui: &SettingsWindow, a: &AutoTypeFixConfig) {
    ui.set_atf_enabled(a.enabled);
    ui.set_atf_model(a.method == AtfMethod::Model);
    ui.set_atf_keyless(a.keyless);
    ui.set_atf_forward(a.forward);
    ui.set_atf_reverse(a.reverse);
    // 수치 항목은 Slider(값 라벨 병기) 와 양방향 바인딩하므로 float 로 노출한다.
    // Rust 는 저장 시 반올림해 정수 config 필드로 되돌린다(모아치기 슬라이더와 동일 패턴).
    ui.set_atf_kor_threshold(f32::from(a.kor_syllable_threshold));
    ui.set_atf_eng_min_length(f32::from(a.eng_word_min_length));
    ui.set_atf_forward_window(unim_num::u32_to_f32(a.forward_time_window_ms));
    ui.set_atf_reverse_window(unim_num::u32_to_f32(a.reverse_time_window_ms));
    ui.set_atf_tentative_expiry(f32::from(a.tentative_expiry_hours));
    ui.set_atf_observation_timeout(f32::from(a.observation_timeout_secs));
    ui.set_atf_skip_english_word(a.suppress.english_word);
    ui.set_atf_skip_complete_syllable(a.suppress.complete_syllable);
    ui.set_atf_rollback_detection(a.suppress.rollback);
    ui.set_atf_user_dict_enabled(a.user_dict.enabled);
}

/// 삭제·복원 직후의 되돌리기 토스트를 띄운다(이미 떠 있으면 남은 시간을 다시 채운다).
pub(super) fn show_undo_toast(ui: &SettingsWindow, message: SharedString) {
    ui.set_toast_message(message);
    ui.set_toast_undoable(true);
    ui.set_toast_remaining_ms(UNDO_WINDOW_MS);
    ui.set_toast_visible(true);
}

/// 억제 단어 목록의 상태별 개수 (확정, 임시, 비활성) — 삭제 확인창 상세 행용.
pub(super) fn blacklist_status_counts(entries: &[BlacklistEntry]) -> (i32, i32, i32) {
    let mut c = (0, 0, 0);
    for e in entries {
        match e.status {
            EntryStatus::Confirmed => c.0 += 1,
            EntryStatus::Tentative => c.1 += 1,
            EntryStatus::Inactive => c.2 += 1,
        }
    }
    c
}

pub(super) fn refresh_blacklist(ui: &SettingsWindow, bl: &Blacklist) {
    let tr = ui.global::<Tr>();
    let (confirmed, tentative, inactive) = blacklist_status_counts(&bl.entries);
    ui.set_bl_count_confirmed(confirmed);
    ui.set_bl_count_tentative(tentative);
    ui.set_bl_count_inactive(inactive);
    let items: Vec<StandardListViewItem> = bl
        .entries
        .iter()
        .map(|e| StandardListViewItem::from(SharedString::from(fmt_blacklist(&tr, e))))
        .collect();
    ui.set_blacklist_model(ModelRc::new(VecModel::from(items)));
    ui.set_atf_bl_corrupt_text(if bl.is_unreadable() {
        tr.invoke_atf_file_corrupt(path_text(Blacklist::default_path()).as_str().into())
    } else {
        "".into()
    });
}

fn path_text(p: Option<std::path::PathBuf>) -> String {
    p.map(|x| x.display().to_string()).unwrap_or_default()
}

/// 저장 실패 안내. 읽을 수 없는 파일 때문이면 경로와 함께 그렇게 알린다(배너도 함께 뜬다).
fn report_atf_save_err(ui: &SettingsWindow, e: &std::io::Error, path: Option<std::path::PathBuf>) {
    let tr = ui.global::<Tr>();
    if unim::atomic_io::is_unreadable_err(e) {
        ui.set_status_text(tr.invoke_atf_file_corrupt(path_text(path).as_str().into()));
    } else {
        ui.set_status_text(tr.invoke_save_failed(e.to_string().as_str().into()));
    }
}

/// 새로 읽은 억제 단어를 저장하고 표시본을 맞춘다. 실패하면 디스크 상태로 되돌리고 안내한다.
pub(super) fn bl_commit(ui: &SettingsWindow, slot: &mut Blacklist, mut fresh: Blacklist) -> bool {
    let ok = match fresh.save_to_default_path() {
        Ok(()) => {
            *slot = fresh;
            true
        }
        Err(e) => {
            *slot = Blacklist::load_from_default_path();
            report_atf_save_err(ui, &e, Blacklist::default_path());
            false
        }
    };
    refresh_blacklist(ui, slot);
    ok
}

pub(super) fn ud_commit(ui: &SettingsWindow, slot: &mut UserDictionary, mut fresh: UserDictionary) -> bool {
    let ok = match fresh.save_to_default_path() {
        Ok(()) => {
            *slot = fresh;
            true
        }
        Err(e) => {
            *slot = UserDictionary::load_from_default_path();
            report_atf_save_err(ui, &e, UserDictionary::default_path());
            false
        }
    };
    refresh_userdict(ui, slot);
    ok
}

/// 행에 보인 억제 단어 항목(ascii·방향·자판 조합)의 현재 파일 속 위치.
fn bl_find(bl: &Blacklist, shown: &BlacklistEntry) -> Option<usize> {
    bl.entries.iter().position(|e| {
        e.ascii == shown.ascii
            && e.direction == shown.direction
            && e.korean_layout == shown.korean_layout
            && e.english_layout == shown.english_layout
    })
}

/// 행에 보인 사용자 사전 항목(단어·메모·등록 시각 전부 일치)의 현재 파일 속 위치.
fn ud_find(ud: &UserDictionary, shown: &ReverseWord) -> Option<usize> {
    ud.reverse_words
        .iter()
        .position(|e| e.word == shown.word && e.note == shown.note && e.added_at == shown.added_at)
}

pub(super) fn refresh_userdict(ui: &SettingsWindow, ud: &UserDictionary) {
    let items: Vec<StandardListViewItem> = ud
        .reverse_words
        .iter()
        .map(|w| StandardListViewItem::from(SharedString::from(fmt_userdict(w))))
        .collect();
    ui.set_userdict_model(ModelRc::new(VecModel::from(items)));
    let tr = ui.global::<Tr>();
    ui.set_atf_ud_corrupt_text(if ud.is_unreadable() {
        tr.invoke_atf_file_corrupt(path_text(UserDictionary::default_path()).as_str().into())
    } else {
        "".into()
    });
}

/// 오타 교정 카드의 화면 값을 설정으로 옮긴다.
pub(super) fn pull_atf_from_ui(ui: &SettingsWindow, a: &mut AutoTypeFixConfig) {
    a.enabled = ui.get_atf_enabled();
    a.method = if ui.get_atf_model() {
        AtfMethod::Model
    } else {
        AtfMethod::Rules
    };
    a.keyless = ui.get_atf_keyless();
    a.forward = ui.get_atf_forward();
    a.reverse = ui.get_atf_reverse();
    // Slider 는 float 값을 주므로 반올림 후 정수 범위로 clamp 한다.
    a.kor_syllable_threshold = unim_num::f32_to_u8(ui.get_atf_kor_threshold().round())
        .clamp(AUTO_TYPEFIX_KOR_THRESHOLD_MIN, AUTO_TYPEFIX_KOR_THRESHOLD_MAX);
    a.eng_word_min_length = unim_num::f32_to_u8(ui.get_atf_eng_min_length().round())
        .clamp(AUTO_TYPEFIX_ENG_MIN_LENGTH_MIN, AUTO_TYPEFIX_ENG_MIN_LENGTH_MAX);
    a.forward_time_window_ms = unim_num::f32_to_u32(ui.get_atf_forward_window().round())
        .clamp(AUTO_TYPEFIX_TIME_WINDOW_MIN, AUTO_TYPEFIX_TIME_WINDOW_MAX);
    a.reverse_time_window_ms = unim_num::f32_to_u32(ui.get_atf_reverse_window().round())
        .clamp(AUTO_TYPEFIX_TIME_WINDOW_MIN, AUTO_TYPEFIX_TIME_WINDOW_MAX);
    a.tentative_expiry_hours = unim_num::f32_to_u16(ui.get_atf_tentative_expiry().round())
        .clamp(AUTO_TYPEFIX_TENTATIVE_EXPIRY_MIN, AUTO_TYPEFIX_TENTATIVE_EXPIRY_MAX);
    a.observation_timeout_secs = unim_num::f32_to_u8(ui.get_atf_observation_timeout().round()).clamp(
        AUTO_TYPEFIX_OBSERVATION_TIMEOUT_MIN,
        AUTO_TYPEFIX_OBSERVATION_TIMEOUT_MAX,
    );
    a.suppress.english_word = ui.get_atf_skip_english_word();
    a.suppress.complete_syllable = ui.get_atf_skip_complete_syllable();
    a.suppress.rollback = ui.get_atf_rollback_detection();
    a.user_dict.enabled = ui.get_atf_user_dict_enabled();
    // 토글 단축키 3종 — 빈 목록 허용(옵트인, 비우면 사용 안 함).
    a.toggle_enabled_keys = split_keys(&ui.get_atf_toggle_enabled_keys());
    a.toggle_forward_keys = split_keys(&ui.get_atf_toggle_forward_keys());
    a.toggle_reverse_keys = split_keys(&ui.get_atf_toggle_reverse_keys());
}

/// 오타 교정 강도 프리셋과 기본값 복원을 잇는다.
pub(super) fn wire_atf(
    ui: &SettingsWindow,
    config: &Rc<RefCell<Config>>,
    delete_snapshot: &Rc<RefCell<Option<DeleteSnapshot>>>,
) {
    // ── 오타 교정 강도 프리셋 (보수적/표준/적극적) 일괄 적용 ──
    {
        let ui_weak = ui.as_weak();
        let config = config.clone();
        ui.on_atf_apply_preset(move |preset| {
            let ui = ui_weak.unwrap();
            let tr = ui.global::<Tr>();
            let mut cfg = config.borrow_mut();
            let prev = cfg.engine.auto_typefix.clone();
            apply_atf_preset(&mut cfg.engine.auto_typefix, preset);
            push_atf_to_ui(&ui, &cfg.engine.auto_typefix);
            let name = match preset {
                0 => tr.get_strength_conservative(),
                2 => tr.get_strength_aggressive(),
                _ => tr.get_strength_standard(),
            };
            if persist_and_report(&ui, &cfg, "atf_preset", tr.invoke_strength_applied(name))
                == SaveOutcome::Failed
            {
                cfg.engine.auto_typefix = prev;
                push_atf_to_ui(&ui, &cfg.engine.auto_typefix);
            }
        });
    }

    // ── 오타 교정 기본값으로 복원 (+ 5초 되돌리기 토스트, WCAG 3.3.4) ──
    {
        let ui_weak = ui.as_weak();
        let config = config.clone();
        let delete_snapshot = delete_snapshot.clone();
        ui.on_atf_restore_defaults(move || {
            let ui = ui_weak.unwrap();
            let tr = ui.global::<Tr>();
            let mut cfg = config.borrow_mut();
            let prev = std::mem::take(&mut cfg.engine.auto_typefix);
            push_atf_to_ui(&ui, &cfg.engine.auto_typefix);
            // 저장되지 않았으면(반려·실패) 복원 성공 토스트를 띄우지 않는다 — 상태줄의 오류를 가리지 않게.
            match persist_and_report(&ui, &cfg, "atf_restore_defaults", tr.get_atf_restored()) {
                SaveOutcome::Saved => {
                    // 복원 직전 값을 스냅샷 → 되돌리기로 원상 복구 가능.
                    *delete_snapshot.borrow_mut() = Some(DeleteSnapshot::AtfDefaults(prev));
                    show_undo_toast(&ui, tr.get_atf_restored());
                }
                SaveOutcome::Rejected => {}
                SaveOutcome::Failed => {
                    cfg.engine.auto_typefix = prev;
                    push_atf_to_ui(&ui, &cfg.engine.auto_typefix);
                }
            }
        });
    }
}

/// 억제 단어 목록의 삭제·확정·모두 삭제를 잇는다.
pub(super) fn wire_blacklist(
    ui: &SettingsWindow,
    blacklist: &Rc<RefCell<Blacklist>>,
    delete_snapshot: &Rc<RefCell<Option<DeleteSnapshot>>>,
) {
    // ── 억제 단어 삭제 (개별) — 삭제 직전 스냅샷 후 되돌리기 토스트 노출 ──
    {
        let ui_weak = ui.as_weak();
        let blacklist = blacklist.clone();
        let delete_snapshot = delete_snapshot.clone();
        ui.on_blacklist_remove(move |idx| {
            let ui = ui_weak.unwrap();
            let tr = ui.global::<Tr>();
            let mut bl = blacklist.borrow_mut();
            // 순번이 아니라 행에 보인 항목 자체를 파일에서 다시 찾아 지운다(CLI·데몬이 바꿨을 수 있음).
            let Some(shown) = (idx >= 0).then(|| bl.entries.get(usize::try_from(idx).unwrap_or(usize::MAX)).cloned()).flatten()
            else {
                return;
            };
            let mut fresh = Blacklist::load_from_default_path();
            let Some(i) = bl_find(&fresh, &shown) else {
                *bl = fresh;
                refresh_blacklist(&ui, &bl);
                ui.set_status_text(tr.get_atf_gone());
                return;
            };
            // I6: 삭제 직전 전체 목록을 스냅샷(복원 시 그대로 되돌림).
            let snap = fresh.clone();
            fresh.remove(i);
            if bl_commit(&ui, &mut bl, fresh) {
                *delete_snapshot.borrow_mut() = Some(DeleteSnapshot::Blacklist(snap));
                ui.set_status_text(tr.get_bl_removed());
                show_undo_toast(&ui, tr.get_bl_removed());
            }
        });
    }
    // ── 억제 단어 영구 활성 (선택) — Tentative→확정 / Inactive→재활성(확정) ──
    // 리눅스 GUI 의 Tentative "확정"·Inactive "재활성화(확정)" 버튼을 단일 버튼으로 통합.
    // StandardListView 는 행내 버튼 불가라 선택 인덱스 기반. 인덱스는 entries 순서와 1:1.
    {
        let ui_weak = ui.as_weak();
        let blacklist = blacklist.clone();
        ui.on_blacklist_confirm(move |idx| {
            let ui = ui_weak.unwrap();
            let tr = ui.global::<Tr>();
            let mut bl = blacklist.borrow_mut();
            let Some(shown) = (idx >= 0).then(|| bl.entries.get(usize::try_from(idx).unwrap_or(usize::MAX)).cloned()).flatten()
            else {
                return;
            };
            let mut fresh = Blacklist::load_from_default_path();
            let Some(i) = bl_find(&fresh, &shown) else {
                *bl = fresh;
                refresh_blacklist(&ui, &bl);
                ui.set_status_text(tr.get_atf_gone());
                return;
            };
            match fresh.entries[i].status {
                // 억제를 영구 확정한다. 이미 Confirmed(영구 활성)면 no-op.
                EntryStatus::Tentative => fresh.promote_to_confirmed(i),
                EntryStatus::Inactive => fresh.reactivate_as_confirmed(i),
                EntryStatus::Confirmed => return,
            }
            if !bl_commit(&ui, &mut bl, fresh) {
                return;
            }
            // 확정(영구 활성)은 되돌리기(undo) 대상이 아니므로 status_text 만 갱신한다.
            // undo 토스트(set_toast_visible)를 재사용하면 confirm 이 delete_snapshot 을
            // 만들지 않아, 직전 삭제 스냅샷이 남아있을 때 "되돌리기" 클릭 시 삭제가 부활하고
            // confirm 이 소실된다(D1). undo 토스트는 삭제/모두삭제 전용.
            ui.set_status_text(tr.get_bl_confirmed());
        });
    }
    // ── 억제 단어 모두 삭제 확인창을 열기 직전 — 디스크를 다시 읽어 개수를 최신으로 맞춘다 ──
    // (삭제 자체가 디스크 기준이라 창에 보이는 개수와 지워질 개수가 어긋나지 않게)
    {
        let ui_weak = ui.as_weak();
        let blacklist = blacklist.clone();
        ui.on_blacklist_clear_prepare(move || {
            let ui = ui_weak.unwrap();
            let mut bl = blacklist.borrow_mut();
            *bl = Blacklist::load_from_default_path();
            refresh_blacklist(&ui, &bl);
        });
    }
    // ── 억제 단어 모두 삭제 (확인 다이얼로그 통과 후 호출) ──
    {
        let ui_weak = ui.as_weak();
        let blacklist = blacklist.clone();
        let delete_snapshot = delete_snapshot.clone();
        ui.on_blacklist_clear(move || {
            let ui = ui_weak.unwrap();
            let tr = ui.global::<Tr>();
            let mut bl = blacklist.borrow_mut();
            let mut fresh = Blacklist::load_from_default_path();
            if fresh.entries.is_empty() {
                *bl = fresh;
                refresh_blacklist(&ui, &bl);
                return;
            }
            // I6: 삭제 직전 전체 목록을 스냅샷.
            let snap = fresh.clone();
            fresh.entries.clear();
            if bl_commit(&ui, &mut bl, fresh) {
                *delete_snapshot.borrow_mut() = Some(DeleteSnapshot::Blacklist(snap));
                ui.set_status_text(tr.get_bl_cleared());
                show_undo_toast(&ui, tr.get_bl_cleared());
            }
        });
    }
}

/// 사용자 사전의 추가·삭제를 잇는다.
pub(super) fn wire_userdict(
    ui: &SettingsWindow,
    userdict: &Rc<RefCell<UserDictionary>>,
    delete_snapshot: &Rc<RefCell<Option<DeleteSnapshot>>>,
) {
    // ── 사용자 사전 추가 ──
    {
        let ui_weak = ui.as_weak();
        let userdict = userdict.clone();
        ui.on_userdict_add(move || {
            let ui = ui_weak.unwrap();
            let tr = ui.global::<Tr>();
            let word = ui.get_userdict_new_word().to_string();
            let word = word.trim();
            if word.is_empty() {
                return;
            }
            let note = ui.get_userdict_new_note().to_string();
            let note = note.trim();
            let note = if note.is_empty() {
                None
            } else {
                Some(note.to_string())
            };
            let mut ud = userdict.borrow_mut();
            let mut fresh = UserDictionary::load_from_default_path();
            if fresh.add(word, note) {
                if ud_commit(&ui, &mut ud, fresh) {
                    ui.set_userdict_new_word("".into());
                    ui.set_userdict_new_note("".into());
                    ui.set_status_text(tr.get_ud_added());
                }
            } else {
                *ud = fresh;
                refresh_userdict(&ui, &ud);
                if !ud.is_unreadable() {
                    ui.set_status_text(tr.get_ud_dup());
                }
            }
        });
    }

    // ── 사용자 사전 삭제 (개별) — 삭제 직전 스냅샷 후 되돌리기 토스트 노출 ──
    {
        let ui_weak = ui.as_weak();
        let userdict = userdict.clone();
        let delete_snapshot = delete_snapshot.clone();
        ui.on_userdict_remove(move |idx| {
            let ui = ui_weak.unwrap();
            let tr = ui.global::<Tr>();
            let mut ud = userdict.borrow_mut();
            let Some(shown) =
                (idx >= 0).then(|| ud.reverse_words.get(usize::try_from(idx).unwrap_or(usize::MAX)).cloned()).flatten()
            else {
                return;
            };
            let mut fresh = UserDictionary::load_from_default_path();
            let Some(i) = ud_find(&fresh, &shown) else {
                *ud = fresh;
                refresh_userdict(&ui, &ud);
                ui.set_status_text(tr.get_atf_gone());
                return;
            };
            // I6: 삭제 직전 전체 목록을 스냅샷.
            let snap = fresh.clone();
            fresh.remove_at(i);
            if ud_commit(&ui, &mut ud, fresh) {
                *delete_snapshot.borrow_mut() = Some(DeleteSnapshot::Userdict(snap));
                ui.set_status_text(tr.get_ud_removed());
                show_undo_toast(&ui, tr.get_ud_removed());
            }
        });
    }
}

/// 깨진 억제 단어·사용자 사전 파일의 보관을 잇는다.
pub(super) fn wire_atf_quarantine(
    ui: &SettingsWindow,
    blacklist: &Rc<RefCell<Blacklist>>,
    userdict: &Rc<RefCell<UserDictionary>>,
) {
    // ── 억제 단어·자동 교정 사전: 깨진 파일 보관하고 새로 시작 ──
    {
        let ui_weak = ui.as_weak();
        let blacklist = blacklist.clone();
        ui.on_blacklist_quarantine(move || {
            let ui = ui_weak.unwrap();
            let tr = ui.global::<Tr>();
            let Some(path) = Blacklist::default_path() else {
                return;
            };
            // 보관 직전에 다시 확인: 그 사이 고쳐져 읽을 수 있게 됐다면 건드리지 않는다.
            if !Blacklist::load_from_path(&path).is_unreadable() {
                *blacklist.borrow_mut() = Blacklist::load_from_default_path();
                refresh_blacklist(&ui, &blacklist.borrow());
                return;
            }
            match Blacklist::quarantine(&path) {
                Ok(_) => {
                    *blacklist.borrow_mut() = Blacklist::load_from_default_path();
                    refresh_blacklist(&ui, &blacklist.borrow());
                    ui.set_status_text(tr.get_atf_quarantined());
                }
                Err(e) => ui.set_status_text(tr.invoke_save_failed(e.to_string().as_str().into())),
            }
        });
    }
    {
        let ui_weak = ui.as_weak();
        let userdict = userdict.clone();
        ui.on_userdict_quarantine(move || {
            let ui = ui_weak.unwrap();
            let tr = ui.global::<Tr>();
            let Some(path) = UserDictionary::default_path() else {
                return;
            };
            if !UserDictionary::load_from_path(&path).is_unreadable() {
                *userdict.borrow_mut() = UserDictionary::load_from_default_path();
                refresh_userdict(&ui, &userdict.borrow());
                return;
            }
            match UserDictionary::quarantine(&path) {
                Ok(_) => {
                    *userdict.borrow_mut() = UserDictionary::load_from_default_path();
                    refresh_userdict(&ui, &userdict.borrow());
                    ui.set_status_text(tr.get_atf_quarantined());
                }
                Err(e) => ui.set_status_text(tr.invoke_save_failed(e.to_string().as_str().into())),
            }
        });
    }
}
