//! 숫자패드 팝업(`--pad`): 실제 숫자패드로 글자를 칠 때 자판 배열을 비치는 작은 창으로 보여 준다.
//!
//! 숫자패드로 글자 치기가 켜져 있고, `NumLock` 이 켜져 있고, 글을 넣을 칸이 있을 때만 뜬다. 「−」나
//! `NumLock` 두 번으로 접으면 작은 단추만 남는다. 실제로 누른 글쇠는 입력기가 알려 줄 때만
//! 비추며(비밀번호 칸은 뺀다), 스스로 엿듣지 않는다.
//!
//! 화면 키보드와 다른 프로세스다. 데몬(Windows 는 팝업 허브)이 띄우고, 설정에서 끄면 스스로 끝난다.

use std::cell::RefCell;
use std::path::PathBuf;
use std::rc::{Rc, Weak};
use std::time::{Duration, Instant};

use i_slint_backend_winit::WinitWindowAccessor;
use i_slint_backend_winit::winit::dpi::PhysicalPosition;
use rust_i18n::t;
use serde::{Deserialize, Serialize};
use slint::{ComponentHandle, Model, ModelRc, Timer, TimerMode, VecModel};
use unim::config::Config;

use unim_osk_common::core::board::{self, Action, Board, Cell, Tool};
use unim_osk_common::core::real_keys::RealKeys;
use unim_osk_common::core::{DRAG_START, FLASH_MS, Ms, down, up};
use unim_osk_common::inject::{Injector, Route};
use unim_osk_common::legend::{self, BASE_KEY, CellView, text_width};
use unim_osk_common::session::{self, Command, Event};
use unim_osk_common::settings::{Dock, Settings, Theme, whole_opacity};
use unim_osk_common::window::{self, Rect};
use unim_osk_common::{icons, launch};

use crate::PadWindow;
use crate::keypad::{self, Keypad};
use crate::num_lock::NumLock;

/// 입력 칸을 떠난 뒤 숨기까지. 창을 옮겨 다닐 때 깜박이지 않게 한다.
const LEAVE_MS: Ms = 1500;
const PILL_HEIGHT: f32 = 44.0;
const SCREEN_CHECK: Duration = Duration::from_secs(1);

/// 팝업이 기억하는 것. 화면 키보드의 설정 파일과 섞지 않는다 — 두 프로세스가 서로의 값을 덮는다.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
struct Memory {
    /// 끌어 옮긴 자리: 창 오른쪽 아래 구석(물리 픽셀). 접어도 이 점은 그대로다.
    corner: Option<(i32, i32)>,
    folded: bool,
}

impl Memory {
    fn path() -> Option<PathBuf> {
        Some(unim::paths::config_dir()?.join("unim").join("osk-pad.json"))
    }

    fn load() -> Self {
        Self::path()
            .and_then(|p| std::fs::read_to_string(p).ok())
            .and_then(|s| serde_json::from_str(&s).ok())
            .unwrap_or_default()
    }

    fn save(self) {
        let saved = Self::path()
            .ok_or_else(|| std::io::Error::other("no config directory"))
            .and_then(|p| unim::atomic_io::atomic_write(&p, serde_json::to_string_pretty(&self)?));
        if let Err(e) = saved {
            eprintln!("[unim-osk] 숫자패드 팝업의 자리를 저장하지 못했다: {e}");
        }
    }
}

struct Drag {
    from: (f32, f32),
    moved: bool,
}

#[allow(clippy::struct_excessive_bools, reason = "서로 무관한 켬/끔 상태다")]
struct Pad {
    ui: slint::Weak<PadWindow>,
    model: Rc<VecModel<crate::CellView>>,
    me: Weak<RefCell<Pad>>,
    start: Instant,
    /// 기다리는 일(두 번째 누름, 숨기기, 강조 끝)이 끝날 때 다시 본다.
    timer: Timer,
    screen_timer: Timer,
    board: Board,
    /// 글쇠 대신 펴 둔 한글 자판 목록. 비어 있으면 글쇠를 보인다.
    choices: Vec<(String, String, bool)>,
    memory: Memory,
    look: Settings,
    system: (bool, f32),
    keypad: Keypad,
    korean: bool,
    num: NumLock,
    left_at: Option<Ms>,
    locked: bool,
    visible: bool,
    /// 확장과 파이프로 이어져 있다.
    pipe: bool,
    blends: bool,
    /// 비치지 않는 정도(%).
    opacity: u32,
    area: Option<Rect>,
    injector: Injector,
    press: Option<usize>,
    drag: Option<Drag>,
    pressed: Option<(usize, Ms)>,
    /// 실제 숫자패드로 누르고 있는 글쇠.
    real: RealKeys,
}

