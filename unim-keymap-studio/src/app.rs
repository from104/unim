//! 화면 상태 연결: Slint 창(StudioWindow)의 속성을 채우고 콜백을 편집 상태에 잇는다.
//!
//! 흐름은 GTK 판과 같다. 자판을 고르면 `EditorState` 를 새로 만들고 `refresh()` 가
//! 네 탭을 다시 채운다. 편집 동작은 `EditorState` 를 바꾼 뒤 해당 탭만 다시 채운다.

use std::cell::RefCell;
use std::collections::{HashMap, HashSet, VecDeque};
use std::path::PathBuf;
use std::rc::{Rc, Weak};
use std::time::Duration;

use rust_i18n::t;
use slint::{ComponentHandle, Model, ModelRc, SharedString, VecModel};

use unim::keystroke::profile::builtin::BUILTIN_NAMES;
use unim::keystroke::profile::{ContextAlt, GalmaAlt, KeyMeta, LayoutProfile, RawTriple};
use unim_keymap_common::keyboard_widget::cell_label_at;
use unim_keymap_common::state::{new_shared_registry, SharedRegistry};
use unim_keymap_common::{layout_user_path, SaveError};

use crate::helpers::config_override::{override_applies, settings_override_for};
use crate::helpers::jamo_catalog::{self, Scope};
use unim_keymap_common::import::{read_layout_file, ImportError};
use unim_keymap_common::name_validator::{validate_new_name, validate_save_name, NameConflict};
use crate::keyboard::{self, SPECIAL_HANGUL, SPECIAL_HANJA};
use crate::logic;
use crate::state::editor_state::{is_builtin_selection, localized_lang};
use crate::state::{ComboKind, EditorState};
use crate::try_typing::{self, TrySession};
use crate::{ComboRow, DropRow, KeyCap, MetaRow, RuleSetRow, StudioWindow, TagChip, TagRow};

/// 알림 하나를 보여 주는 시간.
const TOAST_DURATION: Duration = Duration::from_millis(4500);

/// 시범 입력 탭의 번호(studio.slint 의 current-tab).
const TRY_TAB: i32 = 4;

/// 대화상자 번호(studio.slint 의 Dlg 와 같다).
mod dlg {
    pub const SAVE_AS: i32 = 1;
    pub const COMBO: i32 = 3;
    pub const RULE_SET: i32 = 4;
    pub const KEY_META: i32 = 5;
    pub const HELP: i32 = 6;
    pub const GUARD: i32 = 7;
    pub const NEW_PROFILE: i32 = 8;
    pub const DUPLICATE: i32 = 9;
    pub const FILE_WAIT: i32 = 10;
    pub const ABOUT: i32 = 11;
}

/// 조합 대화상자의 대상.
#[derive(Clone)]
enum ComboTarget {
    Base(ComboKind),
    RuleSet(String),
}

/// 저장 확인 뒤에 이어 할 일.
#[derive(Clone)]
enum GuardNext {
    Select(String),
    New,
    Duplicate,
    Import,
    Close,
}

/// 열린 대화상자의 문맥.
enum Ctx {
    None,
    SaveAs,
    Combo {
        target: ComboTarget,
        idx: Option<usize>,
        scope: Scope,
        extras: [Option<char>; 3],
    },
    RuleSet {
        edit: Option<String>,
    },
    KeyMeta {
        set: Option<String>,
        edit: Option<String>,
        existing: Vec<String>,
    },
    Help,
    About,
    Guard(GuardNext),
    New,
    Duplicate {
        base: Box<LayoutProfile>,
    },
    /// 파일 선택 창(portal)이 열려 있다. 닫힐 때까지 창 조작을 막는다.
    FileDialog,
}

/// 자판 선택 목록 한 묶음(언어 × 출처).
struct DropSection {
    lang_idx: usize,
    builtin: bool,
    items: Vec<(String, String, String)>, // (name, label, badge)
}

/// 시범 입력 탭의 상태.
#[derive(Default)]
struct TryState {
    /// 엔진이 받지 않는 자판이면 비어 있다.
    session: Option<TrySession>,
    /// 엔진이 없는 동안 들고 있는 글.
    kept: String,
    /// 글을 친 자판. 다른 자판을 열면 글을 비운다.
    name: Option<String>,
    /// 자판 그림에서 누른 Shift. 다음 글자 하나에만 쓴다.
    shift: bool,
    /// 모아치기로 칠지. 정하지 않았으면 설정 앱의 값을 따른다.
    chord: Option<bool>,
    /// 누르고 있는 글쇠의 반복을 무시할지(설정 `ignore_key_repeat`). 실제 입력처럼 한글의 글자키만이다.
    ignore_repeat: bool,
    timer: slint::Timer,
}

pub struct App {
    ui: slint::Weak<StudioWindow>,
    registry: SharedRegistry,
    /// 레지스트리·목록 식별자(`buf.name` 과 다를 수 있다).
    current_name: Option<String>,
    editor: Option<EditorState>,
    is_builtin: bool,
    ctx: Ctx,
    allow_close: bool,
    drop_sections: Vec<DropSection>,
    drop_expanded: HashMap<usize, bool>,
    rs_expanded: HashSet<String>,
    /// (글, 오류 여부). 오류 알림은 빨간 표식으로 보인다.
    toasts: VecDeque<(String, bool)>,
    toast_timer: slint::Timer,
    toast_busy: bool,
    keys_model: Rc<VecModel<KeyCap>>,
    cho_model: Rc<VecModel<ComboRow>>,
    jung_model: Rc<VecModel<ComboRow>>,
    jong_model: Rc<VecModel<ComboRow>>,
    rs_model: Rc<VecModel<RuleSetRow>>,
    meta_model: Rc<VecModel<MetaRow>>,
    drop_model: Rc<VecModel<DropRow>>,
    trial: TryState,
}

type Shared = Rc<RefCell<App>>;

fn ss(s: impl AsRef<str>) -> SharedString {
    SharedString::from(s.as_ref())
}

/// 화면에 그릴 자모 목록(첫가끝 자모는 호환 자모로). 저장되는 값은 원본 목록의 같은 위치.
fn jamo_view(v: &[String]) -> ModelRc<SharedString> {
    strings(v.iter().map(|s| keyboard::display_jamo(s)).collect())
}

fn strings(v: Vec<String>) -> ModelRc<SharedString> {
    ModelRc::new(VecModel::from(
        v.into_iter().map(SharedString::from).collect::<Vec<_>>(),
    ))
}

/// 창에 상태를 잇고 첫 자판을 연다. `edit` 가 있으면 그 자판을 열고, 고칠 수 없는 내장 자판이면
/// 사본 만들기까지 띄운다. 반환값은 창이 살아 있는 동안 들고 있어야 한다.
pub fn install(ui: &StudioWindow, edit: Option<&str>) -> Shared {
    let app = Rc::new(RefCell::new(App {
        ui: ui.as_weak(),
        registry: new_shared_registry(),
        current_name: None,
        editor: None,
        is_builtin: false,
        ctx: Ctx::None,
        allow_close: false,
        drop_sections: Vec::new(),
        drop_expanded: HashMap::new(),
        rs_expanded: HashSet::new(),
        toasts: VecDeque::new(),
        toast_timer: slint::Timer::default(),
        toast_busy: false,
        keys_model: Rc::new(VecModel::default()),
        cho_model: Rc::new(VecModel::default()),
        jung_model: Rc::new(VecModel::default()),
        jong_model: Rc::new(VecModel::default()),
        rs_model: Rc::new(VecModel::default()),
        meta_model: Rc::new(VecModel::default()),
        drop_model: Rc::new(VecModel::default()),
        trial: TryState::default(),
    }));

    {
        let a = app.borrow();
        ui.set_keys(ModelRc::from(a.keys_model.clone()));
        ui.set_cho_combos(ModelRc::from(a.cho_model.clone()));
        ui.set_jung_combos(ModelRc::from(a.jung_model.clone()));
        ui.set_jong_combos(ModelRc::from(a.jong_model.clone()));
        ui.set_rule_sets(ModelRc::from(a.rs_model.clone()));
        ui.set_global_metas(ModelRc::from(a.meta_model.clone()));
        ui.set_drop_rows(ModelRc::from(a.drop_model.clone()));
    }
    ui.set_board_width(keyboard::BOARD_WIDTH);
    ui.set_board_height(keyboard::BOARD_HEIGHT);
    ui.set_jamo_cho(strings(jamo_catalog::combo_string_list(Scope::Cho)));
    ui.set_jamo_jung(strings(jamo_catalog::combo_string_list(Scope::Jung)));
    ui.set_jamo_jong(strings(jamo_catalog::combo_string_list(Scope::Jong)));
    ui.set_jamo_view_cho(jamo_view(&jamo_catalog::combo_string_list(Scope::Cho)));
    ui.set_jamo_view_jung(jamo_view(&jamo_catalog::combo_string_list(Scope::Jung)));
    ui.set_jamo_view_jong(jamo_view(&jamo_catalog::combo_string_list(Scope::Jong)));

    wire(ui, &app);

    // 첫 자판: 빌트인 중 첫 한글 자판, 없으면 첫 영문 자판.
    let first = {
        let a = app.borrow();
        let reg = a.registry.borrow();
        ["korean", "english"].iter().find_map(|lang| {
            BUILTIN_NAMES
                .iter()
                .find(|n| reg.find_raw(n).is_some_and(|p| p.language == *lang))
                .map(std::string::ToString::to_string)
        })
    };
    rebuild_dropdown(&app);
    if let Some(name) = first {
        apply_profile_selection(&app, &name);
    } else {
        refresh(&app);
    }
    ui.invoke_focus_main();
    if let Some(name) = edit {
        open_for_edit(&app, name);
    }
    app
}

/// 설정 앱의 「편집」이 넘긴 자판을 연다.
fn open_for_edit(app: &Shared, name: &str) {
    if app.borrow().registry.borrow().find_raw(name).is_none() {
        toast_err(app, t!("toast_edit_not_found", name = name));
        return;
    }
    apply_profile_selection(app, name);
    if app.borrow().is_builtin {
        open_duplicate(app);
    }
}

// ───────────────────────────── 콜백 배선 ─────────────────────────────

/// 콜백을 앱 상태에 잇는다. 앱이 이미 사라졌으면 아무것도 하지 않는다.
macro_rules! on {
    ($ui:ident, $shared:ident, $setter:ident, |$app:ident $(, $arg:ident : $ty:ty)*| $body:block) => {{
        let weak = Rc::downgrade($shared);
        $ui.$setter(move |$($arg: $ty),*| {
            let Some(strong) = weak.upgrade() else { return };
            let $app: &Shared = &strong;
            $body;
        });
    }};
}

/// 뒤쪽 화면 동작: 대화상자가 열려 있으면 무시한다(열린 대화상자의 문맥을 덮어쓰지 않게).
macro_rules! on_bg {
    ($ui:ident, $shared:ident, $setter:ident, |$app:ident $(, $arg:ident : $ty:ty)*| $body:block) => {
        on!($ui, $shared, $setter, |$app $(, $arg: $ty)*| {
            if !matches!($app.borrow().ctx, Ctx::None) {
                return;
            }
            $body
        });
    };
}

