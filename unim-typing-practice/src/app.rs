//! 연습·결과 화면 제어 — ui/app.slint 의 `AppWindow` 를 상태와 잇는다.
//!
//! GTK 판 `practice_page.rs` 의 동작을 그대로 옮겼다. 입력칸은 Slint `TextInput` 이고,
//! 조합 중 글자(preedit)는 `input-preedit` 로 읽는다. 키·IME·마우스 이벤트는 winit 단계에서
//! 먼저 받아(`on_winit_window_event`) Tab 줄 넘김·단축키·붙여넣기 차단·키 반짝임을 처리한다.

use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet};
use std::rc::Rc;
use std::time::{Duration, Instant};

use i_slint_backend_winit::winit::event::{ElementState, Ime, MouseButton, WindowEvent};
use i_slint_backend_winit::winit::keyboard::{Key, KeyCode, ModifiersState, NamedKey, PhysicalKey};
use i_slint_backend_winit::winit::platform::modifier_supplement::KeyEventExtModifierSupplement;
use i_slint_backend_winit::{EventResult as WinitWindowEventResult, WinitWindowAccessor};
use slint::{ComponentHandle, Model, ModelRc, SharedString, Timer, TimerMode, VecModel};
use unim::keystroke::profile::LayoutProfile;

use crate::active_layout;
use crate::corpus::{self, CorpusEntry, CorpusKind, UserCorpus, USER_CORPUS_MAX_BYTES};
use crate::keyboard::Keyboard;
use crate::logic::{layout_subtitle, should_swallow_late_commit, LATE_COMMIT_SWALLOW_MS, TAB_COMMIT_WAIT_MS, resolve_tab_text, tab_appended_preedit, check_line_done, format_stats, line_position_text, format_duration, split_long_line, MAX_CHARS_PER_LINE, TICK_INTERVAL_MS};
use crate::practice_engine::{target_char_marks, CharMark, PracticeSession};
use crate::{AppWindow, CharCell, CorpusItem, KeyCell, LineData, RenameCheck};

/// 키 반짝임 유지 시간.
const FLASH_MS: u64 = 150;
/// 토스트 표시 시간.
const TOAST_MS: u64 = 3000;
/// 자판 변경 감시 주기.
const LAYOUT_POLL_SECS: u64 = 2;

thread_local! {
    static CTRL: RefCell<std::rc::Weak<Ctrl>> = const { RefCell::new(std::rc::Weak::new()) };
}

struct State {
    profile: LayoutProfile,
    layout_code: String,
    en_code: String,
    en_profile: Option<LayoutProfile>,
    subtitle: String,
    entries: Vec<CorpusEntry>,
    selected: usize,
    lines: Vec<String>,
    line_idx: usize,
    session: Option<PracticeSession>,
    finished: bool,
    practice_kb: Keyboard,
    heat_kb: Keyboard,
}

pub struct Ctrl {
    ui: slint::Weak<AppWindow>,
    st: RefCell<State>,
    lines_model: Rc<VecModel<LineData>>,
    practice_keys: Rc<VecModel<KeyCell>>,
    heat_keys: Rc<VecModel<KeyCell>>,
    corpora: Rc<VecModel<CorpusItem>>,
    tick: Timer,
    toast_timer: Timer,
    tab_pending: Cell<bool>,
    late_commit: RefCell<Option<(String, Instant)>>,
    modifiers: Cell<ModifiersState>,
    pressed: RefCell<HashSet<KeyCode>>,
    /// 세션을 새로 시작할 때마다 오른다 — 지연 타이머가 옛 세션에 손대지 않게 한다.
    session_gen: Cell<u64>,
    /// 키 칸별 반짝임 세대 — 연타 때 앞선 타이머가 뒤 반짝임을 일찍 끄지 않게 한다.
    flash_gen: RefCell<HashMap<usize, u64>>,
    eval_scheduled: Cell<bool>,
    /// 파일 고르기 창이 떠 있는 동안 참.
    picking_file: Cell<bool>,
    /// 지문 목록의 연필·휴지통으로 고른 대상(없으면 지금 지문).
    pending_target: RefCell<Option<UserCorpus>>,
}

/// 단축키 판정용 키. 글자 키는 자판이 주는 논리 글자(라틴 소문자)로, 라틴 글자가 아니면
/// 물리 위치(QWERTY)로 읽는다 — Dvorak 같은 자판에서도 Ctrl+V 가 V 글자로 잡힌다.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum K {
    Ch(char),
    Named(NamedKey),
    Other,
}

fn shortcut_key(logical: &Key, code: KeyCode) -> K {
    match logical {
        Key::Character(s) => {
            let mut it = s.chars();
            match (it.next(), it.next()) {
                (Some(c), None) if c.is_ascii_alphanumeric() => K::Ch(c.to_ascii_lowercase()),
                _ => physical_char(code).map_or(K::Other, K::Ch),
            }
        }
        Key::Named(n) => K::Named(*n),
        _ => physical_char(code).map_or(K::Other, K::Ch),
    }
}

fn physical_char(code: KeyCode) -> Option<char> {
    use KeyCode as C;
    Some(match code {
        C::KeyA => 'a', C::KeyB => 'b', C::KeyC => 'c', C::KeyD => 'd', C::KeyE => 'e',
        C::KeyF => 'f', C::KeyG => 'g', C::KeyH => 'h', C::KeyI => 'i', C::KeyJ => 'j',
        C::KeyK => 'k', C::KeyL => 'l', C::KeyM => 'm', C::KeyN => 'n', C::KeyO => 'o',
        C::KeyP => 'p', C::KeyQ => 'q', C::KeyR => 'r', C::KeyS => 's', C::KeyT => 't',
        C::KeyU => 'u', C::KeyV => 'v', C::KeyW => 'w', C::KeyX => 'x', C::KeyY => 'y',
        C::KeyZ => 'z', C::Digit1 => '1', C::Digit2 => '2',
        _ => return None,
    })
}

pub fn build(ui: &AppWindow) -> Rc<Ctrl> {
    let (layout_code, profile) = active_layout::load_active_profile();
    let (en_code, en_profile) = active_layout::load_active_english_profile();
    let subtitle = layout_subtitle(&layout_code, &profile, &en_code, en_profile.as_ref());
    let practice_kb = Keyboard::new(Some(&profile), en_profile.as_ref());
    let heat_kb = Keyboard::new(Some(&profile), en_profile.as_ref());

    let ctrl = Rc::new(Ctrl {
        ui: ui.as_weak(),
        lines_model: Rc::new(VecModel::default()),
        practice_keys: Rc::new(VecModel::from(practice_kb.cells.clone())),
        heat_keys: Rc::new(VecModel::from(heat_kb.cells.clone())),
        corpora: Rc::new(VecModel::default()),
        st: RefCell::new(State {
            profile,
            layout_code,
            en_code,
            en_profile,
            subtitle: subtitle.clone(),
            entries: Vec::new(),
            selected: 0,
            lines: Vec::new(),
            line_idx: 0,
            session: None,
            finished: false,
            practice_kb,
            heat_kb,
        }),
        tick: Timer::default(),
        toast_timer: Timer::default(),
        tab_pending: Cell::new(false),
        late_commit: RefCell::new(None),
        modifiers: Cell::new(ModifiersState::empty()),
        pressed: RefCell::new(HashSet::new()),
        session_gen: Cell::new(0),
        flash_gen: RefCell::new(HashMap::new()),
        eval_scheduled: Cell::new(false),
        picking_file: Cell::new(false),
        pending_target: RefCell::new(None),
    });
    CTRL.with(|c| *c.borrow_mut() = Rc::downgrade(&ctrl));

    ui.set_subtitle(subtitle.into());
    ui.set_lines(ModelRc::from(ctrl.lines_model.clone()));
    ui.set_practice_keys(ModelRc::from(ctrl.practice_keys.clone()));
    ui.set_heat_keys(ModelRc::from(ctrl.heat_keys.clone()));
    ui.set_corpora(ModelRc::from(ctrl.corpora.clone()));
    ctrl.rebuild_corpora(None);

    wire_callbacks(ui, &ctrl);
    wire_window_events(ui, &ctrl);
    Ctrl::start_layout_watch();
    ctrl.start_session();
    ctrl
}