/// 도는 동안 쥐고 있는 것.
pub struct Running(Rc<RefCell<Pad>>);

impl Drop for Running {
    fn drop(&mut self) {
        self.0.borrow_mut().injector.finish();
    }
}

/// 이 설정이면 팝업 프로세스가 있어야 하는가.
fn enabled(config: &Config) -> bool {
    config.engine.keypad_popup_wanted()
}

/// 지금 설정으로 팝업 프로세스가 있어야 하는가.
pub fn wanted_by_settings() -> bool {
    enabled(&Config::load_from_default_path())
}

/// 화면 글꼴 이름을 넘긴다.
pub fn set_font(ui: &PadWindow) {
    let (korean, latin) = launch::fonts();
    ui.set_latin_font(latin.into());
    ui.set_ui_font(korean.into());
}

pub fn start(ui: &PadWindow, pipe: bool) -> Running {
    let model = Rc::new(VecModel::default());
    ui.set_cells(ModelRc::from(model.clone()));
    let app = Rc::new_cyclic(|me: &Weak<RefCell<Pad>>| {
        RefCell::new(Pad {
            ui: ui.as_weak(),
            model,
            me: me.clone(),
            start: Instant::now(),
            timer: Timer::default(),
            screen_timer: Timer::default(),
            board: board::numpad_popup(),
            choices: Vec::new(),
            memory: Memory::load(),
            look: Settings::load(),
            system: session::system_look(),
            keypad: Keypad::default(),
            korean: false,
            num: NumLock::default(),
            left_at: None,
            locked: false,
            visible: false,
            pipe,
            blends: false,
            opacity: 100,
            area: None,
            injector: Injector::start(pipe, |_| session::post(Event::SendFailed)),
            press: None,
            drag: None,
            pressed: None,
            real: RealKeys::default(),
        })
    });
    let a = app.clone();
    ui.on_pointer(move |kind, button, x, y| a.borrow_mut().pointer_event(kind, button, (x, y)));
    let a = app.clone();
    ui.on_activate(move |i| {
        if let Ok(i) = usize::try_from(i) {
            a.borrow_mut().fire(i);
        }
    });
    let a = app.clone();
    ui.on_unfold(move || a.borrow_mut().fold(false));
    let a = app.clone();
    session::set_handler(move |e| a.borrow_mut().on_event(e));
    ui.window().on_close_requested(|| {
        session::post(Event::Quit);
        slint::CloseRequestResponse::KeepWindowShown
    });
    app.borrow_mut().read_config();
    session::watch();
    session::watch_num_lock();
    Running(app)
}

impl Pad {
    fn now(&self) -> Ms {
        u64::try_from(self.start.elapsed().as_millis()).unwrap_or(u64::MAX) + 1
    }

    // ── 사건 ──────────────────────────────────────────────────────────────

    fn on_event(&mut self, event: Event) {
        let now = self.now();
        match event {
            Event::Command(Command::Show) => self.fold(false),
            Event::Command(Command::Hide) => self.fold(true),
            Event::Command(Command::Toggle) => self.fold(!self.memory.folded),
            Event::Mode(korean) => {
                self.korean = korean;
                // 접힌 단추의 폭은 자판 이름을 따른다.
                if self.visible {
                    self.resize();
                }
            }
            Event::RealKey(code, stroke) => {
                if self.visible && !self.memory.folded && self.look.real_keys {
                    self.real.stroke(code, stroke, now);
                }
            }
            Event::ConfigChanged => {
                if !self.read_config() {
                    return;
                }
                self.system = session::system_look();
                self.watch_real_keys();
                self.resize();
                self.apply_opacity();
            }
            Event::NumLock(on) => {
                if self.num.changed(on, now) && self.visible {
                    self.fold(!self.memory.folded);
                }
            }
            Event::Target(ready) => self.left_at = (!ready).then_some(now),
            Event::Lock => self.locked = true,
            Event::Unlock => self.locked = false,
            // 글쇠를 보낼 길이 끊겨도 배열은 볼 수 있다.
            Event::SendFailed => self.injector.route = Route::Unavailable("notice_send_failed"),
            Event::Switch(_) => {}
            Event::Quit => {
                let _ = slint::quit_event_loop();
                return;
            }
        }
        self.update();
    }