fn wire(ui: &StudioWindow, app: &Shared) {
    wire_profile_list(ui, app);
    wire_basic(ui, app);
    wire_keys(ui, app);
    wire_extended(ui, app);
    wire_try(ui, app);
    wire_dialogs(ui, app);
    wire_close(ui, app);
}

/// 메뉴 동작과 자판 선택 목록.
fn wire_profile_list(ui: &StudioWindow, app: &Shared) {
    on!(ui, app, on_action, |a, name: SharedString| {
        action(a, name.as_str());
    });
    on_bg!(ui, app, on_profile_picked, |a, name: SharedString| {
        let n = name.to_string();
        guard(a, GuardNext::Select(n));
    });
    on_bg!(ui, app, on_drop_toggle, |a, section: i32| {
        let s = usize::try_from(section).unwrap_or(usize::MAX);
        {
            let mut b = a.borrow_mut();
            let cur = b.section_expanded(s);
            b.drop_expanded.insert(s, !cur);
        }
        render_dropdown(a);
    });
    {
        let weak = Rc::downgrade(app);
        let w2 = weak.clone();
        ui.on_drop_row_top(move |i| {
            let Some(a) = w2.upgrade() else { return 0.0 };
            let b = a.borrow();
            // studio.slint 의 줄 높이·간격과 같아야 한다(안쪽 여백 6, 줄 사이 1).
            let mut top = 6.0;
            for r in 0..usize::try_from(i.max(0)).unwrap_or(usize::MAX) {
                let h = match b.drop_model.row_data(r).map(|d| d.kind) {
                    Some(0) => 30.0,
                    Some(2) => 46.0,
                    _ => 36.0,
                };
                top += h + 1.0;
            }
            top
        });
        ui.on_drop_move(move |cur, delta| {
            let Some(a) = weak.upgrade() else { return cur };
            let b = a.borrow();
            let n = i32::try_from(b.drop_model.row_count()).unwrap_or(i32::MAX);
            let selectable = |i: i32| {
                b.drop_model
                    .row_data(usize::try_from(i).unwrap_or(usize::MAX))
                    .is_some_and(|r| r.kind == 1 || r.kind == 2)
            };
            let mut i = if cur < 0 && delta > 0 { -1 } else { cur };
            loop {
                i += delta.signum();
                if i < 0 || i >= n {
                    return cur;
                }
                if selectable(i) {
                    return i;
                }
            }
        });
    }
}

/// 기본 정보 탭(이름·종류·상속·태그·언어).
fn wire_basic(ui: &StudioWindow, app: &Shared) {
    on_bg!(ui, app, on_basic_edited,
        |a, field: SharedString, value: SharedString| {
            basic_edited(a, field.as_str(), value.to_string());
        }
    );
    on_bg!(ui, app, on_basic_type_pick, |a, i: i32| {
        // 마지막 칸은 "직접 입력"이다. 값은 그대로 두고 입력칸만 연다.
        let picked = a.borrow().ui().and_then(|ui| {
            let m = ui.get_b_type_model();
            (i >= 0 && usize::try_from(i).unwrap_or(usize::MAX) + 1 < m.row_count()).then(|| m.row_data(usize::try_from(i).unwrap_or(usize::MAX))).flatten()
        });
        if let Some(v) = picked {
            basic_edited(a, "type", v.to_string());
            if let Some(ui) = a.borrow().ui() {
                ui.set_b_type(v);
            }
        }
    });
    on_bg!(ui, app, on_basic_inherits_pick, |a, i: i32| {
        let picked = a.borrow().ui().and_then(|ui| ui.get_b_inh_model().row_data(usize::try_from(i.max(0)).unwrap_or(usize::MAX)));
        if let Some(v) = picked {
            let name = if i <= 0 { String::new() } else { v.to_string() };
            basic_edited(a, "inherits", name.clone());
            if let Some(ui) = a.borrow().ui() {
                ui.set_b_inherits(ss(name));
            }
        }
    });
    on_bg!(ui, app, on_basic_tag_add, |a, text: SharedString| {
        let tags = {
            let mut b = a.borrow_mut();
            let Some(ed) = b.editor.as_mut() else { return };
            let next = logic::add_tags(&ed.buf.metadata.tags, &text);
            if next != ed.buf.metadata.tags {
                ed.set_tags(next);
            }
            ed.buf.metadata.tags.clone()
        };
        if let Some(ui) = a.borrow().ui() {
            fill_tags(&ui, &tags);
            ui.set_b_tag_input(SharedString::default());
        }
    });
    on_bg!(ui, app, on_basic_tag_typing, |a, text: SharedString| {
        // 쉼표를 치면 그때까지의 글이 태그로 바뀐다.
        if text.contains(',') {
            let ui = a.borrow().ui();
            if let Some(ui) = ui {
                ui.invoke_basic_tag_add(text.clone());
            }
        }
    });
    on_bg!(ui, app, on_basic_tag_remove, |a, idx: i32| {
        let tags = {
            let mut b = a.borrow_mut();
            let Some(ed) = b.editor.as_mut() else { return };
            let mut next = ed.buf.metadata.tags.clone();
            if idx >= 0 && usize::try_from(idx).unwrap_or(usize::MAX) < next.len() {
                next.remove(usize::try_from(idx).unwrap_or(usize::MAX));
                ed.set_tags(next);
            }
            ed.buf.metadata.tags.clone()
        };
        if let Some(ui) = a.borrow().ui() {
            fill_tags(&ui, &tags);
        }
    });
    on_bg!(ui, app, on_basic_lang, |a, idx: i32| {
        if let Some(ed) = a.borrow_mut().editor.as_mut() {
            ed.set_language(if idx == 0 { "korean" } else { "english" });
        }
        refresh(a);
    });
    on_bg!(ui, app, on_basic_moachigi, |a, v: bool| {
        if let Some(ed) = a.borrow_mut().editor.as_mut() {
            ed.set_supports_moachigi(v);
        }
        sync_can_galma(&a.borrow());
    });
    on_bg!(ui, app, on_basic_unpack_lone, |a, v: bool| {
        if let Some(ed) = a.borrow_mut().editor.as_mut() {
            ed.set_unpack_lone_double_on_space(v);
        }
    });
}

/// 키 배치와 낱자 결합 규칙.
fn wire_keys(ui: &StudioWindow, app: &Shared) {
    on_bg!(ui, app, on_key_activated, |a, row: i32, col: i32| {
        select_key(a, row, col);
    });
    on_bg!(ui, app, on_key_edited, |a| { key_edited(a) });
    on_bg!(ui, app, on_key_move, |a, dr: i32, dc: i32| {
        if let Some(ui) = a.borrow().ui.upgrade()
            && let Some((r, c)) =
                keyboard::move_focus(ui.get_focus_row(), ui.get_focus_col(), dr, dc)
            {
                ui.set_focus_row(r);
                ui.set_focus_col(c);
            }
    });
    on_bg!(ui, app, on_combo_add, |a, kind: i32| {
        open_combo(a, ComboTarget::Base(logic::kind_from_index(kind)), None);
    });
    on_bg!(ui, app, on_combo_edit, |a, kind: i32, idx: i32| {
        open_combo(
            a,
            ComboTarget::Base(logic::kind_from_index(kind)),
            Some(usize::try_from(idx).unwrap_or(usize::MAX)),
        );
    });
    on_bg!(ui, app, on_combo_remove, |a, kind: i32, idx: i32| {
        if let Some(ed) = a.borrow_mut().editor.as_mut() {
            ed.remove_combo(logic::kind_from_index(kind), usize::try_from(idx).unwrap_or(usize::MAX));
        }
        render_combos(a);
    });
}

/// 규칙 세트와 키별 속성.
fn wire_extended(ui: &StudioWindow, app: &Shared) {
    on_bg!(ui, app, on_rs_add, |a| { open_rule_set(a, None) });
    on_bg!(ui, app, on_rs_edit, |a, name: SharedString| {
        open_rule_set(a, Some(name.to_string()));
    });
    on_bg!(ui, app, on_rs_remove, |a, name: SharedString| {
        if let Some(ed) = a.borrow_mut().editor.as_mut() {
            ed.remove_rule_set(name.as_str());
        }
        render_extended(a);
    });
    on_bg!(ui, app, on_rs_toggle, |a, name: SharedString, v: bool| {
        // 활성 표시만 그 자리에서 바꾼다(다시 그리면 포커스를 잃는다).
        let b = &mut *a.borrow_mut();
        if let Some(ed) = b.editor.as_mut() {
            ed.toggle_rule_set(name.as_str(), v);
            let active = ed.rule_set_effective_active(name.as_str());
            for i in 0..b.rs_model.row_count() {
                if let Some(mut row) = b.rs_model.row_data(i)
                    && row.name == name {
                        row.active = active;
                        b.rs_model.set_row_data(i, row);
                    }
            }
        }
    });
    on_bg!(ui, app, on_rs_expand, |a, name: SharedString, open: bool| {
        {
            let mut b = a.borrow_mut();
            if open {
                b.rs_expanded.insert(name.to_string());
            } else {
                b.rs_expanded.remove(name.as_str());
            }
        }
        render_extended(a);
    });
    on_bg!(ui, app, on_rs_combo_add, |a, name: SharedString| {
        open_combo(a, ComboTarget::RuleSet(name.to_string()), None);
    });
    on_bg!(ui, app, on_rs_combo_edit, |a, name: SharedString, idx: i32| {
        open_combo(
            a,
            ComboTarget::RuleSet(name.to_string()),
            Some(usize::try_from(idx).unwrap_or(usize::MAX)),
        );
    });
    on_bg!(ui, app, on_rs_combo_remove, |a, name: SharedString, idx: i32| {
        if let Some(ed) = a.borrow_mut().editor.as_mut() {
            ed.remove_rule_set_combo(name.as_str(), usize::try_from(idx).unwrap_or(usize::MAX));
        }
        render_extended(a);
    });
    on_bg!(ui, app, on_meta_add, |a, set: SharedString| {
        open_key_meta(a, set_of(&set), None);
    });
    on_bg!(ui, app, on_galma_fill, |a| {
        let n = a.borrow_mut().editor.as_mut().map_or(0, EditorState::fill_galma_from_shift);
        if n == 0 {
            toast(a, t!("toast_galma_fill_none"));
        } else {
            toast(a, t!("toast_galma_filled", n = n));
        }
        render_extended(a);
    });
    on_bg!(ui, app, on_meta_edit, |a, set: SharedString, key: SharedString| {
        open_key_meta(a, set_of(&set), Some(key.to_string()));
    });
    on_bg!(ui, app, on_meta_remove, |a, set: SharedString, key: SharedString| {
        if let Some(ed) = a.borrow_mut().editor.as_mut() {
            match set_of(&set) {
                Some(n) => ed.remove_rule_set_key_meta(&n, key.as_str()),
                None => ed.remove_key_meta(key.as_str()),
            };
        }
        render_extended(a);
    });
}

