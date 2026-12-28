//! 상태를 한데 묶는 곳. 창에서 온 누름과 바깥 사건을 순수 상태 기계에 넘기고, 나온 결과를
//! 글쇠와 화면으로 옮긴다.

use std::cell::RefCell;
use std::rc::{Rc, Weak};
use std::time::{Duration, Instant};

use i_slint_backend_winit::WinitWindowAccessor;
use i_slint_backend_winit::winit::dpi::PhysicalPosition;
use rust_i18n::t;
use slint::platform::WindowEvent;
use slint::{ComponentHandle, Model, ModelRc, Timer, TimerMode, VecModel};
use unim::config::Config;
use unim::input_engine::InputEngine;
use unim::keycode::KeyCode;

use crate::core::board::{self, Action, Board, BoardKind, Cell, SETTINGS_ROWS, Tool};
use crate::core::modifier::{Latch, Modifier, Modifiers};
use crate::core::pointer::{Dwell, Pointer, Target};
use crate::core::scan::Scanner;
use crate::core::{KeyBurst, Ms};
use crate::inject::{Injector, Route};
use crate::labels::{Keypad, Layouts, Turn, a11y_name, pad_a11y_name};
use crate::session::gamepad::Gamepad;
use crate::session::{self, Command, Event};
use crate::settings::{Feedback, Item, Settings, Shown, SwitchMode, Theme, pages};
use crate::window::{self, Rect, SwitchKeyGrab};
use crate::{CellView, OskWindow};

const TICK: Duration = Duration::from_millis(33);
/// 화면의 해상도·배율이 바뀌었는지 보는 간격.
const SCREEN_CHECK: Duration = Duration::from_secs(1);
/// 누름을 알리는 강조·번쩍임이 남는 시간.
const FLASH_MS: Ms = 120;
/// 안내 문구가 남는 시간.
const NOTICE_MS: Ms = 6000;
/// 입력 칸을 떠난 뒤 저절로 숨기까지.
const AUTO_HIDE_MS: Ms = 1500;
/// 이보다 많이 움직이면 누름이 아니라 끌기다(논리 픽셀).
const DRAG_START: f32 = 8.0;
const BASE_KEY: f32 = 48.0;
/// 아무리 줄여도 이보다 작아지지 않는다(WCAG 2.5.8).
const MIN_KEY: f32 = 24.0;
const STATUS_HEIGHT: f32 = 24.0;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Page {
    Keys,
    Settings(usize),
    About,
}

struct Drag {
    /// 누른 점(창 안, 논리 픽셀).
    from: (f32, f32),
    moved: bool,
}

#[allow(clippy::struct_excessive_bools, reason = "서로 무관한 켬/끔 상태다")]
struct App {
    ui: slint::Weak<OskWindow>,
    model: Rc<VecModel<CellView>>,
    me: Weak<RefCell<App>>,
    start: Instant,
    timer: Timer,
    screen_timer: Timer,

    settings: Settings,
    page: Page,
    board: Board,
    layouts: Layouts,
    keypad: Keypad,
    korean: bool,
    toggle_code: u16,
    hanja_code: u16,
    /// 전환키로 정해 둔 글쇠들. 되풀이하면 상태가 뒤집힌다.
    switch_codes: Vec<u16>,

    pointer: Pointer,
    scanner: Option<Scanner>,
    /// 스위치마다 마지막으로 누른 때.
    last_switch: [Option<Ms>; 2],
    mods: Modifiers,
    resting: bool,
    injector: Injector,

    /// 글쇠를 보내지 않고 배열만 본다.
    view_only: bool,
    view_shift: bool,
    turn: Turn,
    faded: bool,
    pass_through: bool,

    /// 확장과 파이프로 이어져 있다.
    pipe: bool,
    visible: bool,
    locked: bool,
    /// 저절로 뜬 창만 저절로 숨는다.
    auto_shown: bool,
    hide_at: Option<Ms>,
    area: Option<Rect>,
    drag: Option<Drag>,
    pressed: Option<(usize, Ms)>,
    flash_until: Ms,
    notice: Option<(String, Ms)>,
    system: (bool, f32),

    gamepad: Option<Gamepad>,
    switch_key: Option<SwitchKeyGrab>,
}

/// 도는 동안 쥐고 있는 것. 버리면 눌린 글쇠를 모두 뗀다. 앱은 콜백과 사건 처리기도 함께 쥐고 있어 여기서
/// 버린다고 없어지지 않으므로, 글쇠 스레드를 직접 끝낸다.
pub struct Running(Rc<RefCell<App>>);

impl Drop for Running {
    fn drop(&mut self) {
        self.0.borrow_mut().injector.finish();
    }
}