    /// 설정을 다시 읽는다. 이제 필요 없으면 끝내기로 하고 거짓.
    fn read_config(&mut self) -> bool {
        let config = Config::load_from_default_path();
        if !enabled(&config) {
            session::post(Event::Quit);
            return false;
        }
        self.keypad = Keypad::load(&config);
        self.opacity = config.engine.korean.keypad_popup_opacity.into();
        self.look = Settings::load();
        // 목록을 편 사이 다른 곳에서 바꾼 자판도 바로 보인다.
        if !self.choices.is_empty() {
            self.choose_from(self.keypad.choices());
        }
        true
    }

    /// 지금 떠 있어야 하는가.
    fn wanted(&self, now: Ms) -> bool {
        self.keypad.on()
            && !self.locked
            && self.num.on(now)
            && self.left_at.is_none_or(|at| now < at + LEAVE_MS)
    }

    /// 상태에 맞게 띄우거나 숨기고 다시 그린다.
    fn update(&mut self) {
        let now = self.now();
        // 칠 일이 없을 때는 상태를 자주 들여다보지 않는다.
        session::num_lock_matters(self.keypad.on() && !self.locked && self.left_at.is_none());
        if self.pressed.is_some_and(|(_, until)| now >= until) {
            self.pressed = None;
        }
        match (self.wanted(now), self.visible) {
            (true, false) => self.show(),
            (false, true) => self.hide(),
            _ => self.refresh(),
        }
        let leaving = self.visible && self.left_at.is_some();
        if self.pressed.is_some() || self.real.any() || self.num.waiting(now) || leaving {
            let me = self.me.clone();
            self.timer.start(TimerMode::SingleShot, Duration::from_millis(60), move || {
                if let Some(app) = me.upgrade() {
                    app.borrow_mut().update();
                }
            });
        }
    }

    // ── 창 ────────────────────────────────────────────────────────────────

    fn show(&mut self) {
        let Some(ui) = self.ui.upgrade() else { return };
        self.visible = true;
        self.look = Settings::load();
        self.system = session::system_look();
        // 창을 만들 때 정해지므로 띄우기 전에 알려야 한다.
        self.watch_real_keys();
        self.blends = window::blends();
        ui.set_blends(self.blends);
        self.resize();
        if ui.show().is_err() {
            session::post(Event::Quit);
            return;
        }
        self.when_window_exists(20);
        let me = self.me.clone();
        self.screen_timer.start(TimerMode::Repeated, SCREEN_CHECK, move || {
            if let Some(app) = me.upgrade() {
                app.borrow_mut().follow_screen();
            }
        });
    }

    /// 창은 이벤트 루프가 돈 뒤에야 만들어진다. 생길 때까지 짧게 다시 본다.
    fn when_window_exists(&self, tries: u32) {
        let me = self.me.clone();
        Timer::single_shot(Duration::from_millis(5), move || {
            let Some(app) = me.upgrade() else { return };
            let mut app = app.borrow_mut();
            let Some(ui) = app.ui.upgrade().filter(|_| app.visible) else { return };
            let near = app.memory.corner.map(|(x, y)| (x - 1, y - 1));
            let ready = ui.window().with_winit_window(|w| {
                window::created(w);
                window::work_area(w, near)
            });
            if let Some(area) = ready {
                app.area = area;
                app.apply_opacity();
                app.resize();
            } else if tries > 0 {
                app.when_window_exists(tries - 1);
            }
        });
    }

    fn follow_screen(&mut self) {
        let Some(ui) = self.ui.upgrade().filter(|_| self.visible && self.drag.is_none()) else { return };
        let near = self.memory.corner.map(|(x, y)| (x - 1, y - 1));
        let area = ui.window().with_winit_window(|w| {
            if let Some(scale_factor) = window::monitor_scale(w).filter(|s| (s - self.scale()).abs() > 0.01) {
                let event = slint::platform::WindowEvent::ScaleFactorChanged { scale_factor };
                let _ = ui.window().dispatch_event_with_result(event);
            }
            window::work_area(w, near)
        });
        if let Some(Some(area)) = area
            && Some(area) != self.area
        {
            self.area = Some(area);
            self.resize();
        }
    }