/// 시범 입력 탭.
fn wire_try(ui: &StudioWindow, app: &Shared) {
    on!(ui, app, on_try_open, |a| { start_try(a) });
    on_bg!(ui, app, on_try_key, |a, row: i32, col: i32| {
        if let Some(key) = try_typing::key_at(row, col) {
            let shift = a.borrow().trial.shift;
            press_try(a, key, shift, Some((row, col)));
        }
    });
    on_bg!(ui, app, on_try_special, |a, name: SharedString| {
        if name == "Shift" {
            let b = &mut *a.borrow_mut();
            b.trial.shift = !b.trial.shift;
            if let Some(ui) = b.ui() {
                ui.set_try_shift(b.trial.shift);
            }
        } else if let Some(key) = try_typing::special_key(&name) {
            press_try(a, key, false, None);
        }
    });
    on_bg!(ui, app, on_try_clear, |a| {
        clear_try(a);
        start_try(a);
    });
    on_bg!(ui, app, on_try_chord_toggled, |a, v: bool| {
        a.borrow_mut().trial.chord = Some(v);
        start_try(a);
    });
    #[cfg(any(target_os = "linux", windows))]
    wire_try_hardware_keys(ui, app);
}

/// 시범 입력 탭의 실제 글쇠. 글자가 아니라 글쇠 자리로 받아야 운영체제의 자판이나 입력기 상태와
/// 상관없이 편집 중인 자판대로 쳐진다. Slint 는 글자만 알려 주므로 그 앞의 winit 이벤트를 본다.
#[cfg(any(target_os = "linux", windows))]
fn wire_try_hardware_keys(ui: &StudioWindow, app: &Shared) {
    use i_slint_backend_winit::winit::{event::WindowEvent, keyboard::ModifiersState, platform::scancode::PhysicalKeyExtScancode};
    use i_slint_backend_winit::{EventResult, WinitWindowAccessor};

    let weak = Rc::downgrade(app);
    let mut mods = ModifiersState::empty();
    ui.window().on_winit_window_event(move |_, event| {
        let input = match event {
            WindowEvent::ModifiersChanged(m) => {
                mods = m.state();
                return EventResult::Propagate;
            }
            WindowEvent::KeyboardInput { event, is_synthetic: false, .. } if event.state.is_pressed() => event,
            _ => return EventResult::Propagate,
        };
        // Ctrl·Alt·Super 조합은 창의 단축키다.
        if !(mods - ModifiersState::SHIFT).is_empty() {
            return EventResult::Propagate;
        }
        let Some(a) = weak.upgrade() else { return EventResult::Propagate };
        let ready = {
            let b = a.borrow();
            matches!(b.ctx, Ctx::None)
                && b.ui().is_some_and(|ui| ui.get_current_tab() == TRY_TAB && ui.get_try_focused())
        };
        let key = input.physical_key.to_scancode().and_then(try_typing::key_from_scancode);
        let (true, Some((key, at))) = (ready, key) else { return EventResult::Propagate };
        if input.repeat && key.is_character_key() && a.borrow().trial.ignore_repeat {
            return EventResult::PreventDefault;
        }
        // 화면의 Shift 를 걸어 두고 실제 글쇠를 쳐도 된다.
        let shift = mods.shift_key() || a.borrow().trial.shift;
        press_try(&a, key, shift, at.map(|(r, c)| (i32::from(r), i32::from(c))));
        EventResult::PreventDefault
    });
}

/// 대화상자 단추와 입력.
fn wire_dialogs(ui: &StudioWindow, app: &Shared) {
    on!(ui, app, on_dialog_ok, |a| { dialog_ok(a) });
    on!(ui, app, on_dialog_cancel, |a| { dialog_cancel(a) });
    on!(ui, app, on_dialog_extra, |a| {
        // 저장 확인의 "버리고 계속".
        let taken = std::mem::replace(&mut a.borrow_mut().ctx, Ctx::None);
        let next = match taken {
            Ctx::Guard(n) => Some(n),
            other => {
                a.borrow_mut().ctx = other;
                None
            }
        };
        if let Some(n) = next {
            close_dialog(a);
            proceed(a, n);
        }
    });
    on!(ui, app, on_sa_changed, |a, text: SharedString| {
        update_save_as_hint(a, text.as_str());
    });
    on!(ui, app, on_km_changed, |a| { update_key_meta_problem(a) });
    on!(ui, app, on_cd_scope_changed, |a, idx: i32| {
        let scope = logic::scope_from_index(idx);
        if let Ctx::Combo {
            scope: s, extras, ..
        } = &mut a.borrow_mut().ctx
        {
            *s = scope;
            *extras = [None, None, None];
        }
        if let Some(ui) = a.borrow().ui.upgrade() {
            let list = jamo_catalog::combo_string_list(scope);
            ui.set_cd_first_model(jamo_view(&list));
            ui.set_cd_second_model(jamo_view(&list));
            ui.set_cd_result_model(jamo_view(&list));
            ui.set_cd_first(0);
            ui.set_cd_second(0);
            ui.set_cd_result(0);
        }
    });
}

/// 창 닫기: 저장하지 않은 변경이 있으면 먼저 묻는다.
fn wire_close(ui: &StudioWindow, app: &Shared) {
    let weak = Rc::downgrade(app);
    ui.window().on_close_requested(move || {
        let Some(a) = weak.upgrade() else {
            return slint::CloseRequestResponse::HideWindow;
        };
        flush_tag_input(&a);
        let dirty = {
            let b = a.borrow();
            !b.allow_close && b.editor.as_ref().is_some_and(super::state::editor_state::EditorState::is_modified)
        };
        if dirty {
            if matches!(a.borrow().ctx, Ctx::None) {
                guard(&a, GuardNext::Close);
            }
            slint::CloseRequestResponse::KeepWindowShown
        } else {
            slint::CloseRequestResponse::HideWindow
        }
    });
}

fn set_of(s: &SharedString) -> Option<String> {
    (!s.is_empty()).then(|| s.to_string())
}

// ───────────────────────────── 상태 갱신 ─────────────────────────────

impl App {
    fn section_expanded(&self, idx: usize) -> bool {
        if let Some(v) = self.drop_expanded.get(&idx) {
            return *v;
        }
        // 빌트인은 처음부터 펼친다. 사용자 묶음은 항목이 있을 때만 펼친다.
        self.drop_sections
            .get(idx)
            .is_none_or(|s| s.builtin || !s.items.is_empty())
    }

    fn ui(&self) -> Option<StudioWindow> {
        self.ui.upgrade()
    }
}

/// 레지스트리를 다시 읽어 자판 선택 목록을 만든다(저장·가져오기·선택 뒤에만).
fn rebuild_dropdown(app: &Shared) {
    {
        let mut b = app.borrow_mut();
        let reg = b.registry.borrow();
        let mut sections = Vec::new();
        for (lang_idx, lang) in ["korean", "english"].iter().enumerate() {
            let entry = |n: &str| {
                reg.find_raw(n).filter(|p| p.language == *lang).map(|p| {
                    (
                        n.to_string(),
                        logic::label_for_profile(&p),
                        p.layout_type.clone(),
                    )
                })
            };
            let builtin: Vec<_> = BUILTIN_NAMES.iter().filter(|n| !reg.is_user_override(n)).filter_map(|n| entry(n)).collect();
            let user: Vec<_> = reg
                .user_names()
                .iter()
                .filter_map(|n| entry(n))
                .collect();
            sections.push(DropSection {
                lang_idx,
                builtin: true,
                items: builtin,
            });
            sections.push(DropSection {
                lang_idx,
                builtin: false,
                items: user,
            });
        }
        drop(reg);
        b.drop_sections = sections;
        b.drop_expanded.clear();
    }
    render_dropdown(app);
}

fn render_dropdown(app: &Shared) {
    let b = app.borrow();
    let mut rows = Vec::new();
    let lang_titles = [t!("dropdown_lang_korean"), t!("dropdown_lang_english")];
    let mut last_lang = usize::MAX;
    for (i, s) in b.drop_sections.iter().enumerate() {
        if s.lang_idx != last_lang {
            last_lang = s.lang_idx;
            rows.push(DropRow {
                kind: 0,
                text: ss(&lang_titles[s.lang_idx]),
                ..Default::default()
            });
        }
        let expanded = b.section_expanded(i);
        let title = if s.builtin {
            t!("dropdown_source_builtin")
        } else {
            t!("dropdown_source_user")
        };
        rows.push(DropRow {
            kind: 1,
            text: ss(title),
            section: i32::try_from(i).unwrap_or(i32::MAX),
            expanded,
            ..Default::default()
        });
        if !expanded {
            continue;
        }
        if s.items.is_empty() {
            rows.push(DropRow {
                kind: 3,
                text: ss(t!("dropdown_empty")),
                ..Default::default()
            });
        }
        for (name, label, badge) in &s.items {
            rows.push(DropRow {
                kind: 2,
                text: ss(label),
                sub: ss(name),
                badge: ss(badge),
                name: ss(name),
                ..Default::default()
            });
        }
    }
    let current = b.current_name.as_deref().unwrap_or("");
    let cur_idx = rows
        .iter()
        .position(|r| r.kind == 2 && r.name == current)
        .map_or(-1, |i| i32::try_from(i).unwrap_or(i32::MAX));
    b.drop_model.set_vec(rows);
    if let Some(ui) = b.ui() {
        ui.set_drop_current(cur_idx);
    }
}

/// 자판 하나를 레지스트리에서 열어 편집 상태로 만든다.
fn apply_profile_selection(app: &Shared, name: &str) {
    let err = {
        let mut b = app.borrow_mut();
        let found = b.registry.borrow().find_raw(name);
        let (ed, err) = match found {
            Some(p) => {
                let (ed, err) = EditorState::with_registry(p, &b.registry.borrow());
                (Some(ed), err)
            }
            None => (None, None),
        };
        b.current_name = Some(name.to_string());
        b.editor = ed;
        let builtin = is_builtin_selection(name, &b.registry.borrow());
        b.is_builtin = builtin;
        b.rs_expanded.clear();
        err
    };
    if let Some(e) = err {
        toast_err(app, t!("toast_inherits_unresolved", err = e));
    }
    refresh(app);
}

/// 레지스트리를 다시 읽고 목록을 새로 만든 뒤 그 자판을 연다.
fn select_profile(app: &Shared, name: &str) {
    app.borrow().registry.borrow_mut().scan();
    rebuild_dropdown(app);
    apply_profile_selection(app, name);
}