/// 앱을 만들고 사건을 받기 시작한다. `background` 면 숨은 채로 입력 칸을 기다린다.
pub fn start(ui: &OskWindow, pipe: bool, background: bool) -> Running {
    let settings = Settings::load();
    let injector = Injector::start(pipe, |_| session::post(Event::SendFailed));
    let view_only = injector.route != Route::Ready;
    let model = Rc::new(VecModel::default());
    ui.set_cells(ModelRc::from(model.clone()));

    let app = Rc::new_cyclic(|me: &Weak<RefCell<App>>| {
        RefCell::new(App {
            ui: ui.as_weak(),
            model,
            me: me.clone(),
            start: Instant::now(),
            timer: Timer::default(),
            screen_timer: Timer::default(),
            pointer: Pointer::new(settings.pointer()),
            settings,
            page: Page::Keys,
            board: Board { cells: Vec::new(), width: 1.0, height: 1.0 },
            layouts: Layouts::load(),
            keypad: Keypad::default(),
            korean: false,
            toggle_code: 122,
            hanja_code: 123,
            switch_codes: Vec::new(),
            scanner: None,
            last_switch: [None; 2],
            mods: Modifiers::default(),
            resting: false,
            injector,
            view_only,
            view_shift: false,
            turn: Turn::default(),
            faded: false,
            pass_through: false,
            pipe,
            visible: false,
            locked: false,
            auto_shown: false,
            hide_at: None,
            area: None,
            drag: None,
            pressed: None,
            flash_until: 0,
            notice: None,
            system: session::system_look(),
            gamepad: None,
            switch_key: None,
        })
    });

    let a = app.clone();
    ui.on_pointer(move |kind, button, x, y| a.borrow_mut().pointer_event(kind, button, x, y));
    let a = app.clone();
    ui.on_activate(move |i| {
        if let Ok(i) = usize::try_from(i) {
            a.borrow_mut().fire(i);
        }
    });
    let a = app.clone();
    session::set_handler(move |e| a.borrow_mut().on_event(e));
    session::watch();
    // 창 관리자나 설치 프로그램이 닫으라고 했다. 창만 숨으면 프로세스가 남는다.
    ui.window().on_close_requested(|| {
        session::post(Event::Quit);
        slint::CloseRequestResponse::KeepWindowShown
    });

    {
        let mut a = app.borrow_mut();
        a.read_engine_config();
        a.apply_inputs();
        a.rebuild();
        if !background {
            a.show();
        }
    }
    let me = Rc::downgrade(&app);
    app.borrow().screen_timer.start(TimerMode::Repeated, SCREEN_CHECK, move || {
        if let Some(app) = me.upgrade() {
            app.borrow_mut().follow_screen();
        }
    });
    Running(app)
}

impl App {
    fn now(&self) -> Ms {
        // 0 은 "없음" 으로 쓰는 곳이 있어 1 부터 센다.
        u64::try_from(self.start.elapsed().as_millis()).unwrap_or(u64::MAX) + 1
    }

    // ── 창 ────────────────────────────────────────────────────────────────

    fn show(&mut self) {
        self.hide_at = None;
        if self.visible {
            return;
        }
        let Some(ui) = self.ui.upgrade() else { return };
        self.visible = true;
        self.report_visible();
        self.system = session::system_look();
        if ui.show().is_err() {
            session::post(Event::Quit);
            return;
        }
        self.rebuild();
        self.when_window_exists(20);
    }

    /// 창은 이벤트 루프가 돈 뒤에야 만들어진다. 생길 때까지 짧게 다시 본다.
    fn when_window_exists(&self, tries: u32) {
        let me = self.me.clone();
        Timer::single_shot(Duration::from_millis(5), move || {
            let Some(app) = me.upgrade() else { return };
            let mut app = app.borrow_mut();
            // 그사이 숨었다.
            if !app.visible {
                return;
            }
            let Some(ui) = app.ui.upgrade() else { return };
            let near = app.settings.position;
            let ready = ui.window().with_winit_window(|w| {
                window::created(w);
                window::work_area(w, near)
            });
            if let Some(area) = ready {
                app.area = area;
                app.apply_opacity();
                app.apply_switch_key();
                app.rebuild();
                let now = app.now();
                app.pointer.appeared(now);
            } else if tries > 0 {
                app.when_window_exists(tries - 1);
            }
        });
    }

    /// 켜 둔 채로 해상도·배율·작업 표시줄이 바뀌면 크기와 자리를 다시 맞춘다.
    fn follow_screen(&mut self) {
        if !self.visible || self.area.is_none() || self.drag.is_some() {
            return;
        }
        let Some(ui) = self.ui.upgrade() else { return };
        let near = self.settings.position;
        let Some((area, scale)) =
            ui.window().with_winit_window(|w| (window::work_area(w, near), window::monitor_scale(w)))
        else {
            return;
        };
        // 누를 때도 활성화하지 않는 창에는 Windows 의 배율 변경 알림이 오지 않았다.
        let rescaled = scale.filter(|s| (s - self.scale()).abs() > 0.01);
        if let Some(scale_factor) = rescaled {
            let _ = ui.window().dispatch_event_with_result(WindowEvent::ScaleFactorChanged { scale_factor });
        }
        if rescaled.is_some() || (area.is_some() && area != self.area) {
            self.area = area.or(self.area);
            self.rebuild();
        }
    }

    fn report_visible(&self) {
        if self.pipe {
            session::report_visible(self.visible);
        }
    }

    /// 눌러 둔 것과 걸어 둔 조합 글쇠, 누르거나 머물던 것을 모두 지운다.
    fn clear_input(&mut self) {
        self.release();
        self.mods = Modifiers::default();
        self.drag = None;
        let now = self.now();
        self.pointer.replaced(now);
    }

    fn hide(&mut self) {
        self.clear_input();
        self.switch_key = None;
        if self.settings.auto_show {
            self.visible = false;
            self.report_visible();
            self.auto_shown = false;
            self.hide_at = None;
            self.page = Page::Keys;
            if self.injector.route == Route::Ready {
                self.view_only = false;
            }
            self.faded = false;
            self.pass_through = false;
            if let Some(ui) = self.ui.upgrade() {
                let _ = ui.hide();
            }
        } else {
            // 숨은 채로 메모리를 차지할 까닭이 없다. 다시 열면 새로 뜬다.
            session::post(Event::Quit);
        }
    }

    fn scale(&self) -> f32 {
        self.ui.upgrade().map_or(1.0, |ui| ui.window().scale_factor())
    }