    /// 한글 자판 목록을 펴거나(빈 목록이 아니면) 글쇠로 돌아간다.
    fn choose_from(&mut self, choices: Vec<(String, String, bool)>) {
        self.board = if choices.is_empty() { board::numpad_popup() } else { board::numpad_choices(choices.len()) };
        self.choices = choices;
        self.pressed = None;
        self.real.clear();
    }

    fn hide(&mut self) {
        self.visible = false;
        self.choose_from(Vec::new());
        self.press = None;
        self.drag = None;
        self.pressed = None;
        self.screen_timer.stop();
        self.watch_real_keys();
        if let Some(ui) = self.ui.upgrade() {
            let _ = ui.hide();
        }
    }

    /// 배열이 보이는 동안만 실제로 누른 글쇠를 받는다.
    fn watch_real_keys(&mut self) {
        let on = self.visible && !self.memory.folded && self.look.real_keys;
        if !on {
            self.real.clear();
        }
        // 파이프로 이어진 확장은 누름과 뗌을 모두 알려 준다.
        session::watch_keys(on && !self.pipe);
        if self.pipe {
            session::report_visible(on);
        }
    }

    fn fold(&mut self, folded: bool) {
        self.choose_from(Vec::new());
        self.press = None;
        self.drag = None;
        self.pressed = None;
        if self.memory.folded != folded {
            self.memory.folded = folded;
            self.memory.save();
        }
        self.watch_real_keys();
        self.resize();
    }

    fn apply_opacity(&self) {
        if let Some(ui) = self.ui.upgrade().filter(|_| !self.blends) {
            let percent = if self.memory.folded || self.contrast() { 100 } else { whole_opacity(self.opacity) };
            ui.window().with_winit_window(|w| window::set_opacity(w, percent, false));
        }
    }

    fn scale(&self) -> f32 {
        self.ui.upgrade().map_or(1.0, |ui| ui.window().scale_factor())
    }

    fn contrast(&self) -> bool {
        self.look.high_contrast(self.system.0)
    }

    fn unit(&self) -> f32 {
        let wanted = BASE_KEY * unim_num::u32_to_f32(self.look.scale_pct.min(200)) / 100.0;
        let fit = self.area.map_or(wanted, |a| {
            let s = self.scale();
            let w = unim_num::i32_to_f32(a.w) / s * 0.5 / self.board.width;
            let h = unim_num::i32_to_f32(a.h) / s * 0.6 / self.board.height;
            w.min(h)
        });
        wanted.min(fit).max(30.0).floor()
    }

    /// 크기와 모습을 다시 정하고 제자리에 놓는다.
    fn resize(&mut self) {
        let Some(ui) = self.ui.upgrade() else { return };
        let unit = self.unit();
        let text = self.look.text_scale(self.system.1);
        let name = self.keypad.name(self.korean).unwrap_or_default();
        let (w, h) = if self.memory.folded {
            let label = text_width(&name, 14.0) * text.min(1.3);
            ((label + 56.0) * unit / BASE_KEY, PILL_HEIGHT * unit / BASE_KEY)
        } else {
            (self.board.width * unit, self.board.height * unit)
        };
        ui.set_unit(unit);
        ui.set_view_width(w.ceil());
        ui.set_view_height(h.ceil());
        ui.set_text_scale(text);
        ui.set_folded(self.memory.folded);
        ui.set_pill_icon(icons::PAD.into());
        ui.set_show_name(t!("a11y_pad_show", name = name).into_owned().into());
        ui.set_layout_name(name.into());
        ui.set_high_contrast(self.contrast());
        ui.set_solid(if self.blends { unim_num::u32_to_f32(self.opacity) / 100.0 } else { 1.0 });
        match self.look.theme {
            Theme::Light => ui.invoke_set_dark(false),
            Theme::Dark => ui.invoke_set_dark(true),
            Theme::System | Theme::HighContrast => {}
        }
        self.apply_opacity();
        self.refresh();
        self.place();
    }

    fn size(&self, ui: &PadWindow) -> (i32, i32) {
        let px = |v: f32| unim_num::f32_to_i32((v * self.scale()).round());
        (px(ui.get_view_width()), px(ui.get_view_height()))
    }