fn with_ctrl(f: impl FnOnce(&Rc<Ctrl>)) {
    // 대여는 곧바로 놓고(upgrade 만 하고) 그 바깥에서 부른다.
    if let Some(ctrl) = CTRL.with(|c| c.borrow().upgrade()) {
        f(&ctrl);
    }
}

fn wire_callbacks(ui: &AppWindow, ctrl: &Rc<Ctrl>) {
    let w = Rc::downgrade(ctrl);
    macro_rules! on {
        ($setter:ident, |$c:ident $(, $arg:ident)*| $body:expr) => {{
            let w = w.clone();
            ui.$setter(move |$($arg),*| {
                if let Some($c) = w.upgrade() {
                    $body
                }
            });
        }};
    }
    on!(on_corpus_selected, |c, idx| c.select_corpus(usize::try_from(idx.max(0)).unwrap_or(usize::MAX)));
    on!(on_restart, |c| {
        c.start_session();
    });
    on!(on_copy_result, |c| c.copy_result());
    on!(on_import_file, |c| c.import_file());
    on!(on_import_clipboard, |c| c.import_clipboard());
    on!(on_request_rename, |c| c.request_rename(None));
    on!(on_request_delete, |c| c.request_delete(None));
    on!(on_request_rename_at, |c, idx| c.request_rename(Some(usize::try_from(idx.max(0)).unwrap_or(usize::MAX))));
    on!(on_request_delete_at, |c, idx| c.request_delete(Some(usize::try_from(idx.max(0)).unwrap_or(usize::MAX))));
    on!(on_confirm_rename, |c, text, preedit, cursor| {
        c.confirm_rename(&compose_with_preedit(text.as_str(), preedit.as_str(), cursor));
    });
    {
        let w = w.clone();
        ui.on_check_rename(move |text, preedit, cursor| match w.upgrade() {
            Some(c) => c.rename_check(&compose_with_preedit(text.as_str(), preedit.as_str(), cursor)),
            None => RenameCheck { ok: true, kind: 0, msg: SharedString::new() },
        });
    }
    on!(on_confirm_delete, |c| c.confirm_delete());
    on!(on_input_edited, |c| {
        if c.practice_active() {
            c.schedule_evaluate();
        }
    });
    on!(on_input_accepted, |c| {
        if c.practice_active() {
            c.on_enter();
        }
    });
    on!(on_view_changed, |c, v| c.on_view_changed(v));
    on!(on_start_drag, |c| c.start_drag());
    ui.on_open_settings(|| {
        crate::platform::open_settings();
    });
    ui.on_close_window(|| {
        let _ = slint::quit_event_loop();
    });
}

/// winit 이벤트를 Slint 보다 먼저 본다.
fn wire_window_events(ui: &AppWindow, ctrl: &Rc<Ctrl>) {
    let w = Rc::downgrade(ctrl);
    ui.window().on_winit_window_event(move |_, ev| {
        let Some(c) = w.upgrade() else {
            return WinitWindowEventResult::Propagate;
        };
        c.on_window_event(ev)
    });
}

impl Ctrl {
    fn ui(&self) -> Option<AppWindow> {
        self.ui.upgrade()
    }

    // ── 창 이벤트 ───────────────────────────────────────────────────────

    fn on_window_event(self: &Rc<Self>, ev: &WindowEvent) -> WinitWindowEventResult {
        use WinitWindowEventResult::{PreventDefault, Propagate};
        let Some(ui) = self.ui() else { return Propagate };
        if debug_events() {
            match ev {
                WindowEvent::Ime(_) | WindowEvent::KeyboardInput { .. } => eprintln!("[tp] {ev:?}"),
                _ => {}
            }
        }
        // 마우스를 누르면 지문 목록이 닫혔을 수 있다(바깥 클릭) — 가리킨 줄 기억을 거둔다.
        if matches!(ev, WindowEvent::MouseInput { state: ElementState::Pressed, .. }) {
            ui.invoke_corpus_pointer_down();
        }
        match ev {
            WindowEvent::ModifiersChanged(m) => {
                self.modifiers.set(m.state());
                Propagate
            }
            WindowEvent::Focused(false) => {
                // 창 밖에서 뗀 키는 오지 않는다 — 눌림 상태를 비운다.
                self.modifiers.set(ModifiersState::empty());
                self.pressed.borrow_mut().clear();
                Propagate
            }
            WindowEvent::Ime(ime) => {
                if let Ime::Commit(text) = ime {
                    // Tab 대체 경로가 이미 덧붙인 조합 글자가 뒤늦게 확정되면 삼킨다.
                    let mut slot = self.late_commit.borrow_mut();
                    if let Some((appended, at)) = slot.as_ref() {
                        let age = at.elapsed();
                        if should_swallow_late_commit(appended, age, text) {
                            *slot = None;
                            return PreventDefault;
                        }
                        if age >= Duration::from_millis(LATE_COMMIT_SWALLOW_MS) {
                            *slot = None;
                        }
                    }
                }
                // Slint 가 이 이벤트를 반영한 뒤(글·조합 글자 갱신 후) 평가한다.
                // 이름 변경 칸에서 친 글은 연습과 무관하다.
                if self.practice_active() {
                    self.schedule_evaluate();
                }
                Propagate
            }
            WindowEvent::MouseInput { button: MouseButton::Middle, .. } => {
                // 중간 클릭(primary selection) 붙여넣기 차단.
                if ui.get_rename_open() {
                    Propagate
                } else {
                    PreventDefault
                }
            }
            WindowEvent::KeyboardInput { event, is_synthetic: false, .. } => {
                let PhysicalKey::Code(code) = event.physical_key else {
                    return Propagate;
                };
                if event.state == ElementState::Released {
                    // 입력기가 누름을 가져간 키(조합 키)는 뗌만 온다 — 그때 반짝인다.
                    if !self.pressed.borrow_mut().remove(&code) {
                        self.flash(code);
                    }
                    return Propagate;
                }
                if !event.repeat {
                    self.pressed.borrow_mut().insert(code);
                    self.flash(code);
                }
                let key = shortcut_key(&event.key_without_modifiers(), code);
                self.on_key_pressed(&ui, key, code)
            }
            _ => Propagate,
        }
    }

