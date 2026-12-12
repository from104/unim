//! 메인 윈도우 — 헤더(좌: ProfileDropdown + 저장 / 우: 도움말·설정·메뉴) + ViewStack 4탭.
//!
//! 구조:
//!   adw::ApplicationWindow
//!   └─ ToastOverlay
//!      └─ Box(vertical)
//!         ├─ adw::HeaderBar
//!         │   start: ProfileDropdown (3중 깊이) + [저장] [다른 이름으로 저장]
//!         │   title: WindowTitle (앱 이름 + 현재 자판)
//!         │   end:   [도움말 ?] [UNIM 설정 ⚙] [메뉴 ☰]
//!         ├─ adw::ViewSwitcherBar (segmented)
//!         └─ adw::ViewStack (기본 / 자판 / 조합 / 확장)
//!
//! editor 교체 후 UI 갱신은 `AppState::run_ui_refresh` 단일 진입점으로 통일.

use std::rc::Rc;

use gtk4::prelude::*;
use gtk4::{self as gtk, gio};
use gtk4::glib;
use libadwaita::{self as adw};

use unim_keymap_common::state::new_shared_registry;

use crate::dialogs::{save_as, unsaved_guard};
use crate::helpers::name_validator::{conflict_message_key, validate_save_name, NameConflict};
use crate::header::{menu_actions, ProfileDropdown};
use crate::state::editor_state::is_builtin_selection;
use crate::state::{AppState, EditorState, SharedAppState};
use crate::tabs::{tab_basic, tab_combos, tab_extended, tab_keymap};

