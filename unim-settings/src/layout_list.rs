//! 「한글 자판」(분류해서 보여 준다)과 「영문 자판」 목록, 자판 폴더 변화 반영, 키맵 스튜디오로 편집

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::path::PathBuf;
use std::process::{Child, Command};
use std::rc::Rc;
use std::time::Duration;

use slint::{ComponentHandle, Model, ModelRc, SharedString, VecModel};
use unim::config::{Config, ENGLISH_LAYOUT_BUILTINS, english_layout_keymap_name};
use unim::keystroke::profile::{ProfileRegistry, user_dir_fingerprint};
use unim::keystroke::user_english_layouts;
use unim_keymap_common::category::LayoutCategory;

use super::layout_import::report;
use super::layouts::{
    KoreanLayout, LayoutNames, category_title, collect_korean_layouts, english_layouts, forget_moachigi_support, layout_rows, load_profile,
    push_moachigi_to_ui, rule_set_items_for, toggle_category,
};
use super::{LayoutRow, RuleSetItem, SettingsWindow, Tr, string_model};

pub(super) struct LayoutList {
    config: Rc<RefCell<Config>>,
    names: LayoutNames,
    english: LayoutNames,
    rule_model: Rc<VecModel<RuleSetItem>>,
    items: RefCell<Vec<KoreanLayout>>,
    rows: Rc<VecModel<LayoutRow>>,
    /// 목록을 연 뒤 사용자가 접거나 편 분류. 다시 열면 비운다.
    toggled: RefCell<HashMap<LayoutCategory, bool>>,
    /// 마지막으로 읽은 자판 폴더의 지문.
    seen: RefCell<Option<String>>,
    /// 여기서 띄운 키맵 스튜디오.
    studio: RefCell<Option<Child>>,
}

/// 목록을 채우고 콜백을 잇는다. 타이머는 창이 살아 있는 동안 들고 있어야 한다.
pub(super) fn wire(
    ui: &SettingsWindow,
    config: &Rc<RefCell<Config>>,
    names: &LayoutNames,
    english: &LayoutNames,
    rule_model: &Rc<VecModel<RuleSetItem>>,
) -> (Rc<LayoutList>, slint::Timer) {
    let list = Rc::new(LayoutList {
        config: config.clone(),
        names: names.clone(),
        english: english.clone(),
        rule_model: rule_model.clone(),
        items: RefCell::default(),
        rows: Rc::default(),
        toggled: RefCell::default(),
        seen: RefCell::default(),
        studio: RefCell::default(),
    });
    ui.set_korean_layout_rows(ModelRc::from(list.rows.clone()));
    list.reload(ui);
    {
        let (w, list) = (ui.as_weak(), list.clone());
        ui.on_korean_layouts_opening(move || {
            let ui = w.unwrap();
            list.toggled.borrow_mut().clear();
            list.render(&ui);
            let current = ui.get_korean_layout_index();
            to_row(list.rows.iter().position(|r| !r.header && r.index == current).unwrap_or(0))
        });
    }
    {
        let list = list.clone();
        ui.on_korean_layout_header_of(move |row| {
            let above = usize::try_from(row).unwrap_or(0).saturating_add(1);
            let header = list.rows.iter().take(above).enumerate().filter(|(_, r)| r.header).last();
            header.map_or(row, |(i, _)| to_row(i))
        });
    }
    {
        let (w, list) = (ui.as_weak(), list.clone());
        ui.on_korean_layout_group_toggled(move |index| {
            let ui = w.unwrap();
            toggle_category(
                &list.items.borrow(),
                current_index(&ui),
                usize::try_from(index).unwrap_or(usize::MAX),
                &mut list.toggled.borrow_mut(),
            );
            list.render(&ui);
        });
    }
    {
        let (w, list) = (ui.as_weak(), list.clone());
        ui.on_layout_edit(move || list.edit(&w.unwrap()));
    }
    {
        let (w, list) = (ui.as_weak(), list.clone());
        ui.on_english_layout_edit(move || list.edit_english(&w.unwrap()));
    }
    // 키맵 스튜디오에서 저장했거나 폴더에 직접 넣은 자판이 바로 보이게 한다.
    let timer = slint::Timer::default();
    {
        let (w, list) = (ui.as_weak(), list.clone());
        // 폴더가 안정된 뒤(두 번 연속 같은 지문) 한 번만 읽어, 쓰는 도중의 파일을 붙잡지 않는다.
        let pending: Cell<Option<Option<String>>> = Cell::new(None);
        timer.start(slint::TimerMode::Repeated, Duration::from_secs(1), move || {
            let Some(ui) = w.upgrade() else { return };
            list.check_studio(&ui);
            let now = user_dir_fingerprint();
            if now == *list.seen.borrow() {
                pending.set(None);
            } else if pending.take().as_ref() == Some(&now) {
                list.reload(&ui);
            } else {
                pending.set(Some(now));
            }
        });
    }
    (list, timer)
}