    fn on_key_pressed(self: &Rc<Self>, ui: &AppWindow, key: K, code: KeyCode) -> WinitWindowEventResult {
        use WinitWindowEventResult::{PreventDefault, Propagate};
        let m = self.modifiers.get();
        let ctrl = m.control_key();
        let shift = m.shift_key();
        let alt = m.alt_key();
        let named = |n: NamedKey| key == K::Named(n);

        // 붙여넣기 차단 — 직접 친 키만 측정한다. 이름 변경 칸에서는 허용.
        // 논리 글자 V 와 물리 V 자리를 모두 막는다(자판이 바뀌어도 새지 않게).
        let is_paste = (ctrl && !shift && (key == K::Ch('v') || code == KeyCode::KeyV))
            || (shift && !ctrl && (named(NamedKey::Insert) || code == KeyCode::Insert))
            || named(NamedKey::Paste)
            || code == KeyCode::Paste;
        if is_paste && !ui.get_rename_open() {
            return PreventDefault;
        }

        if ui.get_any_dialog() {
            if named(NamedKey::Escape) {
                ui.set_help_open(false);
                ui.set_rename_open(false);
                ui.set_delete_open(false);
                return PreventDefault;
            }
            // 대화상자 키(Enter 등)는 대화상자 쪽 FocusScope·입력칸이 받는다.
            return Propagate;
        }

        if alt {
            return Propagate;
        }
        let handled = match (ctrl, shift, key) {
            (false, false, K::Named(NamedKey::F1)) => {
                ui.set_help_open(true);
                true
            }
            (false, false, K::Named(NamedKey::F2)) => {
                // 지문 목록에서 키보드로 가리킨 사용자 지문이 있으면 그 지문, 없으면 지금 지문.
                self.request_rename(usize::try_from(ui.invoke_highlighted_user_corpus()).ok());
                true
            }
            (false, false, K::Named(NamedKey::F4)) => {
                ui.invoke_open_corpus_list();
                true
            }
            (false, false, K::Named(NamedKey::F10)) => {
                ui.invoke_open_menu();
                true
            }
            (false, false, K::Named(NamedKey::Escape)) if !ui.get_input_focused() && ui.get_view() == 0 => {
                // 단추에 가 있던 키보드 초점을 입력칸으로 되돌린다. Esc 자체는 흘려보내
                // 열린 지문 목록·메뉴가 먼저 닫히게 한다.
                self.focus_input_later();
                false
            }
            (true, false, K::Ch('r')) => {
                self.start_session();
                true
            }
            (true, true, K::Ch('c')) => {
                self.copy_result();
                true
            }
            (true, false, K::Ch('1')) => {
                ui.set_view(0);
                self.on_view_changed(0);
                true
            }
            (true, false, K::Ch('2')) => {
                ui.set_view(1);
                self.on_view_changed(1);
                true
            }
            (true, false, K::Ch('o')) => {
                self.import_file();
                true
            }
            (true, true, K::Ch('v')) => {
                self.import_clipboard();
                true
            }
            (true, true, K::Named(NamedKey::Delete)) => {
                self.request_delete(usize::try_from(ui.invoke_highlighted_user_corpus()).ok());
                true
            }
            (false, false, K::Named(NamedKey::Tab)) if self.practice_active() && ui.get_input_focused() => {
                self.on_tab(ui);
                true
            }
            (false, false, K::Named(NamedKey::Backspace)) => {
                let has_text =
                    !ui.get_input_text().is_empty() || !ui.get_input_preedit().is_empty();
                if has_text && ui.get_input_focused() && self.practice_active() {
                    if let Some(s) = self.st.borrow_mut().session.as_mut() {
                        s.backspace_count += 1;
                    }
                }
                false
            }
            _ => false,
        };
        if handled {
            // 단축키로 다른 동작을 했으면 열린 목록·메뉴를 닫는다(F4·F10 은 여는 키).
            if !matches!(key, K::Named(NamedKey::F4 | NamedKey::F10)) {
                ui.invoke_close_popups();
            }
            PreventDefault
        } else {
            Propagate
        }
    }

    /// 연습 입력이 살아 있는가 — 연습 화면이고 대화상자가 없다.
    fn practice_active(&self) -> bool {
        self.ui().is_some_and(|ui| ui.get_view() == 0 && !ui.get_any_dialog())
    }

    /// Tab: 줄을 강제로 닫는다. 조합 중 글자가 남아 있으면 입력기의 확정을 잠깐 기다린 뒤,
    /// 확정이 오지 않았으면 그 글자를 직접 덧붙여 센다(GTK 판과 같은 규칙).
    fn on_tab(self: &Rc<Self>, ui: &AppWindow) {
        if self.tab_pending.get() {
            return;
        }
        let before = ui.get_input_text().to_string();
        let pre = ui.get_input_preedit().to_string();
        if pre.is_empty() {
            self.try_advance(&before, true);
            return;
        }
        self.tab_pending.set(true);
        let idx_at_press = self.st.borrow().line_idx;
        let gen_at_press = self.session_gen.get();
        let w = Rc::downgrade(self);
        Timer::single_shot(Duration::from_millis(TAB_COMMIT_WAIT_MS), move || {
            let Some(c) = w.upgrade() else { return };
            if c.session_gen.get() != gen_at_press {
                return;
            }
            c.tab_pending.set(false);
            if c.st.borrow().line_idx != idx_at_press {
                return;
            }
            let Some(ui) = c.ui() else { return };
            let after = ui.get_input_text().to_string();
            let text = resolve_tab_text(&before, &after, &pre);
            if tab_appended_preedit(&before, &after) {
                *c.late_commit.borrow_mut() = Some((pre.clone(), Instant::now()));
                // 입력기가 확정하지 않은 조합 글자를 앱이 대신 셌다 — 입력기 조합 상태를
                // 비운다(GTK 판 reset_im_context 대응). 뒤늦은 확정은 late_commit 이 삼킨다.
                ui.window().with_winit_window(|w| {
                    w.set_ime_allowed(false);
                    w.set_ime_allowed(true);
                });
            }
            c.try_advance(&text, true);
        });
    }

    fn on_enter(self: &Rc<Self>) {
        if let Some(ui) = self.ui() {
            let text = ui.get_input_text().to_string();
            self.try_advance(&text, true);
        }
    }

    fn on_view_changed(self: &Rc<Self>, view: i32) {
        if view == 0 {
            self.focus_input_later();
        }
    }

    fn start_drag(&self) {
        if let Some(ui) = self.ui() {
            ui.window().with_winit_window(|w| {
                let _ = w.drag_window();
            });
        }
    }

    fn focus_input_later(self: &Rc<Self>) {
        let w = self.ui.clone();
        Timer::single_shot(Duration::from_millis(0), move || {
            if let Some(ui) = w.upgrade() {
                if ui.get_view() == 0 && !ui.get_any_dialog() {
                    ui.invoke_focus_input();
                }
            }
        });
    }

    // ── 키 반짝임 ───────────────────────────────────────────────────────

    fn flash(self: &Rc<Self>, code: KeyCode) {
        let Some(idx) = self.st.borrow().practice_kb.index_of(code) else { return };
        self.set_pressed(idx, true);
        let gen = {
            let mut g = self.flash_gen.borrow_mut();
            let e = g.entry(idx).or_insert(0);
            *e += 1;
            *e
        };
        let w = Rc::downgrade(self);
        Timer::single_shot(Duration::from_millis(FLASH_MS), move || {
            if let Some(c) = w.upgrade() {
                if c.flash_gen.borrow().get(&idx) == Some(&gen) {
                    c.set_pressed(idx, false);
                }
            }
        });
    }

    fn set_pressed(&self, idx: usize, on: bool) {
        if let Some(mut cell) = self.practice_keys.row_data(idx) {
            if cell.pressed != on {
                cell.pressed = on;
                self.practice_keys.set_row_data(idx, cell);
            }
        }
    }

    // ── 평가 ────────────────────────────────────────────────────────────

    /// 이벤트 처리가 끝난 뒤 한 번 평가한다(winit 이벤트는 Slint 반영 전에 오므로).
    fn schedule_evaluate(self: &Rc<Self>) {
        // IME 이벤트와 edited 가 같은 입력으로 겹쳐 와도 한 번만 평가한다.
        if self.eval_scheduled.replace(true) {
            return;
        }
        let w = Rc::downgrade(self);
        Timer::single_shot(Duration::from_millis(0), move || {
            if let Some(c) = w.upgrade() {
                c.eval_scheduled.set(false);
                c.evaluate();
            }
        });
    }

