//! 음성 입력 막대 — popup-service(GTK4) 렌더러.
//!
//! 한자·이모지 팝업과 같은 "단일 SoT, 다중 렌더러" 분기(POPUP_SPEC §12.3)를 따른다.
//! 상태의 출처는 unim-voice 의 D-Bus 시그널 `org.atit.unim.Voice.{StateChanged, Level, Result, Unrecognized}`
//! 하나뿐이고, 그리는 곳만 환경별로 다르다.
//!
//! | 환경 | 렌더러 |
//! |---|---|
//! | X11 (GNOME·KDE·XFCE 등) | 이 모듈 — override-redirect 창, 화면 아래 가운데 |
//! | Wayland — layer-shell 지원 컴포지터(KWin·wlroots) | 이 모듈 — layer-shell Overlay, 키보드 없음 |
//! | Wayland — GNOME | GNOME 확장 `voice_bar.js` (Mutter 가 layer-shell 미지원) |
//!
//! 모양·글·색은 확장 `voice_bar.js` 와 똑같이 맞춘다(상태 7가지, 입력 결과 1.8초 유지).
//!
//! **포커스를 절대 가져가지 않는다** — 막대가 포커스를 뺏으면 데몬의 포커스 게이트가 음성 글
//! 커밋을 거부한다. X11 은 override-redirect·focusable(false), Wayland 는 `KeyboardMode::None`.
//! layer-shell 을 못 쓰는 Wayland 에서는 일반 창으로 떨어지지 않고 **아예 그리지 않는다**.
//!
//! 개인정보: 인식된 글은 화면에만 보이고 로그에는 글자 수만 남긴다.

use std::cell::RefCell;
use std::rc::Rc;
use std::time::Duration;

use gtk4::glib;
use gtk4::prelude::*;
use rust_i18n::t;
use unim::unim_log;

use crate::backend::x11::{self as popup_positioning, DisplayServer};

/// D-Bus 리스너 → GTK 스레드로 넘기는 음성 사건.
#[derive(Debug, Clone, PartialEq)]
pub enum VoiceEvent {
    /// loading · idle · listening · processing
    State(String),
    /// 소리 크기(0~1)와 말하는 중인지
    Level(f64, bool),
    /// 인식 글과 입력칸에 들어갔는지
    Result { text: String, committed: bool },
    /// 말은 들었는데 알아듣지 못해 입력하지 않음
    Unrecognized,
    /// unim-voice 가 버스에서 사라짐 — 막대를 숨긴다
    Vanished,
}

/// 막대 모양 7가지. 확장 `unim-voice-{loading,…}` 스타일 클래스와 1:1.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Look {
    Loading,
    Listening,
    Speaking,
    Processing,
    Done,
    Refused,
    /// 못 알아들음 — 입력 못 함과 같은 주황, 글만 다르다.
    Unclear,
}

impl Look {
    fn class(self) -> &'static str {
        match self {
            Look::Loading => "unim-voice-loading",
            Look::Listening => "unim-voice-listening",
            Look::Speaking => "unim-voice-speaking",
            Look::Processing => "unim-voice-processing",
            Look::Done => "unim-voice-done",
            Look::Refused => "unim-voice-refused",
            Look::Unclear => "unim-voice-unclear",
        }
    }

    /// 동그라미·소리 막대 색 (Catppuccin Mocha, 확장 stylesheet.css 와 같음).
    fn color(self) -> (f64, f64, f64) {
        let hex = match self {
            Look::Loading => 0x6c7086,
            Look::Listening => 0x89b4fa,
            Look::Speaking => 0xf38ba8,
            Look::Processing => 0xf9e2af,
            Look::Done => 0xa6e3a1,
            Look::Refused | Look::Unclear => 0xfab387,
        };
        (
            ((hex >> 16) & 0xff) as f64 / 255.0,
            ((hex >> 8) & 0xff) as f64 / 255.0,
            (hex & 0xff) as f64 / 255.0,
        )
    }

    fn shows_meter(self) -> bool {
        matches!(self, Look::Listening | Look::Speaking | Look::Processing)
    }

    fn icon(self) -> &'static str {
        match self {
            Look::Done => "object-select-symbolic",
            Look::Refused | Look::Unclear => "dialog-warning-symbolic",
            _ => "audio-input-microphone-symbolic",
        }
    }
}