fn to_row(i: usize) -> i32 {
    i32::try_from(i).unwrap_or(i32::MAX)
}

fn current_index(ui: &SettingsWindow) -> Option<usize> {
    usize::try_from(ui.get_korean_layout_index()).ok()
}

impl LayoutList {
    /// 자판을 다시 읽어 목록과 지금 자판의 옵션을 맞춘다. 고른 자판은 바꾸지 않는다.
    pub(super) fn reload(&self, ui: &SettingsWindow) {
        // 읽는 사이 바뀐 것은 다음 확인에서 다시 잡히도록 지문을 먼저 잰다.
        *self.seen.borrow_mut() = user_dir_fingerprint();
        forget_moachigi_support();
        let cfg = self.config.borrow();
        let current = cfg.engine.korean.effective_layout_name();
        let registry = ProfileRegistry::new();
        let items = collect_korean_layouts(&current, &registry);
        let index = items.iter().position(|l| l.name == current).unwrap_or(0);
        *self.names.borrow_mut() = items.iter().map(|l| l.name.clone()).collect();
        ui.set_korean_layouts(string_model(items.iter().map(|l| l.label.clone()).collect()));
        *self.items.borrow_mut() = items;
        ui.set_korean_layout_index(to_row(index));
        ui.set_korean_layout_version(ui.get_korean_layout_version().wrapping_add(1));
        self.render(ui);
        let english = english_layouts(&cfg.engine.english.layout, &registry);
        let index = english.iter().position(|(n, _)| *n == cfg.engine.english.layout).unwrap_or(0);
        let (names, labels) = english.into_iter().unzip();
        *self.english.borrow_mut() = names;
        ui.set_english_layouts(string_model(labels));
        ui.set_english_layout_index(to_row(index));
        // 지금 쓰는 자판이나 그 부모가 바뀌었을 수 있다. 화면의 자판 옵션을 새 파일에 맞춘다
        // (엔진은 자판 폴더의 변화를 스스로 본다).
        let p = load_profile(&current);
        self.rule_model.set_vec(p.as_ref().map(|p| rule_set_items_for(&cfg, p)).unwrap_or_default());
        push_moachigi_to_ui(ui, &cfg, p.as_ref());
        super::keypad_page::push_keypad_to_ui(ui, &cfg.engine.korean);
    }

    fn render(&self, ui: &SettingsWindow) {
        self.rows.set_vec(layout_rows(
            &self.items.borrow(),
            current_index(ui),
            &self.toggled.borrow(),
            |cat| category_title(ui, cat),
        ));
    }

    pub(super) fn label_of(&self, ui: &SettingsWindow, name: &str) -> Option<SharedString> {
        let korean = self.items.borrow().iter().find(|l| l.name == name).map(|l| l.label.clone());
        korean.or_else(|| {
            let row = self.english.borrow().iter().position(|n| n == name)?;
            ui.get_english_layouts().row_data(row)
        })
    }

    /// 고른 자판을 키맵 스튜디오에서 연다. 내장 자판은 스튜디오가 사본 만들기를 바로 띄운다.
    fn edit(&self, ui: &SettingsWindow) {
        let Some(layout) = current_index(ui).and_then(|i| self.items.borrow().get(i).cloned()) else { return };
        self.open_studio(ui, &layout.name, layout.category.is_some(), layout.user);
    }