    fn evaluate(self: &Rc<Self>) {
        let Some(ui) = self.ui() else { return };
        let committed = ui.get_input_text().to_string();
        let pre = ui.get_input_preedit().to_string();
        let combined = format!("{committed}{pre}");
        if debug_events() {
            eprintln!("[tp] eval {combined:?}");
        }
        let done = {
            let mut st = self.st.borrow_mut();
            if st.finished {
                return;
            }
            let Some(sess) = st.session.as_mut() else { return };
            let eval = sess.evaluate(&combined);
            ui.set_progress(unim_num::f64_to_f32(eval.progress));
            let target = sess.target_text();
            pre.is_empty() && check_line_done(&target, &committed, false)
        };
        self.paint_current_line();
        if done {
            self.finalize_line(&committed);
        }
    }

    fn try_advance(self: &Rc<Self>, text: &str, force: bool) -> bool {
        let target = {
            let st = self.st.borrow();
            st.session.as_ref().map(super::practice_engine::PracticeSession::target_text).unwrap_or_default()
        };
        if check_line_done(&target, text, force) {
            self.finalize_line(text);
            true
        } else {
            false
        }
    }

    fn finalize_line(self: &Rc<Self>, text: &str) {
        let Some(ui) = self.ui() else { return };
        let mut st = self.st.borrow_mut();
        if st.finished {
            return;
        }
        let next_idx = st.line_idx + 1;
        let total = st.lines.len();
        let next_line = st.lines.get(next_idx).cloned();
        let State { session, heat_kb, .. } = &mut *st;
        let Some(sess) = session.as_mut() else { return };
        sess.commit_line(text);
        sess.tick();
        let (wpm, cpm, acc, err) = format_stats(sess);
        ui.set_wpm(wpm.clone().into());
        ui.set_cpm(cpm.clone().into());
        ui.set_acc(acc.clone().into());
        ui.set_err(err.clone().into());

        if let Some(next_line) = next_line {
            sess.advance_to_line(&next_line);
            st.line_idx = next_idx;
            drop(st);
            ui.set_progress(0.0);
            ui.set_input_text(SharedString::new());
            ui.set_line_pos(line_position_text(next_idx, total).into());
            self.paint_lines();
            ui.invoke_focus_input();
            return;
        }

        // 마지막 줄 — 결과 화면으로.
        heat_kb.set_heatmap(&sess.key_stats);
        for (i, cell) in heat_kb.cells.iter().enumerate() {
            self.heat_keys.set_row_data(i, cell.clone());
        }
        let (worst_key, worst_count) = match heat_kb.worst_key(&sess.key_stats) {
            Some((key, n)) => (key, rust_i18n::t!("result_worst_count", n = n).to_string()),
            None => (String::new(), String::new()),
        };
        ui.set_kc_worst_key(worst_key.into());
        ui.set_kc_worst_count(worst_count.into());
        ui.set_big_wpm(wpm.into());
        ui.set_big_cpm(cpm.into());
        ui.set_big_acc(acc.into());
        ui.set_big_err(err.into());
        ui.set_kc_typed(sess.stats.typed_chars.to_string().into());
        ui.set_kc_errors(sess.stats.error_chars.to_string().into());
        ui.set_kc_bs(sess.backspace_count.to_string().into());
        ui.set_kc_time(format_duration(sess.stats.elapsed_secs).into());
        set_sparkline(&ui, &sess.wpm_per_line);
        let stats = sess.stats;
        st.line_idx = next_idx;
        st.finished = true;
        drop(st);
        self.tick.stop();
        self.paint_lines();
        ui.set_has_result(true);
        ui.set_view(1);
        self.toast_done(
            &rust_i18n::t!("toast_done_title"),
            &rust_i18n::t!(
                "toast_done_detail",
                wpm = format!("{:.0}", stats.wpm()),
                acc = format!("{:.0}", stats.accuracy())
            ),
        );
    }

    /// 지금 줄만 다시 칠한다(타자 한 번마다).
    fn paint_current_line(&self) {
        let st = self.st.borrow();
        let i = st.line_idx;
        if i < self.lines_model.row_count() {
            if let Some(row) = line_row(&st, i) {
                self.lines_model.set_row_data(i, row);
            }
        }
    }

    /// 목표 줄 모델을 다시 칠하고 지금 줄이 보이게 스크롤한다.
    fn paint_lines(&self) {
        let Some(ui) = self.ui() else { return };
        let st = self.st.borrow();
        if st.session.is_none() {
            return;
        }
        let cur = st.line_idx;
        for i in 0..st.lines.len() {
            let Some(row) = line_row(&st, i) else { continue };
            if i < self.lines_model.row_count() {
                self.lines_model.set_row_data(i, row);
            } else {
                self.lines_model.push(row);
            }
        }
        while self.lines_model.row_count() > st.lines.len() {
            self.lines_model.remove(self.lines_model.row_count() - 1);
        }
        if !st.finished {
            let idx = i32::try_from(cur).unwrap_or(i32::MAX);
            let w = ui.as_weak();
            Timer::single_shot(Duration::from_millis(0), move || {
                if let Some(ui) = w.upgrade() {
                    ui.invoke_scroll_to_line(idx);
                }
            });
        }
    }

    // ── 세션 ────────────────────────────────────────────────────────────

    /// 고른 지문으로 새 세션을 연다. 지문에 칠 글이 없으면 false.
    fn start_session(self: &Rc<Self>) -> bool {
        let Some(ui) = self.ui() else { return false };
        let mut st = self.st.borrow_mut();
        let text = st
            .entries
            .get(st.selected)
            .or_else(|| st.entries.first())
            .map(super::corpus::CorpusEntry::text)
            .unwrap_or_default();
        let split: Vec<String> = text
            .split('\n')
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
            .flat_map(|line| split_long_line(&line, MAX_CHARS_PER_LINE))
            .collect();
        if split.is_empty() {
            return false;
        }
        self.session_gen.set(self.session_gen.get() + 1);
        let sess = PracticeSession::new(st.profile.clone(), st.layout_code.clone(), &split[0]);
        st.lines = split;
        st.line_idx = 0;
        st.session = Some(sess);
        st.finished = false;
        let total = st.lines.len();
        st.heat_kb.set_heatmap(&HashMap::new());
        for (i, cell) in st.heat_kb.cells.iter().enumerate() {
            self.heat_keys.set_row_data(i, cell.clone());
        }
        drop(st);
        *self.late_commit.borrow_mut() = None;
        self.tab_pending.set(false);

        self.lines_model.set_vec(Vec::new());
        ui.set_input_text(SharedString::new());
        ui.set_line_pos(line_position_text(0, total).into());
        ui.set_progress(0.0);
        ui.set_wpm("0".into());
        ui.set_cpm("0".into());
        ui.set_acc("100".into());
        ui.set_err("0".into());
        for set in [
            AppWindow::set_big_wpm,
            AppWindow::set_big_cpm,
            AppWindow::set_big_acc,
            AppWindow::set_big_err,
            AppWindow::set_kc_typed,
            AppWindow::set_kc_errors,
            AppWindow::set_kc_bs,
            AppWindow::set_kc_time,
            AppWindow::set_kc_worst_key,
            AppWindow::set_kc_worst_count,
        ] {
            set(&ui, SharedString::new());
        }
        set_sparkline(&ui, &[]);
        ui.set_has_result(false);
        ui.set_view(0);
        self.paint_lines();
        self.start_tick();
        ui.invoke_focus_input();
        self.focus_input_later();
        true
    }