/// 지금 보일 모양. `None` 이면 막대를 숨긴다(꺼짐이고 보일 결과도 없음).
///
/// 입력 결과(`result`)가 있으면 상태보다 먼저 보인다 — 마지막 결과를 마저 보이고 숨기려고.
/// `result` 는 Done·Refused·Unclear 중 하나.
pub fn look_for(state: &str, speaking: bool, result: Option<Look>) -> Option<Look> {
    if result.is_some() {
        return result;
    }
    match state {
        "loading" => Some(Look::Loading),
        "processing" => Some(Look::Processing),
        "listening" if speaking => Some(Look::Speaking),
        "listening" => Some(Look::Listening),
        _ => None,
    }
}

/// 막대에 보일 입력 글 — 최대 `RESULT_MAX_CHARS` 자, 넘치면 말줄임표.
pub fn shorten(text: &str) -> String {
    if text.chars().count() > RESULT_MAX_CHARS {
        let head: String = text.chars().take(RESULT_MAX_CHARS).collect();
        format!("{head}…")
    } else {
        text.to_string()
    }
}

/// 화면 아래 가장자리에서 띄울 거리(논리 px) — 확장과 같다.
const BOTTOM_MARGIN: i32 = 72;
/// 입력함·입력 못 함 표시 유지 시간
const RESULT_HOLD: Duration = Duration::from_millis(1800);
const RESULT_MAX_CHARS: usize = 28;
/// 애니메이션 틱
const TICK: Duration = Duration::from_millis(80);
/// 막대 전체 너비 — 고정해서 글 길이·소리 막대 유무로 창 크기가 바뀌지 않게 한다
/// (override-redirect 창은 크기가 바뀌어도 다시 가운데로 오지 않는다).
const BAR_WIDTH: i32 = 460;
/// 글 칸 최대 너비(라틴 평균 글자 폭 단위, 한글은 약 2칸) — 막대 너비 안에 들어가게.
const TEXT_MAX_WIDTH_CHARS: i32 = 26;

/// 동그라미 칸(크게 뛸 여유 포함)과 소리 막대 칸. 한 DrawingArea 에 함께 그린다.
const DOT_AREA: f64 = 68.0;
const DOT_RADIUS: f64 = 28.0;
const METER_GAP: f64 = 18.0;
const METER_BARS: usize = 7;
const METER_BAR_W: f64 = 7.0;
const METER_SPACING: f64 = 5.0;
const METER_MIN: f64 = 4.0;
const METER_MAX: f64 = 36.0;
const METER_SHAPE: [f64; METER_BARS] = [0.45, 0.7, 0.9, 1.0, 0.9, 0.7, 0.45];

fn canvas_width() -> i32 {
    (DOT_AREA + METER_GAP + METER_BARS as f64 * METER_BAR_W + (METER_BARS - 1) as f64 * METER_SPACING)
        .ceil() as i32
}

#[derive(Default)]
struct Model {
    state: String,
    speaking: bool,
    level: f64,
    /// 보이는 중인 입력 결과 (Done·Refused·Unclear, 들어간 글 — Done 에서만 채움)
    result: Option<(Look, String)>,
    /// 결과 유지 타이머 세대 — 새 결과가 오면 옛 타이머는 아무 일도 안 한다
    result_gen: u64,
    look: Option<Look>,
    phase: u64,
    ticking: bool,
}

struct Inner {
    window: gtk4::Window,
    bar: gtk4::Box,
    canvas: gtk4::DrawingArea,
    icon: gtk4::Image,
    title: gtk4::Label,
    sub: gtk4::Label,
    display_server: DisplayServer,
    /// 이 환경에서 포커스 없이 띄울 수 있는가. 아니면 아무것도 그리지 않는다.
    usable: bool,
    model: RefCell<Model>,
}