    /// 글쇠 한 칸의 크기(논리 픽셀). 화면을 넘지 않게 줄인다.
    fn unit(&self) -> f32 {
        let wanted = BASE_KEY * unim_num::u32_to_f32(self.settings.scale_pct) / 100.0;
        let fit = self.area.map_or(wanted, |a| {
            let s = self.scale();
            let w = (unim_num::i32_to_f32(a.w) / s - 16.0) / self.board.width;
            let h = (unim_num::i32_to_f32(a.h) / s * 0.8 - STATUS_HEIGHT) / self.board.height;
            w.min(h)
        });
        wanted.min(fit).max(MIN_KEY).floor()
    }

    fn place(&mut self) {
        let (Some(area), Some(ui)) = (self.area, self.ui.upgrade()) else {
            return;
        };
        let s = self.scale();
        let px = |v: f32| unim_num::f32_to_i32((v * s).round());
        let size = (px(ui.get_view_width()), px(ui.get_view_height()));
        let (x, y) = match self.settings.position {
            Some(p) => window::keep_inside(area, size, p),
            None => window::dock_position(area, size, self.settings.dock),
        };
        ui.window().with_winit_window(|w| w.set_outer_position(PhysicalPosition::new(x, y)));
    }

    fn apply_opacity(&self) {
        if let Some(ui) = self.ui.upgrade() {
            let faded = self.view_only && self.faded;
            let pass = self.view_only && self.pass_through;
            ui.window().with_winit_window(|w| {
                window::set_opacity(w, if faded { 55 } else { 100 }, pass);
                let _ = w.set_cursor_hittest(!pass);
            });
        }
    }

    // ── 화면 그리기 ───────────────────────────────────────────────────────

    /// 판이 바뀌었다: 칸을 다시 놓고 창 크기와 자리를 맞춘다.
    fn rebuild(&mut self) {
        let board = match self.page {
            Page::Keys => board::build(self.settings.board, &self.tools()),
            Page::Settings(p) => {
                let (first, items, count) = settings_page(p);
                let ids: Vec<usize> = (first..first + items.len()).collect();
                board::settings(&ids, count)
            }
            Page::About => {
                let mut b = board::settings(&[], 1);
                b.cells.retain(|c| matches!(c.action, Action::SettingsBack | Action::Tool(_)));
                b
            }
        };
        let now = self.now();
        // 설정 값만 바뀐 때처럼 칸이 그대로면 머묾 상태를 이어 간다.
        if board != self.board {
            self.board = board;
            self.pressed = None;
            self.pointer.replaced(now);
        }
        if self.page == Page::Keys && !self.board.cells.iter().any(|c| matches!(c.action, Action::Modifier(_))) {
            // 걸어 둔 Ctrl 을 풀 칸이 없는 판에서는 모든 글쇠가 단축키가 된다.
            self.release();
            self.mods = Modifiers::default();
        }
        self.pointer.config = self.settings.pointer();
        if self.keypad.repeat_timeout_ms > 0 {
            // 엔진이 새 글자로 보기 전에 다음 누름이 닿아야 글자가 바뀐다.
            let limit = u64::from(self.keypad.repeat_timeout_ms) * 2 / 3;
            self.pointer.config.cycle_again_ms = self.pointer.config.cycle_again_ms.min(limit);
        }
        self.pointer.config.dwell &= self.settings.switch == SwitchMode::Off;
        self.scanner = (self.settings.switch != SwitchMode::Off).then(|| {
            let auto = (self.settings.switch == SwitchMode::One).then_some(self.settings.scan_ms.into());
            Scanner::new(self.board.scan_tree(|_| true), auto, now)
        });
        let Some(ui) = self.ui.upgrade() else { return };
        let unit = self.unit();
        let height = unit * self.board.height;
        ui.set_board_height(height);
        ui.set_view_width(unit * self.board.width);
        ui.set_view_height(height + STATUS_HEIGHT);
        ui.set_about_open(self.page == Page::About);
        ui.set_labels(self.settings.labels as i32);
        let (contrast, text) = self.system;
        ui.set_text_scale((text * unim_num::u32_to_f32(self.settings.text_pct) / 100.0).clamp(0.8, 1.6));
        ui.set_high_contrast(
            self.settings.theme == Theme::HighContrast || (self.settings.theme == Theme::System && contrast),
        );
        match self.settings.theme {
            Theme::Light => ui.invoke_set_dark(false),
            Theme::Dark => ui.invoke_set_dark(true),
            Theme::System | Theme::HighContrast => {}
        }
        self.refresh();
        self.place();
        self.update_timer();
    }

    fn tools(&self) -> Vec<Tool> {
        let mut t = vec![Tool::Move, Tool::NextBoard, Tool::ViewOnly];
        if self.view_only {
            if self.layouts.uses_galma() {
                t.push(Tool::Turn);
            }
            t.extend([Tool::Fade, Tool::PassThrough]);
        }
        if self.settings.dwell && self.settings.switch == SwitchMode::Off {
            t.push(Tool::RestDwell);
        }
        t.extend([Tool::Settings, Tool::Hide]);
        t
    }