    fn place(&self) {
        let (Some(area), Some(ui)) = (self.area, self.ui.upgrade()) else { return };
        let size = self.size(&ui);
        let (x, y) = match self.memory.corner {
            Some((x, y)) => window::keep_inside(area, size, (x - size.0, y - size.1)),
            None => window::dock_position(area, size, Dock::BottomRight),
        };
        ui.window().with_winit_window(|w| w.set_outer_position(PhysicalPosition::new(x, y)));
    }

    // ── 그리기 ────────────────────────────────────────────────────────────

    fn refresh(&mut self) {
        let unit = self.unit();
        let now = self.now();
        let real = self.real.cells(&self.board, &[], now);
        let views = self.board.cells.iter().enumerate().map(|(i, c)| {
            let mut v = self.view_of(c);
            legend::fit(&mut v, c.w, self.look.text_scale(self.system.1));
            (v.x, v.y, v.w, v.h) = (c.x * unit, c.y * unit, c.w * unit, c.h * unit);
            v.pressed = self.pressed.is_some_and(|(p, _)| p == i) || real.contains(&i);
            crate::CellView::from(v)
        });
        if self.model.row_count() != self.board.cells.len() {
            self.model.set_vec(views.collect::<Vec<_>>());
            return;
        }
        for (i, v) in views.enumerate() {
            if self.model.row_data(i).as_ref() != Some(&v) {
                self.model.set_row_data(i, v);
            }
        }
    }

    fn view_of(&self, c: &Cell) -> CellView {
        let word = |k: &str| t!(k).into_owned();
        let code = match c.action {
            Action::Key(code) => code,
            Action::PadLayout => {
                let name = self.keypad.name(self.korean).unwrap_or_default();
                return CellView {
                    style: legend::TOOL,
                    weight: 700,
                    icon: icons::CHEVRON.into(),
                    name: format!("{}, {name}", word("pad_layout")).into(),
                    main: name.into(),
                    ..CellView::default()
                };
            }
            Action::PadChoice(i) => {
                let Some((_, name, chosen)) = self.choices.get(i) else { return CellView::default() };
                return CellView {
                    style: legend::FN,
                    size: 15.0,
                    weight: 700,
                    active: *chosen,
                    name: name.into(),
                    main: name.into(),
                    ..CellView::default()
                };
            }
            Action::Tool(tool) => {
                let (icon, name) =
                    if tool == Tool::Hide { (icons::MINUS, "pad_hide") } else { (icons::GRIP, "tool_move") };
                return CellView {
                    style: legend::TOOL,
                    icon: icon.into(),
                    name: word(name).into(),
                    ..CellView::default()
                };
            }
            _ => return CellView::default(),
        };
        if let Some((row, col)) = board::pad_place(code, self.keypad.by_digit) {
            let mut v = keypad::face(self.keypad.label(row, col, self.korean), board::pad_digit(code), 24.0);
            // 글쇠가 좁아 큰 글자 옆에는 자리가 없다.
            v.right = std::mem::take(&mut v.rest);
            return v;
        }
        let mut v = CellView { style: legend::FN, size: 13.0, weight: 600, ..CellView::default() };
        let (left, main, sub, name) = match code {
            69 => ("", "Num".to_string(), word("pad_twice"), word("a11y_pad_num")),
            98 => ("/", word("pad_toggle"), String::new(), word("hangul")),
            74 => ("-", word("erase"), String::new(), word("key_backspace")),
            78 => ("+", word("pad_next_short"), word("pad_space"), format!("{}, {}", word("pad_next"), word("pad_space"))),
            _ => {
                v.style = legend::GO;
                v.icon = icons::ENTER.into();
                ("", String::new(), String::new(), word("key_enter"))
            }
        };
        if !left.is_empty() && sub.is_empty() {
            v.drop = 6.0;
        }
        (v.left, v.main, v.sub, v.name) = (left.into(), main.into(), sub.into(), name.into());
        v
    }

    // ── 누름 ──────────────────────────────────────────────────────────────

    fn cell_at(&self, (x, y): (f32, f32)) -> Option<usize> {
        let unit = self.unit();
        self.board.hit(x / unit, y / unit)
    }