    fn start_tick(self: &Rc<Self>) {
        let w = Rc::downgrade(self);
        self.tick.start(TimerMode::Repeated, Duration::from_millis(TICK_INTERVAL_MS), move || {
            let Some(c) = w.upgrade() else { return };
            let Some(ui) = c.ui() else { return };
            let mut st = c.st.borrow_mut();
            if st.finished {
                return;
            }
            if let Some(s) = st.session.as_mut() {
                s.tick();
                let (wpm, cpm, acc, err) = format_stats(s);
                ui.set_wpm(wpm.into());
                ui.set_cpm(cpm.into());
                ui.set_acc(acc.into());
                ui.set_err(err.into());
            }
        });
    }

    fn copy_result(&self) {
        let Some(ui) = self.ui() else { return };
        let st = self.st.borrow();
        if !st.finished {
            return;
        }
        let Some(s) = st.session.as_ref() else { return };
        let report = rust_i18n::t!(
            "result_copy_report",
            wpm = format!("{:.0}", s.stats.wpm()),
            cpm = format!("{:.0}", s.stats.cpm()),
            acc = format!("{:.1}", s.stats.accuracy()),
            errors = s.stats.error_chars,
            secs = format!("{:.1}", s.stats.elapsed_secs)
        )
        .to_string();
        drop(st);
        ui.invoke_copy_to_clipboard(report.into());
        self.toast(&rust_i18n::t!("toast_copied"));
    }

    // ── 자판 변경 감시 ──────────────────────────────────────────────────

    /// 자판 이름은 `DBus` 로 묻는다 — 데몬이 늦어도 화면이 멈추지 않게 작업 스레드에서 읽고,
    /// 바뀌었을 때만 이벤트 루프로 넘긴다.
    fn start_layout_watch() {
        std::thread::spawn(|| loop {
            std::thread::sleep(Duration::from_secs(LAYOUT_POLL_SECS));
            let new_ko = active_layout::read_korean_layout_name();
            let new_en = active_layout::read_english_layout_name();
            let notice = active_layout::take_fallback_notice();
            if slint::invoke_from_event_loop(move || {
                with_ctrl(|c| {
                    let changed = {
                        let st = c.st.borrow();
                        new_ko != st.layout_code || new_en != st.en_code
                    };
                    if changed {
                        c.reload_layout();
                    }
                    if let Some(name) = notice {
                        c.toast_error(&rust_i18n::t!("toast_layout_fallback", name = name));
                    }
                });
            })
            .is_err()
            {
                break; // 이벤트 루프가 끝났다.
            }
        });
    }

    fn reload_layout(self: &Rc<Self>) {
        let Some(ui) = self.ui() else { return };
        let (real_ko, profile) = active_layout::load_active_profile();
        let (new_en, en_profile) = active_layout::load_active_english_profile();
        let subtitle = layout_subtitle(&real_ko, &profile, &new_en, en_profile.as_ref());
        {
            let mut st = self.st.borrow_mut();
            st.practice_kb = Keyboard::new(Some(&profile), en_profile.as_ref());
            st.heat_kb = Keyboard::new(Some(&profile), en_profile.as_ref());
            self.practice_keys.set_vec(st.practice_kb.cells.clone());
            self.heat_keys.set_vec(st.heat_kb.cells.clone());
            st.profile = profile;
            st.layout_code = real_ko;
            st.en_code = new_en;
            st.en_profile = en_profile;
            st.subtitle.clone_from(&subtitle);
        }
        ui.set_subtitle(subtitle.clone().into());
        self.toast(&rust_i18n::t!("toast_layout_changed", label = subtitle));
        self.start_session();
    }

    // ── 지문 ────────────────────────────────────────────────────────────

    /// 지문 목록을 다시 읽는다. `select_name` 이 사용자 지문이면 그것을 고른다.
    fn rebuild_corpora(&self, select_name: Option<&str>) {
        let mut st = self.st.borrow_mut();
        st.entries.clear();
        for k in CorpusKind::all() {
            st.entries.push(CorpusEntry::Builtin(k));
        }
        for u in corpus::list_user_corpora() {
            st.entries.push(CorpusEntry::User(u));
        }
        let mut idx = 0;
        if let Some(name) = select_name {
            if let Some(i) = st
                .entries
                .iter()
                .position(|e| matches!(e, CorpusEntry::User(u) if u.name == name))
            {
                idx = i;
            }
        }
        st.selected = idx;
        let items: Vec<CorpusItem> = st
            .entries
            .iter()
            .map(|e| CorpusItem {
                label: e.display_label().into(),
                meta: corpus_meta(corpus_line_count(e)).into(),
                user: matches!(e, CorpusEntry::User(_)),
            })
            .collect();
        drop(st);
        self.corpora.set_vec(items);
        if let Some(ui) = self.ui() {
            ui.set_selected_corpus(i32::try_from(idx).unwrap_or(i32::MAX));
        }
    }

    fn select_corpus(self: &Rc<Self>, idx: usize) {
        let prev = {
            let mut st = self.st.borrow_mut();
            if idx >= st.entries.len() {
                return;
            }
            std::mem::replace(&mut st.selected, idx)
        };
        if self.start_session() {
            if let Some(ui) = self.ui() {
                ui.set_selected_corpus(i32::try_from(idx).unwrap_or(i32::MAX));
            }
            return;
        }
        // 칠 글이 없는 지문(밖에서 비운 파일 등) — 앞 선택으로 되돌리고 알린다.
        let label = {
            let mut st = self.st.borrow_mut();
            st.selected = prev;
            st.entries.get(idx).map(super::corpus::CorpusEntry::display_label).unwrap_or_default()
        };
        if let Some(ui) = self.ui() {
            ui.set_selected_corpus(i32::try_from(prev).unwrap_or(i32::MAX));
        }
        self.toast_error(&rust_i18n::t!("toast_corpus_empty", name = label));
    }

    fn selected_user_corpus(&self) -> Option<UserCorpus> {
        let st = self.st.borrow();
        match st.entries.get(st.selected) {
            Some(CorpusEntry::User(u)) => Some(u.clone()),
            _ => None,
        }
    }

    fn ingest_user_text(self: &Rc<Self>, name_hint: &str, text: &str) {
        match corpus::save_user_corpus(name_hint, text) {
            Ok(saved) => {
                self.rebuild_corpora(Some(&saved.name));
                self.toast(&rust_i18n::t!("toast_corpus_imported", name = saved.name.clone()));
                self.start_session();
            }
            Err(msg) => {
                self.toast_error(&rust_i18n::t!("toast_corpus_import_failed", reason = msg));
            }
        }
    }

    fn import_file(self: &Rc<Self>) {
        // 고르기 창이 떠 있는 동안 다시 누르면 무시한다.
        if self.picking_file.replace(true) {
            return;
        }
        let title = rust_i18n::t!("dialog_pick_corpus_title").to_string();
        let filter = rust_i18n::t!("file_filter_text").to_string();
        std::thread::spawn(move || {
            // 고르기와 읽기 모두 작업 스레드에서 한다(느린 파일·특수 파일이 화면을 막지 않게).
            let result = crate::portal::pick_text_file(&title, &filter)
                .and_then(|p| p.map(|p| read_corpus_file(&p).map(|t| (p, t))).transpose());
            let _ = slint::invoke_from_event_loop(move || {
                with_ctrl(|c| c.finish_import_file(result));
            });
        });
    }