#[derive(Clone)]
pub struct VoiceBar {
    inner: Rc<Inner>,
}

impl VoiceBar {
    pub fn new(app: &libadwaita::Application) -> Self {
        let display_server = popup_positioning::detect_display_server();

        let window = gtk4::Window::builder()
            .application(app)
            .decorated(false)
            .resizable(false)
            .focusable(false)
            .can_focus(false)
            .build();
        window.add_css_class("unim-voice-window");
        // 막대 전체(바탕·동그라미·글) 반투명 — 뒤의 글이 비쳐 보이게. 확장 BAR_OPACITY 와 같은 값.
        window.set_opacity(0.6);
        // L3 시험(harness voice_serve)이 이 이름으로 막대 창을 찾는다 — 화면에는 안 보인다.
        window.set_title(Some("unim-voice-bar"));

        let canvas = gtk4::DrawingArea::new();
        canvas.set_content_width(canvas_width());
        canvas.set_content_height(DOT_AREA as i32);
        canvas.set_can_target(false);

        let icon = gtk4::Image::from_icon_name("audio-input-microphone-symbolic");
        icon.set_pixel_size(30);
        icon.add_css_class("unim-voice-icon");
        icon.set_halign(gtk4::Align::Start);
        icon.set_valign(gtk4::Align::Center);
        icon.set_margin_start(((DOT_AREA - 30.0) / 2.0) as i32);
        icon.set_can_target(false);

        let overlay = gtk4::Overlay::new();
        overlay.set_child(Some(&canvas));
        overlay.add_overlay(&icon);
        overlay.set_valign(gtk4::Align::Center);

        let title = gtk4::Label::new(None);
        title.add_css_class("unim-voice-title");
        let sub = gtk4::Label::new(None);
        sub.add_css_class("unim-voice-sub");
        for l in [&title, &sub] {
            l.set_xalign(0.0);
            l.set_ellipsize(gtk4::pango::EllipsizeMode::End);
            l.set_hexpand(true);
            // 자연 너비를 묶어 둔다 — 안 묶으면 긴 입력 글에 창이 늘어나 가운데에서 벗어난다.
            l.set_width_chars(1);
            l.set_max_width_chars(TEXT_MAX_WIDTH_CHARS);
        }
        let texts = gtk4::Box::new(gtk4::Orientation::Vertical, 2);
        texts.set_valign(gtk4::Align::Center);
        texts.append(&title);
        texts.append(&sub);

        let bar = gtk4::Box::new(gtk4::Orientation::Horizontal, 18);
        bar.add_css_class("unim-voice-bar");
        bar.set_size_request(BAR_WIDTH, -1);
        bar.append(&overlay);
        bar.append(&texts);
        window.set_child(Some(&bar));

        let usable = prepare_surface(&window, display_server);

        let inner = Rc::new(Inner {
            window,
            bar,
            canvas,
            icon,
            title,
            sub,
            display_server,
            usable,
            model: RefCell::new(Model { state: "idle".into(), ..Model::default() }),
        });

        let weak = Rc::downgrade(&inner);
        inner.canvas.set_draw_func(move |_, cr, _w, h| {
            if let Some(inner) = weak.upgrade() {
                draw(&inner.model.borrow(), cr, h as f64);
            }
        });

        unim_log!(
            "INDICATOR",
            "[VoiceBar] 초기화 — display={:?}, 표시 가능={}",
            display_server,
            usable
        );
        Self { inner }
    }