    /// 칸의 모습만 다시 계산해 바뀐 것만 넘긴다.
    fn refresh(&mut self) {
        let now = self.now();
        let unit = self.unit();
        let lit = self.scanner.as_ref().map(Scanner::highlighted).unwrap_or_default();
        let pressed = if self.settings.highlight {
            self.pointer.pressed_cell().or(self.pressed.filter(|(_, until)| now < *until).map(|(c, _)| c))
        } else {
            None
        };
        let views: Vec<CellView> = self
            .board
            .cells
            .iter()
            .enumerate()
            .map(|(i, c)| {
                let mut v = self.view_of(c, now);
                (v.x, v.y, v.w, v.h) = (c.x * unit, c.y * unit, c.w * unit, unit);
                v.pressed = pressed == Some(i);
                v.lit = lit.contains(&i);
                v
            })
            .collect();
        if self.model.row_count() == views.len() {
            for (i, v) in views.into_iter().enumerate() {
                if self.model.row_data(i).as_ref() != Some(&v) {
                    self.model.set_row_data(i, v);
                }
            }
        } else {
            self.model.set_vec(views);
        }
        let Some(ui) = self.ui.upgrade() else { return };
        ui.set_korean(self.korean);
        ui.set_shift(self.shift_shown());
        let (status, warn) = self.status(now);
        ui.set_status(status.into());
        ui.set_status_warn(warn);
        ui.set_flash(now < self.flash_until);
        self.refresh_ring(&ui, now, unit);
    }

    /// 머묾 고리. 움직임 줄이기를 켜면 네 단계로만 바뀐다.
    fn refresh_ring(&self, ui: &OskWindow, now: Ms, unit: f32) {
        let ring = self.pointer.dwell_progress(now).and_then(|(i, f)| Some((self.board.cells.get(i)?, f)));
        let Some((cell, mut done)) = ring.filter(|(_, f)| *f > 0.0) else {
            ui.set_ring_visible(false);
            return;
        };
        if self.settings.reduce_motion {
            done = (done * 4.0).floor() / 4.0;
        }
        let angle = done.min(0.999) * std::f32::consts::TAU;
        let (x, y) = (50.0 + 44.0 * angle.sin(), 50.0 - 44.0 * angle.cos());
        let large = i32::from(done > 0.5);
        ui.set_ring_path(format!("M 50 6 A 44 44 0 {large} 1 {x:.1} {y:.1}").into());
        ui.set_ring_size(unit * 0.86);
        ui.set_ring_x((cell.x + cell.w / 2.0) * unit);
        ui.set_ring_y((cell.y + 0.5) * unit);
        ui.set_ring_visible(done > 0.0);
    }

    fn shift_shown(&self) -> bool {
        self.view_shift || self.mods.get(Modifier::Shift) != Latch::Off
    }

    fn view_of(&self, c: &Cell, now: Ms) -> CellView {
        let word = |k: &str| -> String { t!(k).into_owned() };
        let mut v = CellView::default();
        if let Some(ascii) = c.ascii {
            let f = self.layouts.face(ascii, if self.view_only { self.turn } else { Turn::Cho });
            v.name = a11y_name(&f, self.korean).into();
            v.ko_upper_role = f.ko_upper_role;
            v.ko_lower_role = f.ko_lower_role;
            v.en_upper = f.en_upper.into();
            v.en_lower = f.en_lower.into();
            v.ko_upper = f.ko_upper.into();
            v.ko_lower = f.ko_lower.into();
            return v;
        }
        if let Action::Pad(row, col) = c.action {
            let digit = board::pad_digit(board::pad_code(row, col, self.keypad.by_digit));
            v.kind = 5;
            // 영문 상태에서는 숫자가 그대로 들어간다.
            if let Some(label) = self.keypad.label(row, col).filter(|_| self.korean || self.view_only) {
                v.name = pad_a11y_name(&label, digit).into();
                v.text = label.into();
                v.badge = digit.into();
            } else {
                (v.name, v.text) = (digit.into(), digit.into());
            }
            return v;
        }
        v.kind = if matches!(c.action, Action::Key(_) | Action::Modifier(_) | Action::PadNext) { 1 } else { 2 };
        let mut text = c.name.strip_prefix('@').map_or_else(|| c.name.to_string(), word);
        let mut badge = String::new();
        let on = |b: bool| if b { word("on") } else { String::new() };
        match c.action {
            Action::Modifier(m) => {
                let latch = if self.view_only && m == Modifier::Shift && self.view_shift {
                    Latch::Locked
                } else {
                    self.mods.get(m)
                };
                v.active = latch != Latch::Off;
                badge = match latch {
                    Latch::Off => String::new(),
                    Latch::Once => word("latch_once"),
                    Latch::Locked => word("latch_locked"),
                };
            }
            Action::Key(122) => badge = word(if self.korean { "mode_ko" } else { "mode_en" }),
            Action::PadNext if self.keypad.on() && self.korean => text = word("pad_next"),
            Action::PadNext => text = board::pad_digit(board::PAD_NEXT).to_string(),
            Action::PadLayout => badge = self.keypad.name().unwrap_or_else(|| word("off")),
            Action::HoldModifiers => {
                v.active = self.mods.holding();
                badge = match self.mods.hold_warning(now) {
                    Some(s) => t!("hold_left", s = s).into_owned(),
                    None => on(v.active),
                };
            }
            Action::SwitchWindow => v.active = self.mods.switching(),
            Action::Tool(tool) => {
                v.active = match tool {
                    Tool::ViewOnly => self.view_only,
                    Tool::Fade => self.faded,
                    Tool::PassThrough => self.pass_through,
                    Tool::RestDwell => self.resting,
                    _ => false,
                };
                badge = on(v.active);
                match tool {
                    Tool::Turn => badge = word(self.turn.key()),
                    Tool::NextBoard => badge = self.shown(Item::Board),
                    _ => {}
                }
            }
            Action::Label(i) => {
                v.kind = 3;
                text = item(i).map(|i| word(i.key())).unwrap_or_default();
            }
            Action::Value(i) => {
                v.kind = 4;
                text = item(i).map(|i| self.shown(i)).unwrap_or_default();
            }
            Action::Step(i, dir) => {
                let name = item(i).map(|i| word(i.key())).unwrap_or_default();
                let key = if dir > 0 { "a11y_next" } else { "a11y_prev" };
                v.name = t!(key, name = name).into_owned().into();
            }
            _ => {}
        }
        if v.name.is_empty() {
            let spoken = match c.action {
                Action::Key(code) => key_name(code).map_or_else(|| text.clone(), word),
                _ => text.clone(),
            };
            v.name = if badge.is_empty() { spoken } else { format!("{spoken}, {badge}") }.into();
        }
        v.text = text.into();
        v.badge = badge.into();
        v
    }