    fn finish_import_file(self: &Rc<Self>, picked: Result<Option<(std::path::PathBuf, String)>, String>) {
        self.picking_file.set(false);
        let (path, raw) = match picked {
            Ok(Some(v)) => v,
            Ok(None) => return,
            Err(e) => {
                self.toast_error(&rust_i18n::t!("toast_corpus_import_failed", reason = e));
                return;
            }
        };
        let name = path
            .file_stem().map_or_else(|| "imported".to_string(), |s| s.to_string_lossy().to_string());
        self.ingest_user_text(&name, &raw);
    }

    fn import_clipboard(self: &Rc<Self>) {
        let Some(ui) = self.ui() else { return };
        let text = ui.invoke_read_clipboard().to_string();
        ui.invoke_clear_clipboard_buffer();
        if text.trim().is_empty() {
            self.toast_error(&rust_i18n::t!(
                "toast_corpus_import_failed",
                reason = rust_i18n::t!("reason_clipboard_empty", limit = USER_CORPUS_MAX_BYTES)
            ));
            return;
        }
        let name = format!("clipboard_{}", local_timestamp());
        self.ingest_user_text(&name, &text);
    }

    /// 이름 변경·삭제 대상 — 목록에서 고른 줄(`at`)이 있으면 그것, 없으면 지금 지문.
    /// 목록에서 고를 때 연습 세션은 건드리지 않는다.
    fn user_corpus_at(&self, at: Option<usize>) -> Option<UserCorpus> {
        let st = self.st.borrow();
        match st.entries.get(at.unwrap_or(st.selected)) {
            Some(CorpusEntry::User(u)) => Some(u.clone()),
            _ => None,
        }
    }

    fn request_rename(&self, at: Option<usize>) {
        let Some(ui) = self.ui() else { return };
        if let Some(u) = self.user_corpus_at(at) {
            ui.set_rename_text(u.name.clone().into());
            *self.pending_target.borrow_mut() = Some(u);
            ui.set_rename_open(true);
        }
    }

    /// 이름 변경 입력 판정 — 저장 때 쓰는 규칙(`corpus::check_rename`)과 같은 기준.
    fn rename_check(&self, typed: &str) -> RenameCheck {
        let Some(old) = self.pending_target.borrow().clone() else {
            return RenameCheck { ok: true, kind: 0, msg: SharedString::new() };
        };
        let (ok, kind, key, name) = rename_check_view(&corpus::check_rename(&old, typed), typed);
        let msg = if key.is_empty() {
            String::new()
        } else {
            rust_i18n::t!(key, name = name).to_string()
        };
        RenameCheck { ok, kind, msg: msg.into() }
    }

    fn confirm_rename(self: &Rc<Self>, new_name: &str) {
        let Some(old) = self.pending_target.borrow_mut().take() else { return };
        let was_selected = self.selected_user_corpus().is_some_and(|u| u.name == old.name);
        match corpus::rename_user_corpus(&old, new_name) {
            // 이름이 그대로면 바꿀 것이 없다(안내 토스트도 띄우지 않는다).
            Ok(renamed) if renamed.name == old.name => {}
            Ok(renamed) => {
                // 지금 지문이 아니면 선택을 그대로 둔다.
                if was_selected {
                    self.rebuild_corpora(Some(&renamed.name));
                } else {
                    self.rebuild_keep_selection();
                }
                self.toast(&rust_i18n::t!(
                    "toast_corpus_renamed",
                    old = old.name.clone(),
                    new = renamed.name.clone()
                ));
            }
            Err(msg) => self.toast_error(&rust_i18n::t!("toast_corpus_rename_failed", reason = msg)),
        }
    }

    fn request_delete(&self, at: Option<usize>) {
        let Some(ui) = self.ui() else { return };
        if let Some(u) = self.user_corpus_at(at) {
            ui.set_delete_name(u.name.clone().into());
            ui.set_delete_meta(
                delete_meta(corpus_line_count(&CorpusEntry::User(u.clone()))).into(),
            );
            *self.pending_target.borrow_mut() = Some(u);
            ui.set_delete_open(true);
        }
    }

    fn confirm_delete(self: &Rc<Self>) {
        let Some(target) = self.pending_target.borrow_mut().take() else { return };
        let was_selected = self.selected_user_corpus().is_some_and(|u| u.name == target.name);
        match corpus::delete_user_corpus(&target) {
            Ok(()) => {
                if was_selected {
                    self.rebuild_corpora(None);
                    self.start_session();
                } else {
                    self.rebuild_keep_selection();
                }
                self.toast(&rust_i18n::t!("toast_corpus_deleted", name = target.name.clone()));
            }
            Err(msg) => self.toast_error(&rust_i18n::t!("toast_corpus_delete_failed", reason = msg)),
        }
    }

    /// 목록을 다시 읽되 지금 고른 지문을 그대로 둔다(내장 지문은 앞자리라 순번이 같다).
    fn rebuild_keep_selection(&self) {
        let (prev_idx, prev_user) = {
            let st = self.st.borrow();
            (st.selected, self.selected_user_corpus().map(|u| u.name))
        };
        if let Some(name) = prev_user { self.rebuild_corpora(Some(&name)) } else {
            self.rebuild_corpora(None);
            self.st.borrow_mut().selected = prev_idx;
            if let Some(ui) = self.ui() {
                ui.set_selected_corpus(i32::try_from(prev_idx).unwrap_or(i32::MAX));
            }
        }
    }

    // ── 토스트 ──────────────────────────────────────────────────────────

    /// 일반 토스트.
    fn toast(&self, msg: &str) {
        self.show_toast(0, "", msg);
    }

    /// 오류·실패 토스트(빨간 경고 원).
    fn toast_error(&self, msg: &str) {
        self.show_toast(2, "", msg);
    }

    /// 완료 토스트: 초록 체크 원 + 굵은 제목 + 보조 문구.
    fn toast_done(&self, title: &str, detail: &str) {
        self.show_toast(1, title, detail);
    }

    fn show_toast(&self, kind: i32, title: &str, msg: &str) {
        let Some(ui) = self.ui() else { return };
        ui.set_toast_kind(kind);
        ui.set_toast_title(title.into());
        ui.set_toast(msg.into());
        let w = ui.as_weak();
        self.toast_timer.start(TimerMode::SingleShot, Duration::from_millis(TOAST_MS), move || {
            if let Some(ui) = w.upgrade() {
                ui.set_toast(SharedString::new());
                ui.set_toast_title(SharedString::new());
                ui.set_toast_kind(0);
            }
        });
    }
}

/// 줄 수 표시(1줄은 단수형 문구).
fn corpus_meta(n: usize) -> String {
    if n == 1 {
        rust_i18n::t!("corpus_meta_line_one").to_string()
    } else {
        rust_i18n::t!("corpus_meta_lines", n = n).to_string()
    }
}

fn delete_meta(n: usize) -> String {
    if n == 1 {
        rust_i18n::t!("dialog_delete_meta_one").to_string()
    } else {
        rust_i18n::t!("dialog_delete_meta", n = n).to_string()
    }
}

/// 지문의 연습 줄 수. 연습을 시작할 때 줄을 나누는 방식과 같다(`start_session`).
/// 너무 큰 파일·일반 파일이 아닌 것은 목록을 그릴 때마다 읽지 않도록 0 으로 둔다.
fn corpus_line_count(entry: &CorpusEntry) -> usize {
    // 읽기 상한을 넘거나 일반 파일이 아닌 사용자 파일은 `text()` 가 빈 글로 돌려준다.
    entry
        .text()
        .split('\n')
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(|l| split_long_line(l, MAX_CHARS_PER_LINE).len())
        .sum()
}