pub fn build_window(app: &adw::Application) {
    let registry = new_shared_registry();
    let toast = adw::ToastOverlay::new();
    let state = AppState::new(registry.clone(), toast.clone());

    // 헤더 — 좌측 ProfileDropdown + 저장 버튼들.
    let dropdown = ProfileDropdown::new(registry.clone());
    let header = adw::HeaderBar::builder().build();
    header.pack_start(dropdown.widget());

    let btn_save = gtk::Button::builder()
        .icon_name("document-save-symbolic")
        .tooltip_text(rust_i18n::t!("btn_save"))
        .action_name("win.save")
        .build();
    header.pack_start(&btn_save);

    let btn_save_as = gtk::Button::builder()
        .icon_name("document-save-as-symbolic")
        .tooltip_text(rust_i18n::t!("btn_save_as"))
        .action_name("win.save-as")
        .build();
    header.pack_start(&btn_save_as);

    let title = adw::WindowTitle::new(&rust_i18n::t!("app_title"), "");
    header.set_title_widget(Some(&title));

    // 헤더 우측 — 시각 순서(좌→우): [도움말 ?] [UNIM 설정 ⚙] [메뉴 ☰].
    let btn_menu = gtk::MenuButton::builder()
        .icon_name("open-menu-symbolic")
        .tooltip_text(rust_i18n::t!("header_menu_tooltip"))
        .menu_model(&menu_actions::build_menu_model())
        .build();
    header.pack_end(&btn_menu);

    let btn_settings = gtk::Button::builder()
        .icon_name("preferences-system-symbolic")
        .tooltip_text(rust_i18n::t!("header_settings_tooltip"))
        .build();
    {
        // 토스트 오버레이는 약한 참조로 — 버튼 → 클로저 → 오버레이 순환을 피한다.
        let toast_weak = toast.downgrade();
        btn_settings.connect_clicked(move |_| {
            if let Err(e) = std::process::Command::new("unim-settings").spawn() {
                if let Some(toast) = toast_weak.upgrade() {
                    toast.add_toast(adw::Toast::new(&rust_i18n::t!(
                        "toast_settings_launch_failed",
                        err = e.to_string()
                    )));
                }
            }
        });
    }
    header.pack_end(&btn_settings);

    let btn_help = gtk::Button::builder()
        .icon_name("help-about-symbolic")
        .tooltip_text(rust_i18n::t!("header_help_tooltip"))
        .action_name("win.help")
        .build();
    header.pack_end(&btn_help);

    // ViewStack 4 탭.
    let stack = adw::ViewStack::new();
    let _page_basic = stack.add_titled_with_icon(
        &tab_basic::build(state.clone()),
        Some("basic"),
        &rust_i18n::t!("tab_basic"),
        "preferences-system-symbolic",
    );
    let _page_keymap = stack.add_titled_with_icon(
        &tab_keymap::build(state.clone()),
        Some("keymap"),
        &rust_i18n::t!("tab_keymap"),
        "input-keyboard-symbolic",
    );
    let page_combos = stack.add_titled_with_icon(
        &tab_combos::build(state.clone()),
        Some("combos"),
        &rust_i18n::t!("tab_combos"),
        "view-list-symbolic",
    );
    let page_extended = stack.add_titled_with_icon(
        &tab_extended::build(state.clone()),
        Some("extended"),
        &rust_i18n::t!("tab_extended"),
        "applications-engineering-symbolic",
    );

    let switcher_bar = adw::ViewSwitcherBar::builder()
        .stack(&stack)
        .reveal(true)
        .build();

    let body = gtk::Box::new(gtk::Orientation::Vertical, 0);
    body.append(&switcher_bar);
    body.append(&stack);
    stack.set_vexpand(true);
    stack.set_hexpand(true);

    let outer = gtk::Box::new(gtk::Orientation::Vertical, 0);
    outer.append(&header);
    outer.append(&body);
    body.set_vexpand(true);

    toast.set_child(Some(&outer));

    body.insert_action_group("win", Some(&state.action_group));
    header.insert_action_group("win", Some(&state.action_group));

    let window = adw::ApplicationWindow::builder()
        .application(app)
        .title(rust_i18n::t!("app_title"))
        .default_width(1024)
        .default_height(720)
        .content(&toast)
        .build();

    // 언어 변경 옵저버 — 기본 탭에서 한글/영문 전환 시 조합·확장 탭 가시성 토글.
    {
        let page_combos = page_combos.clone();
        let page_extended = page_extended.clone();
        state.register_language_observer(Rc::new(move |is_korean| {
            page_combos.set_visible(is_korean);
            page_extended.set_visible(is_korean);
        }));
    }

    // 전체 UI 갱신 진입점 — editor/current_name/is_builtin 을 읽어 UI 동기화.
    {
        let state_weak = Rc::downgrade(&state);
        let title = title.clone();
        // 약한 참조 — dropdown → on_select → 가드 → state → ui_refresh → dropdown 순환을 끊는다.
        let dropdown_weak = Rc::downgrade(&dropdown);
        let page_combos = page_combos.clone();
        let page_extended = page_extended.clone();
        state.set_ui_refresh(Rc::new(move || {
            let (Some(state), Some(dropdown)) = (state_weak.upgrade(), dropdown_weak.upgrade())
            else {
                return;
            };
            let name = state.current_name.borrow().clone().unwrap_or_default();
            let is_korean = state
                .editor
                .borrow()
                .as_ref()
                .map(|e| e.buf.language == "korean")
                .unwrap_or(false);
            let is_builtin = state.is_builtin.get();
            page_combos.set_visible(is_korean);
            page_extended.set_visible(is_korean);
            let subtitle = if is_builtin {
                format!("{}  ·  {}", name, &*rust_i18n::t!("badge_builtin"))
            } else {
                name.clone()
            };
            title.set_subtitle(&subtitle);
            dropdown.select_by_name(&name);
            state.refresh_all();
        }));
    }

    // import 후 사용자 폴더에서 자판 재선택하는 콜백.
    let select_profile: Rc<dyn Fn(String)> = {
        let state = state.clone();
        let dropdown_weak = Rc::downgrade(&dropdown);
        Rc::new(move |name: String| {
            state.registry.borrow_mut().scan();
            if let Some(dropdown) = dropdown_weak.upgrade() {
                dropdown.refresh();
            }
            apply_profile_selection(state.clone(), &name);
        })
    };

    // ── 저장 공통 경로 — win.save 와 미저장 가드의 "저장하고 계속" 이 함께 쓴다 ────
    // 성공하면 true. 빌트인·이름 충돌·저장 실패는 토스트로 알리고 false.
    let save_current: Rc<dyn Fn() -> bool> = {
        let state = state.clone();
        // 약한 참조 — dropdown → on_select → 가드 → save_current → dropdown 순환을 끊는다.
        let dropdown_weak = Rc::downgrade(&dropdown);
        Rc::new(move || {
            if state.is_builtin.get() {
                state.toast(&rust_i18n::t!("toast_builtin_save_blocked"));
                return false;
            }
            // 이름을 바꿨다면(기본 탭 이름 편집) 새 이름이 내장·별칭을 가리거나 기존 사용자
            // 자판을 덮어쓰지 않는지 본다. 이름이 그대로면 자기 자신 덮어쓰기라 허용.
            let conflict = {
                let ed = state.editor.borrow();
                match ed.as_ref() {
                    Some(ed) => validate_save_name(
                        &ed.buf.name,
                        &state.registry.borrow(),
                        &ed.original.name,
                    ),
                    None => return false,
                }
            };
            if conflict != NameConflict::None {
                state.toast(&rust_i18n::t!(
                    "toast_name_conflict",
                    reason = rust_i18n::t!(conflict_message_key(conflict))
                ));
                return false;
            }
            let res = {
                let reg = state.registry.borrow();
                state.editor.borrow_mut().as_mut().map(|e| e.save(&reg))
            };
            match res {
                Some(Ok(path)) => {
                    state.toast(&rust_i18n::t!("toast_saved", path = path.to_string_lossy()));
                    warn_ignored_row1(&state);
                    *state.current_name.borrow_mut() =
                        state.editor.borrow().as_ref().map(|e| e.buf.name.clone());
                    state.registry.borrow_mut().scan();
                    if let Some(dropdown) = dropdown_weak.upgrade() {
                        dropdown.refresh();
                    }
                    state.run_ui_refresh();
                    true
                }
                Some(Err(e)) => {
                    state.toast(&save_error_text(&e));
                    false
                }
                None => false,
            }
        })
    };

    // 미저장 가드 — 창 닫기·새 자판·복제·가져오기·자판 전환이 공유.
    let guard = unsaved_guard::make(&window, state.clone(), save_current.clone());

    // ── 액션: win.save ───────────────────────────────────────────────────
    let act_save = gio::SimpleAction::new("save", None);
    {
        let save_current = save_current.clone();
        act_save.connect_activate(move |_, _| {
            save_current();
        });
    }
    state.action_group.add_action(&act_save);

    // ── 액션: win.save-as ────────────────────────────────────────────────
    let act_save_as = gio::SimpleAction::new("save-as", None);
    {
        let state = state.clone();
        let window = window.clone();
        let select_profile = select_profile.clone();
        act_save_as.connect_activate(move |_, _| {
            if state.editor.borrow().is_none() {
                return;
            }
            let prefill = {
                let cur = state.current_name.borrow().clone().unwrap_or_default();
                if state.is_builtin.get() {
                    format!("{cur}_copy")
                } else {
                    cur
                }
            };
            let on_saved: Rc<dyn Fn(String)> = select_profile.clone();
            save_as::open(&window, state.clone(), &prefill, on_saved);
        });
    }
    state.action_group.add_action(&act_save_as);

    // ── 액션: win.revert ─────────────────────────────────────────────────
    let act_revert = gio::SimpleAction::new("revert", None);
    {
        let state = state.clone();
        act_revert.connect_activate(move |_, _| {
            let had = {
                let mut editor = state.editor.borrow_mut();
                match editor.as_mut() {
                    Some(ed) => {
                        ed.revert();
                        true
                    }
                    None => false,
                }
            };
            if had {
                state.run_ui_refresh();
                state.toast(&rust_i18n::t!("toast_reverted"));
            }
        });
    }
    state.action_group.add_action(&act_revert);

    // 탭 전환 액션 (Ctrl+1~4).
    for (name, child) in [
        ("tab-basic", "basic"),
        ("tab-keymap", "keymap"),
        ("tab-combos", "combos"),
        ("tab-extended", "extended"),
    ] {
        let action = gio::SimpleAction::new(name, None);
        let stack = stack.clone();
        let child = child.to_string();
        action.connect_activate(move |_, _| {
            stack.set_visible_child_name(&child);
        });
        state.action_group.add_action(&action);
    }

    // 헤더 메뉴 액션 (새 자판/복제/내보내기/가져오기/폴더/도움말).
    menu_actions::register(state.clone(), window.clone(), select_profile.clone(), guard.clone());

    // 저장 버튼 sensitivity — 편집 대상이 있으면 활성.
    {
        let state_weak = Rc::downgrade(&state);
        let act_save = act_save.clone();
        state.register_refresh(Rc::new(move || {
            if let Some(state) = state_weak.upgrade() {
                let has_editor = state.editor.borrow().is_some();
                // 빌트인에서도 활성 — Save 를 시도하면 막힌 이유를 토스트로 알린다.
                act_save.set_enabled(has_editor);
            }
        }));
    }

    // 단축키가 찾는 `win.*` 액션은 창 자신의 액션 맵에 있어야 한다. 위의 insert_action_group 은
    // 헤더·본문 위젯에만 걸려 있어 창에 붙은 ShortcutController 가 액션을 못 찾았다(Ctrl+N·F1 등
    // 전부 무반응). 같은 액션 객체를 창에도 등록한다 — 활성/비활성 상태는 공유된다.
    for name in state.action_group.list_actions() {
        if let Some(action) = state.action_group.lookup_action(&name) {
            window.add_action(&action);
        }
    }

    // 단축키 컨트롤러.
    install_shortcuts(&window);

    // ProfileDropdown 선택 콜백 — 미저장 가드 후 자판 변경.
    {
        let state = state.clone();
        let guard = guard.clone();
        let dropdown_weak = Rc::downgrade(&dropdown);
        dropdown.set_on_select(move |name| {
            let name = name.to_string();
            let proceed: Rc<dyn Fn()> = {
                let state = state.clone();
                let name = name.clone();
                Rc::new(move || apply_profile_selection(state.clone(), &name))
            };
            // 취소하면 드롭다운을 현재 자판으로 되돌린다.
            let cancelled: Rc<dyn Fn()> = {
                let state = state.clone();
                let dropdown_weak = dropdown_weak.clone();
                Rc::new(move || {
                    let cur = state.current_name.borrow().clone();
                    if let (Some(dd), Some(cur)) = (dropdown_weak.upgrade(), cur.as_ref()) {
                        dd.select_by_name(cur);
                    }
                })
            };
            guard(proceed, cancelled);
        });
    }

    // 창 닫기 — 미저장이면 가드. 통과(저장/버리기)하면 플래그를 세우고 다시 닫는다.
    {
        let guard = guard.clone();
        let allow_close = Rc::new(std::cell::Cell::new(false));
        window.connect_close_request(move |win| {
            if allow_close.get() {
                return glib::Propagation::Proceed;
            }
            let proceed: Rc<dyn Fn()> = {
                let win = win.clone();
                let allow_close = allow_close.clone();
                Rc::new(move || {
                    allow_close.set(true);
                    win.close();
                })
            };
            guard(proceed, Rc::new(|| {}));
            glib::Propagation::Stop
        });
    }

    apply_css();

    // 자판 목록(ProfileDropdown)의 강한 참조는 창이 쥔다 — 위 콜백들은 순환을 피하려고 약한
    // 참조만 잡으므로, 여기서 쥐지 않으면 build_window 가 끝날 때 해제돼 선택·갱신이 모두 멎는다.
    {
        let keep_dropdown = dropdown.clone();
        window.connect_destroy(move |_| {
            let _ = &keep_dropdown;
        });
    }

    // 첫 자판 자동 선택.
    if let Some(first) = dropdown.first_selectable() {
        apply_profile_selection(state.clone(), &first);
    }

    window.present();
}