/// 머리줄과 네 탭 전체를 편집 상태에 맞춘다.
fn refresh(app: &Shared) {
    {
        let b = app.borrow();
        let Some(ui) = b.ui() else { return };
        let name = b.current_name.clone().unwrap_or_default();
        let is_korean = b
            .editor
            .as_ref()
            .is_some_and(|e| e.buf.language == "korean");
        ui.set_has_editor(b.editor.is_some());
        ui.set_is_builtin(b.is_builtin);
        ui.set_is_korean(is_korean);
        let subtitle = if b.is_builtin && !name.is_empty() {
            format!("{name}  ·  {}", t!("badge_builtin"))
        } else {
            name.clone()
        };
        ui.set_window_title(ss(if subtitle.is_empty() {
            t!("app_title").to_string()
        } else {
            format!("{} — {subtitle}", t!("app_title"))
        }));
        // 목록에 없는 자판(새로 만들기·복제 직후)은 식별자를 그대로 보인다.
        let label = if name.is_empty() {
            t!("header_profile_dropdown_label").to_string()
        } else {
            b.registry
                .borrow()
                .find_raw(&name)
                .map(|p| logic::label_for_profile(&p))
                .unwrap_or(name)
        };
        ui.set_dropdown_label(ss(label));
        let source = if b.current_name.as_deref().unwrap_or_default().is_empty() {
            String::new()
        } else if b.is_builtin {
            t!("dropdown_source_builtin").to_string()
        } else {
            t!("dropdown_source_user").to_string()
        };
        ui.set_dropdown_source(ss(source));
        // 자판이 바뀌었으면 선택한 키도 풀어 낡은 글자가 남지 않게 한다.
        ui.set_sel_row(-1);
        ui.set_sel_col(-1);
        ui.set_ke_problem(SharedString::default());
        fill_basic(&ui, b.editor.as_ref(), &b.drop_sections);
    }
    render_dropdown(app);
    render_keys(app);
    render_combos(app);
    render_extended(app);
    if app.borrow().ui().is_some_and(|ui| ui.get_current_tab() == TRY_TAB) {
        start_try(app);
    }
}

// ───────────────────────────── 시범 입력 ─────────────────────────────

/// 지금 편집 상태로 엔진을 새로 만든다(탭을 열 때, 탭에서 자판을 바꿨을 때). 친 글은 이어 쓴다.
fn start_try(app: &Shared) {
    if app.borrow().trial.name != app.borrow().current_name {
        clear_try(app);
    }
    {
        let b = &mut *app.borrow_mut();
        let Some(ui) = b.ui() else { return };
        b.trial.timer.stop();
        b.trial.shift = false;
        b.trial.name.clone_from(&b.current_name);
        let kept = b.trial.session.take().map_or_else(|| std::mem::take(&mut b.trial.kept), TrySession::finish);
        let user = unim::config::Config::load_from_default_path().engine;
        b.trial.ignore_repeat = user.ignore_key_repeat && b.editor.as_ref().is_some_and(|e| e.buf.language == "korean");
        let user = user.korean;
        let chord = b.trial.chord.unwrap_or_else(|| try_typing::chord_ms(&user).is_some());
        let mut problem = String::new();
        if let Some(ed) = b.editor.as_ref() {
            ui.set_override_active(override_applies(&user.layout, user.active_rule_sets.as_ref(), &ed.buf.name));
            match TrySession::new(&ed.to_save_profile(), &b.registry.borrow(), &user, chord, kept.clone()) {
                Ok(s) => b.trial.session = Some(s),
                Err(e) => {
                    b.trial.kept = kept;
                    problem = e;
                }
            }
        }
        ui.set_try_shift(false);
        ui.set_try_row(-1);
        ui.set_try_col(-1);
        ui.set_try_problem(ss(problem));
        ui.set_try_can_chord(b.editor.as_ref().is_some_and(|e| e.buf.language == "korean" && e.buf.moachigi.is_some()));
        ui.set_try_chord(chord);
    }
    show_try(&app.borrow());
}

/// 친 글을 비운다.
fn clear_try(app: &Shared) {
    let mut b = app.borrow_mut();
    b.trial.session = None;
    b.trial.kept.clear();
}

/// 시범 입력에 글쇠 하나를 넣는다. `at` 은 자판 그림에 비출 자리.
fn press_try(app: &Shared, key: unim::keycode::KeyCode, shift: bool, at: Option<(i32, i32)>) {
    let b = &mut *app.borrow_mut();
    let Some(ui) = b.ui() else { return };
    b.trial.shift = false;
    ui.set_try_shift(false);
    let Some(s) = b.trial.session.as_mut() else { return };
    s.press(key, shift);
    let (row, col) = at.unwrap_or((-1, -1));
    ui.set_try_row(row);
    ui.set_try_col(col);
    match s.chord_pending() {
        Some((epoch, ms)) => {
            let w = Rc::downgrade(app);
            b.trial.timer.start(slint::TimerMode::SingleShot, Duration::from_millis(ms.into()), move || {
                let Some(a) = w.upgrade() else { return };
                if let Some(s) = a.borrow_mut().trial.session.as_mut() {
                    s.chord_timeout(epoch);
                }
                show_try(&a.borrow());
            });
        }
        None => b.trial.timer.stop(),
    }
    show_try(b);
}

fn show_try(b: &App) {
    let Some(ui) = b.ui() else { return };
    let (text, preedit) = b.trial.session.as_ref().map_or((b.trial.kept.as_str(), ""), |s| (s.text(), s.preedit()));
    ui.set_try_text(ss(text));
    ui.set_try_preedit(ss(preedit));
}

fn fill_basic(ui: &StudioWindow, ed: Option<&EditorState>, sections: &[DropSection]) {
    let Some(ed) = ed else {
        for set in [
            StudioWindow::set_b_type,
            StudioWindow::set_b_name,
            StudioWindow::set_b_disp_ko,
            StudioWindow::set_b_disp_en,
            StudioWindow::set_b_inherits,
            StudioWindow::set_b_author,
            StudioWindow::set_b_version,
            StudioWindow::set_b_license,
            StudioWindow::set_b_desc_ko,
            StudioWindow::set_b_desc_en,
            StudioWindow::set_b_tag_input,
        ] {
            set(ui, SharedString::default());
        }
        ui.set_b_type_model(strings(Vec::new()));
        ui.set_b_inh_model(strings(Vec::new()));
        ui.set_b_type_idx(0);
        ui.set_b_inh_idx(0);
        ui.set_b_lang(0);
        ui.set_b_moachigi(false);
        ui.set_b_unpack_lone(false);
        ui.set_b_tag_rows(ModelRc::default());
        return;
    };
    let p = &ed.buf;
    ui.set_b_lang(i32::from(p.language != "korean"));
    ui.set_b_type(ss(&p.layout_type));
    ui.set_b_name(ss(&p.name));
    ui.set_b_disp_ko(ss(localized_lang(p.metadata.display_name.as_ref(), "ko")));
    ui.set_b_disp_en(ss(localized_lang(p.metadata.display_name.as_ref(), "en")));
    ui.set_b_inherits(ss(p.inherits.clone().unwrap_or_default()));
    ui.set_b_author(ss(p.metadata.author.clone().unwrap_or_default()));
    ui.set_b_version(ss(p.metadata.version.clone().unwrap_or_default()));
    ui.set_b_license(ss(p.metadata.license.clone().unwrap_or_default()));
    ui.set_b_desc_ko(ss(localized_lang(p.metadata.description.as_ref(), "ko")));
    ui.set_b_desc_en(ss(localized_lang(p.metadata.description.as_ref(), "en")));
    ui.set_b_tag_input(SharedString::default());
    fill_tags(ui, &p.metadata.tags);
    ui.set_b_moachigi(p.moachigi.is_some());
    ui.set_b_unpack_lone(p.unpack_lone_double_default());
    // 자판 유형·상속 선택칸. 알려진 값 목록은 자판 선택 목록(빌트인·사용자)에서 모은다.
    let lang_idx = usize::from(p.language != "korean");
    let in_lang = || sections.iter().filter(|s| s.lang_idx == lang_idx).flat_map(|s| s.items.iter());
    let custom = t!("type_custom_entry").to_string();
    let types: Vec<String> = in_lang().map(|i| i.2.clone()).filter(|t| *t != custom).collect();
    let (mut tlist, tidx) = logic::type_choices(&types, &p.layout_type);
    tlist.push(custom);
    ui.set_b_type_idx(i32::try_from(tidx).unwrap_or(i32::MAX));
    ui.set_b_type_model(strings(tlist));
    // 상속은 레지스트리의 어느 자판이든 가리킬 수 있다(언어 무관).
    let names: Vec<String> = sections
        .iter()
        .flat_map(|s| s.items.iter())
        .map(|i| i.0.clone())
        .filter(|n| *n != p.name)
        .collect();
    let (ilist, iidx) = logic::inherits_choices(&names, p.inherits.as_deref().unwrap_or(""));
    let ilist: Vec<String> = ilist
        .into_iter()
        .enumerate()
        .map(|(i, n)| if i == 0 { t!("dropdown_empty").to_string() } else { n })
        .collect();
    ui.set_b_inh_idx(i32::try_from(iidx).unwrap_or(i32::MAX));
    ui.set_b_inh_model(strings(ilist));
}

/// 태그 칩을 줄 나눔해 그린다.
fn fill_tags(ui: &StudioWindow, tags: &[String]) {
    let rows: Vec<TagRow> = logic::wrap_tags(tags, 34)
        .into_iter()
        .map(|row| TagRow {
            chips: ModelRc::from(Rc::new(VecModel::from(
                row.into_iter()
                    .map(|(t, i)| TagChip { text: ss(t), index: i32::try_from(i).unwrap_or(i32::MAX) })
                    .collect::<Vec<_>>(),
            ))),
        })
        .collect();
    ui.set_b_tag_rows(ModelRc::from(Rc::new(VecModel::from(rows))));
}

fn render_keys(app: &Shared) {
    let b = app.borrow();
    let caps = match b.editor.as_ref() {
        None => keyboard::key_caps(None, None),
        Some(ed) if ed.buf.language == "korean" => keyboard::key_caps(Some(&ed.buf), None),
        Some(ed) => keyboard::key_caps_editing_english(&ed.buf),
    };
    let rows: Vec<KeyCap> = caps
        .into_iter()
        .map(|k| {
            let special = match k.special.as_str() {
                SPECIAL_HANJA => t!("kbv_key_hanja").to_string(),
                SPECIAL_HANGUL => t!("kbv_key_hangul").to_string(),
                s => s.to_string(),
            };
            let a11y = if k.row < 0 {
                special.clone()
            } else {
                let eng = pair_label(&k.eng_lower, &k.eng_upper);
                if k.han_lower.is_empty() && k.han_upper.is_empty() {
                    eng
                } else {
                    let han = pair_label(&k.han_lower, &k.han_upper);
                    t!("key_cell_a11y_with_han", eng = eng, han = han).to_string()
                }
            };
            KeyCap {
                x: k.x,
                y: k.y,
                w: k.w,
                h: k.h,
                special: ss(special),
                eng_upper: ss(k.eng_upper),
                eng_lower: ss(k.eng_lower),
                han_upper: ss(k.han_upper),
                han_lower: ss(k.han_lower),
                han_upper_role: k.han_upper_role,
                han_lower_role: k.han_lower_role,
                row: k.row,
                col: k.col,
                a11y: ss(a11y),
            }
        })
        .collect();
    b.keys_model.set_vec(rows);
    refresh_changes(app);
}

fn combo_text(t: &RawTriple) -> String {
    format!(
        "{} + {} → {}",
        keyboard::display_jamo(&t.first),
        keyboard::display_jamo(&t.second),
        keyboard::display_jamo(&t.result)
    )
}