    fn shown(&self, item: Item) -> String {
        match self.settings.shown(item) {
            Shown::Word(k) => t!(&k).into_owned(),
            Shown::Percent(p) => format!("{p}%"),
            Shown::Seconds(0) => t!("off").into_owned(),
            Shown::Seconds(ms) => {
                let s = format!("{:.2}", unim_num::u32_to_f32(ms) / 1000.0);
                t!("seconds", s = s.trim_end_matches('0').trim_end_matches('.')).into_owned()
            }
        }
    }

    fn status(&self, now: Ms) -> (String, bool) {
        if let Some(s) = self.mods.hold_warning(now) {
            return (t!("status_hold", s = s).into_owned(), true);
        }
        if let Some((text, _)) = self.notice.as_ref().filter(|(_, until)| now < *until) {
            return (text.clone(), true);
        }
        if let Page::Settings(p) = self.page {
            let hint = if p == 3 { t!("status_switch_hint") } else { t!("status_settings") };
            return (format!("{}/{} · {hint}", p + 1, pages().len()), false);
        }
        if self.view_only {
            let why = match self.injector.route {
                Route::Unavailable(k) => t!(k).into_owned(),
                Route::Ready => self.layouts.korean_name().to_string(),
            };
            return (format!("{} · {why}", t!("status_view_only")), true);
        }
        let mode = if self.korean { t!("mode_ko") } else { t!("mode_en") };
        if self.settings.board == BoardKind::Keypad {
            return match self.keypad.name() {
                Some(name) => (format!("{mode} · {name}"), false),
                None => (t!("status_pad_off").into_owned(), true),
            };
        }
        (format!("{mode} · {}", self.layouts.korean_name()), false)
    }

    fn say(&mut self, key: &str) {
        self.notice = Some((t!(key).into_owned(), self.now() + NOTICE_MS));
    }

    // ── 누름 ──────────────────────────────────────────────────────────────

    fn target(&self, x: f32, y: f32) -> Option<Target> {
        let unit = self.unit();
        let cell = self.board.hit(x / unit, y / unit)?;
        let c = &self.board.cells[cell];
        let rest = c.action == Action::Tool(Tool::RestDwell);
        let switches = matches!(c.action, Action::Key(code) if self.switch_codes.contains(&code));
        Some(Target {
            cell,
            repeats: c.repeats() && !switches && !self.view_only,
            on_release: c.action == Action::Tool(Tool::Move),
            dwell: match c.action {
                _ if self.resting && !rest => Dwell::Never,
                Action::Pad(row, col) if self.korean && self.keypad.cycles(row, col) => Dwell::Cycles,
                _ => Dwell::Fires,
            },
        })
    }

    fn pointer_event(&mut self, kind: i32, button: i32, x: f32, y: f32) {
        let now = self.now();
        let target = self.target(x, y);
        // 스위치 주사 중에는 창 어디를 눌러도 스위치다. 단추 둘짜리 장치는 둘째 단추로 고른다.
        if self.scanner.is_some() {
            if kind == 0 {
                self.on_switch(u8::from(button != 0));
            }
            return;
        }
        let fired = match kind {
            0 if button == 0 => {
                if target.is_some_and(|t| self.board.cells[t.cell].action == Action::Tool(Tool::Move)) {
                    self.drag = Some(Drag { from: (x, y), moved: false });
                }
                self.pointer.pressed(target, now)
            }
            1 if button == 0 => {
                if self.drag.take().is_some_and(|d| d.moved) {
                    self.save();
                    // 배율이나 크기가 다른 모니터로 갔을 수 있다.
                    self.rebuild();
                    None
                } else {
                    self.pointer.released(target, now)
                }
            }
            2 => {
                self.drag = None;
                self.pointer.cancelled();
                None
            }
            3 => {
                if !self.drag_to(x, y) {
                    self.pointer.moved(target, (x, y), now);
                }
                None
            }
            4 => {
                self.pointer.left();
                None
            }
            _ => None,
        };
        if let Some(cell) = fired {
            self.fire(cell);
        } else {
            self.refresh();
            self.update_timer();
        }
    }

    /// 「옮기기」 칸을 끌고 있으면 창을 옮긴다.
    fn drag_to(&mut self, x: f32, y: f32) -> bool {
        let Some(drag) = &mut self.drag else {
            return false;
        };
        let (dx, dy) = (x - drag.from.0, y - drag.from.1);
        if !drag.moved && dx.hypot(dy) < DRAG_START {
            return false;
        }
        drag.moved = true;
        self.pointer.cancelled();
        let scale = self.scale();
        let Some(ui) = self.ui.upgrade() else {
            return true;
        };
        let step = |v: f32| unim_num::f32_to_i32((v * scale).round());
        let area = self.area;
        let moved = ui.window().with_winit_window(|w| {
            let at = w.outer_position().ok()?;
            // 포인터가 다른 모니터로 넘어갔으면 그 모니터 안에 놓는다.
            let pointer = (at.x + step(x), at.y + step(y));
            let area = area.filter(|a| a.contains(pointer)).or_else(|| window::work_area(w, Some(pointer)));
            Some(((at.x + step(dx), at.y + step(dy)), area))
        });
        if let Some((at, area)) = moved.flatten() {
            self.area = area;
            self.settings.position = Some(at);
            self.place();
        }
        true
    }