/// 목표 줄 하나의 그림 자료(글자별 표식·상태·글 폭).
fn line_row(st: &State, i: usize) -> Option<LineData> {
    let sess = st.session.as_ref()?;
    let text = st.lines.get(i)?;
    let cur = st.line_idx;
    let (state, marks): (i32, Vec<CharMark>) = if st.finished || i < cur {
        let input = sess.line_inputs.get(i).map_or("", String::as_str);
        (2, target_char_marks(text, input, true))
    } else if i == cur {
        (1, target_char_marks(text, sess.last_input(), false))
    } else {
        (0, text.chars().map(|_| CharMark::Pending).collect())
    };
    let cursor = if state == 1 {
        cursor_index(&marks, sess.last_input().ends_with(char::is_whitespace))
    } else {
        -1
    };
    let chars: Vec<CharCell> = text
        .chars()
        .zip(marks)
        .map(|(ch, m)| CharCell {
            ch: ch.to_string().into(),
            mark: match m {
                CharMark::Correct => 1,
                CharMark::Wrong => 2,
                CharMark::Space | CharMark::Pending => 0,
            },
        })
        .collect();
    Some(LineData { chars: ModelRc::new(VecModel::from(chars)), state, em: text_em_width(text), cursor })
}

/// 지금 칠 자리(세로 커서가 놓일 글자 번호) — 마지막으로 판정된 글자의 바로 뒤.
/// 아직 친 글자가 없으면 0, 줄을 다 쳤으면 글자 수(줄 끝).
/// 입력이 공백으로 끝났으면(`typed_space`) 판정에서 빠지는 공백 칸을 넘어 다음 글자 앞에 놓는다.
fn cursor_index(marks: &[CharMark], typed_space: bool) -> i32 {
    let mut at = marks
        .iter()
        .rposition(|m| matches!(m, CharMark::Correct | CharMark::Wrong))
        .map_or(0, |i| i + 1);
    if typed_space {
        while marks.get(at) == Some(&CharMark::Space) {
            at += 1;
        }
    }
    i32::try_from(at).unwrap_or(i32::MAX)
}

/// 글 폭을 글자 크기(em) 단위로 어림한다 — 한글·한자 등 넓은 글자는 1, 나머지는 0.62.
/// 목표 줄이 카드 폭을 넘지 않게 글자 크기를 줄이는 데 쓴다.
fn text_em_width(text: &str) -> f32 {
    text.chars()
        .map(|c| {
            let u = c as u32;
            let wide = (0x1100..=0x115F).contains(&u)
                || (0x2E80..=0xA4CF).contains(&u)
                || (0xAC00..=0xD7A3).contains(&u)
                || (0xF900..=0xFAFF).contains(&u)
                || (0xFF00..=0xFF60).contains(&u);
            if wide {
                1.0
            } else {
                0.62
            }
        })
        .sum()
}

/// `UNIM_TP_DEBUG=1` 이면 키·IME 이벤트를 표준 오류로 찍는다(입력기 연동 진단용).
fn debug_events() -> bool {
    thread_local! {
        static ON: bool = std::env::var_os("UNIM_TP_DEBUG").is_some_and(|v| v == "1");
    }
    ON.with(|v| *v)
}

/// 조합 중인 글(`preedit`)을 입력칸의 커서 자리(`cursor`, 바이트)에 끼워 넣는다.
/// 칸 중간에서 한글을 쳐도 화면에 보이는 이름과 같은 글로 판정·저장하게 한다.
fn compose_with_preedit(text: &str, preedit: &str, cursor: i32) -> String {
    let mut at = usize::try_from(cursor).unwrap_or(0).min(text.len());
    while !text.is_char_boundary(at) {
        at -= 1;
    }
    format!("{}{}{}", &text[..at], preedit, &text[at..])
}

/// 이름 변경 판정을 화면용 (저장 가능, 종류, 문구 키, 문구에 넣을 이름)으로 바꾼다.
/// 종류: 0 중립, 1 사용 가능, 2 알림(이름이 달라져 저장됨), 3 저장 불가.
fn rename_check_view(c: &corpus::NameCheck, typed: &str) -> (bool, i32, &'static str, String) {
    use corpus::NameCheck as N;
    let (kind, key, name) = match c {
        N::Empty => (3, "rename_check_empty", String::new()),
        N::Invalid => (3, "rename_check_invalid", String::new()),
        N::Duplicate(n) => (3, "rename_check_duplicate", n.clone()),
        N::Unchanged => (0, "rename_check_unchanged", String::new()),
        N::Ok(n) if n == typed => (1, "rename_check_ok", String::new()),
        N::Ok(n) => (2, "rename_check_saved_as", n.clone()),
    };
    (c.can_save(), kind, key, name)
}

/// 줄별 WPM 요약에 쓸 (줄 번호, 정수 WPM) 목록. 너무 길어지지 않게 앞 30줄까지.
fn line_wpm_items(data: &[f64]) -> Vec<(usize, u32)> {
    data.iter()
        .take(30)
        .enumerate()
        .map(|(i, w)| (i + 1, if w.is_finite() && *w > 0.0 { unim_num::f64_to_u32(w.round()) } else { 0 }))
        .collect()
}

/// 결과 화면 "줄별 WPM" 카드 오른쪽 요약(예: "1줄 12 · 2줄 11 · 3줄 10").
fn line_wpm_summary(data: &[f64]) -> String {
    line_wpm_items(data)
        .into_iter()
        .map(|(n, w)| rust_i18n::t!("result_line_wpm_item", n = n, wpm = w).to_string())
        .collect::<Vec<_>>()
        .join(" · ")
}

/// 줄별 WPM 꺾은선 — 1000×100 좌표계의 SVG 경로로 넘긴다.
fn set_sparkline(ui: &AppWindow, data: &[f64]) {
    ui.set_line_wpm_summary(line_wpm_summary(data).into());
    match sparkline_paths(data) {
        Some((fill, line, dx, dy)) => {
            ui.set_spark_fill(fill.into());
            ui.set_spark_line(line.into());
            ui.set_spark_dot_x(dx);
            ui.set_spark_dot_y(dy);
            ui.set_spark_visible(true);
        }
        None => ui.set_spark_visible(false),
    }
}

/// (채움 경로, 선 경로, 마지막 점 x 비율, y 비율). 점이 2개 미만이면 None.
fn sparkline_paths(data: &[f64]) -> Option<(String, String, f32, f32)> {
    use std::fmt::Write as _;
    const W: f64 = 1000.0;
    const H: f64 = 100.0;
    const PAD: f64 = 6.0;
    if data.len() < 2 {
        return None;
    }
    let cw = W - PAD * 2.0;
    let ch = H - PAD * 2.0;
    let max = data.iter().copied().fold(0.0_f64, f64::max).max(1.0);
    let dx = cw / unim_num::usize_to_f64(data.len() - 1);
    let y = |v: f64| PAD + ch - (v / max).clamp(0.0, 1.0) * ch;
    let pts: Vec<(f64, f64)> =
        data.iter().enumerate().map(|(i, v)| (PAD + unim_num::usize_to_f64(i) * dx, y(*v))).collect();
    let mut line = format!("M {:.1} {:.1}", pts[0].0, pts[0].1);
    for (x, yy) in &pts[1..] {
        let _ = write!(line, " L {x:.1} {yy:.1}");
    }
    let mut fill = format!("M {PAD:.1} {:.1}", PAD + ch);
    for (x, yy) in &pts {
        let _ = write!(fill, " L {x:.1} {yy:.1}");
    }
    let _ = write!(fill, " L {:.1} {:.1} Z", PAD + cw, PAD + ch);
    let last = pts[pts.len() - 1];
    Some((fill, line, unim_num::f64_to_f32(last.0 / W), unim_num::f64_to_f32(last.1 / H)))
}