fn combo_rows(list: &[RawTriple]) -> Vec<ComboRow> {
    list.iter()
        .enumerate()
        .map(|(i, t)| ComboRow {
            text: ss(combo_text(t)),
            idx: i32::try_from(i).unwrap_or(i32::MAX),
            a: ss(keyboard::display_jamo(&t.first)),
            b: ss(keyboard::display_jamo(&t.second)),
            c: ss(keyboard::display_jamo(&t.result)),
        })
        .collect()
}

/// 접근성 이름의 "아래 / 위" 표기. 한쪽이 비면 슬래시 없이 남은 쪽만.
fn pair_label(lower: &str, upper: &str) -> String {
    match (lower.is_empty(), upper.is_empty()) {
        (false, false) => format!("{lower} / {upper}"),
        (false, true) => lower.to_string(),
        (true, false) => upper.to_string(),
        (true, true) => String::new(),
    }
}

/// 조합·확장 탭의 목록을 다시 만들면 포커스를 가진 줄이 사라진다.
/// 단축키가 계속 먹도록 창으로 포커스를 되돌린다(대화상자가 열려 있으면 두지 않는다).
fn refocus_list_tab(app: &Shared) {
    let b = app.borrow();
    if !matches!(b.ctx, Ctx::None) {
        return;
    }
    if let Some(ui) = b.ui()
        && matches!(ui.get_current_tab(), 2 | 3) && ui.get_dialog() == 0 {
            ui.invoke_focus_main();
        }
}

fn render_combos(app: &Shared) {
    render_combos_inner(app);
    refocus_list_tab(app);
}

fn render_combos_inner(app: &Shared) {
    let b = app.borrow();
    let get = |k| b.editor.as_ref().map(|e| e.combos(k)).unwrap_or_default();
    b.cho_model.set_vec(combo_rows(&get(ComboKind::Cho)));
    b.jung_model.set_vec(combo_rows(&get(ComboKind::Jung)));
    b.jong_model.set_vec(combo_rows(&get(ComboKind::Jong)));
}

fn meta_rows(list: Vec<(String, KeyMeta)>) -> Vec<MetaRow> {
    list.into_iter()
        .map(|(k, m)| MetaRow {
            title: ss(t!("key_meta_row_title", key = k)),
            summary: ss(logic::meta_summary(&m)),
            key: ss(k),
        })
        .collect()
}

fn render_extended(app: &Shared) {
    render_extended_inner(app);
    refocus_list_tab(app);
}

/// 규칙 세트 description 을 한 줄로. 현재 UI 언어를 먼저, 없으면 다른 언어.
fn rule_set_desc(ed: &EditorState, name: &str) -> String {
    let Some(rs) = ed.rule_sets().get(name) else { return String::new() };
    let ko_first = rust_i18n::locale().starts_with("ko");
    let (a, b) = if ko_first { ("ko", "en") } else { ("en", "ko") };
    let pick = |l: &str| localized_lang(rs.description.as_ref(), l);
    logic::one_line_desc(&pick(a), &pick(b))
}

fn render_extended_inner(app: &Shared) {
    let b = app.borrow();
    let Some(ui) = b.ui() else { return };
    let Some(ed) = b.editor.as_ref() else {
        ui.set_override_active(false);
        ui.set_rs_any_expanded(false);
        ui.set_can_galma(false);
        b.rs_model.set_vec(Vec::new());
        b.meta_model.set_vec(Vec::new());
        return;
    };
    ui.set_override_active(settings_override_for(&ed.buf.name));
    let rows: Vec<RuleSetRow> = ed
        .rule_set_names()
        .into_iter()
        .map(|name| RuleSetRow {
            active: ed.rule_set_effective_active(&name),
            expanded: b.rs_expanded.contains(&name),
            combos: ModelRc::new(VecModel::from(combo_rows(&ed.rule_set_combos(&name)))),
            metas: ModelRc::new(VecModel::from(meta_rows(ed.rule_set_key_meta_iter(&name)))),
            desc: ss(rule_set_desc(ed, &name)),
            name: ss(name),
        })
        .collect();
    let any_expanded = rows.iter().any(|r| r.expanded);
    b.rs_model.set_vec(rows);
    ui.set_rs_any_expanded(any_expanded);
    b.meta_model.set_vec(meta_rows(ed.key_meta_iter()));
    sync_can_galma(&b);
}

/// 갈마들이를 쓸 수 있는 자판일 때만 채우기 단추를 보인다.
fn sync_can_galma(b: &App) {
    if let Some(ui) = b.ui() {
        ui.set_can_galma(b.editor.as_ref().is_some_and(EditorState::can_use_galma));
    }
}

fn basic_edited(app: &Shared, field: &str, v: String) {
    let b = &mut *app.borrow_mut();
    let Some(ed) = b.editor.as_mut() else { return };
    let non_empty = |v: String| Some(v).filter(|s| !s.is_empty());
    match field {
        "type" => {
            ed.set_layout_type(&v);
            let can_galma = ed.can_use_galma();
            let is_korean = ed.buf.language == "korean";
            // 두벌식 여부가 바뀌면 자판 탭의 선택한 키 상태(읽기 전용·자모 도우미)도 맞춘다.
            if let Some(ui) = b.ui() {
                ui.set_can_galma(can_galma);
                let row = ui.get_sel_row();
                if row >= 0 {
                    let is_2bul = logic::is_2bul_type(&v);
                    let readonly = is_2bul && row == 0;
                    ui.set_ke_is_2bul(is_2bul);
                    ui.set_ke_readonly(readonly);
                    ui.set_ke_helper(is_korean && !readonly);
                    if is_2bul && ui.get_ke_scope() > 1 {
                        ui.set_ke_scope(0);
                    }
                }
            }
        }
        "name" => ed.rename(v),
        "display-ko" => ed.set_display_name_ko(Some(v)),
        "display-en" => ed.set_display_name_en(Some(v)),
        "inherits" => {
            let base = if v.is_empty() {
                None
            } else {
                let reg = b.registry.borrow();
                reg.find_raw(&v)
                    .and_then(|p| unim::keystroke::profile::resolve_inherits(&p, &reg).ok())
            };
            ed.set_inherits(Some(v));
            ed.set_base(base);
        }
        "author" => ed.set_metadata_author(non_empty(v)),
        "version" => ed.set_metadata_version(non_empty(v)),
        "license" => ed.set_license(Some(v)),
        "desc-ko" => ed.set_description_ko(Some(v)),
        "desc-en" => ed.set_description_en(Some(v)),
        _ => {}
    }
}

// ───────────────────────────── 알림 ─────────────────────────────

fn toast(app: &Shared, text: impl Into<String>) {
    push_toast(app, text.into(), false);
}

/// 실패·거부를 알리는 알림.
fn toast_err(app: &Shared, text: impl Into<String>) {
    push_toast(app, text.into(), true);
}

fn push_toast(app: &Shared, text: String, error: bool) {
    app.borrow_mut().toasts.push_back((text, error));
    if !app.borrow().toast_busy {
        next_toast(app);
    }
}

fn next_toast(app: &Shared) {
    let mut b = app.borrow_mut();
    let Some(ui) = b.ui() else { return };
    let Some((text, error)) = b.toasts.pop_front() else {
        b.toast_busy = false;
        ui.set_toast_visible(false);
        return;
    };
    b.toast_busy = true;
    ui.set_toast_text(ss(text));
    ui.set_toast_error(error);
    ui.set_toast_visible(true);
    let w: Weak<RefCell<App>> = Rc::downgrade(app);
    b.toast_timer
        .start(slint::TimerMode::SingleShot, TOAST_DURATION, move || {
            if let Some(a) = w.upgrade() {
                next_toast(&a);
            }
        });
}

// ───────────────────────────── 동작 ─────────────────────────────

fn action(app: &Shared, name: &str) {
    // 대화상자가 열려 있으면 단축키·메뉴 동작을 받지 않는다.
    if !matches!(app.borrow().ctx, Ctx::None) {
        return;
    }
    match name {
        "new" => guard(app, GuardNext::New),
        "duplicate" => guard(app, GuardNext::Duplicate),
        "import" => guard(app, GuardNext::Import),
        "save" => {
            save_current(app);
        }
        "save-as" => open_save_as(app),
        "export" => export_json(app),
        "revert" => {
            let reverted = match app.borrow_mut().editor.as_mut() {
                Some(ed) => {
                    ed.revert();
                    true
                }
                None => false,
            };
            if reverted {
                refresh(app);
                toast(app, t!("toast_reverted"));
            }
        }
        "folder" => open_user_folder(app),
        "help" => open_dialog(app, Ctx::Help, dlg::HELP),
        "about" => open_dialog(app, Ctx::About, dlg::ABOUT),
        "settings" => {
            if let Err(e) = spawn_detached(std::process::Command::new(settings_program())) {
                toast_err(app, t!("toast_settings_launch_failed", err = e.to_string()));
            }
        }
        _ => {}
    }
}

/// 파일 선택 창 공통 설정. Windows 는 두 가지를 정한다.
/// - 시작 폴더: 지정하지 않으면 작업 폴더(시작 메뉴에서는 설치 폴더)에서 열리므로 문서 폴더를 준다.
/// - 부모 창: 부모가 없으면 선택 창이 모달이 아니어서, 창을 닫는 Enter·클릭이 편집기로 새어
///   들어간다(빈 칸 클릭이 키 편집을 연 사례). 부모를 주면 그동안 편집기 창이 비활성화된다.
///
/// 그 밖의 플랫폼은 포털이 고르는 기본값을 따른다.
fn file_dialog(app: &Shared) -> rfd::AsyncFileDialog {
    let d = rfd::AsyncFileDialog::new();
    #[cfg(windows)]
    {
        let mut d = d;
        if let Some(docs) = dirs::document_dir().filter(|p| p.is_dir()) {
            d = d.set_directory(docs);
        }
        if let Some(ui) = app.borrow().ui() {
            d = d.set_parent(&ui.window().window_handle());
        }
        d
    }
    #[cfg(not(windows))]
    {
        let _ = app;
        d
    }
}

/// UNIM 설정 앱 실행 파일. Windows 는 설치 폴더(이 exe 와 같은 곳)의 unim-settings.exe,
/// 그 밖은 PATH 의 unim-settings.
fn settings_program() -> std::path::PathBuf {
    #[cfg(windows)]
    if let Some(p) = std::env::current_exe()
        .ok()
        .and_then(|e| e.parent().map(|d| d.join("unim-settings.exe")))
        .filter(|p| p.is_file())
    {
        return p;
    }
    std::path::PathBuf::from("unim-settings")
}

/// 자식 프로세스를 띄우고, 끝나면 거두는 스레드를 붙인다(좀비 방지).
fn spawn_detached(mut cmd: std::process::Command) -> std::io::Result<()> {
    let mut child = cmd.spawn()?;
    std::thread::spawn(move || {
        let _ = child.wait();
    });
    Ok(())
}

fn open_user_folder(app: &Shared) {
    let dir = layout_user_path("_").and_then(|p| p.parent().map(std::path::Path::to_path_buf));
    let ok = dir.is_some_and(|d| {
        if std::fs::create_dir_all(&d).is_err() {
            return false;
        }
        #[cfg(target_os = "windows")]
        let mut cmd = std::process::Command::new("explorer");
        #[cfg(target_os = "macos")]
        let mut cmd = std::process::Command::new("open");
        #[cfg(not(any(target_os = "windows", target_os = "macos")))]
        let mut cmd = std::process::Command::new("xdg-open");
        cmd.arg(&d);
        spawn_detached(cmd).is_ok()
    });
    if !ok {
        toast_err(app, t!("toast_open_folder_failed"));
    }
}