    fn on_switch(&mut self, which: u8) {
        let now = self.now();
        let debounce: Ms = self.settings.debounce_ms.into();
        let last = &mut self.last_switch[usize::from(which != 0)];
        let shaking = last.replace(now).is_some_and(|at| now < at + debounce);
        if shaking {
            return;
        }
        let Some(s) = &mut self.scanner else { return };
        let cell = if self.settings.switch == SwitchMode::Two && which == 0 {
            s.next(now);
            None
        } else {
            s.select(now)
        };
        if let Some(cell) = cell {
            self.fire(cell);
        } else {
            self.refresh();
            self.update_timer();
        }
    }

    fn fire(&mut self, index: usize) {
        let Some(cell) = self.board.cells.get(index).copied() else {
            return;
        };
        let now = self.now();
        self.pressed = Some((index, now + FLASH_MS));
        // 누름 말고 다른 일을 하는 칸은 창 바꾸기를 끝낸다.
        if !matches!(cell.action, Action::Key(_) | Action::Pad(..) | Action::PadNext | Action::SwitchWindow | Action::HoldModifiers) {
            let burst = self.mods.end_switching();
            self.injector.send(burst);
        }
        let mut layout_changed = false;
        match cell.action {
            Action::Key(_) | Action::Pad(..) | Action::PadNext | Action::HoldModifiers | Action::SwitchWindow
                if self.view_only => {}
            Action::Key(code) => {
                let code = match code {
                    122 => self.toggle_code,
                    123 => self.hanja_code,
                    c => c,
                };
                let burst = self.mods.tap(code);
                if self.settings.switch_key.evdev() == Some(code) && self.switch_key.take().is_some() {
                    // 우리가 보낸 글쇠를 우리가 가로채지 않게 잠시 풀어 둔다.
                    self.regrab_switch_key_soon();
                }
                self.send(burst);
            }
            Action::Pad(row, col) => self.send_numpad(board::pad_code(row, col, self.keypad.by_digit)),
            Action::PadNext => self.send_numpad(board::PAD_NEXT),
            Action::PadLayout => self.next_keypad(),
            Action::Modifier(Modifier::Shift) if self.view_only => self.view_shift = !self.view_shift,
            Action::Modifier(_) if self.view_only => {}
            Action::Modifier(m) => self.mods.press(m),
            Action::HoldModifiers => {
                if !self.mods.any() && !self.mods.holding() {
                    self.say("notice_hold");
                }
                let burst = self.mods.toggle_hold(now);
                self.send(burst);
            }
            Action::SwitchWindow => {
                let burst = self.mods.switch_window(now);
                self.send(burst);
            }
            Action::Tool(t) => layout_changed = self.tool(t),
            Action::Step(i, dir) => {
                if let Some(item) = item(i) {
                    self.change(item, dir);
                }
                layout_changed = true;
            }
            Action::SettingsPage(dir) => {
                if let Page::Settings(p) = self.page {
                    let n = pages().len();
                    self.page = Page::Settings(if dir > 0 { (p + 1) % n } else { (p + n - 1) % n });
                }
                layout_changed = true;
            }
            Action::SettingsBack => {
                self.page = if self.page == Page::About { Page::Settings(0) } else { Page::Keys };
                layout_changed = true;
            }
            Action::About => {
                self.page = Page::About;
                layout_changed = true;
            }
            Action::OpenUnimSettings => session::open_unim_settings(),
            Action::Reset => {
                let autostart = self.settings.autostart;
                self.settings = Settings { autostart, ..Settings::default() };
                self.save();
                self.apply_inputs();
                self.apply_switch_key();
                self.say("notice_reset");
                self.apply_autostart();
                layout_changed = true;
            }
            Action::Label(_) | Action::Value(_) => {}
        }
        self.feedback(now);
        if layout_changed && self.visible {
            self.rebuild();
        } else {
            self.refresh();
            self.update_timer();
        }
    }

    fn send(&mut self, burst: KeyBurst) {
        self.warn_if_elevated();
        self.injector.send(burst);
    }

    fn send_numpad(&mut self, code: u16) {
        self.warn_if_elevated();
        let burst = self.mods.tap(code);
        self.injector.send_numpad(burst);
    }

    #[cfg_attr(not(windows), allow(clippy::unused_self, clippy::needless_pass_by_ref_mut))]
    fn warn_if_elevated(&mut self) {
        #[cfg(windows)]
        if crate::inject::foreground_is_elevated() {
            self.say("notice_elevated");
        }
    }

    /// 키패드 자판을 다음 것으로 바꾼다. UNIM 설정이라 실제 숫자패드에도 똑같이 적용된다.
    fn next_keypad(&mut self) {
        let name = self.keypad.next();
        if !session::set_keypad_layout(&name) {
            self.say("notice_save_failed");
            return;
        }
        self.read_engine_config();
        if self.keypad.on() {
            self.say("notice_pad");
        }
    }

    /// 눌러 둔 조합 글쇠를 모두 뗀다.
    fn release(&mut self) {
        let burst = self.mods.release();
        self.injector.send(burst);
    }