    fn pointer_event(&mut self, kind: i32, button: i32, at: (f32, f32)) {
        match kind {
            0 if button == 0 => {
                self.press = if self.memory.folded { None } else { self.cell_at(at) };
                let unit = self.unit();
                let grip = self.board.grip(at.0 / unit, at.1 / unit);
                // 접힌 단추는 어디를 잡아도 옮겨진다. 머리 줄은 숨기기 단추만 빼고 옮겨진다.
                self.drag = (self.memory.folded || grip).then_some(Drag { from: at, moved: false });
            }
            1 if button == 0 => {
                let moved = self.drag.take().is_some_and(|d| d.moved);
                let press = self.press.take();
                if moved {
                    self.memory.save();
                    self.resize();
                } else if self.memory.folded {
                    self.fold(false);
                } else if let Some(cell) = press.filter(|_| self.cell_at(at) == press) {
                    self.fire(cell);
                }
            }
            2 => {
                self.drag = None;
                self.press = None;
            }
            3 => self.drag_to(at),
            _ => {}
        }
    }

    fn drag_to(&mut self, (x, y): (f32, f32)) {
        let Some(drag) = &mut self.drag else { return };
        let (dx, dy) = (x - drag.from.0, y - drag.from.1);
        if !drag.moved && dx.hypot(dy) < DRAG_START {
            return;
        }
        drag.moved = true;
        let Some(ui) = self.ui.upgrade() else { return };
        let scale = self.scale();
        let step = |v: f32| unim_num::f32_to_i32((v * scale).round());
        let size = self.size(&ui);
        let area = self.area;
        let moved = ui.window().with_winit_window(|w| {
            let at = w.outer_position().ok()?;
            let pointer = (at.x + step(x), at.y + step(y));
            let area = area.filter(|a| a.contains(pointer)).or_else(|| window::work_area(w, Some(pointer)))?;
            let to = window::keep_inside(area, size, (at.x + step(dx), at.y + step(dy)));
            Some(((to.0 + size.0, to.1 + size.1), area))
        });
        if let Some((corner, area)) = moved.flatten() {
            self.area = Some(area);
            self.memory.corner = Some(corner);
            self.place();
        }
    }

    fn fire(&mut self, index: usize) {
        let Some(cell) = self.board.cells.get(index) else { return };
        match cell.action {
            // 숫자패드 글쇠를 그대로 보낸다. 진짜 숫자패드로 친 것과 같다.
            Action::Key(code) if code != 69 => {
                if self.injector.route == Route::Ready {
                    // 꺼져 있었으면 보내는 쪽이 켠다. 그것을 두 번째 누름으로 세지 않는다.
                    self.num.forget();
                    self.injector.send_numpad(vec![down(code), up(code)]);
                    self.pressed = Some((index, self.now() + FLASH_MS));
                }
            }
            Action::PadLayout => {
                let choices = if self.choices.is_empty() { self.keypad.choices() } else { Vec::new() };
                self.choose_from(choices);
            }
            Action::PadChoice(i) => {
                let picked = self.choices.get(i).filter(|c| !c.2).map(|c| c.0.clone());
                self.choose_from(Vec::new());
                if picked.is_some_and(|n| session::set_keypad_layout(&n)) {
                    self.read_config();
                    self.resize();
                }
            }
            Action::Key(_) | Action::Tool(Tool::Hide) => self.fold(true),
            _ => {}
        }
        self.update();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn popup_runs_only_with_a_keypad_layout() {
        let mut config = Config::default();
        assert!(!enabled(&config));
        config.engine.korean.keypad_layout = "ko_pad_sky".into();
        assert!(enabled(&config));
        config.engine.keypad_enabled = false;
        assert!(!enabled(&config));
        config.engine.keypad_enabled = true;
        config.engine.korean.keypad_popup = false;
        assert!(!enabled(&config));
    }

    /// 이 창에 나올 수 있는 모든 말이 두 언어에 다 있다.
    #[test]
    fn every_word_is_translated() {
        let keys = [
            "a11y_dot",
            "a11y_pad_num",
            "a11y_pad_show",
            "erase",
            "hangul",
            "key_backspace",
            "key_enter",
            "pad_hide",
            "pad_layout",
            "pad_next",
            "pad_next_short",
            "pad_space",
            "pad_toggle",
            "pad_twice",
            "tool_move",
        ];
        for lang in ["ko", "en"] {
            for k in keys {
                let text = t!(k, locale = lang);
                assert!(!text.is_empty() && !text.ends_with(k), "{lang}: {k}");
            }
        }
    }
}