/// 자판 선택 적용 — registry 에서 editor 재생성 + is_builtin 갱신 + UI 갱신.
fn apply_profile_selection(state: SharedAppState, name: &str) {
    // inherits 가 있으면 상속 대상까지 해석해 연다(안 그러면 빈 자판으로 보이고 키 편집이 사라진다).
    let (editor, inherit_err) = match state.registry.borrow().find_raw(name) {
        Some(profile) => {
            let (ed, err) = EditorState::with_registry(profile, &state.registry.borrow());
            (Some(ed), err)
        }
        None => (None, None),
    };
    *state.current_name.borrow_mut() = Some(name.to_string());
    *state.editor.borrow_mut() = editor;
    if let Some(err) = inherit_err {
        state.toast(&rust_i18n::t!("toast_inherits_unresolved", err = err));
    }

    let is_builtin = is_builtin_selection(name, &state.registry.borrow());
    state.is_builtin.set(is_builtin);

    state.run_ui_refresh();
}

/// 두벌식 자판 1행에 한글이 적혀 있으면(엔진이 무시) 저장 뒤 경고 토스트.
pub fn warn_ignored_row1(state: &SharedAppState) {
    let warn = state
        .editor
        .borrow()
        .as_ref()
        .map(|e| unim_keymap_common::has_ignored_row1_hangul(&e.buf))
        .unwrap_or(false);
    if warn {
        state.toast(&rust_i18n::t!("toast_row1_ignored"));
    }
    // 저장이 남긴 안내(상속 끊김·꺼진 규칙 세트 경고).
    let notes = state
        .editor
        .borrow_mut()
        .as_mut()
        .map(|e| e.take_save_notes())
        .unwrap_or_default();
    for note in notes {
        match note {
            crate::state::editor_state::SaveNote::InheritanceBroken => {
                state.toast(&rust_i18n::t!("toast_inheritance_broken"))
            }
            crate::state::editor_state::SaveNote::InactiveBroken(why) => {
                state.toast(&rust_i18n::t!("toast_inactive_set_broken", err = why))
            }
        }
    }
}