    fn edit_english(&self, ui: &SettingsWindow) {
        let index = usize::try_from(ui.get_english_layout_index()).unwrap_or(0);
        let Some(name) = self.english.borrow().get(index).cloned() else { return };
        let builtin = ENGLISH_LAYOUT_BUILTINS.contains(&name.as_str());
        let found = builtin || user_english_layouts(&ProfileRegistry::new()).iter().any(|p| p.name == name);
        self.open_studio(ui, &english_layout_keymap_name(&name), found, !builtin);
    }

    /// `found` 는 자판 파일을 읽을 수 있는지, `user` 는 사용자 자판인지.
    fn open_studio(&self, ui: &SettingsWindow, name: &str, found: bool, user: bool) {
        let tr = ui.global::<Tr>();
        self.check_studio(ui);
        // 거듭 눌러 같은 자판을 두 창에서 고치는 일을 막는다(따로 켠 스튜디오까지는 알지 못한다).
        if self.studio.borrow().is_some() {
            report(ui, tr.get_ls_already_open());
            return;
        }
        if !found {
            report(ui, tr.get_ls_no_file());
            return;
        }
        // 자판 이름은 셸을 거치지 않고 인자 하나로 넘어간다.
        match Command::new(sibling_program("unim-keymap-studio")).arg("--edit").arg(name).spawn() {
            Ok(child) => {
                *self.studio.borrow_mut() = Some(child);
                report(ui, if user { tr.get_ls_opened() } else { tr.get_ls_opened_copy() });
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => report(ui, tr.get_ls_missing()),
            Err(e) => report(ui, tr.invoke_ls_failed(e.to_string().into())),
        }
    }

    /// 띄운 키맵 스튜디오가 끝났으면 거둔다. 오류로 끝났으면 알린다.
    fn check_studio(&self, ui: &SettingsWindow) {
        let ended = match self.studio.borrow_mut().as_mut().map(Child::try_wait) {
            None | Some(Ok(None)) => return,
            Some(Ok(Some(status))) => (!status.success()).then(|| status.to_string()),
            Some(Err(e)) => Some(e.to_string()),
        };
        self.studio.borrow_mut().take();
        if let Some(why) = ended {
            report(ui, ui.global::<Tr>().invoke_ls_crashed(why.into()));
            return;
        }
        // 스튜디오가 닫혔으니 "열었습니다" 안내는 지우고, 다른 안내(자판 추가 결과 등)는 둔다.
        let tr = ui.global::<Tr>();
        let shown = ui.get_layout_import_result();
        if [tr.get_ls_opened(), tr.get_ls_opened_copy(), tr.get_ls_already_open()].contains(&shown) {
            ui.set_layout_import_result(SharedString::new());
        }
    }
}

/// 함께 설치되는 UNIM 앱의 실행 파일. 설정 앱과 같은 폴더의 것을 먼저 쓰고, 없으면 PATH 에서 찾는다.
fn sibling_program(name: &str) -> PathBuf {
    let file = format!("{name}{}", std::env::consts::EXE_SUFFIX);
    std::env::current_exe()
        .ok()
        .and_then(|e| Some(e.parent()?.join(&file)))
        .filter(|p| p.is_file())
        .unwrap_or_else(|| file.into())
}

/// 접근성 페이지의 「열기」를 잇는다. 이미 떠 있으면 화면 키보드가 스스로 그 창을 앞에 보인다.
pub(super) fn wire_screen_keyboard(ui: &SettingsWindow) {
    let w = ui.as_weak();
    ui.on_open_screen_keyboard(move || {
        let ui = w.unwrap();
        let tr = ui.global::<Tr>();
        let status = match Command::new(sibling_program("unim-osk")).arg("--show").spawn() {
            Ok(mut child) => {
                // 끝난 프로세스를 거두는 일만 한다.
                std::thread::spawn(move || child.wait());
                SharedString::new()
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => tr.get_osk_missing(),
            Err(e) => tr.invoke_osk_failed(e.to_string().into()),
        };
        ui.set_status_text(status);
    });
}
