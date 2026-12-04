//! 음성 막대의 톱니 창 — 마이크 고르기·마이크 볼륨·지금 소리 크기·신호음·연산 장치.
//!
//! 막대와 똑같이 **포커스를 안 뺏는 별도 창**이다(X11 override-redirect·focusable(false),
//! layer-shell `KeyboardMode::None`). `Popover` 는 GTK4 에서 grab·포커스를 가질 수 있어 쓰지 않는다.
//! 위젯은 전부 포커스를 받지 않게 하고(`no_focus`) 마우스로만 다룬다.
//!
//! 닫기: 톱니 버튼을 다시 누르면 닫히고, 입력 없이 8초가 지나면(듣는 중이 아닐 때) 막대가 닫는다.
//! 바깥 클릭 감시는 하지 않는다(X11 override-redirect 창에서는 구현이 어렵다).
//!
//! 설정 쓰기는 모두 데몬 `SetConfig`(`VoiceCmd::SetConfig`)로 한다. 마이크 볼륨은 시스템 입력 장치 음량을
//! `pactl` 로 직접 바꾸는데, 느릴 수 있어 전부 작업 스레드(`run_async`)에서 하고 결과는 `VoiceEvent` 로 돌려받는다.

use std::cell::RefCell;
use std::rc::Rc;
use std::sync::mpsc::Sender;
use std::time::{Duration, Instant};

use gtk4::glib;
use gtk4::prelude::*;
use rust_i18n::t;
use tokio::sync::mpsc::UnboundedSender;
use unim_gui_common::audio_devices::{self, AudioSource};
use unim_gui_common::voice_devices::{self, GpuProbe};

use super::voice::{move_window, no_focus, prepare_surface, window_size, Mons, VoiceEvent};
use super::voice_logic::{self as logic, Rect};
use crate::backend::x11::DisplayServer;
use crate::voice_listener::VoiceCmd;

const MENU_WIDTH: i32 = 340;
const ROW_H: i32 = 48;
const GAP: i32 = 8;
/// 볼륨 슬라이더를 놓고 이만큼 기다렸다가 시스템 음량에 쓴다(끄는 동안 pactl 을 두들기지 않게).
const VOLUME_DEBOUNCE: Duration = Duration::from_millis(250);

struct MenuState {
    open: bool,
    /// 고른 마이크(빈 문자열 = 시스템 기본)
    mic: String,
    sources: Vec<AudioSource>,
    backend: String,
    /// GPU 조사 결과 — None 이면 아직 모른다(막지 않는다)
    gpu_blocked: bool,
    gpu_probed: bool,
    last_touch: Instant,
    /// 코드가 위젯 값을 바꾸는 중 — 시그널이 SetConfig 를 되부르지 않게
    updating: bool,
    volume_gen: u64,
    /// 마지막으로 붙은 막대 사각형 — 내용이 늘면 이걸 기준으로 다시 놓는다
    bar: Option<Rect>,
}