    fn feedback(&mut self, now: Ms) {
        if matches!(self.settings.feedback, Feedback::Sound | Feedback::Both) {
            session::play_click(crate::click::wav());
        }
        if matches!(self.settings.feedback, Feedback::Flash | Feedback::Both) {
            self.flash_until = now + FLASH_MS;
        }
    }

    /// 도구 단추. 판을 다시 그려야 하면 참.
    fn tool(&mut self, tool: Tool) -> bool {
        match tool {
            Tool::Move => {
                self.settings.next_dock(1);
                self.save();
            }
            Tool::NextBoard => self.change(Item::Board, 1),
            Tool::ViewOnly => {
                if self.injector.route == Route::Ready {
                    self.release();
                    self.mods = Modifiers::default();
                    self.view_only = !self.view_only;
                    self.view_shift = false;
                    self.turn = Turn::default();
                    self.faded = false;
                    self.pass_through = false;
                    self.apply_opacity();
                }
            }
            Tool::Turn => self.turn = self.turn.next(),
            Tool::Fade => {
                self.faded = !self.faded;
                self.apply_opacity();
            }
            Tool::PassThrough => {
                self.pass_through = true;
                self.say("notice_pass");
                self.apply_opacity();
            }
            Tool::RestDwell => {
                self.resting = !self.resting;
                return false;
            }
            Tool::Settings => self.page = Page::Settings(0),
            Tool::Hide => {
                self.hide();
                return false;
            }
        }
        true
    }

    // ── 설정 ──────────────────────────────────────────────────────────────

    fn change(&mut self, item: Item, dir: i32) {
        self.settings.step(item, dir);
        self.save();
        match item {
            Item::Gamepad => self.apply_inputs(),
            Item::Switch | Item::SwitchKey => {
                self.apply_switch_key();
                if self.switch_key.is_some() {
                    self.say("notice_switch_key");
                }
            }
            Item::Autostart | Item::AutoShow => self.apply_autostart(),
            Item::Theme if self.settings.theme == Theme::System => self.say("notice_theme"),
            _ => {}
        }
    }

    fn apply_autostart(&mut self) {
        if let Err(e) = session::set_autostart(self.settings.autostart, self.settings.auto_show) {
            eprintln!("[unim-osk] 자동 시작 설정 실패: {e}");
            self.say("notice_save_failed");
        }
    }

    fn save(&mut self) {
        if let Err(e) = self.settings.save() {
            eprintln!("[unim-osk] 설정 저장 실패: {e}");
            self.say("notice_save_failed");
        }
    }

    fn apply_inputs(&mut self) {
        self.gamepad = self.settings.gamepad.then(|| Gamepad::start(|which| session::post(Event::Switch(which))));
    }

    fn apply_switch_key(&mut self) {
        // 옛 등록을 먼저 푼다.
        self.switch_key = None;
        // 쓰지 않을 때 쥐고 있으면 다른 앱이 그 글쇠를 잃는다. 잠금 화면에서는 암호를 못 친다.
        if self.settings.switch == SwitchMode::Off || self.locked || !self.visible {
            return;
        }
        let key = self.settings.switch_key;
        let Some(ui) = self.ui.upgrade() else { return };
        self.switch_key =
            ui.window().with_winit_window(|w| SwitchKeyGrab::new(w, key, || session::post(Event::Switch(0)))).flatten();
    }

    fn regrab_switch_key_soon(&self) {
        let me = self.me.clone();
        Timer::single_shot(Duration::from_millis(150), move || {
            if let Some(app) = me.upgrade() {
                app.borrow_mut().apply_switch_key();
            }
        });
    }

    /// 엔진 설정에서 한/영·한자 칸이 보낼 글쇠와 키패드 자판을 읽는다.
    fn read_engine_config(&mut self) {
        let config = Config::load_from_default_path();
        let engine = &config.engine;
        self.toggle_code = code_for(&engine.toggle_keys, 122);
        self.hanja_code = code_for(&engine.hanja_keys, 123);
        self.keypad = Keypad::load(&config);
        self.switch_codes = [codes(&engine.toggle_keys), codes(&engine.hanja_keys)].concat();
    }

    // ── 사건과 시간 ───────────────────────────────────────────────────────

    fn on_event(&mut self, event: Event) {
        match event {
            Event::Command(c) => {
                self.auto_shown = false;
                match (c, self.visible) {
                    // 누름이 통과하는 동안에는 단추를 누를 수 없다. 다시 부르면 되돌린다.
                    (Command::Show | Command::Toggle, true) if self.pass_through => {
                        self.pass_through = false;
                        self.apply_opacity();
                    }
                    (Command::Show, _) | (Command::Toggle, false) => self.show(),
                    (Command::Hide | Command::Toggle, true) => self.hide(),
                    (Command::Hide, false) => {}
                }
            }
            Event::Mode(korean) => self.korean = korean,
            Event::ConfigChanged => {
                self.layouts = Layouts::load();
                self.read_engine_config();
            }
            Event::Target(ready) if self.settings.auto_show => {
                if ready {
                    if !self.visible {
                        self.auto_shown = true;
                        self.show();
                    }
                    self.hide_at = None;
                } else if self.visible && self.auto_shown {
                    self.hide_at = Some(self.now() + AUTO_HIDE_MS);
                }
            }
            Event::Target(_) => {}
            Event::Lock => {
                self.clear_input();
                self.locked = true;
                self.switch_key = None;
            }
            Event::Unlock => {
                self.locked = false;
                self.apply_switch_key();
            }
            Event::Switch(which) => {
                if self.visible {
                    self.on_switch(which);
                }
            }
            Event::SendFailed => {
                // 길이 끊겼다. 눌러도 들어가지 않으니 배열 보기로 바꾼다.
                self.clear_input();
                self.injector.route = Route::Unavailable("notice_send_failed");
                self.view_only = true;
                if self.visible {
                    self.rebuild();
                }
            }
            Event::Quit => {
                self.release();
                let _ = slint::quit_event_loop();
                return;
            }
        }
        if self.visible {
            self.refresh();
        }
        self.update_timer();
    }