/// 저장하지 않은 변경이 있으면 확인 대화상자를 띄우고, 없으면 바로 이어 한다.
fn guard(app: &Shared, next: GuardNext) {
    flush_tag_input(app);
    let dirty = app.borrow().editor.as_ref().is_some_and(super::state::editor_state::EditorState::is_modified);
    if dirty {
        set_guard_info(app);
        open_dialog(app, Ctx::Guard(next), dlg::GUARD);
    } else {
        proceed(app, next);
    }
}

/// 저장 확인창에 보일 "무엇이 바뀌었나" 목록.
fn set_guard_info(app: &Shared) {
    let b = app.borrow();
    let (Some(ui), Some(ed)) = (b.ui(), b.editor.as_ref()) else { return };
    let name = ui.get_dropdown_label();
    ui.set_guard_title(ss(t!("change_title", name = name.to_string())));
    let lines = crate::change_text::lines(&ed.changes(), 8);
    ui.set_guard_lines(strings(lines));
}

/// 키 단위 변경 표시(선택한 키의 "바뀜" 칩, "바꾼 키 N개")를 맞춘다.
fn refresh_changes(app: &Shared) {
    let b = app.borrow();
    let Some(ui) = b.ui() else { return };
    let Some(ed) = b.editor.as_ref() else {
        ui.set_changed_key_count(0);
        ui.set_sel_changed(false);
        return;
    };
    let n = crate::state::changes::key_changes(&ed.original, &ed.buf).len();
    ui.set_changed_key_count(i32::try_from(n).unwrap_or(i32::MAX));
    let (r, c) = (ui.get_sel_row(), ui.get_sel_col());
    ui.set_sel_changed(
        r >= 0 && c >= 0 && crate::state::changes::key_changed(&ed.original, &ed.buf, u8::try_from(r).unwrap_or(u8::MAX), u8::try_from(c).unwrap_or(u8::MAX)),
    );
}

fn proceed(app: &Shared, next: GuardNext) {
    match next {
        GuardNext::Select(name) => apply_profile_selection(app, &name),
        GuardNext::New => open_new_profile(app),
        GuardNext::Duplicate => open_duplicate(app),
        GuardNext::Import => import_json(app),
        GuardNext::Close => {
            app.borrow_mut().allow_close = true;
            let _ = slint::quit_event_loop();
        }
    }
}

fn open_dialog(app: &Shared, ctx: Ctx, id: i32) {
    app.borrow_mut().ctx = ctx;
    if let Some(ui) = app.borrow().ui() {
        ui.set_dialog(id);
    }
}

fn close_dialog(app: &Shared) {
    app.borrow_mut().ctx = Ctx::None;
    if let Some(ui) = app.borrow().ui() {
        ui.invoke_close_dialog();
    }
}

fn dialog_cancel(app: &Shared) {
    // 파일 선택 창은 그 창에서 닫아야 한다.
    if matches!(app.borrow().ctx, Ctx::FileDialog) {
        return;
    }
    // 저장 확인의 취소·Esc 는 "아무것도 하지 않음"이다(자판 선택도 그대로).
    close_dialog(app);
}

fn dialog_ok(app: &Shared) {
    let ctx = std::mem::replace(&mut app.borrow_mut().ctx, Ctx::None);
    let ui = app.borrow().ui();
    let Some(ui) = ui else { return };
    match ctx {
        Ctx::None => {}
        Ctx::FileDialog => app.borrow_mut().ctx = Ctx::FileDialog,
        Ctx::Help | Ctx::About => close_dialog(app),
        Ctx::Guard(next) => {
            close_dialog(app);
            if save_current(app) {
                proceed(app, next);
            }
        }
        Ctx::SaveAs => {
            confirm_save_as(app, &ui);
        }
        Ctx::Combo {
            target,
            idx,
            scope,
            extras,
        } => {
            confirm_combo(app, &ui, &target, idx, scope, extras);
        }
        Ctx::RuleSet { edit } => {
            confirm_rule_set(app, &ui, edit.as_deref());
        }
        Ctx::KeyMeta {
            set,
            edit,
            existing,
        } => {
            confirm_key_meta(app, &ui, set, edit, existing);
        }
        Ctx::New => {
            close_dialog(app);
            create_new_profile(app, &ui);
        }
        Ctx::Duplicate { base } => {
            confirm_duplicate(app, &ui, *base);
        }
    }
}

/// 다른 이름으로 저장 확인.
fn confirm_save_as(app: &Shared, ui: &StudioWindow) {
    let name = ui.get_sa_text().trim().to_string();
    let conflict = {
        let b = app.borrow();
        let reg = b.registry.borrow();
        validate_new_name(&name, &reg, b.current_name.as_deref())
    };
    if conflict != NameConflict::None {
        // 확인 단추가 꺼져 있어 여기 오지 않지만, 대화상자는 그대로 둔다.
        app.borrow_mut().ctx = Ctx::SaveAs;
        return;
    }
    close_dialog(app);
    let res = {
        let b = &mut *app.borrow_mut();
        let reg = b.registry.borrow();
        b.editor.as_mut().map(|ed| {
            let old = ed.buf.metadata.display_name.clone();
            // 같은 이름으로 덮어쓸 때는 사본이 아니므로 표시 이름을 그대로 둔다.
            if let Some(shown) = old.as_ref().filter(|_| ed.buf.name != name) {
                ed.buf.metadata.display_name = Some(logic::copy_display_name(shown, &name, &reg));
            }
            let res = ed.save_as(name.clone(), &reg);
            if res.is_err() {
                ed.buf.metadata.display_name = old;
            }
            res
        })
    };
    match res {
        Some(Ok(path)) => {
            toast(app, t!("toast_saved", path = path.display().to_string()));
            warn_ignored_row1(app);
            select_profile(app, &name);
        }
        Some(Err(e)) => toast_err(app, save_error_text(&e)),
        None => {}
    }
}

/// 낱자 결합 규칙 추가·수정 확인.
fn confirm_combo(
    app: &Shared,
    ui: &StudioWindow,
    target: &ComboTarget,
    idx: Option<usize>,
    scope: Scope,
    extras: [Option<char>; 3],
) {
    close_dialog(app);
    let picks = [ui.get_cd_first(), ui.get_cd_second(), ui.get_cd_result()];
    let mut chars = [None; 3];
    for (slot, sel) in picks.iter().enumerate() {
        chars[slot] = jamo_catalog::entry_at(scope, u32::try_from((*sel).max(0)).unwrap_or(u32::MAX))
            .map(|e| jamo_catalog::combo_char(scope, e))
            .or(extras[slot]);
    }
    let [Some(first), Some(second), Some(result)] = chars else {
        return;
    };
    let triple = RawTriple {
        first: first.to_string(),
        second: second.to_string(),
        result: result.to_string(),
    };
    if let Some(ed) = app.borrow_mut().editor.as_mut() {
        match (target, idx) {
            (ComboTarget::Base(k), Some(i)) => {
                ed.update_combo(*k, i, triple);
            }
            (ComboTarget::Base(k), None) => ed.push_combo(*k, triple),
            (ComboTarget::RuleSet(n), Some(i)) => {
                ed.update_rule_set_combo(n, i, triple);
            }
            (ComboTarget::RuleSet(n), None) => ed.push_rule_set_combo(n, triple),
        }
    }
    match target {
        ComboTarget::Base(_) => render_combos(app),
        ComboTarget::RuleSet(_) => render_extended(app),
    }
}

/// 규칙 세트 추가·수정 확인.
fn confirm_rule_set(app: &Shared, ui: &StudioWindow, edit: Option<&str>) {
    close_dialog(app);
    let name = edit.map_or_else(|| ui.get_rs_name().to_string(), str::to_string);
    if name.is_empty() {
        toast_err(app, t!("rule_set_name_required"));
        return;
    }
    let added = {
        let mut b = app.borrow_mut();
        let Some(ed) = b.editor.as_mut() else { return };
        if edit.is_none() && !ed.add_rule_set(name.clone()) {
            false
        } else {
            ed.set_rule_set_description(
                &name,
                ui.get_rs_desc_ko().to_string(),
                ui.get_rs_desc_en().to_string(),
            );
            ed.toggle_rule_set(&name, ui.get_rs_active());
            true
        }
    };
    if !added {
        toast_err(app, t!("rule_set_name_exists"));
        return;
    }
    render_extended(app);
}

/// 키별 속성 추가·수정 확인.
/// 키 메타 대화상자의 갈마들이 칸을 읽는다.
fn galma_input(ui: &StudioWindow) -> Result<Option<GalmaAlt>, &'static str> {
    logic::parse_galma(
        ui.get_km_galma_on(),
        ui.get_km_ctx_on(),
        [&ui.get_km_galma_jung(), &ui.get_km_galma_jong(), &ui.get_km_galma_join()],
    )
}

fn confirm_key_meta(
    app: &Shared,
    ui: &StudioWindow,
    set: Option<String>,
    edit: Option<String>,
    existing: Vec<String>,
) {
    let key = ui.get_km_key().to_string();
    let ctx_on = ui.get_km_ctx_on();
    let to = ui.get_km_to().to_string();
    let fallback = ui.get_km_fallback().to_string();
    let galma = galma_input(ui);
    if let Some(p) = logic::input_problem(&key, &existing, edit.as_deref(), ctx_on, &to, &fallback)
        .or(galma.as_ref().err().copied())
    {
        // 확인 단추가 꺼져 있어 보통 오지 않는다. 대화상자는 그대로 두고 알린다.
        app.borrow_mut().ctx = Ctx::KeyMeta {
            set,
            edit,
            existing,
        };
        toast_err(app, t!(p));
        return;
    }
    close_dialog(app);
    let vowel_combine_head = match ui.get_km_vch() {
        1 => Some(true),
        2 => Some(false),
        _ => None,
    };
    let when_idx = usize::try_from(ui.get_km_when().max(0)).unwrap_or(usize::MAX).min(logic::WHEN_VARIANTS.len() - 1);
    let context_alt = ctx_on.then(|| ContextAlt {
        when: logic::WHEN_VARIANTS[when_idx].clone(),
        to,
        fallback,
    });
    let meta = KeyMeta {
        vowel_combine_head,
        context_alt,
        galma: galma.unwrap_or_default(),
    };
    if let Some(ed) = app.borrow_mut().editor.as_mut() {
        let renamed = edit.as_deref().filter(|old| *old != key);
        match &set {
            None => {
                if let Some(old) = renamed {
                    ed.remove_key_meta(old);
                }
                ed.set_key_meta(key, meta);
            }
            Some(n) => {
                if let Some(old) = renamed {
                    ed.remove_rule_set_key_meta(n, old);
                }
                ed.set_rule_set_key_meta(n, key, meta);
            }
        }
    }
    render_extended(app);
}