struct MenuInner {
    window: gtk4::Window,
    display_server: DisplayServer,
    usable: bool,
    mic_list: gtk4::Box,
    mic_rows: RefCell<Vec<(String, gtk4::CheckButton)>>,
    /// 마이크 라디오 묶음의 기준 버튼 — 줄이 하나여도 둥글게 보이도록 살려 둔다
    mic_anchor: RefCell<Option<gtk4::CheckButton>>,
    vol: gtk4::Scale,
    vol_text: gtk4::Label,
    level: gtk4::LevelBar,
    beep: gtk4::Switch,
    backend_rows: Vec<(&'static str, gtk4::CheckButton)>,
    st: RefCell<MenuState>,
    ev_tx: Sender<VoiceEvent>,
    cmd_tx: UnboundedSender<VoiceCmd>,
}

#[derive(Clone)]
pub struct VoiceMenu {
    inner: Rc<MenuInner>,
}

fn caption(text: &str) -> gtk4::Label {
    let l = gtk4::Label::new(Some(text));
    l.add_css_class("unim-voice-menu-caption");
    l.set_xalign(0.0);
    l
}

fn radio_row(text: &str, group: Option<&gtk4::CheckButton>) -> gtk4::CheckButton {
    let b = gtk4::CheckButton::with_label(text);
    b.set_size_request(-1, ROW_H);
    // 긴 장치 이름은 말줄임으로 — 창 너비가 늘어나 자리를 벗어나지 않게.
    if let Some(l) = b.last_child().and_downcast::<gtk4::Label>() {
        l.set_xalign(0.0);
        l.set_hexpand(true);
        l.set_ellipsize(gtk4::pango::EllipsizeMode::End);
        l.set_width_chars(1);
        l.set_max_width_chars(30);
    }
    if let Some(g) = group {
        b.set_group(Some(g));
    }
    no_focus(&b);
    b
}

impl VoiceMenu {
    pub fn new(
        app: &libadwaita::Application,
        display_server: DisplayServer,
        bar_usable: bool,
        ev_tx: Sender<VoiceEvent>,
        cmd_tx: UnboundedSender<VoiceCmd>,
    ) -> Self {
        let window = gtk4::Window::builder()
            .application(app)
            .decorated(false)
            .resizable(false)
            .focusable(false)
            .can_focus(false)
            .build();
        window.add_css_class("unim-voice-menu-window");
        window.set_title(Some("unim-voice-menu"));
        let usable = bar_usable && prepare_surface(&window, display_server);

        let root = gtk4::Box::new(gtk4::Orientation::Vertical, 0);
        root.add_css_class("unim-voice-menu");
        root.set_size_request(MENU_WIDTH, -1);
        no_focus(&root);

        // ① 마이크
        root.append(&caption(&t!("voice_menu_mic")));
        let mic_list = gtk4::Box::new(gtk4::Orientation::Vertical, 0);
        root.append(&mic_list);

        // ② 마이크 볼륨 — 슬라이더(+/- 스핀 금지)
        root.append(&caption(&t!("voice_menu_volume")));
        let vol = gtk4::Scale::with_range(gtk4::Orientation::Horizontal, 0.0, 100.0, 1.0);
        vol.set_draw_value(false);
        vol.set_hexpand(true);
        vol.set_size_request(-1, ROW_H);
        for v in [0.0, 25.0, 50.0, 75.0, 100.0] {
            vol.add_mark(v, gtk4::PositionType::Bottom, Some(&format!("{}", v as i32)));
        }
        no_focus(&vol);
        let vol_text = gtk4::Label::new(Some("–"));
        vol_text.set_width_chars(5);
        vol_text.set_xalign(1.0);
        vol_text.add_css_class("unim-voice-menu-row");
        let vol_row = gtk4::Box::new(gtk4::Orientation::Horizontal, GAP);
        vol_row.append(&vol);
        vol_row.append(&vol_text);
        root.append(&vol_row);

        // 지금 소리 크기
        root.append(&caption(&t!("voice_menu_level")));
        let level = gtk4::LevelBar::for_interval(0.0, 1.0);
        level.set_value(0.0);
        level.set_valign(gtk4::Align::Center);
        level.set_size_request(-1, 24);
        let level_row = gtk4::Box::new(gtk4::Orientation::Vertical, 0);
        level_row.set_size_request(-1, ROW_H);
        level_row.set_valign(gtk4::Align::Center);
        level_row.append(&level);
        root.append(&level_row);

        // ③ 신호음
        let beep_label = gtk4::Label::new(Some(&t!("voice_menu_beep")));
        beep_label.set_xalign(0.0);
        beep_label.set_hexpand(true);
        beep_label.add_css_class("unim-voice-menu-row");
        let beep = gtk4::Switch::new();
        beep.set_valign(gtk4::Align::Center);
        no_focus(&beep);
        let beep_row = gtk4::Box::new(gtk4::Orientation::Horizontal, GAP);
        beep_row.set_size_request(-1, ROW_H);
        beep_row.set_margin_top(8);
        beep_row.append(&beep_label);
        beep_row.append(&beep);
        root.append(&beep_row);

        // ④ 연산 장치
        root.append(&caption(&t!("voice_menu_backend")));
        let mut backend_rows: Vec<(&'static str, gtk4::CheckButton)> = Vec::new();
        for (value, label) in [
            ("auto", t!("voice_backend_auto").to_string()),
            ("gpu", t!("voice_backend_gpu").to_string()),
            ("cpu", t!("voice_backend_cpu").to_string()),
        ] {
            let b = radio_row(&label, backend_rows.first().map(|(_, f)| f));
            root.append(&b);
            backend_rows.push((value, b));
        }
        window.set_child(Some(&root));

        let inner = Rc::new(MenuInner {
            window,
            display_server,
            usable,
            mic_list,
            mic_rows: RefCell::new(Vec::new()),
            mic_anchor: RefCell::new(None),
            vol,
            vol_text,
            level,
            beep,
            backend_rows,
            st: RefCell::new(MenuState {
                open: false,
                mic: String::new(),
                sources: Vec::new(),
                backend: "auto".into(),
                gpu_blocked: false,
                gpu_probed: false,
                last_touch: Instant::now(),
                updating: false,
                volume_gen: 0,
                bar: None,
            }),
            ev_tx,
            cmd_tx,
        });
        let menu = Self { inner };
        menu.rebuild_mic_rows();
        menu.connect_widgets();
        menu.apply_backend();
        menu
    }

    fn connect_widgets(&self) {
        let inner = &self.inner;

        // 창 안에서 마우스를 움직이거나 누르면 "입력 있음" — 자동으로 닫히지 않게.
        let motion = gtk4::EventControllerMotion::new();
        let w = Rc::downgrade(inner);
        motion.connect_motion(move |_, _, _| {
            if let Some(i) = w.upgrade() {
                i.st.borrow_mut().last_touch = Instant::now();
            }
        });
        inner.window.add_controller(motion);
        let click = gtk4::GestureClick::new();
        click.set_propagation_phase(gtk4::PropagationPhase::Capture);
        let w = Rc::downgrade(inner);
        click.connect_pressed(move |_, _, _, _| {
            if let Some(i) = w.upgrade() {
                i.st.borrow_mut().last_touch = Instant::now();
            }
        });
        inner.window.add_controller(click);

        // 볼륨 — 끄는 동안은 라벨만, 놓고 250ms 뒤에 시스템 음량에 쓴다.
        let w = Rc::downgrade(inner);
        inner.vol.connect_value_changed(move |s| {
            let Some(i) = w.upgrade() else { return };
            let pct = s.value().round().clamp(0.0, 100.0) as u32;
            i.vol_text.set_text(&format!("{pct}%"));
            if i.st.borrow().updating {
                return;
            }
            let generation = {
                let mut st = i.st.borrow_mut();
                st.last_touch = Instant::now();
                st.volume_gen += 1;
                st.volume_gen
            };
            let w2 = Rc::downgrade(&i);
            glib::timeout_add_local_once(VOLUME_DEBOUNCE, move || {
                let Some(i) = w2.upgrade() else { return };
                let name = {
                    let st = i.st.borrow();
                    if st.volume_gen != generation {
                        return;
                    }
                    st.mic.clone()
                };
                // pactl 은 느릴 수 있다 — UI 스레드 밖에서.
                audio_devices::run_async(move || audio_devices::set_volume(&name, pct), |_| {});
            });
        });

        // 신호음
        let w = Rc::downgrade(inner);
        inner.beep.connect_active_notify(move |s| {
            let Some(i) = w.upgrade() else { return };
            if i.st.borrow().updating {
                return;
            }
            let _ = i.cmd_tx.send(VoiceCmd::SetConfig("voice_beep".into(), s.is_active().to_string()));
        });

        // 연산 장치
        for (value, btn) in &inner.backend_rows {
            let w = Rc::downgrade(inner);
            let value = *value;
            btn.connect_toggled(move |b| {
                let Some(i) = w.upgrade() else { return };
                if !b.is_active() || i.st.borrow().updating {
                    return;
                }
                i.st.borrow_mut().backend = value.to_string();
                let _ = i.cmd_tx.send(VoiceCmd::SetConfig("voice_backend".into(), value.into()));
            });
        }
    }

    /// 마이크 라디오 줄을 지금 목록·선택대로 다시 만든다.
    fn rebuild_mic_rows(&self) {
        let inner = &self.inner;
        let (choices, idx) = {
            let st = inner.st.borrow();
            logic::mic_choices(&st.sources, &st.mic, &t!("voice_mic_default"))
        };
        inner.st.borrow_mut().updating = true;
        while let Some(c) = inner.mic_list.first_child() {
            inner.mic_list.remove(&c);
        }
        let mut rows: Vec<(String, gtk4::CheckButton)> = Vec::new();
        // 줄이 하나뿐이어도 둥근 라디오로 보이게, 화면에 안 붙는 기준 버튼에 묶는다.
        let anchor = gtk4::CheckButton::new();
        for (i, c) in choices.iter().enumerate() {
            let b = radio_row(&c.label, Some(&anchor));
            b.set_active(i == idx);
            let w = Rc::downgrade(inner);
            let value = c.value.clone();
            b.connect_toggled(move |b| {
                let Some(inn) = w.upgrade() else { return };
                if !b.is_active() || inn.st.borrow().updating {
                    return;
                }
                {
                    let mut st = inn.st.borrow_mut();
                    st.mic = value.clone();
                    st.last_touch = Instant::now();
                }
                let _ = inn.cmd_tx.send(VoiceCmd::SetConfig("voice_microphone".into(), value.clone()));
                // 장치가 바뀌었으니 그 장치의 음량을 읽어 슬라이더를 맞춘다.
                request_volume(&inn);
            });
            inner.mic_list.append(&b);
            rows.push((c.value.clone(), b));
        }
        *inner.mic_rows.borrow_mut() = rows;
        *inner.mic_anchor.borrow_mut() = Some(anchor);
        inner.st.borrow_mut().updating = false;
    }

    /// 연산 장치 라디오를 설정값·GPU 잠금대로 맞춘다.
    fn apply_backend(&self) {
        let inner = &self.inner;
        let (current, blocked) = {
            let st = inner.st.borrow();
            (st.backend.clone(), st.gpu_blocked)
        };
        let choices = logic::backend_choices(blocked);
        inner.st.borrow_mut().updating = true;
        for ((value, btn), (_, enabled)) in inner.backend_rows.iter().zip(choices) {
            btn.set_sensitive(enabled);
            btn.set_active(*value == current);
        }
        // GPU 없음이 확인되면 이름에도 알린다.
        if let Some((_, gpu)) = inner.backend_rows.iter().find(|(v, _)| *v == "gpu") {
            gpu.set_label(Some(&if blocked {
                t!("voice_backend_gpu_none").to_string()
            } else {
                t!("voice_backend_gpu").to_string()
            }));
        }
        inner.st.borrow_mut().updating = false;
    }

    // ── 막대가 부르는 것 ─────────────────────────────────────────────

    pub fn is_open(&self) -> bool {
        self.inner.st.borrow().open
    }

    /// 마지막 입력 뒤로 흐른 초.
    pub fn idle_secs(&self) -> u64 {
        self.inner.st.borrow().last_touch.elapsed().as_secs()
    }

    pub fn touch(&self) {
        self.inner.st.borrow_mut().last_touch = Instant::now();
    }

    pub(super) fn open(&self, bar: Rect, mons: &Mons) {
        let inner = &self.inner;
        if !inner.usable {
            return;
        }
        {
            let mut st = inner.st.borrow_mut();
            st.open = true;
            st.last_touch = Instant::now();
        }
        // 열 때마다 최신 설정·장치를 다시 읽는다(다른 곳에서 바뀌었을 수 있다).
        for key in crate::voice_listener::WATCHED_KEYS {
            let _ = inner.cmd_tx.send(VoiceCmd::GetConfig(key));
        }
        let tx = inner.ev_tx.clone();
        audio_devices::run_async(audio_devices::list_sources, move |list| {
            let _ = tx.send(VoiceEvent::MicList(list));
        });
        request_volume(inner);
        if !inner.st.borrow().gpu_probed {
            let tx = inner.ev_tx.clone();
            voice_devices::probe_async(move |p| {
                let _ = tx.send(VoiceEvent::Gpu(p));
            });
        }
        self.place(bar, mons);
        inner.window.set_visible(true);
        self.place(bar, mons);
    }

    pub fn close(&self) {
        let inner = &self.inner;
        inner.st.borrow_mut().open = false;
        self.drop_surface();
    }

    /// 창을 숨기고(X11 은 표면까지 걷어) 다음에 열 때 지금 내용의 자연 크기로 다시 만들어지게 한다.
    /// 다시 만들어질 때 `prepare_surface` 의 훅이 override-redirect 를 다시 건다.
    fn drop_surface(&self) {
        let w = &self.inner.window;
        w.set_visible(false);
        if self.inner.display_server == DisplayServer::X11 {
            WidgetExt::unrealize(w);
        }
    }

    /// 막대가 움직이거나 모양이 바뀌면 따라간다.
    pub(super) fn reposition(&self, bar: Rect, mons: &Mons) {
        if self.is_open() {
            self.place(bar, mons);
        }
    }

    fn place(&self, bar: Rect, mons: &Mons) {
        let inner = &self.inner;
        inner.st.borrow_mut().bar = Some(bar);
        if mons.infos.is_empty() {
            return;
        }
        let size = window_size(&inner.window);
        let origin = logic::menu_origin(&bar, size, &mons.infos, GAP);
        let center = (origin.0 + size.0 / 2, origin.1 + size.1 / 2);
        move_window(&inner.window, inner.display_server, origin, mons, center);
    }

    pub fn set_level(&self, level: f64) {
        if self.is_open() {
            self.inner.level.set_value(level);
        }
    }

    // ── 데몬·작업 스레드에서 온 값 ───────────────────────────────────

    pub fn on_config(&self, key: &str, value: &str) {
        let inner = &self.inner;
        match key {
            "voice_microphone" => {
                let changed = {
                    let mut st = inner.st.borrow_mut();
                    let changed = st.mic != value;
                    st.mic = value.to_string();
                    changed
                };
                if changed {
                    self.rebuild_mic_rows();
                    if self.is_open() {
                        request_volume(inner);
                    }
                }
            }
            "voice_beep" => {
                let on = logic::parse_bool(value, true);
                inner.st.borrow_mut().updating = true;
                inner.beep.set_active(on);
                inner.st.borrow_mut().updating = false;
            }
            "voice_backend" => {
                inner.st.borrow_mut().backend = value.to_string();
                self.apply_backend();
            }
            _ => {}
        }
    }

    pub fn on_mic_list(&self, list: Vec<AudioSource>) {
        let changed = {
            let mut st = self.inner.st.borrow_mut();
            let changed = st.sources != list;
            st.sources = list;
            changed
        };
        if changed {
            self.rebuild_mic_rows();
            self.relayout();
        }
    }

    /// 줄 수가 바뀌어 창 크기가 달라졌다 — 크기를 다시 재서 막대 곁에 다시 놓는다.
    fn relayout(&self) {
        let inner = &self.inner;
        if !self.is_open() {
            return;
        }
        let bar = inner.st.borrow().bar;
        // X11 override-redirect 창은 한번 만들어지면 크기가 처음 그대로 굳어서(실측) 표면을 걷어 내고 다시 편다.
        self.drop_surface();
        if let Some(bar) = bar {
            self.place(bar, &Mons::query());
        }
        inner.window.set_visible(true);
    }

    pub fn on_volume(&self, pct: Option<u32>) {
        let inner = &self.inner;
        match pct {
            Some(p) => {
                inner.st.borrow_mut().updating = true;
                inner.vol.set_value(p.min(100) as f64);
                inner.vol.set_sensitive(true);
                inner.st.borrow_mut().updating = false;
                inner.vol_text.set_text(&format!("{}%", p.min(100)));
            }
            None => {
                // pactl 이 없거나 장치를 못 읽음 — 건드리지 못하게 막는다.
                inner.vol.set_sensitive(false);
                inner.vol_text.set_text("–");
            }
        }
    }

    pub fn on_gpu(&self, probe: GpuProbe) {
        {
            let mut st = self.inner.st.borrow_mut();
            st.gpu_probed = true;
            st.gpu_blocked = probe.blocks_setting();
        }
        self.apply_backend();
    }
}

/// 고른 입력 장치의 음량을 작업 스레드에서 읽어 `VoiceEvent::Volume` 으로 돌려준다.
fn request_volume(inner: &Rc<MenuInner>) {
    let name = inner.st.borrow().mic.clone();
    let tx = inner.ev_tx.clone();
    audio_devices::run_async(move || audio_devices::get_volume(&name), move |v| {
        let _ = tx.send(VoiceEvent::Volume(v));
    });
}