    pub fn handle(&self, ev: VoiceEvent) {
        match ev {
            VoiceEvent::State(state) => {
                unim_log!("INDICATOR", "[VoiceBar] 상태 {}", state);
                {
                    let mut m = self.inner.model.borrow_mut();
                    if state != "listening" {
                        m.speaking = false;
                    }
                    m.state = state;
                }
                self.render();
            }
            VoiceEvent::Level(level, speaking) => {
                let changed = {
                    let mut m = self.inner.model.borrow_mut();
                    m.level = level.clamp(0.0, 1.0);
                    let changed = m.speaking != speaking;
                    m.speaking = speaking;
                    changed
                };
                if changed {
                    self.render();
                }
            }
            VoiceEvent::Result { text, committed } => {
                unim_log!(
                    "INDICATOR",
                    "[VoiceBar] 결과 {} ({}자)",
                    if committed { "입력함" } else { "입력 못 함" },
                    text.chars().count()
                );
                let shown = if committed { (Look::Done, text) } else { (Look::Refused, String::new()) };
                self.show_result(shown);
            }
            VoiceEvent::Unrecognized => {
                unim_log!("INDICATOR", "[VoiceBar] 못 알아들음");
                self.show_result((Look::Unclear, String::new()));
            }

            VoiceEvent::Vanished => {
                unim_log!("INDICATOR", "[VoiceBar] unim-voice 사라짐 — 숨김");
                {
                    let mut m = self.inner.model.borrow_mut();
                    m.state = "idle".into();
                    m.speaking = false;
                    m.result = None;
                }
                self.render();
            }
        }
    }

    /// 입력 결과를 `RESULT_HOLD` 동안 보인다.
    fn show_result(&self, shown: (Look, String)) {
        let generation = {
            let mut m = self.inner.model.borrow_mut();
            m.result = Some(shown);
            m.result_gen += 1;
            m.result_gen
        };
        let this = self.clone();
        glib::timeout_add_local_once(RESULT_HOLD, move || {
            let expired = {
                let mut m = this.inner.model.borrow_mut();
                if m.result_gen == generation {
                    m.result = None;
                    true
                } else {
                    false
                }
            };
            if expired {
                this.render();
            }
        });
        self.render();
    }

    /// 지금 상태로 막대를 다시 그린다.
    fn render(&self) {
        let inner = &self.inner;
        let look = {
            let m = inner.model.borrow();
            look_for(&m.state, m.speaking, m.result.as_ref().map(|r| r.0))
        };
        inner.model.borrow_mut().look = look;

        let Some(look) = look.filter(|_| inner.usable) else {
            inner.window.set_visible(false);
            return;
        };

        let (title, sub) = match look {
            Look::Done => {
                let text = inner.model.borrow().result.as_ref().map(|r| shorten(&r.1)).unwrap_or_default();
                (t!("voice_done").to_string(), text)
            }
            Look::Refused => (t!("voice_refused").to_string(), t!("voice_refused_sub").to_string()),
            Look::Unclear => (t!("voice_unclear").to_string(), t!("voice_unclear_sub").to_string()),
            Look::Loading => (t!("voice_loading").to_string(), t!("voice_loading_sub").to_string()),
            Look::Processing => (t!("voice_processing").to_string(), t!("voice_processing_sub").to_string()),
            Look::Speaking => (t!("voice_speaking").to_string(), t!("voice_speaking_sub").to_string()),
            Look::Listening => (t!("voice_listening").to_string(), t!("voice_listening_sub").to_string()),
        };
        for l in [Look::Loading, Look::Listening, Look::Speaking, Look::Processing, Look::Done, Look::Refused, Look::Unclear] {
            inner.bar.remove_css_class(l.class());
        }
        inner.bar.add_css_class(look.class());
        inner.icon.set_icon_name(Some(look.icon()));
        inner.title.set_text(&title);
        inner.sub.set_text(&sub);
        inner.canvas.queue_draw();

        let was_visible = inner.window.is_visible();
        if !was_visible {
            popup_positioning::position_bottom_center(&inner.window, BOTTOM_MARGIN, inner.display_server);
            inner.window.set_visible(true);
        }
        self.start_tick();
    }