/// 자판 복제 확인.
fn confirm_duplicate(app: &Shared, ui: &StudioWindow, mut copy: LayoutProfile) {
    close_dialog(app);
    let text = ui.get_dp_name().to_string();
    let Some(name) = checked_new_name(app, &text) else {
        return;
    };
    copy.name.clone_from(&name);
    if let Some(shown) = copy.metadata.display_name.take() {
        let named = logic::copy_display_name(&shown, &name, &app.borrow().registry.borrow());
        copy.metadata.display_name = Some(named);
    }
    let mut ed = EditorState::new(copy);
    ed.mark_unsaved_new();
    {
        let mut b = app.borrow_mut();
        b.editor = Some(ed);
        b.current_name = Some(name);
        b.is_builtin = false;
        b.rs_expanded.clear();
    }
    refresh(app);
}

/// 새 이름 검사(새로 만들기·복제). 문제가 있으면 알리고 None.
fn checked_new_name(app: &Shared, text: &str) -> Option<String> {
    if text.is_empty() {
        toast_err(app, t!("rule_set_name_required"));
        return None;
    }
    let name = text.trim().to_string();
    let conflict = validate_new_name(&name, &app.borrow().registry.borrow(), None);
    if conflict != NameConflict::None {
        toast_err(app, name_conflict_text(conflict));
        return None;
    }
    Some(name)
}

/// 사용자에게 보일 검증 메시지의 i18n 키.
fn conflict_message_key(conflict: NameConflict) -> &'static str {
    match conflict {
        NameConflict::None => "save_as_hint_ok",
        NameConflict::BuiltinExists => "save_as_hint_builtin",
        NameConflict::UserExists => "save_as_hint_user_exists",
        NameConflict::InvalidChars => "save_as_hint_invalid",
        NameConflict::Empty => "save_as_hint_empty",
    }
}

fn name_conflict_text(c: NameConflict) -> String {
    t!("toast_name_conflict", reason = t!(conflict_message_key(c))).to_string()
}

fn create_new_profile(app: &Shared, ui: &StudioWindow) {
    let text = ui.get_np_name().to_string();
    let Some(name) = checked_new_name(app, &text) else {
        return;
    };
    let korean = ui.get_np_lang() == 0;
    let (language, base, default_type) = if korean {
        ("korean", "ko_2bulstd", "2bul")
    } else {
        ("english", "en_qwerty", "qwerty")
    };
    let typed = ui.get_np_type().to_string();
    let layout_type = if typed.is_empty() {
        default_type.to_string()
    } else {
        typed
    };
    let Ok(base_profile) = unim::keystroke::profile::load_builtin_profile(base) else {
        return;
    };
    let profile = logic::blank_layout(base_profile, name.clone(), language, layout_type);
    let mut ed = EditorState::new(profile);
    ed.mark_unsaved_new();
    {
        let mut b = app.borrow_mut();
        b.editor = Some(ed);
        b.current_name = Some(name);
        b.is_builtin = false;
        b.rs_expanded.clear();
    }
    refresh(app);
}

fn save_error_text(e: &SaveError) -> String {
    match e {
        SaveError::Invalid(why) => t!("toast_save_invalid", err = why).to_string(),
        other => t!("toast_save_failed", err = other.to_string()).to_string(),
    }
}

/// 저장 뒤 안내: 두벌식 1행 한글, 상속 끊김, 꺼진 규칙 세트 문제.
fn warn_ignored_row1(app: &Shared) {
    let (row1, notes) = {
        let mut b = app.borrow_mut();
        let Some(ed) = b.editor.as_mut() else { return };
        (
            unim_keymap_common::has_ignored_row1_hangul(&ed.buf),
            ed.take_save_notes(),
        )
    };
    if row1 {
        toast_err(app, t!("toast_row1_ignored"));
    }
    for note in notes {
        match note {
            crate::state::editor_state::SaveNote::InheritanceBroken => {
                toast_err(app, t!("toast_inheritance_broken"));
            }
            crate::state::editor_state::SaveNote::InactiveBroken(why) => {
                toast_err(app, t!("toast_inactive_set_broken", err = why));
            }
            crate::state::editor_state::SaveNote::UnpackNeedsRuleSet => {
                toast(app, t!("toast_unpack_needs_rule_set"));
            }
            crate::state::editor_state::SaveNote::GalmaNeedsHead => {
                toast(app, t!("toast_galma_needs_head"));
            }
        }
    }
}

/// 현재 자판을 제자리에 저장한다. 성공하면 true.
/// 태그 입력칸에 확정 전 글이 남아 있으면 태그로 넣는다(저장·전환·닫기 직전).
fn flush_tag_input(app: &Shared) {
    let ui = app.borrow().ui();
    if let Some(ui) = ui {
        let t = ui.get_b_tag_input();
        if !t.trim().is_empty() {
            ui.invoke_basic_tag_add(t);
        }
    }
}

fn save_current(app: &Shared) -> bool {
    flush_tag_input(app);
    // 선택한 키 칸이 오류 상태면(한 글자가 아님) 화면과 다른 값으로 저장하지 않는다.
    let problem = app.borrow().ui().is_some_and(|ui| !ui.get_ke_problem().is_empty());
    if problem {
        toast_err(app, t!("key_edit_validation_one_char").to_string());
        return false;
    }
    let (is_builtin, has_editor) = {
        let b = app.borrow();
        (b.is_builtin, b.editor.is_some())
    };
    if !has_editor {
        return false;
    }
    if is_builtin {
        toast_err(app, t!("toast_builtin_save_blocked"));
        return false;
    }
    // 식별자 앞뒤 공백은 파일 이름에 들어가지 않게 저장 전에 떼어 낸다.
    let trimmed = {
        let b = &mut *app.borrow_mut();
        let ed = b.editor.as_mut().expect("editor");
        let t = ed.buf.name.trim().to_string();
        if t == ed.buf.name {
            None
        } else {
            ed.rename(t.clone());
            Some(t)
        }
    };
    if let Some(t) = trimmed
        && let Some(ui) = app.borrow().ui() {
            ui.set_b_name(ss(t));
        }
    let conflict = {
        let b = app.borrow();
        let ed = b.editor.as_ref().expect("editor");
        let reg = b.registry.borrow();
        validate_save_name(&ed.buf.name, &reg, &ed.original.name)
    };
    if conflict != NameConflict::None {
        toast_err(app, name_conflict_text(conflict));
        return false;
    }
    let res = {
        let b = &mut *app.borrow_mut();
        let reg = b.registry.borrow();
        b.editor.as_mut().expect("editor").save(&reg)
    };
    match res {
        Ok(path) => {
            toast(app, t!("toast_saved", path = path.display().to_string()));
            warn_ignored_row1(app);
            {
                let b = &mut *app.borrow_mut();
                let saved = b.editor.as_ref().map(|e| e.buf.name.clone());
                // 이름을 바꿔 저장해도 같은 자판이다. 시범 입력에 친 글을 남긴다.
                if b.trial.name == b.current_name {
                    b.trial.name.clone_from(&saved);
                }
                b.current_name = saved;
                b.registry.borrow_mut().scan();
            }
            rebuild_dropdown(app);
            refresh(app);
            true
        }
        Err(e) => {
            toast_err(app, save_error_text(&e));
            false
        }
    }
}

// ───────────────────────────── 대화상자 열기 ─────────────────────────────

fn open_save_as(app: &Shared) {
    flush_tag_input(app);
    let prefill = {
        let b = app.borrow();
        if b.editor.is_none() {
            return;
        }
        let cur = b.current_name.clone().unwrap_or_default();
        if b.is_builtin {
            format!("{cur}_copy")
        } else {
            cur
        }
    };
    if let Some(ui) = app.borrow().ui() {
        ui.set_sa_text(ss(&prefill));
        ui.set_sa_subtitle(ss(t!("save_as_subtitle_named", name = ui.get_dropdown_label().to_string())));
    }
    update_save_as_hint(app, &prefill);
    open_dialog(app, Ctx::SaveAs, dlg::SAVE_AS);
}

fn update_save_as_hint(app: &Shared, text: &str) {
    let b = app.borrow();
    let Some(ui) = b.ui() else { return };
    let trimmed = text.trim();
    let c = validate_new_name(trimmed, &b.registry.borrow(), b.current_name.as_deref());
    ui.set_sa_hint(ss(t!(conflict_message_key(c))));
    ui.set_sa_ok(c == NameConflict::None);
    let path = (c == NameConflict::None)
        .then(|| layout_user_path(trimmed))
        .flatten()
        .map(|p| t!("save_as_path_preview", path = p.display().to_string()).to_string())
        .unwrap_or_default();
    ui.set_sa_path(ss(path));
}

/// 자판 탭 보드에서 키를 고른다. "선택한 키" 카드가 그 키의 위·아래 글자를 보이고 고친다.
fn select_key(app: &Shared, row: i32, col: i32) {
    if row < 0 || col < 0 {
        return;
    }
    let b = app.borrow();
    let Some(ui) = b.ui() else { return };
    if b.editor.is_none() {
        return;
    }
    ui.set_sel_row(row);
    ui.set_sel_col(col);
    ui.set_focus_row(row);
    ui.set_focus_col(col);
    ui.set_ke_problem(SharedString::default());
    let Some(ed) = b.editor.as_ref() else { return };
    let (r, c) = (u8::try_from(row).unwrap_or(u8::MAX), u8::try_from(col).unwrap_or(u8::MAX));
    let is_korean = ed.buf.language == "korean";
    let is_2bul = logic::is_2bul_type(&ed.buf.layout_type);
    let readonly = is_2bul && row == 0;
    let (upper, lower) = (
        cell_label_at(&ed.buf.layout.upper, r, c),
        cell_label_at(&ed.buf.layout.lower, r, c),
    );
    ui.set_ke_upper(ss(upper));
    ui.set_ke_lower(ss(lower));
    ui.set_ke_orig_upper(ss(upper));
    ui.set_ke_orig_lower(ss(lower));
    ui.set_ke_physical(ss(keyboard::physical_label(row, col)));
    ui.set_ke_readonly(readonly);
    ui.set_ke_is_2bul(is_2bul);
    ui.set_ke_helper(is_korean && !readonly);
    ui.set_ke_scope(0);
    refresh_changes(app);
}

/// "선택한 키" 카드의 위·아래 글자가 바뀌었다. 한 글자씩이면 곧바로 자판에 반영한다.
fn key_edited(app: &Shared) {
    let (row, col, upper, lower) = {
        let b = app.borrow();
        let Some(ui) = b.ui() else { return };
        (
            ui.get_sel_row(),
            ui.get_sel_col(),
            logic::normalize_label(&ui.get_ke_upper()),
            logic::normalize_label(&ui.get_ke_lower()),
        )
    };
    if row < 0 || col < 0 {
        return;
    }
    if upper.chars().count() > 1 || lower.chars().count() > 1 {
        if let Some(ui) = app.borrow().ui() {
            ui.set_ke_problem(ss(t!("key_edit_validation_one_char")));
        }
        return;
    }
    if let Some(ui) = app.borrow().ui() {
        ui.set_ke_problem(SharedString::default());
    }
    // 값이 그대로면 편집 내역(dirty)을 세우지 않는다.
    let changed = {
        let mut b = app.borrow_mut();
        let Some(ed) = b.editor.as_mut() else { return };
        let (r, c) = (u8::try_from(row).unwrap_or(u8::MAX), u8::try_from(col).unwrap_or(u8::MAX));
        let same = cell_label_at(&ed.buf.layout.lower, r, c) == lower
            && cell_label_at(&ed.buf.layout.upper, r, c) == upper;
        if !same {
            ed.set_key_label(false, r, c, lower);
            ed.set_key_label(true, r, c, upper);
        }
        !same
    };
    if changed {
        render_keys(app);
    }
}

