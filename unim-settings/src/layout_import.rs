//! 「자판」: 파일에서 한글 자판 추가
//!
//! 검사와 저장은 키맵 스튜디오의 가져오기와 같은 코드(`unim-keymap-common`)를 쓴다.

use std::cell::RefCell;
use std::path::Path;
use std::rc::Rc;

use slint::{ComponentHandle, SharedString, VecModel};
use unim::config::Config;
use unim::keystroke::profile::{LayoutProfile, ProfileRegistry};
use unim_keymap_common::import::{ImportError, read_layout_file, replace_layout};
use unim_keymap_common::name_validator::NameConflict;
use unim_keymap_common::{inactive_rule_set_warning, save_profile_json};

use super::layouts::{
    KoreanNames, build_layout_lists_from_pairs, collect_korean_profile_choices, forget_moachigi_support,
    load_profile, push_moachigi_to_ui, rule_set_items_for,
};
use super::{RuleSetItem, SettingsWindow, Tr, string_model};

struct Import {
    config: Rc<RefCell<Config>>,
    names: KoreanNames,
    rule_model: Rc<VecModel<RuleSetItem>>,
    /// 덮어쓸지 묻는 동안 들고 있는 자판.
    pending: RefCell<Option<LayoutProfile>>,
}

/// 자판 추가 단추와 덮어쓰기 확인을 잇는다.
pub(super) fn wire(
    ui: &SettingsWindow,
    config: &Rc<RefCell<Config>>,
    names: &KoreanNames,
    rule_model: &Rc<VecModel<RuleSetItem>>,
) {
    let st = Rc::new(Import {
        config: config.clone(),
        names: names.clone(),
        rule_model: rule_model.clone(),
        pending: RefCell::new(None),
    });
    {
        let (w, st) = (ui.as_weak(), st.clone());
        ui.on_layout_import(move || pick_file(&w.unwrap(), &st));
    }
    let w = ui.as_weak();
    ui.on_layout_overwrite_answer(move |yes| {
        let pending = st.pending.borrow_mut().take();
        if let (true, Some(profile)) = (yes, pending) {
            save(&w.unwrap(), &st, &profile, true);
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
        Ok((profile, true)) => {
            ui.invoke_ask_layout_overwrite(profile.name.as_str().into());
            *st.pending.borrow_mut() = Some(profile);
        }
        Ok((profile, false)) => save(ui, st, &profile, false),
    }
}

/// 파일을 읽어 `(자판, 같은 이름이 이미 있는지)` 를 돌려준다. 쓸 수 없으면 보여 줄 까닭.
fn check(path: &Path, registry: &ProfileRegistry, tr: &Tr) -> Result<(LayoutProfile, bool), SharedString> {
    match read_layout_file(path, registry) {
        Ok(i) if i.profile.language != "korean" => Err(tr.get_li_not_korean()),
        Ok(i) => Ok((i.profile, i.replaces_existing)),
        Err(ImportError::Read(e)) => Err(tr.invoke_li_read_failed(e.to_string().into())),
        Err(ImportError::TooBig) => Err(tr.get_li_too_big()),
        Err(ImportError::Invalid(why)) => Err(tr.invoke_li_invalid(why.into())),
        Err(ImportError::Name(NameConflict::BuiltinExists)) => Err(tr.get_li_builtin_name()),
        Err(ImportError::Name(_)) => Err(tr.get_li_bad_name()),
    }
}

/// 저장하고 목록을 바로 다시 만든다. 자판은 바꾸지 않는다(사용자가 목록에서 고른다).
fn save(ui: &SettingsWindow, st: &Import, profile: &LayoutProfile, replace: bool) {
    let tr = ui.global::<Tr>();
    let saved = if replace { replace_layout(profile) } else { save_profile_json(profile).map(|_| ()) };
    if let Err(e) = saved {
        report(ui, tr.invoke_li_save_failed(e.to_string().into()));
        return;
    }
    forget_moachigi_support();
    let cfg = st.config.borrow();
    let current = cfg.engine.korean.effective_layout_name();
    let (names, labels, index) = build_layout_lists_from_pairs(&current, &collect_korean_profile_choices());
    // 목록에 보이는 그대로 부른다.
    let name = profile.name.as_str();
    let label = names.iter().position(|n| n == name).map_or_else(|| name.into(), |i| labels[i].clone());
    *st.names.borrow_mut() = names;
    ui.set_korean_layouts(string_model(labels));
    ui.set_korean_layout_index(index);

    let mut text = if replace { tr.invoke_li_replaced(label) } else { tr.invoke_li_added(label) };
    if let Some(why) = inactive_rule_set_warning(profile, &ProfileRegistry::new()) {
        text = format!("{text}\n{}", tr.invoke_li_inactive_broken(why.into())).into();
    }

    report(ui, text);
    // 지금 쓰는 자판이나 그 부모가 바뀌었을 수 있다. 화면의 자판 옵션을 새 파일에 맞춘다
    // (엔진은 자판 폴더의 변화를 스스로 본다).
    let p = load_profile(&current);
    st.rule_model.set_vec(p.as_ref().map(|p| rule_set_items_for(&cfg, p)).unwrap_or_default());
    push_moachigi_to_ui(ui, &cfg, p.as_ref());
}

fn report(ui: &SettingsWindow, text: SharedString) {
    ui.set_layout_import_result(text.clone());
    ui.set_status_text(text);
}
