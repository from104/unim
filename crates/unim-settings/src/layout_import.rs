//! 「자판」: 파일에서 자판 추가
//!
//! 검사와 저장은 키맵 스튜디오의 가져오기와 같은 코드(`unim-keymap-common`)를 쓴다.

use std::cell::RefCell;
use std::path::Path;
use std::rc::Rc;

use slint::{ComponentHandle, SharedString};
use unim::keystroke::profile::ProfileRegistry;
use unim_keymap_common::import::{ImportError, Imported, read_any_layout_file, replace_layout, save_keypad};
use unim_keymap_common::name_validator::NameConflict;
use unim_keymap_common::{inactive_rule_set_warning, save_profile_json};

use super::layout_list::LayoutList;
use super::{SettingsWindow, Tr};

struct Import {
    list: Rc<LayoutList>,
    /// 덮어쓸지 묻는 동안 들고 있는 자판.
    pending: RefCell<Option<Imported>>,
}

/// 자판 추가 단추와 덮어쓰기 확인을 잇는다.
pub(super) fn wire(ui: &SettingsWindow, list: &Rc<LayoutList>) {
    let st = Rc::new(Import { list: list.clone(), pending: RefCell::new(None) });
    {
        let (w, st) = (ui.as_weak(), st.clone());
        ui.on_layout_import(move || pick_file(&w.unwrap(), &st));
    }
    let w = ui.as_weak();
    ui.on_layout_overwrite_answer(move |yes| {
        let pending = st.pending.borrow_mut().take();
        if let (true, Some(file)) = (yes, pending) {
            save(&w.unwrap(), &st, &file, true);
        }
    });
}

fn pick_file(ui: &SettingsWindow, st: &Rc<Import>) {
    let dialog = rfd::AsyncFileDialog::new()
        .set_title(ui.global::<Tr>().get_li_dialog_title().as_str())
        .add_filter("JSON", &["json"]);
    // Windows 는 지정하지 않으면 설치 폴더에서 열리고, 부모가 없으면 선택 창 뒤의 설정 창이 눌린다.
    #[cfg(windows)]
    let dialog = {
        let dialog = dialog.set_parent(&ui.window().window_handle());
        match dirs::document_dir().filter(|p| p.is_dir()) {
            Some(docs) => dialog.set_directory(docs),
            None => dialog,
        }
    };
    ui.set_layout_import_result(SharedString::new());
    ui.set_layout_import_busy(true);
    let (w, st) = (ui.as_weak(), st.clone());
    let spawned = slint::spawn_local(async move {
        let picked = dialog.pick_file().await;
        let Some(ui) = w.upgrade() else { return };
        ui.set_layout_import_busy(false);
        if let Some(file) = picked {
            import(&ui, &st, file.path());
        }
    });
    if spawned.is_err() {
        ui.set_layout_import_busy(false);
    }
}

fn import(ui: &SettingsWindow, st: &Import, path: &Path) {
    let tr = ui.global::<Tr>();
    match check(path, &ProfileRegistry::new(), &tr) {
        Err(why) => report(ui, why),
        Ok((file, true)) => {
            ui.invoke_ask_layout_overwrite(name_of(&file).into());
            *st.pending.borrow_mut() = Some(file);
        }
        Ok((file, false)) => save(ui, st, &file, false),
    }
}

fn name_of(file: &Imported) -> &str {
    match file {
        Imported::Layout(l) => &l.profile.name,
        Imported::Keypad(k) => &k.profile.name,
    }
}

/// 파일을 읽어 `(자판, 같은 이름이 이미 있는지)` 를 돌려준다. 쓸 수 없으면 보여 줄 까닭.
fn check(path: &Path, registry: &ProfileRegistry, tr: &Tr) -> Result<(Imported, bool), SharedString> {
    match read_any_layout_file(path, registry) {
        Ok(Imported::Layout(l)) if !matches!(l.profile.language.as_str(), "korean" | "english") => {
            Err(tr.get_li_other_language())
        },
        Ok(file) => {
            let replaces = match &file {
                Imported::Layout(l) => l.replaces_existing,
                Imported::Keypad(k) => k.replaces_existing,
            };
            Ok((file, replaces))
        }
        Err(ImportError::Read(e)) => Err(tr.invoke_li_read_failed(e.to_string().into())),
        Err(ImportError::TooBig) => Err(tr.get_li_too_big()),
        Err(ImportError::Invalid(why)) => Err(tr.invoke_li_invalid(why.into())),
        Err(ImportError::Name(NameConflict::BuiltinExists)) => Err(tr.get_li_builtin_name()),
        Err(ImportError::OtherKind) => Err(tr.get_li_other_kind()),
        Err(ImportError::Name(_)) => Err(tr.get_li_bad_name()),
    }
}

/// 저장하고 목록을 바로 다시 만든다. 자판은 바꾸지 않는다(사용자가 목록에서 고른다).
fn save(ui: &SettingsWindow, st: &Import, file: &Imported, replace: bool) {
    let tr = ui.global::<Tr>();
    let saved = match file {
        Imported::Keypad(k) => save_keypad(k),
        Imported::Layout(l) if replace => replace_layout(&l.profile),
        Imported::Layout(l) => save_profile_json(&l.profile).map(|_| ()),
    };
    if let Err(e) = saved {
        report(ui, tr.invoke_li_save_failed(e.to_string().into()));
        return;
    }
    st.list.reload(ui);
    let profile = match file {
        Imported::Keypad(k) => {
            let label = k.profile.display_name("ko").into();
            report(ui, if replace { tr.invoke_li_replaced(label) } else { tr.invoke_li_keypad_added(label) });
            return;
        }
        Imported::Layout(l) => &l.profile,
    };
    // 목록에 보이는 그대로 부른다.
    let label = st.list.label_of(ui, &profile.name).unwrap_or_else(|| profile.name.as_str().into());

    let mut text = if replace {
        tr.invoke_li_replaced(label)
    } else if profile.language == "english" {
        tr.invoke_li_english_added(label)
    } else {
        tr.invoke_li_added(label)
    };
    if let Some(why) = inactive_rule_set_warning(profile, &ProfileRegistry::new()) {
        text = format!("{text}\n{}", tr.invoke_li_inactive_broken(why.into())).into();
    }

    report(ui, text);
}

pub(super) fn report(ui: &SettingsWindow, text: SharedString) {
    ui.set_layout_import_result(text.clone());
    ui.set_status_text(text);
}