fn open_combo(app: &Shared, target: ComboTarget, idx: Option<usize>) {
    let b = app.borrow();
    let Some(ui) = b.ui() else { return };
    let Some(ed) = b.editor.as_ref() else { return };
    let existing = idx.and_then(|i| match &target {
        ComboTarget::Base(k) => ed.combos(*k).get(i).cloned(),
        ComboTarget::RuleSet(n) => ed.rule_set_combos(n).get(i).cloned(),
    });
    let scope = match &target {
        ComboTarget::Base(k) => logic::scope_of_kind(*k),
        ComboTarget::RuleSet(_) => existing
            .as_ref()
            .and_then(|t| t.first.chars().next())
            .and_then(logic::infer_combo_scope)
            .unwrap_or(Scope::Cho),
    };
    let base = jamo_catalog::combo_string_list(scope);
    let mut extras = [None; 3];
    let mut models = [base.clone(), base.clone(), base];
    let mut sel = [0i32; 3];
    if let Some(t) = &existing {
        for (slot, text) in [&t.first, &t.second, &t.result].into_iter().enumerate() {
            let Some(ch) = text.chars().next() else {
                continue;
            };
            if let Some(i) = jamo_catalog::index_of_combo_char(scope, ch) { sel[slot] = i32::try_from(i).unwrap_or(i32::MAX) } else {
                // 목록에 없는 글자(옛한글 등)는 끝에 붙여 그대로 보존한다.
                models[slot].push(ch.to_string());
                sel[slot] = i32::try_from(models[slot].len()).unwrap_or(i32::MAX) - 1;
                extras[slot] = Some(ch);
            }
        }
    }
    ui.set_cd_is_add(idx.is_none());
    ui.set_cd_show_scope(matches!(target, ComboTarget::RuleSet(_)));
    ui.set_cd_scope(logic::scope_to_index(scope));
    let [m0, m1, m2] = models;
    ui.set_cd_first_model(jamo_view(&m0));
    ui.set_cd_second_model(jamo_view(&m1));
    ui.set_cd_result_model(jamo_view(&m2));
    ui.set_cd_first(sel[0]);
    ui.set_cd_second(sel[1]);
    ui.set_cd_result(sel[2]);
    drop(b);
    open_dialog(
        app,
        Ctx::Combo {
            target,
            idx,
            scope,
            extras,
        },
        dlg::COMBO,
    );
}

fn open_rule_set(app: &Shared, edit: Option<String>) {
    let b = app.borrow();
    let Some(ui) = b.ui() else { return };
    let Some(ed) = b.editor.as_ref() else { return };
    let rs = edit.as_ref().and_then(|n| ed.rule_sets().get(n));
    ui.set_rs_is_add(edit.is_none());
    ui.set_rs_name(ss(edit.clone().unwrap_or_default()));
    ui.set_rs_desc_ko(ss(localized_lang(
        rs.and_then(|r| r.description.as_ref()),
        "ko",
    )));
    ui.set_rs_desc_en(ss(localized_lang(
        rs.and_then(|r| r.description.as_ref()),
        "en",
    )));
    ui.set_rs_active(rs.is_some_and(|r| r.active));
    drop(b);
    open_dialog(app, Ctx::RuleSet { edit }, dlg::RULE_SET);
}

fn open_key_meta(app: &Shared, set: Option<String>, edit: Option<String>) {
    let b = app.borrow();
    let Some(ui) = b.ui() else { return };
    let Some(ed) = b.editor.as_ref() else { return };
    let list = match &set {
        None => ed.key_meta_iter(),
        Some(n) => ed.rule_set_key_meta_iter(n),
    };
    let existing: Vec<String> = list.iter().map(|(k, _)| k.clone()).collect();
    let meta = edit.as_ref().and_then(|k| {
        list.iter()
            .find(|(key, _)| key == k)
            .map(|(_, m)| m.clone())
    });
    ui.set_km_key(ss(edit.clone().unwrap_or_default()));
    ui.set_km_vch(match meta.as_ref().and_then(|m| m.vowel_combine_head) {
        None => 0,
        Some(true) => 1,
        Some(false) => 2,
    });
    let ca = meta.as_ref().and_then(|m| m.context_alt.as_ref());
    ui.set_km_ctx_on(ca.is_some());
    ui.set_km_when(ca.map_or(0, |c| i32::try_from(logic::when_index(&c.when)).unwrap_or(i32::MAX)));
    ui.set_km_to(ss(ca.map(|c| c.to.clone()).unwrap_or_default()));
    ui.set_km_fallback(ss(ca.map(|c| c.fallback.clone()).unwrap_or_default()));
    let g = meta.as_ref().and_then(|m| m.galma.as_ref());
    let cell = |scope, v: Option<&String>| ss(v.map(|t| logic::compat_label(scope, t)).unwrap_or_default());
    ui.set_km_galma_on(g.is_some());
    ui.set_km_galma_jung(cell(Scope::Jung, g.and_then(|g| g.jung.as_ref())));
    ui.set_km_galma_jong(cell(Scope::Jong, g.and_then(|g| g.jong.as_ref())));
    ui.set_km_galma_join(cell(Scope::Jung, g.and_then(|g| g.jung_join.as_ref())));
    ui.set_km_galma_visible(g.is_some() || ed.can_use_galma());
    drop(b);
    open_dialog(
        app,
        Ctx::KeyMeta {
            set,
            edit,
            existing,
        },
        dlg::KEY_META,
    );
    update_key_meta_problem(app);
}

fn update_key_meta_problem(app: &Shared) {
    let b = app.borrow();
    let Some(ui) = b.ui() else { return };
    let Ctx::KeyMeta { edit, existing, .. } = &b.ctx else {
        return;
    };
    let problem = logic::input_problem(
        &ui.get_km_key(),
        existing,
        edit.as_deref(),
        ui.get_km_ctx_on(),
        &ui.get_km_to(),
        &ui.get_km_fallback(),
    )
    .or(galma_input(&ui).err());
    ui.set_km_problem(ss(problem.map(|p| t!(p).to_string()).unwrap_or_default()));
}

fn open_new_profile(app: &Shared) {
    if let Some(ui) = app.borrow().ui() {
        ui.set_np_name(SharedString::default());
        ui.set_np_lang(0);
        ui.set_np_type(SharedString::default());
    }
    open_dialog(app, Ctx::New, dlg::NEW_PROFILE);
}

fn open_duplicate(app: &Shared) {
    let base = {
        let b = app.borrow();
        let Some(ed) = b.editor.as_ref() else { return };
        ed.buf.clone()
    };
    // 이미 만든 사본이 있으면 `_copy2`, `_copy3` … 로 비어 있는 이름을 채워 둔다.
    let first = format!("{}_copy", base.name);
    let free = |n: &String| validate_new_name(n, &app.borrow().registry.borrow(), None) != NameConflict::UserExists;
    let name = std::iter::once(first.clone())
        .chain((2..100).map(|i| format!("{first}{i}")))
        .find(free)
        .unwrap_or(first);
    if let Some(ui) = app.borrow().ui() {
        ui.set_dp_name(ss(name));
    }
    open_dialog(
        app,
        Ctx::Duplicate {
            base: Box::new(base),
        },
        dlg::DUPLICATE,
    );
}

// ───────────────────────────── JSON 가져오기·내보내기 ─────────────────────────────

fn export_json(app: &Shared) {
    let json_and_name = {
        let b = app.borrow();
        let Some(ed) = b.editor.as_ref() else { return };
        let buf = ed.to_save_profile();
        (
            unim_keymap_common::serializable::to_pretty_json(&buf),
            buf.name,
        )
    };
    let (json, name) = match json_and_name {
        (Ok(j), n) => (j, n),
        (Err(e), _) => {
            toast_err(app, t!("toast_save_failed", err = e.to_string()));
            return;
        }
    };
    let w = Rc::downgrade(app);
    let dialog = file_dialog(app)
        .set_title(t!("menu_export_json").to_string())
        .add_filter("JSON", &["json"])
        .set_file_name(format!("{name}.json"));
    open_dialog(app, Ctx::FileDialog, dlg::FILE_WAIT);
    let _ = slint::spawn_local(async move {
        let picked = dialog.save_file().await;
        let Some(a) = w.upgrade() else { return };
        close_dialog(&a);
        let Some(handle) = picked else { return };
        let path: PathBuf = handle.path().to_path_buf();
        match unim::atomic_io::atomic_write(&path, &json) {
            Ok(()) => toast(&a, t!("toast_exported", path = path.display().to_string())),
            Err(e) => toast_err(&a, t!("toast_save_failed", err = e.to_string())),
        }
    });
}

fn import_json(app: &Shared) {
    let w = Rc::downgrade(app);
    let dialog = file_dialog(app)
        .set_title(t!("menu_import_json").to_string())
        .add_filter("JSON", &["json"]);
    open_dialog(app, Ctx::FileDialog, dlg::FILE_WAIT);
    let _ = slint::spawn_local(async move {
        let picked = dialog.pick_file().await;
        let Some(a) = w.upgrade() else { return };
        close_dialog(&a);
        let Some(handle) = picked else { return };
        let path: PathBuf = handle.path().to_path_buf();
        import_from_path(&a, &path);
    });
}

fn import_from_path(app: &Shared, path: &std::path::Path) {
    let read = read_layout_file(path, &app.borrow().registry.borrow());
    let profile = match read {
        Ok(i) if i.replaces_existing => {
            toast_err(app, name_conflict_text(NameConflict::UserExists));
            return;
        }
        Ok(i) => i.profile,
        Err(e) => {
            toast_err(app, match e {
                ImportError::Read(e) => t!("toast_import_read_failed", err = e.to_string()).to_string(),
                ImportError::TooBig => t!("toast_import_invalid", err = t!("import_too_big")).to_string(),
                ImportError::Invalid(why) => t!("toast_import_invalid", err = why).to_string(),
                ImportError::Name(c) => name_conflict_text(c),
                ImportError::OtherKind => name_conflict_text(NameConflict::UserExists),
            });
            return;
        }
    };
    match unim_keymap_common::save_profile_json(&profile) {
        Ok(_) => {
            toast(app, t!("toast_imported", name = profile.name.clone()));
            let warn = {
                let b = app.borrow();
                let reg = b.registry.borrow();
                unim_keymap_common::inactive_rule_set_warning(&profile, &reg)
            };
            if let Some(why) = warn {
                toast_err(app, t!("toast_inactive_set_broken", err = why));
            }
            select_profile(app, &profile.name);
        }
        Err(e) => toast_err(app, t!("toast_save_failed", err = e.to_string())),
    }
}