    fn tick(&mut self) {
        let now = self.now();
        let burst = self.mods.tick(now);
        self.injector.send(burst);
        if self.pressed.is_some_and(|(_, until)| now >= until) {
            self.pressed = None;
        }
        if self.notice.as_ref().is_some_and(|(_, until)| now >= *until) {
            self.notice = None;
        }
        if self.hide_at.is_some_and(|at| now >= at) {
            self.hide();
            return;
        }
        if let Some(cell) = self.pointer.tick(now) {
            self.fire(cell);
            return;
        }
        if let Some(s) = &mut self.scanner {
            s.tick(now);
        }
        self.refresh();
        self.update_timer();
    }

    /// 기다리는 일이 있을 때만 시계를 돌린다.
    fn update_timer(&self) {
        let now = self.now();
        let needed = self.pointer.needs_tick()
            || self.mods.needs_tick()
            || self.scanner.as_ref().is_some_and(Scanner::needs_tick)
            || self.pressed.is_some()
            || self.notice.is_some()
            || self.hide_at.is_some()
            || now < self.flash_until;
        if !needed || !(self.visible || self.mods.needs_tick()) {
            self.timer.stop();
        } else if !self.timer.running() {
            let me = self.me.clone();
            self.timer.start(TimerMode::Repeated, TICK, move || {
                if let Some(app) = me.upgrade() {
                    app.borrow_mut().tick();
                }
            });
        }
    }
}

/// 전환키 목록에서 글쇠 하나로 보낼 수 있는 첫 이름의 evdev 번호.
fn code_for(names: &[String], fallback: u16) -> u16 {
    let all = codes(names);
    if all.contains(&fallback) { fallback } else { all.first().copied().unwrap_or(fallback) }
}

fn codes(names: &[String]) -> Vec<u16> {
    let code = |name: &String| {
        let key = InputEngine::parse_switch_key(name)?;
        (1..=255_u16).find(|c| KeyCode::from_evdev_keycode(*c) == key)
    };
    names.iter().filter_map(code).collect()
}

/// 전체 항목 번호.
fn item(i: usize) -> Option<Item> {
    pages().concat().get(i).copied()
}

/// 설정 쪽의 (첫 항목 번호, 항목들, 전체 쪽 수).
fn settings_page(p: usize) -> (usize, Vec<Item>, usize) {
    let all = pages();
    let count = all.len();
    let p = p.min(count - 1);
    let first = all[..p].iter().map(Vec::len).sum();
    debug_assert!(all[p].len() <= SETTINGS_ROWS);
    (first, all[p].clone(), count)
}

/// 기호로 적은 글쇠의 읽는 이름.
fn key_name(code: u16) -> Option<&'static str> {
    Some(match code {
        14 => "key_backspace",
        57 => "key_space",
        28 | 96 => "key_enter",
        103 => "key_up",
        105 => "key_left",
        106 => "key_right",
        108 => "key_down",
        _ => return None,
    })
}

/// 화면 글꼴 이름을 넘긴다.
pub fn set_font(ui: &OskWindow) {
    let korean = unim_keymap_common::fonts::korean_font_family();
    ui.set_latin_font(unim_keymap_common::fonts::latin_font_family(&korean).into());
    ui.set_ui_font(korean.into());
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn switch_cells_follow_the_configured_keys() {
        let names = |v: &[&str]| v.iter().map(ToString::to_string).collect::<Vec<_>>();
        assert_eq!(code_for(&names(&["Korean", "RightAlt"]), 122), 122);
        assert_eq!(code_for(&names(&["RightAlt"]), 122), 100);
        assert_eq!(code_for(&names(&["NoSuchKey"]), 122), 122);
    }

    /// 화면에 나올 수 있는 모든 말이 두 언어에 다 있다.
    #[test]
    fn every_word_is_translated() {
        let mut keys: Vec<String> = ["on", "off", "seconds", "mode_ko", "mode_en"].map(String::from).to_vec();
        for i in pages().concat() {
            keys.push(i.key().to_string());
            let mut s = Settings::default();
            for _ in 0..5 {
                if let Shown::Word(k) = s.shown(i) {
                    keys.push(k);
                }
                s.step(i, 1);
            }
        }
        let boards = board::BOARDS.map(|k| {
            board::build(
                k,
                &[
                    Tool::Move,
                    Tool::NextBoard,
                    Tool::ViewOnly,
                    Tool::Turn,
                    Tool::Fade,
                    Tool::PassThrough,
                    Tool::RestDwell,
                    Tool::Settings,
                    Tool::Hide,
                ],
            )
        });
        for c in boards.iter().flat_map(|b| &b.cells).chain(&board::settings(&[0], 2).cells) {
            keys.extend(c.name.strip_prefix('@').map(String::from));
        }
        for lang in ["ko", "en"] {
            for k in &keys {
                let text = t!(k.as_str(), locale = lang);
                assert!(!text.is_empty() && !text.ends_with(k.as_str()), "{lang}: {k}");
            }
        }
    }
}
