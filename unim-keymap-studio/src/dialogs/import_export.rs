//! JSON 내보내기(Ctrl+E) / 가져오기(Ctrl+I) — gtk::FileDialog 사용.

use std::rc::Rc;

use gtk4::prelude::*;
use gtk4::{self as gtk, gio};

use unim::keystroke::profile::parse_profile_str;
use unim_keymap_common::{save_profile_json, serializable::to_pretty_json, validate_profile};

use crate::helpers::name_validator::{conflict_message_key, validate_new_name, NameConflict};
use crate::state::SharedAppState;

fn parent_window(parent: &impl IsA<gtk::Widget>) -> Option<gtk::Window> {
    parent.root().and_then(|r| r.downcast::<gtk::Window>().ok())
}

/// 현재 자판을 임의 경로 .json 으로 내보낸다.
pub fn export(parent: &impl IsA<gtk::Widget>, state: SharedAppState) {
    let buf = match state.editor.borrow().as_ref() {
        Some(ed) => ed.to_save_profile(),
        None => return,
    };
    let json = match to_pretty_json(&buf) {
        Ok(j) => j,
        Err(e) => {
            state.toast(&rust_i18n::t!("toast_save_failed", err = e.to_string()));
            return;
        }
    };

    let dialog = gtk::FileDialog::builder()
        .title(rust_i18n::t!("menu_export_json"))
        .initial_name(format!("{}.json", buf.name))
        .build();
    let window = parent_window(parent);
    let state = state.clone();
    dialog.save(window.as_ref(), gio::Cancellable::NONE, move |res| {
        if let Ok(file) = res {
            if let Some(path) = file.path() {
                // 원자적 저장 — 도중 중단돼도 잘린 파일이 남지 않는다.
                match unim::atomic_io::atomic_write(&path, &json) {
                    Ok(_) => state.toast(&rust_i18n::t!(
                        "toast_exported",
                        path = path.to_string_lossy()
                    )),
                    Err(e) => {
                        state.toast(&rust_i18n::t!("toast_save_failed", err = e.to_string()))
                    }
                }
            }
        }
    });
}

/// 외부 .json 을 사용자 폴더로 가져온다. 성공 시 `on_imported(name)`.
pub fn import(
    parent: &impl IsA<gtk::Widget>,
    state: SharedAppState,
    on_imported: Rc<dyn Fn(String)>,
) {
    let filter = gtk::FileFilter::new();
    filter.add_suffix("json");
    filter.set_name(Some("JSON"));
    let filters = gio::ListStore::new::<gtk::FileFilter>();
    filters.append(&filter);

    let dialog = gtk::FileDialog::builder()
        .title(rust_i18n::t!("menu_import_json"))
        .filters(&filters)
        .build();
    let window = parent_window(parent);
    let state = state.clone();
    dialog.open(window.as_ref(), gio::Cancellable::NONE, move |res| {
        let Ok(file) = res else {
            return;
        };
        let Some(path) = file.path() else {
            return;
        };
        let txt = match std::fs::read_to_string(&path) {
            Ok(t) => t,
            Err(e) => {
                state.toast(&rust_i18n::t!("toast_import_read_failed", err = e.to_string()));
                return;
            }
        };
        let profile = match parse_profile_str(&txt) {
            Ok(p) => p,
            Err(e) => {
                state.toast(&rust_i18n::t!("toast_import_invalid", err = e.to_string()));
                return;
            }
        };
        // 엔진이 받아들이는 자판인지 미리 본다(상속 대상·자모 해석 포함).
        if let Err(why) = validate_profile(&profile, &state.registry.borrow()) {
            state.toast(&rust_i18n::t!("toast_import_invalid", err = why));
            return;
        }
        // 가져온 이름이 내장·별칭을 가리거나 기존 사용자 자판을 덮어쓰면 거부한다.
        {
            let conflict = validate_new_name(&profile.name, &state.registry.borrow(), None);
            if conflict != NameConflict::None {
                state.toast(&rust_i18n::t!(
                    "toast_name_conflict",
                    reason = rust_i18n::t!(conflict_message_key(conflict))
                ));
                return;
            }
        }
        match save_profile_json(&profile) {
            Ok(_) => {
                state.toast(&rust_i18n::t!("toast_imported", name = profile.name.clone()));
                if let Some(why) = unim_keymap_common::inactive_rule_set_warning(&profile, &state.registry.borrow()) {
                    state.toast(&rust_i18n::t!("toast_inactive_set_broken", err = why));
                }
                on_imported(profile.name.clone());
            }
            Err(e) => state.toast(&rust_i18n::t!("toast_save_failed", err = e.to_string())),
        }
    });
}