    fn start_tick(&self) {
        {
            let mut m = self.inner.model.borrow_mut();
            if m.ticking {
                return;
            }
            m.ticking = true;
        }
        let this = self.clone();
        glib::timeout_add_local(TICK, move || {
            let inner = &this.inner;
            if !inner.window.is_visible() {
                inner.model.borrow_mut().ticking = false;
                return glib::ControlFlow::Break;
            }
            inner.model.borrow_mut().phase += 1;
            inner.canvas.queue_draw();
            glib::ControlFlow::Continue
        });
    }
}

/// 창을 포커스 없는 떠 있는 표면으로 준비한다. 띄울 수 없는 환경이면 false.
fn prepare_surface(window: &gtk4::Window, display_server: DisplayServer) -> bool {
    match display_server {
        DisplayServer::X11 => true,
        DisplayServer::GnomeWayland => false,
        DisplayServer::WaylandLayerShell => prepare_layer_shell(window),
    }
}

#[cfg(feature = "wayland-backend")]
fn prepare_layer_shell(window: &gtk4::Window) -> bool {
    use gtk4_layer_shell::{Edge, KeyboardMode, Layer, LayerShell};
    if !gtk4_layer_shell::is_supported() {
        unim_log!("INDICATOR", "[VoiceBar] layer-shell 미지원 — 막대를 그리지 않음");
        return false;
    }
    window.init_layer_shell();
    window.set_layer(Layer::Overlay);
    // 키보드를 절대 받지 않는다 — 포커스 게이트가 음성 글을 거부하지 않게.
    window.set_keyboard_mode(KeyboardMode::None);
    window.set_exclusive_zone(-1);
    // 아래만 고정 → 가로는 가운데.
    window.set_anchor(Edge::Bottom, true);
    window.set_margin(Edge::Bottom, BOTTOM_MARGIN);
    true
}

#[cfg(not(feature = "wayland-backend"))]
fn prepare_layer_shell(_window: &gtk4::Window) -> bool {
    unim_log!(
        "INDICATOR",
        "[VoiceBar] wayland-backend 기능 없이 빌드됨 — Wayland 에서 막대를 그리지 않음"
    );
    false
}

fn animations_enabled() -> bool {
    gtk4::Settings::default()
        .map(|s| s.is_gtk_enable_animations())
        .unwrap_or(true)
}

/// 동그라미와 소리 막대를 그린다. 움직임 공식은 확장 `voice_bar.js` `_tick()` 과 같다.
fn draw(m: &Model, cr: &gtk4::cairo::Context, height: f64) {
    let Some(look) = m.look else { return };
    let (r, g, b) = look.color();
    let p = m.phase as f64;
    let animate = animations_enabled();

    // 동그라미: 말할 땐 소리 따라 커지고, 준비 중엔 깜빡인다.
    let (scale, alpha) = if !animate {
        (1.0, 1.0)
    } else if look == Look::Speaking {
        (1.0 + m.level.min(1.0) * 0.2, 1.0)
    } else if look == Look::Loading {
        (1.0, (140.0 + 115.0 * ((p * 0.3).sin() + 1.0) / 2.0) / 255.0)
    } else {
        (1.0, 1.0)
    };
    let cy = height / 2.0;
    cr.set_source_rgba(r, g, b, alpha);
    cr.arc(DOT_AREA / 2.0, cy, DOT_RADIUS * scale, 0.0, std::f64::consts::TAU);
    let _ = cr.fill();

    if !look.shows_meter() {
        return;
    }
    cr.set_source_rgb(r, g, b);
    for (i, shape) in METER_SHAPE.iter().enumerate() {
        let fi = i as f64;
        let h = if !animate {
            METER_MIN + (METER_MAX - METER_MIN) * 0.3 * shape
        } else if look == Look::Processing {
            // 물결 — 가운데서 바깥으로 흐른다.
            METER_MIN + ((p * 0.5 - (fi - 3.0).abs() * 0.9).sin() + 1.0) / 2.0 * (METER_MAX * 0.55)
        } else {
            // 소리 크기대로, 막대마다 살짝 다르게 출렁인다(조용해도 숨 쉬듯).
            let jitter = 0.75 + 0.25 * (p * 0.9 + fi * 1.7).sin();
            let floor = 0.08 + 0.04 * (p * 0.35 + fi).sin();
            let lv = m.level.max(floor);
            METER_MIN + lv * shape * jitter * (METER_MAX - METER_MIN)
        };
        let x = DOT_AREA + METER_GAP + fi * (METER_BAR_W + METER_SPACING);
        rounded_rect(cr, x, cy - h / 2.0, METER_BAR_W, h, METER_BAR_W / 2.0);
        let _ = cr.fill();
    }
}