/// 클립보드 지문 이름용 지역 시각 `YYYYMMDD_HHMMSS`.
fn local_timestamp() -> String {
    chrono::Local::now().format("%Y%m%d_%H%M%S").to_string()
}

/// 지문 파일을 읽는다. 보통 파일만 받고, 크기 상한 + 1 바이트까지만 읽어 상한을 넘으면 거절한다
/// (`/dev/zero`·FIFO·읽는 사이 커진 파일도 막힌다).
fn read_corpus_file(path: &std::path::Path) -> Result<String, String> {
    use std::io::Read;
    let file = std::fs::File::open(path).map_err(|e| e.to_string())?;
    let meta = file.metadata().map_err(|e| e.to_string())?;
    if !meta.is_file() {
        return Err(rust_i18n::t!("reason_not_regular_file").to_string());
    }
    let mut buf = Vec::new();
    file.take(USER_CORPUS_MAX_BYTES as u64 + 1)
        .read_to_end(&mut buf)
        .map_err(|e| e.to_string())?;
    if buf.len() > USER_CORPUS_MAX_BYTES {
        return Err(rust_i18n::t!(
            "reason_corpus_too_large",
            size = meta.len().max(buf.len() as u64),
            limit = USER_CORPUS_MAX_BYTES
        )
        .to_string());
    }
    String::from_utf8(buf).map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shortcut_key_prefers_latin_logical_then_physical() {
        // Dvorak: 물리 Period 자리에서 논리 'v'.
        assert_eq!(shortcut_key(&Key::Character("v".into()), KeyCode::Period), K::Ch('v'));
        assert_eq!(shortcut_key(&Key::Character("V".into()), KeyCode::Period), K::Ch('v'));
        // 라틴이 아닌 자판(러시아어 등): 물리 자리로.
        assert_eq!(shortcut_key(&Key::Character("м".into()), KeyCode::KeyV), K::Ch('v'));
        assert_eq!(shortcut_key(&Key::Named(NamedKey::F2), KeyCode::F2), K::Named(NamedKey::F2));
    }

    #[test]
    fn em_width_counts_hangul_wide() {
        assert!((text_em_width("가나") - 2.0).abs() < 1e-6);
        assert!((text_em_width("ab") - 1.24).abs() < 1e-6);
    }

    #[test]
    fn corpus_file_reader_rejects_special_and_large_files() {
        assert!(read_corpus_file(std::path::Path::new("/dev/zero")).is_err());
        let dir = std::env::temp_dir().join(format!("unim_tp_test_{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let small = dir.join("small.txt");
        std::fs::write(&small, "가나다").unwrap();
        assert_eq!(read_corpus_file(&small).unwrap(), "가나다");
        let big = dir.join("big.txt");
        std::fs::write(&big, vec![b'a'; USER_CORPUS_MAX_BYTES + 1]).unwrap();
        assert!(read_corpus_file(&big).is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn sparkline_needs_two_points() {
        assert!(sparkline_paths(&[]).is_none());
        assert!(sparkline_paths(&[10.0]).is_none());
    }

    #[test]
    fn sparkline_ends_at_last_point() {
        let (fill, line, x, y) = sparkline_paths(&[0.0, 50.0, 100.0]).unwrap();
        assert!(line.starts_with("M 6.0 94.0"));
        assert!(fill.ends_with('Z'));
        assert!((x - 0.994).abs() < 1e-3);
        assert!((y - 0.06).abs() < 1e-3);
    }

    #[test]
    fn cursor_sits_after_last_judged_char() {
        use CharMark::{Correct as C, Pending as P, Space as S, Wrong as W};
        assert_eq!(cursor_index(&[P, P, S, P], false), 0, "아직 친 글자 없음");
        assert_eq!(cursor_index(&[C, C, P, S, P], false), 2);
        assert_eq!(cursor_index(&[C, W, S, P], false), 2, "공백을 아직 안 쳤으면 공백 자리에 놓인다");
        assert_eq!(cursor_index(&[C, W, S, P], true), 3, "공백을 쳤으면 다음 글자 앞");
        assert_eq!(cursor_index(&[C, W, S, C], false), 4, "줄 끝");
        assert_eq!(cursor_index(&[], false), 0);
    }

    #[test]
    fn cursor_follows_real_marks_past_typed_space() {
        let target = "하늘이 푸르고";
        let marks = target_char_marks(target, "하늘이 ", false);
        assert_eq!(cursor_index(&marks, true), 4, "공백 뒤 '푸' 앞");
        let marks = target_char_marks(target, "하늘이", false);
        assert_eq!(cursor_index(&marks, false), 3, "공백 자리");
    }

    #[test]
    fn preedit_is_inserted_at_cursor() {
        assert_eq!(compose_with_preedit("연습문", "ㄱ", i32::try_from("연".len()).unwrap_or(i32::MAX)), "연ㄱ습문");
        assert_eq!(compose_with_preedit("abc", "ㅎ", 99), "abcㅎ");
        assert_eq!(compose_with_preedit("abc", "", -1), "abc");
        // 글자 경계가 아닌 바이트 자리는 앞쪽 경계로 맞춘다.
        assert_eq!(compose_with_preedit("한글", "x", 4), "한x글");
    }

    #[test]
    fn oversize_or_non_file_corpus_has_zero_lines() {
        let dir = std::env::temp_dir().join(format!("unim-tp-lines-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let big = dir.join("big.txt");
        std::fs::write(&big, "가나다\n".repeat(30_000)).unwrap();
        let sub = dir.join("sub.txt");
        std::fs::create_dir_all(&sub).unwrap();
        let ok = dir.join("ok.txt");
        std::fs::write(&ok, "가나다\n라마바\n").unwrap();
        let mk = |p: &std::path::PathBuf| CorpusEntry::User(UserCorpus { name: "t".into(), path: p.clone() });
        assert_eq!(corpus_line_count(&mk(&big)), 0);
        assert_eq!(corpus_line_count(&mk(&sub)), 0);
        assert_eq!(corpus_line_count(&mk(&ok)), 2);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn rename_check_view_maps_every_case() {
        use corpus::NameCheck as N;
        assert_eq!(rename_check_view(&N::Empty, ""), (false, 3, "rename_check_empty", String::new()));
        assert_eq!(rename_check_view(&N::Invalid, "!!"), (false, 3, "rename_check_invalid", String::new()));
        assert_eq!(
            rename_check_view(&N::Duplicate("a".into()), "a"),
            (false, 3, "rename_check_duplicate", "a".to_string())
        );
        assert_eq!(rename_check_view(&N::Unchanged, "x"), (true, 0, "rename_check_unchanged", String::new()));
        assert_eq!(rename_check_view(&N::Ok("a_b".into()), "a_b"), (true, 1, "rename_check_ok", String::new()));
        assert_eq!(
            rename_check_view(&N::Ok("a_b".into()), "a b"),
            (true, 2, "rename_check_saved_as", "a_b".to_string())
        );
    }

    #[test]
    fn line_wpm_items_rounds_and_caps() {
        assert_eq!(line_wpm_items(&[]), [] as [(usize, u32); 0]);
        assert_eq!(line_wpm_items(&[12.4, 10.6, f64::NAN, -3.0]), vec![(1, 12), (2, 11), (3, 0), (4, 0)]);
        assert_eq!(line_wpm_items(&vec![50.0; 40]).len(), 30);
    }
}