/// 저장 오류를 사용자 문장으로 — 엔진 거부는 별도 문구.
pub fn save_error_text(e: &unim_keymap_common::SaveError) -> String {
    match e {
        unim_keymap_common::SaveError::Invalid(why) => {
            rust_i18n::t!("toast_save_invalid", err = why.clone()).to_string()
        }
        other => rust_i18n::t!("toast_save_failed", err = other.to_string()).to_string(),
    }
}

/// 윈도우에 단축키 컨트롤러 설치 (win.* 액션 트리거).
fn install_shortcuts(window: &adw::ApplicationWindow) {
    let controller = gtk::ShortcutController::new();
    controller.set_scope(gtk::ShortcutScope::Managed);
    let bindings = [
        ("F1", "win.help"),
        ("<Primary>n", "win.new-profile"),
        ("<Primary>d", "win.duplicate-profile"),
        ("<Primary>s", "win.save"),
        ("<Primary><Shift>s", "win.save-as"),
        ("<Primary>e", "win.export-json"),
        ("<Primary>i", "win.import-json"),
        ("<Primary>1", "win.tab-basic"),
        ("<Primary>2", "win.tab-keymap"),
        ("<Primary>3", "win.tab-combos"),
        ("<Primary>4", "win.tab-extended"),
    ];
    for (trigger, action) in bindings {
        if let Some(t) = gtk::ShortcutTrigger::parse_string(trigger) {
            let a = gtk::NamedAction::new(action);
            controller.add_shortcut(gtk::Shortcut::new(Some(t), Some(a)));
        }
    }
    window.add_controller(controller);
}

fn apply_css() {
    let provider = gtk::CssProvider::new();
    let css = format!(
        r#"
.studio-keyboard-card {{
    background: transparent;
    border: none;
}}
{}
"#,
        unim_keymap_common::keyboard_view::KEYBOARD_CSS
    );
    provider.load_from_data(&css);
    if let Some(display) = gtk::gdk::Display::default() {
        gtk::style_context_add_provider_for_display(
            &display,
            &provider,
            gtk::STYLE_PROVIDER_PRIORITY_APPLICATION,
        );
    }
}