fn rounded_rect(cr: &gtk4::cairo::Context, x: f64, y: f64, w: f64, h: f64, r: f64) {
    let r = r.min(w / 2.0).min(h / 2.0);
    use std::f64::consts::{FRAC_PI_2, PI};
    cr.new_sub_path();
    cr.arc(x + w - r, y + r, r, -FRAC_PI_2, 0.0);
    cr.arc(x + w - r, y + h - r, r, 0.0, FRAC_PI_2);
    cr.arc(x + r, y + h - r, r, FRAC_PI_2, PI);
    cr.arc(x + r, y + r, r, PI, PI + FRAC_PI_2);
    cr.close_path();
}

/// 막대 CSS — 확장 stylesheet.css 의 `.unim-voice-*` 와 같은 값.
pub fn voice_css() -> &'static str {
    r#"
window.unim-voice-window {
    background: transparent;
    box-shadow: none;
}
.unim-voice-bar {
    background-color: rgba(24, 24, 37, 0.85); /* 막대 전체가 0.6 으로 비친다(voice_bar.js BAR_OPACITY) */
    color: #cdd6f4;
    border: 2px solid #45475a;
    border-radius: 40px;
    padding: 10px 28px 10px 14px;
}
.unim-voice-icon { color: #11111b; }
.unim-voice-title { font-size: 22px; font-weight: bold; color: #cdd6f4; }
.unim-voice-sub { font-size: 15px; color: #a6adc8; }
.unim-voice-loading    { border-color: #6c7086; }
.unim-voice-listening  { border-color: #89b4fa; }
.unim-voice-speaking   { border-color: #f38ba8; }
.unim-voice-processing { border-color: #f9e2af; }
.unim-voice-done       { border-color: #a6e3a1; }
.unim-voice-refused    { border-color: #fab387; }
.unim-voice-unclear    { border-color: #fab387; }
"#
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn look_follows_state_and_result() {
        assert_eq!(look_for("idle", false, None), None);
        assert_eq!(look_for("loading", false, None), Some(Look::Loading));
        assert_eq!(look_for("listening", false, None), Some(Look::Listening));
        assert_eq!(look_for("listening", true, None), Some(Look::Speaking));
        assert_eq!(look_for("processing", true, None), Some(Look::Processing));
        // 결과는 상태보다 먼저 — 꺼진 뒤에도 마지막 결과를 마저 보인다.
        assert_eq!(look_for("idle", false, Some(Look::Done)), Some(Look::Done));
        assert_eq!(look_for("listening", true, Some(Look::Refused)), Some(Look::Refused));
        assert_eq!(look_for("listening", false, Some(Look::Unclear)), Some(Look::Unclear));
        assert_eq!(look_for("엉뚱함", false, None), None);
    }

    #[test]
    fn shorten_cuts_by_chars_not_bytes() {
        assert_eq!(shorten("안녕"), "안녕");
        let long: String = "가".repeat(30);
        let s = shorten(&long);
        assert_eq!(s.chars().count(), RESULT_MAX_CHARS + 1);
        assert!(s.ends_with('…'));
    }

    #[test]
    fn meter_only_while_hearing() {
        assert!(Look::Listening.shows_meter());
        assert!(Look::Speaking.shows_meter());
        assert!(Look::Processing.shows_meter());
        assert!(!Look::Loading.shows_meter());
        assert!(!Look::Done.shows_meter());
        assert!(!Look::Refused.shows_meter());
        assert!(!Look::Unclear.shows_meter());
    }
}
