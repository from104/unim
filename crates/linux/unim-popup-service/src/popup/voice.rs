//! 음성 입력 막대 — popup-service(GTK4) 렌더러.
//!
//! 한자·이모지 팝업과 같은 "단일 `SoT`, 다중 렌더러" 분기(`POPUP_SPEC` §12.3)를 따른다.
//! 상태의 출처는 unim-voice 의 D-Bus 시그널 `org.atit.unim.Voice.{StateChanged, Level, Result, Unrecognized, ModelMissing}`
//! 하나뿐이고, 그리는 곳만 환경별로 다르다.
//!
//! | 환경 | 렌더러 |
//! |---|---|
//! | X11 (GNOME·KDE·XFCE 등) | 이 모듈 — override-redirect 창 |
//! | Wayland — layer-shell 지원 컴포지터(KWin·wlroots) | 이 모듈 — layer-shell Overlay, 키보드 없음 |
//! | Wayland — GNOME | GNOME 확장 `voice_bar.js` (Mutter 가 layer-shell 미지원) |
//!
//! 막대는 두 모양이다(§5.8). **작은 막대**(마이크 버튼 + 톱니 버튼)는 설정 `voice_bar_visible` 이 true 인 동안
//! 늘 떠 있고, 듣는 중·인식 중·결과 표시 동안은 **큰 막대**(동그라미·소리 막대·글)로 같은 중심에서 커진다.
//! 큰 막대의 모양·글·색은 확장 `voice_bar.js` 와 똑같이 맞춘다(상태 7가지, 입력 결과 1.8초 유지).
//!
//! 마이크 버튼 = unim-voice `Toggle`, 톱니 버튼 = 설정 창(`voice_menu.rs`). 막대는 끌어 옮길 수 있고
//! (임계값 8px 미만은 클릭) 자리는 상태 파일 `voice-bar.json` 에 기억한다. 순수 로직은 `voice_logic.rs`.
//!
//! **포커스를 절대 가져가지 않는다** — 막대가 포커스를 뺏으면 데몬의 포커스 게이트가 음성 글
//! 커밋을 거부한다. X11 은 override-redirect·focusable(false) 창(WM 이 모르는 창이라 포커스를 줄 수 없고,
//! GTK 가 `XSetInputFocus` 를 부르지도 않는다), Wayland 는 `KeyboardMode::None`. 클릭·끌기는 포인터 제스처
//! (GestureDrag)로만 받고 버튼 위젯·Popover 는 쓰지 않는다. layer-shell 을 못 쓰는 Wayland 에서는 일반 창으로
//! 떨어지지 않고 **아예 그리지 않는다**.
//!
//! 개인정보: 인식된 글은 화면에만 보이고 로그에는 글자 수만 남긴다.

use std::cell::RefCell;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::mpsc::{Receiver, Sender};
use std::time::Duration;

use gtk4::glib;
use gtk4::prelude::*;
use rust_i18n::t;
use tokio::sync::mpsc::UnboundedSender;
use unim::unim_log;
use unim_gui_common::audio_devices::AudioSource;
use unim_gui_common::voice_devices::GpuProbe;

use super::voice_logic::{
    self as logic, BarMode, DragTracker, MonitorInfo, Rect, SavedPos,
};
use super::voice_menu::VoiceMenu;
use crate::backend::x11::{self as popup_positioning, DisplayServer};
use crate::voice_listener::VoiceCmd;

/// D-Bus 리스너·작업 스레드 → GTK 스레드로 넘기는 음성 사건.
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
    /// 켰는데 인식 모델 파일이 없음 — 설정에서 받도록 안내한다
    ModelMissing,
    /// unim-voice 가 버스에서 사라짐 — 큰 막대를 접는다(작은 막대는 설정대로)
    Vanished,
    /// unim-voice 가 설치돼 있는지(떠 있거나 D-Bus 로 띄울 수 있는지). 없으면 작은 막대를 띄우지 않는다.
    Installed(bool),
    /// 데몬 설정 값(`voice_bar_visible`·`voice_microphone`·`voice_beep`·`voice_backend`)
    Config { key: String, value: String },
    /// 입력 장치 목록(톱니 창을 열 때 작업 스레드가 조사)
    MicList(Vec<AudioSource>),
    /// 고른 입력 장치의 음량 퍼센트(못 읽으면 None)
    Volume(Option<u32>),
    /// 데몬이 알린 "받아쓴 글을 넣을 칸 있음"(`InputTargetChanged`). 데몬이 없거나 옛 데몬이면 참.
    Target(bool),
    /// GPU 조사 결과
    Gpu(GpuProbe),
}

/// `gtk_ui` 가 막대를 돌리는 데 필요한 연결.
pub struct VoiceWiring {
    pub rx: Receiver<VoiceEvent>,
    /// 작업 스레드 결과를 GTK 스레드로 돌려보내는 보내는 쪽(같은 채널)
    pub ev_tx: Sender<VoiceEvent>,
    pub cmd_tx: UnboundedSender<VoiceCmd>,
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
    /// 인식 모델 없음 — 같은 주황, 누르면 설정 열기
    NoModel,
    /// 넣을 칸이 없는데 작은 막대 마이크를 누름 — 같은 주황, 켜지 않았다.
    NoTarget,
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
            Look::NoModel => "unim-voice-nomodel",
            Look::NoTarget => "unim-voice-notarget",
        }
    }

    /// 동그라미·소리 막대 색 (Catppuccin Mocha, 확장 stylesheet.css 와 같음).
    fn color(self) -> (f64, f64, f64) {
        let hex = match self {
            Look::Loading => 0x006c_7086,
            Look::Listening => 0x0089_b4fa,
            Look::Speaking => 0x00f3_8ba8,
            Look::Processing => 0x00f9_e2af,
            Look::Done => 0x00a6_e3a1,
            Look::Refused | Look::Unclear | Look::NoModel | Look::NoTarget => 0x00fa_b387,
        };
        (
            f64::from((hex >> 16) & 0xff) / 255.0,
            f64::from((hex >> 8) & 0xff) / 255.0,
            f64::from(hex & 0xff) / 255.0,
        )
    }

    fn shows_meter(self) -> bool {
        matches!(self, Look::Listening | Look::Speaking | Look::Processing)
    }

    fn icon(self) -> &'static str {
        match self {
            Look::Done => "object-select-symbolic",
            Look::Refused | Look::Unclear | Look::NoModel | Look::NoTarget => "dialog-warning-symbolic",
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

/// 작은 막대 기본 자리 — 화면 아래 가장자리에서 띄울 거리(논리 px), 확장과 같다.
const BOTTOM_MARGIN: i32 = 72;
/// 입력함·입력 못 함 표시 유지 시간
const RESULT_HOLD: Duration = Duration::from_millis(1800);
/// 모델 없음 안내 유지 시간 — 읽고 누를 틈을 준다
const NOMODEL_HOLD: Duration = Duration::from_millis(6000);
const RESULT_MAX_CHARS: usize = 28;
/// 애니메이션 틱
const TICK: Duration = Duration::from_millis(80);
/// 큰 막대 전체 너비 — 고정해서 글 길이·소리 막대 유무로 창 크기가 바뀌지 않게 한다.
const BAR_WIDTH: i32 = 460;
/// 글 칸 최대 너비(라틴 평균 글자 폭 단위, 한글은 약 2칸) — 막대 너비 안에 들어가게.
const TEXT_MAX_WIDTH_CHARS: i32 = 26;
/// 작은 막대의 둥근 버튼 지름 — 발로 쓰는 마우스를 위해 48px 이상.
const BUTTON_SIZE: i32 = 48;
const BUTTON_GAP: i32 = 8;
/// 작은 막대 높이 근사(버튼 + 안쪽 여백 2×6 + 테두리 2×2) — 기본 자리 계산용.
const SMALL_BAR_H: i32 = BUTTON_SIZE + 16;

/// 동그라미 칸(크게 뛸 여유 포함)과 소리 막대 칸. 한 `DrawingArea` 에 함께 그린다.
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
    unim_num::f64_to_i32((DOT_AREA + METER_GAP + unim_num::usize_to_f64(METER_BARS) * METER_BAR_W + unim_num::usize_to_f64(METER_BARS - 1) * METER_SPACING)
        .ceil())
}

// ── 모니터·창 이동(막대와 톱니 창이 함께 쓴다) ───────────────────────────

/// GDK 모니터 하나와 그 논리 좌표.
#[derive(Clone)]
pub(super) struct MonGeom {
    pub scale: i32,
    #[cfg_attr(not(feature = "wayland-backend"), allow(dead_code))]
    pub gdk: gtk4::gdk::Monitor,
}

/// 지금 연결된 모니터들 — 주 모니터가 맨 앞.
pub(super) struct Mons {
    pub geoms: Vec<MonGeom>,
    pub infos: Vec<MonitorInfo>,
}

impl Mons {
    pub fn query() -> Self {
        let mut geoms = Vec::new();
        let mut infos = Vec::new();
        let Some(display) = gtk4::gdk::Display::default() else {
            return Self { geoms, infos };
        };
        let list = display.monitors();
        for i in 0..list.n_items() {
            let Some(m) = list.item(i).and_downcast::<gtk4::gdk::Monitor>() else { continue };
            let g = m.geometry();
            infos.push(MonitorInfo {
                name: m.connector().map(|s| s.to_string()).filter(|s| !s.is_empty()),
                rect: Rect::new(g.x(), g.y(), g.width(), g.height()),
            });
            geoms.push(MonGeom { scale: m.scale_factor().max(1), gdk: m });
        }
        // X11 은 주 모니터를 맨 앞으로 — 기본 자리(화면 아래 가운데)가 거기다.
        #[cfg(feature = "x11-backend")]
        if let Some(d) = display.downcast_ref::<gdk4_x11::X11Display>() {
            let primary = d.primary_monitor().upcast::<gtk4::gdk::Monitor>();
            if let Some(pos) = geoms.iter().position(|g| g.gdk == primary) {
                let g = geoms.remove(pos);
                let i = infos.remove(pos);
                geoms.insert(0, g);
                infos.insert(0, i);
            }
        }
        Self { geoms, infos }
    }

    fn index_at(&self, p: (i32, i32)) -> Option<usize> {
        logic::monitor_index_at(&self.infos, p.0, p.1)
    }
}

/// 창의 자연 크기(논리 px).
pub(super) fn window_size(window: &gtk4::Window) -> (i32, i32) {
    let (_, w, _, _) = window.measure(gtk4::Orientation::Horizontal, -1);
    let (_, h, _, _) = window.measure(gtk4::Orientation::Vertical, w);
    (w.max(1), h.max(1))
}

/// 창을 전체 데스크톱 좌표 `origin`(왼쪽 위)으로 옮긴다. `center` 가 놓인 모니터를 기준으로 삼는다.
///
/// - X11: 직접 `XMoveWindow` (override-redirect 창은 WM 이 안 만져 준다). 장치 px = 논리 × 배율.
/// - layer-shell: 위·왼쪽 앵커에 모니터 기준 마진.
pub(super) fn move_window(
    window: &gtk4::Window,
    display_server: DisplayServer,
    origin: (i32, i32),
    mons: &Mons,
    center: (i32, i32),
) {
    let Some(mi) = mons.index_at(center) else { return };
    match display_server {
        DisplayServer::X11 => move_x11(window, origin, mons.geoms[mi].scale),
        DisplayServer::WaylandLayerShell => move_layer(window, origin, &mons.geoms[mi], &mons.infos[mi]),
        DisplayServer::GnomeWayland => {}
    }
}

#[cfg(feature = "x11-backend")]
fn move_x11(window: &gtk4::Window, origin: (i32, i32), scale: i32) {
    // 아직 안 만들어졌으면 먼저 만든다 — 만들어지는 순간 `prepare_surface` 의 훅이 override-redirect 를 건다.
    if !window.is_realized() {
        WidgetExt::realize(window);
    }
    if let Some(surface) = window.surface()
        && let Some(xs) = surface.downcast_ref::<gdk4_x11::X11Surface>() {
            popup_positioning::x11_move_window(&surface.display(), xs, origin.0 * scale, origin.1 * scale);
        }
}

#[cfg(not(feature = "x11-backend"))]
fn move_x11(_window: &gtk4::Window, _origin: (i32, i32), _scale: i32) {}

#[cfg(feature = "wayland-backend")]
fn move_layer(window: &gtk4::Window, origin: (i32, i32), mon: &MonGeom, info: &MonitorInfo) {
    use gtk4_layer_shell::{Edge, LayerShell};
    window.set_monitor(Some(&mon.gdk));
    window.set_margin(Edge::Left, origin.0 - info.rect.x);
    window.set_margin(Edge::Top, origin.1 - info.rect.y);
}

#[cfg(not(feature = "wayland-backend"))]
fn move_layer(_window: &gtk4::Window, _origin: (i32, i32), _mon: &MonGeom, _info: &MonitorInfo) {}

/// X11 루트 기준 포인터(장치 px). X11 이 아니면 None.
fn pointer_root(display_server: DisplayServer) -> Option<(i32, i32)> {
    if display_server != DisplayServer::X11 {
        return None;
    }
    #[cfg(feature = "x11-backend")]
    {
        let display = gtk4::gdk::Display::default()?;
        popup_positioning::x11_pointer_root(&display)
    }
    #[cfg(not(feature = "x11-backend"))]
    {
        None
    }
}

/// 창을 포커스 없는 떠 있는 표면으로 준비한다. 띄울 수 없는 환경이면 false.
pub(super) fn prepare_surface(window: &gtk4::Window, display_server: DisplayServer) -> bool {
    match display_server {
        DisplayServer::X11 => prepare_x11(window),
        DisplayServer::GnomeWayland => false,
        DisplayServer::WaylandLayerShell => prepare_layer_shell(window),
    }
}

#[cfg(feature = "x11-backend")]
fn prepare_x11(window: &gtk4::Window) -> bool {
    window.connect_realize(|win| {
        if let Some(surface) = win.surface()
            && let Some(xs) = surface.downcast_ref::<gdk4_x11::X11Surface>() {
                popup_positioning::x11_set_popup_type(&surface.display(), xs);
            }
    });
    true
}

#[cfg(not(feature = "x11-backend"))]
fn prepare_x11(_window: &gtk4::Window) -> bool {
    unim_log!("INDICATOR", "[VoiceBar] x11-backend 기능 없이 빌드됨 — X11 에서 막대를 그리지 않음");
    false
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
    // 위·왼쪽 앵커 + 마진으로 자리를 표현한다(끌어 옮길 수 있게).
    window.set_anchor(Edge::Top, true);
    window.set_anchor(Edge::Left, true);
    window.set_anchor(Edge::Bottom, false);
    window.set_anchor(Edge::Right, false);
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

// ── 막대 ─────────────────────────────────────────────────────────────

/// 한 번만 걸어 두는 주기 타이머가 돌고 있는지.
#[derive(Default)]
struct Timers {
    /// 그리기 위상 타이머
    ticking: bool,
    /// 톱니 메뉴 창 감시 타이머
    menu_watch: bool,
}

#[derive(Default)]
#[allow(clippy::struct_excessive_bools, reason = "서로 무관한 켬/끔 상태다")]
struct Model {
    state: String,
    speaking: bool,
    level: f64,
    /// 보이는 중인 입력 결과 (Done·Refused·Unclear·NoModel, 들어간 글 — Done 에서만 채움)
    result: Option<(Look, String)>,
    /// 결과 유지 타이머 세대 — 새 결과가 오면 옛 타이머는 아무 일도 안 한다
    result_gen: u64,
    look: Option<Look>,
    mode: Option<BarMode>,
    phase: u64,
    /// 돌고 있는 주기 타이머.
    timers: Timers,
    /// 작은 막대를 늘 띄울지(`voice_bar_visible`). 데몬 응답 전에는 기본 true.
    bar_visible: bool,
    /// unim-voice 가 설치돼 있는가. 버스에 물어보기 전에는 거짓.
    installed: bool,
    /// 막대 중심의 전체 데스크톱 좌표(논리 px). None 이면 기억한 자리·기본 자리로 정한다.
    center: Option<(i32, i32)>,
    /// 파일에서 읽었거나 마지막으로 저장한 자리
    saved: Option<SavedPos>,
    /// 지금 창이 차지하는 사각형(논리 px, 전체 좌표) — 톱니 창이 이걸 보고 붙는다
    rect: Option<Rect>,
    drag: Option<DragSession>,
    /// 받아쓴 글을 넣을 칸이 있는가 — 거짓이면 작은 막대 마이크를 사선·붉은색으로 그리고 켜지 않는다.
    target_ready: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Hit {
    Mic,
    Gear,
    /// 큰 막대의 동그라미 — 눌러서 끌 수 있다
    BigDot,
    Other,
}

struct DragSession {
    tracker: DragTracker,
    hit: Hit,
    /// X11: 누른 순간의 루트 포인터(장치 px). Wayland 는 None 이고 제스처 오프셋을 증분으로 쓴다.
    start_ptr: Option<(i32, i32)>,
    start_center: (i32, i32),
    /// Wayland: 방금 옮겼고 아직 컴포지터가 반영하기 전이다(그동안 오프셋은 낡은 값)
    waiting: bool,
}

struct Inner {
    window: gtk4::Window,
    stack: gtk4::Stack,
    bar: gtk4::Box,
    mic_btn: gtk4::Box,
    mic_img: gtk4::Image,
    gear_btn: gtk4::Box,
    big_dot: gtk4::Overlay,
    canvas: gtk4::DrawingArea,
    icon: gtk4::Image,
    title: gtk4::Label,
    sub: gtk4::Label,
    display_server: DisplayServer,
    /// 이 환경에서 포커스 없이 띄울 수 있는가. 아니면 아무것도 그리지 않는다.
    usable: bool,
    state_path: Option<PathBuf>,
    menu: VoiceMenu,
    cmd_tx: UnboundedSender<VoiceCmd>,
    model: RefCell<Model>,
}

#[derive(Clone)]
pub struct VoiceBar {
    inner: Rc<Inner>,
}

/// 마우스가 올라가도 키보드 포커스를 받는 위젯이 되지 않게 한다.
pub(super) fn no_focus(w: &impl IsA<gtk4::Widget>) {
    w.set_focusable(false);
    w.set_can_focus(false);
    w.set_focus_on_click(false);
}

fn round_button(icon_name: &str) -> (gtk4::Box, gtk4::Image) {
    let b = gtk4::Box::new(gtk4::Orientation::Horizontal, 0);
    b.add_css_class("unim-voice-btn");
    b.set_size_request(BUTTON_SIZE, BUTTON_SIZE);
    b.set_halign(gtk4::Align::Center);
    b.set_valign(gtk4::Align::Center);
    let img = gtk4::Image::from_icon_name(icon_name);
    img.set_pixel_size(26);
    img.set_hexpand(true);
    img.set_vexpand(true);
    img.set_halign(gtk4::Align::Center);
    img.set_valign(gtk4::Align::Center);
    b.append(&img);
    no_focus(&b);
    (b, img)
}

/// 큰 막대의 동그라미와 소리 크기 그림: (겹침 상자, 그림판, 아이콘).
fn build_dot() -> (gtk4::Overlay, gtk4::DrawingArea, gtk4::Image) {
    let canvas = gtk4::DrawingArea::new();
    canvas.set_content_width(canvas_width());
    canvas.set_content_height(unim_num::f64_to_i32(DOT_AREA));
    canvas.set_can_target(false);

    let icon = gtk4::Image::from_icon_name("audio-input-microphone-symbolic");
    icon.set_pixel_size(30);
    icon.add_css_class("unim-voice-icon");
    icon.set_halign(gtk4::Align::Start);
    icon.set_valign(gtk4::Align::Center);
    icon.set_margin_start(unim_num::f64_to_i32((DOT_AREA - 30.0) / 2.0));
    icon.set_can_target(false);

    let overlay = gtk4::Overlay::new();
    overlay.set_child(Some(&canvas));
    overlay.add_overlay(&icon);
    overlay.set_valign(gtk4::Align::Center);
    (overlay, canvas, icon)
}

/// 큰 막대의 제목·부제: (상자, 제목, 부제).
fn build_texts() -> (gtk4::Box, gtk4::Label, gtk4::Label) {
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
        l.set_can_target(false);
    }
    let texts = gtk4::Box::new(gtk4::Orientation::Vertical, 2);
    texts.set_valign(gtk4::Align::Center);
    texts.append(&title);
    texts.append(&sub);
    (texts, title, sub)
}

impl VoiceBar {
    pub fn new(app: &libadwaita::Application, ev_tx: Sender<VoiceEvent>, cmd_tx: UnboundedSender<VoiceCmd>) -> Self {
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

        let (overlay, canvas, icon) = build_dot();

        let (texts, title, sub) = build_texts();

        let bar = gtk4::Box::new(gtk4::Orientation::Horizontal, 18);
        bar.add_css_class("unim-voice-bar");
        bar.set_size_request(BAR_WIDTH, -1);
        bar.append(&overlay);
        bar.append(&texts);

        // 작은 막대: 마이크 버튼 + 톱니 버튼
        let (mic_btn, mic_img) = round_button("audio-input-microphone-symbolic");
        let (gear_btn, _) = round_button("emblem-system-symbolic");
        let small = gtk4::Box::new(gtk4::Orientation::Horizontal, BUTTON_GAP);
        small.add_css_class("unim-voice-small");
        small.append(&mic_btn);
        small.append(&gear_btn);

        let stack = gtk4::Stack::new();
        stack.set_hhomogeneous(false);
        stack.set_vhomogeneous(false);
        stack.set_transition_type(gtk4::StackTransitionType::None);
        stack.add_named(&small, Some("small"));
        stack.add_named(&bar, Some("big"));
        stack.set_visible_child_name("small");
        no_focus(&stack);
        window.set_child(Some(&stack));

        let usable = prepare_surface(&window, display_server);
        let menu = VoiceMenu::new(app, display_server, usable, ev_tx, cmd_tx.clone());

        let state_path = logic::default_state_file();
        let saved = state_path.as_deref().and_then(logic::load_pos);

        let inner = Rc::new(Inner {
            window,
            stack,
            bar,
            mic_btn,
            mic_img,
            gear_btn,
            big_dot: overlay,
            canvas,
            icon,
            title,
            sub,
            display_server,
            usable,
            state_path,
            menu,
            cmd_tx,
            model: RefCell::new(Model {
                state: "idle".into(),
                bar_visible: true,
                target_ready: true,
                saved,
                ..Model::default()
            }),
        });

        let weak = Rc::downgrade(&inner);
        inner.canvas.set_draw_func(move |_, cr, _w, h| {
            if let Some(inner) = weak.upgrade() {
                draw(&inner.model.borrow(), cr, f64::from(h));
            }
        });

        let this = Self { inner };
        this.install_gestures();

        // 모니터가 늘거나 줄면 기억한 자리를 다시 풀어 안쪽으로 당긴다.
        if let Some(display) = gtk4::gdk::Display::default() {
            let weak = Rc::downgrade(&this.inner);
            display.monitors().connect_items_changed(move |_, _, _, _| {
                if let Some(inner) = weak.upgrade() {
                    inner.model.borrow_mut().center = None;
                    VoiceBar { inner }.place();
                }
            });
        }

        unim_log!(
            "INDICATOR",
            "[VoiceBar] 초기화 — display={:?}, 표시 가능={}",
            display_server,
            usable
        );
        // 작은 막대는 시그널이 없어도 처음부터 보인다(상태 없음 = idle).
        this.render();
        this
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
            VoiceEvent::Target(ready) => {
                let changed = std::mem::replace(&mut self.inner.model.borrow_mut().target_ready, ready) != ready;
                if changed {
                    unim_log!("INDICATOR", "[VoiceBar] 넣을 칸 {}", if ready { "있음" } else { "없음" });
                    self.render_mic();
                }
            }
            VoiceEvent::Level(level, speaking) => {
                let changed = {
                    let mut m = self.inner.model.borrow_mut();
                    m.level = level.clamp(0.0, 1.0);
                    let changed = m.speaking != speaking;
                    m.speaking = speaking;
                    changed
                };
                self.inner.menu.set_level(logic::level_value(level));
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
            VoiceEvent::ModelMissing => {
                unim_log!("INDICATOR", "[VoiceBar] 음성 모델 없음");
                self.show_result((Look::NoModel, String::new()));
            }

            VoiceEvent::Vanished => {
                unim_log!("INDICATOR", "[VoiceBar] unim-voice 사라짐 — 큰 막대 접음");
                {
                    let mut m = self.inner.model.borrow_mut();
                    m.state = "idle".into();
                    m.speaking = false;
                    m.result = None;
                }
                self.inner.menu.set_level(0.0);
                self.render();
            }
            VoiceEvent::Installed(v) => {
                let changed = {
                    let mut m = self.inner.model.borrow_mut();
                    let changed = m.installed != v;
                    m.installed = v;
                    changed
                };
                if changed {
                    unim_log!("INDICATOR", "[VoiceBar] unim-voice 설치됨={}", v);
                    self.render();
                }
            }
            VoiceEvent::Config { key, value } => {
                if key == "voice_bar_visible" {
                    let v = logic::parse_bool(&value, true);
                    let changed = {
                        let mut m = self.inner.model.borrow_mut();
                        let changed = m.bar_visible != v;
                        m.bar_visible = v;
                        changed
                    };
                    unim_log!("INDICATOR", "[VoiceBar] 작은 막대 표시={}", v);
                    if changed {
                        self.render();
                    }
                } else {
                    self.inner.menu.on_config(&key, &value);
                }
            }
            VoiceEvent::MicList(list) => self.inner.menu.on_mic_list(list),
            VoiceEvent::Volume(v) => self.inner.menu.on_volume(v),
            VoiceEvent::Gpu(p) => self.inner.menu.on_gpu(&p),
        }
    }

    /// 입력 결과를 `RESULT_HOLD` 동안 보인다.
    fn show_result(&self, shown: (Look, String)) {
        let shown_look = shown.0;
        let generation = {
            let mut m = self.inner.model.borrow_mut();
            m.result = Some(shown);
            m.result_gen += 1;
            m.result_gen
        };
        let hold = if shown_look == Look::NoModel { NOMODEL_HOLD } else { RESULT_HOLD };
        let this = self.clone();
        glib::timeout_add_local_once(hold, move || {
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
        let (look, mode) = {
            let m = inner.model.borrow();
            let look = logic_look(&m);
            (look, logic::mode_for(look, m.bar_visible && m.installed))
        };
        {
            let mut m = inner.model.borrow_mut();
            m.look = look;
            m.mode = Some(mode);
        }

        if !inner.usable || mode == BarMode::Hidden {
            inner.window.set_visible(false);
            inner.menu.close();
            inner.model.borrow_mut().rect = None;
            return;
        }

        match mode {
            BarMode::Small => inner.stack.set_visible_child_name("small"),
            BarMode::Big(look) => {
                let (title, sub) = match look {
                    Look::Done => {
                        let text =
                            inner.model.borrow().result.as_ref().map(|r| shorten(&r.1)).unwrap_or_default();
                        (t!("voice_done").to_string(), text)
                    }
                    Look::Refused => (t!("voice_refused").to_string(), t!("voice_refused_sub").to_string()),
                    Look::Unclear => (t!("voice_unclear").to_string(), t!("voice_unclear_sub").to_string()),
                    Look::NoModel => (t!("voice_nomodel").to_string(), t!("voice_nomodel_sub").to_string()),
                    Look::NoTarget => (t!("voice_notarget").to_string(), t!("voice_notarget_sub").to_string()),
                    Look::Loading => (t!("voice_loading").to_string(), t!("voice_loading_sub").to_string()),
                    Look::Processing => (t!("voice_processing").to_string(), t!("voice_processing_sub").to_string()),
                    Look::Speaking => (t!("voice_speaking").to_string(), t!("voice_speaking_sub").to_string()),
                    Look::Listening => (t!("voice_listening").to_string(), t!("voice_listening_sub").to_string()),
                };
                for l in [
                    Look::Loading,
                    Look::Listening,
                    Look::Speaking,
                    Look::Processing,
                    Look::Done,
                    Look::Refused,
                    Look::Unclear,
                    Look::NoModel,
                    Look::NoTarget,
                ] {
                    inner.bar.remove_css_class(l.class());
                }
                inner.bar.add_css_class(look.class());
                inner.icon.set_icon_name(Some(look.icon()));
                inner.title.set_text(&title);
                inner.sub.set_text(&sub);
                inner.canvas.queue_draw();
                inner.stack.set_visible_child_name("big");
            }
            BarMode::Hidden => {}
        }

        // 먼저 자리를 잡고(처음이면 창도 만들어진다) 나서 보인다.
        self.place();
        if !inner.window.is_visible() {
            inner.window.set_visible(true);
            self.place();
        }
        if matches!(mode, BarMode::Big(_)) {
            self.start_tick();
        }
    }

    /// 지금 모양의 크기로, 기억한 중심을 지키며 창을 놓는다(화면 밖으로 못 나간다).
    fn place(&self) {
        let inner = &self.inner;
        if !inner.usable || inner.model.borrow().mode.is_none_or(|m| m == BarMode::Hidden) {
            return;
        }
        let mons = Mons::query();
        if mons.infos.is_empty() {
            return;
        }
        let size = window_size(&inner.window);
        let center = {
            let mut m = inner.model.borrow_mut();
            if let Some(c) = m.center { c } else {
                let Some(c) = logic::global_center(m.saved.as_ref(), &mons.infos, SMALL_BAR_H, BOTTOM_MARGIN)
                else {
                    return;
                };
                m.center = Some(c);
                c
            }
        };
        let origin = logic::place_origin(center, size, &mons.infos);
        move_window(&inner.window, inner.display_server, origin, &mons, center);
        let rect = Rect::new(origin.0, origin.1, size.0, size.1);
        inner.model.borrow_mut().rect = Some(rect);
        inner.menu.reposition(rect, &mons);
    }

    /// 중심을 옮기고(화면 안으로 고정) 창을 다시 놓는다. 실제로 쓴 중심을 돌려준다.
    fn move_center(&self, wanted: (i32, i32)) {
        let inner = &self.inner;
        let mons = Mons::query();
        let size = window_size(&inner.window);
        let origin = logic::place_origin(wanted, size, &mons.infos);
        // 고정된 결과를 중심으로 되돌려 둔다 — 안 그러면 화면 가장자리 밖으로 끌고 나간 만큼 되돌아올 때 헛돈다.
        let c = (origin.0 + size.0 / 2, origin.1 + size.1 / 2);
        inner.model.borrow_mut().center = Some(c);
        self.place();
    }

    fn start_tick(&self) {
        {
            let mut m = self.inner.model.borrow_mut();
            if m.timers.ticking {
                return;
            }
            m.timers.ticking = true;
        }
        let this = self.clone();
        glib::timeout_add_local(TICK, move || {
            let inner = &this.inner;
            let big = matches!(inner.model.borrow().mode, Some(BarMode::Big(_)));
            if !inner.window.is_visible() || !big {
                inner.model.borrow_mut().timers.ticking = false;
                return glib::ControlFlow::Break;
            }
            inner.model.borrow_mut().phase += 1;
            inner.canvas.queue_draw();
            glib::ControlFlow::Continue
        });
    }

    // ── 클릭·끌기 ────────────────────────────────────────────────────

    fn install_gestures(&self) {
        let drag = gtk4::GestureDrag::new();
        drag.set_button(1);
        let w = Rc::downgrade(&self.inner);
        drag.connect_drag_begin(move |_, x, y| {
            if let Some(inner) = w.upgrade() {
                VoiceBar { inner }.drag_begin(x, y);
            }
        });
        let w = Rc::downgrade(&self.inner);
        drag.connect_drag_update(move |_, ox, oy| {
            if let Some(inner) = w.upgrade() {
                VoiceBar { inner }.drag_update(ox, oy);
            }
        });
        let w = Rc::downgrade(&self.inner);
        drag.connect_drag_end(move |_, _, _| {
            if let Some(inner) = w.upgrade() {
                VoiceBar { inner }.drag_end(true);
            }
        });
        let w = Rc::downgrade(&self.inner);
        drag.connect_cancel(move |_, _| {
            if let Some(inner) = w.upgrade() {
                VoiceBar { inner }.drag_end(false);
            }
        });
        self.inner.stack.add_controller(drag);
    }

    fn hit_at(&self, x: f64, y: f64) -> Hit {
        let inner = &self.inner;
        let Some(w) = inner.stack.pick(x, y, gtk4::PickFlags::DEFAULT) else { return Hit::Other };
        let within = |p: &gtk4::Widget| w == *p || w.is_ancestor(p);
        if within(inner.mic_btn.upcast_ref()) {
            Hit::Mic
        } else if within(inner.gear_btn.upcast_ref()) {
            Hit::Gear
        } else if within(inner.big_dot.upcast_ref()) {
            Hit::BigDot
        } else {
            Hit::Other
        }
    }

    fn set_pressed(&self, hit: Hit, on: bool) {
        let w = match hit {
            Hit::Mic => &self.inner.mic_btn,
            Hit::Gear => &self.inner.gear_btn,
            _ => return,
        };
        if on {
            w.add_css_class("pressed");
        } else {
            w.remove_css_class("pressed");
        }
    }

    fn drag_begin(&self, x: f64, y: f64) {
        let hit = self.hit_at(x, y);
        let start_ptr = pointer_root(self.inner.display_server);
        let start_center = {
            let m = self.inner.model.borrow();
            m.center
                .or_else(|| m.rect.map(|r| (r.x + r.w / 2, r.y + r.h / 2)))
                .unwrap_or((0, 0))
        };
        self.inner.model.borrow_mut().drag = Some(DragSession {
            tracker: DragTracker::new(),
            hit,
            start_ptr,
            start_center,
            waiting: false,
        });
        self.set_pressed(hit, true);
        // 막대를 만지는 중에는 톱니 창이 자동으로 닫히지 않게 한다.
        self.inner.menu.touch();
    }

    fn drag_update(&self, ox: f64, oy: f64) {
        let inner = &self.inner;
        // 세션을 잠깐 꺼내 쓴다 — 아래에서 모델을 다시 빌리므로.
        let Some(mut s) = inner.model.borrow_mut().drag.take() else { return };
        let next_center = if let Some(sp) = s.start_ptr {
            // X11: 루트 포인터로 계산한다(창이 움직여도 흔들리지 않는다).
            let mons = Mons::query();
            let scale = mons
                .index_at(s.start_center)
                .map_or(1.0, |i| f64::from(mons.geoms[i].scale))
                .max(1.0);
            pointer_root(inner.display_server).and_then(|cur| {
                let dx = f64::from(cur.0 - sp.0) / scale;
                let dy = f64::from(cur.1 - sp.1) / scale;
                s.tracker
                    .update(dx, dy)
                    .then(|| (s.start_center.0 + unim_num::f64_to_i32(dx.round()), s.start_center.1 + unim_num::f64_to_i32(dy.round())))
            })
        } else {
            // Wayland: 오프셋은 창 기준이라 창을 옮기면 같이 변한다 → 증분으로 옮기고,
            // 컴포지터가 반영할 때까지(다음 프레임) 새 오프셋을 받지 않는다.
            let dragging = s.tracker.update(ox, oy);
            if dragging && !s.waiting {
                let cur = inner.model.borrow().center.unwrap_or(s.start_center);
                Some((cur.0 + unim_num::f64_to_i32(ox.round()), cur.1 + unim_num::f64_to_i32(oy.round())))
            } else {
                None
            }
        };
        let moved = next_center.is_some();
        if s.start_ptr.is_none() && moved {
            s.waiting = true;
        }
        inner.model.borrow_mut().drag = Some(s);
        if let Some(c) = next_center {
            self.move_center(c);
            if moved && inner.display_server != DisplayServer::X11 {
                let w = Rc::downgrade(inner);
                inner.window.add_tick_callback(move |_, _| {
                    if let Some(inner) = w.upgrade()
                        && let Some(s) = inner.model.borrow_mut().drag.as_mut() {
                            s.waiting = false;
                        }
                    glib::ControlFlow::Break
                });
            }
        }
    }

    fn drag_end(&self, completed: bool) {
        let inner = &self.inner;
        let Some(s) = inner.model.borrow_mut().drag.take() else { return };
        self.set_pressed(s.hit, false);
        if s.tracker.is_dragging() {
            self.save_position();
            return;
        }
        if !completed {
            return;
        }
        // 모델 없음 안내가 떠 있으면 톱니 말고 어디를 눌러도 설정을 연다.
        let nomodel = inner.model.borrow().result.as_ref().is_some_and(|r| r.0 == Look::NoModel);
        if nomodel && s.hit != Hit::Gear {
            open_settings();
            {
                let mut m = inner.model.borrow_mut();
                m.result = None;
                m.result_gen += 1;
            }
            self.render();
            return;
        }
        match s.hit {
            // 작은 막대는 꺼져 있을 때만 보이니 이 누름은 늘 켜기다 — 넣을 칸이 없으면 켜지 않고 알린다.
            // 큰 막대 동그라미도 꺼진 채 결과만 보이는 중이면 켜기다.
            Hit::Mic | Hit::BigDot
                if !inner.model.borrow().target_ready && inner.model.borrow().state == "idle" =>
            {
                unim_log!("INDICATOR", "[VoiceBar] 넣을 칸 없이 마이크 누름 — 켜지 않음");
                self.show_result((Look::NoTarget, String::new()));
            }
            Hit::Mic | Hit::BigDot => {
                let _ = inner.cmd_tx.send(VoiceCmd::Toggle);
            }
            Hit::Gear => self.toggle_menu(),
            Hit::Other => {}
        }
    }

    /// 끌기가 끝나면 자리를 파일에 기억한다(임시 파일 + rename).
    fn save_position(&self) {
        let inner = &self.inner;
        let Some(center) = inner.model.borrow().center else { return };
        let mons = Mons::query();
        let Some(pos) = logic::to_saved(center, &mons.infos) else { return };
        inner.model.borrow_mut().saved = Some(pos.clone());
        if let Some(path) = &inner.state_path {
            match logic::save_pos(path, &pos) {
                Ok(()) => unim_log!("INDICATOR", "[VoiceBar] 자리 저장 ({},{}) {:?}", pos.x, pos.y, pos.monitor),
                Err(e) => unim_log!("INDICATOR", "[VoiceBar] 자리 저장 실패: {}", e),
            }
        }
    }

    // ── 톱니 창 ──────────────────────────────────────────────────────

    /// 작은 막대 마이크 모양: 넣을 칸이 없으면 사선 그은 마이크·붉은색(색만으로 알리지 않는다).
    fn render_mic(&self) {
        let inner = &self.inner;
        let ready = inner.model.borrow().target_ready;
        inner.mic_img.set_icon_name(Some(if ready {
            "audio-input-microphone-symbolic"
        } else {
            "microphone-disabled-symbolic"
        }));
        if ready {
            inner.mic_btn.remove_css_class("blocked");
        } else {
            inner.mic_btn.add_css_class("blocked");
        }
    }

    fn toggle_menu(&self) {
        let inner = &self.inner;
        if inner.menu.is_open() {
            inner.menu.close();
            inner.gear_btn.remove_css_class("active");
            return;
        }
        let Some(rect) = inner.model.borrow().rect else { return };
        let mons = Mons::query();
        inner.menu.open(rect, &mons);
        inner.gear_btn.add_css_class("active");
        self.watch_menu_idle();
    }

    /// 톱니 창이 열려 있는 동안 1초마다 본다 — 입력 없이 오래되면 닫는다(듣는 중에는 소리 크기를 보며 조절하니 안 닫는다).
    fn watch_menu_idle(&self) {
        {
            let mut m = self.inner.model.borrow_mut();
            if m.timers.menu_watch {
                return;
            }
            m.timers.menu_watch = true;
        }
        let this = self.clone();
        glib::timeout_add_seconds_local(1, move || {
            let inner = &this.inner;
            if !inner.menu.is_open() {
                inner.gear_btn.remove_css_class("active");
                inner.model.borrow_mut().timers.menu_watch = false;
                return glib::ControlFlow::Break;
            }
            let busy = inner.model.borrow().state != "idle";
            if !busy && inner.menu.idle_secs() >= logic::MENU_IDLE_CLOSE_SECS {
                inner.menu.close();
                inner.gear_btn.remove_css_class("active");
                inner.model.borrow_mut().timers.menu_watch = false;
                return glib::ControlFlow::Break;
            }
            glib::ControlFlow::Continue
        });
    }
}

/// 설정 앱(`unim-settings`)을 띄운다.
fn open_settings() {
    match std::process::Command::new("unim-settings").spawn() {
        Ok(mut child) => {
            // 끝난 뒤 좀비로 남지 않게 따로 거둔다.
            std::thread::spawn(move || {
                let _ = child.wait();
            });
        }
        Err(e) => unim_log!("INDICATOR", "[VoiceBar] unim-settings 실행 실패: {}", e),
    }
}

fn logic_look(m: &Model) -> Option<Look> {
    look_for(&m.state, m.speaking, m.result.as_ref().map(|r| r.0))
}

fn animations_enabled() -> bool {
    gtk4::Settings::default()
        .is_none_or(|s| s.is_gtk_enable_animations())
}

/// 동그라미와 소리 막대를 그린다. 움직임 공식은 확장 `voice_bar.js` `_tick()` 과 같다.
#[allow(clippy::many_single_char_names, reason = "좌표·크기(x·y·w·h)와 짧은 수식 변수는 관례 이름이 더 읽기 쉽다")]
fn draw(m: &Model, cr: &gtk4::cairo::Context, height: f64) {
    let Some(look) = m.look else { return };
    let (r, g, b) = look.color();
    let p = unim_num::u64_to_f64(m.phase);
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
        let fi = unim_num::usize_to_f64(i);
        let h = if !animate {
            METER_MIN + (METER_MAX - METER_MIN) * 0.3 * shape
        } else if look == Look::Processing {
            // 물결 — 가운데서 바깥으로 흐른다.
            METER_MIN + f64::midpoint((p * 0.5 - (fi - 3.0).abs() * 0.9).sin(), 1.0) * (METER_MAX * 0.55)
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

#[allow(clippy::many_single_char_names, reason = "좌표·크기(x·y·w·h)와 짧은 수식 변수는 관례 이름이 더 읽기 쉽다")]
fn rounded_rect(cr: &gtk4::cairo::Context, x: f64, y: f64, w: f64, h: f64, r: f64) {
    use std::f64::consts::{FRAC_PI_2, PI};

    let r = r.min(w / 2.0).min(h / 2.0);
    cr.new_sub_path();
    cr.arc(x + w - r, y + r, r, -FRAC_PI_2, 0.0);
    cr.arc(x + w - r, y + h - r, r, 0.0, FRAC_PI_2);
    cr.arc(x + r, y + h - r, r, FRAC_PI_2, PI);
    cr.arc(x + r, y + r, r, PI, PI + FRAC_PI_2);
    cr.close_path();
}

/// 막대 CSS — 확장 stylesheet.css 의 `.unim-voice-*` 와 같은 값.
pub fn voice_css() -> &'static str {
    r"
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
.unim-voice-nomodel    { border-color: #fab387; }
.unim-voice-notarget   { border-color: #fab387; }

/* 작은 막대 — 마이크·톱니 둥근 버튼 둘(48px, 간격 8px) */
.unim-voice-small {
    background-color: rgba(24, 24, 37, 0.85);
    border: 2px solid #45475a;
    border-radius: 32px;
    padding: 6px;
}
.unim-voice-btn {
    background-color: #45475a;
    color: #cdd6f4;
    border-radius: 24px;
    min-width: 48px;
    min-height: 48px;
}
.unim-voice-btn:hover { background-color: #585b70; }
.unim-voice-btn.pressed { background-color: #6c7086; }
.unim-voice-btn.active { background-color: #89b4fa; color: #11111b; }
/* 넣을 칸 없음 — 사선 그은 마이크를 붉게(render_mic). */
.unim-voice-btn.blocked { color: #f38ba8; }

/* 톱니 창 */
window.unim-voice-menu-window { background: transparent; box-shadow: none; }
.unim-voice-menu {
    background-color: #181825;
    color: #cdd6f4;
    border: 2px solid #45475a;
    border-radius: 20px;
    padding: 10px 14px;
}
.unim-voice-menu-caption { font-size: 14px; font-weight: bold; color: #a6adc8; margin-top: 8px; min-height: 32px; }
.unim-voice-menu checkbutton { min-height: 48px; padding: 0 6px; font-size: 16px; }
.unim-voice-menu checkbutton:hover { background-color: #313244; border-radius: 12px; }
.unim-voice-menu checkbutton radio { min-width: 22px; min-height: 22px; }
.unim-voice-menu-row { min-height: 48px; font-size: 16px; }
.unim-voice-menu scale { min-height: 48px; }
.unim-voice-menu scale trough { min-height: 10px; }
.unim-voice-menu scale slider { min-width: 28px; min-height: 28px; }
.unim-voice-menu levelbar { min-height: 14px; }
.unim-voice-menu switch { min-width: 64px; min-height: 32px; }
"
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
        assert_eq!(look_for("idle", false, Some(Look::NoModel)), Some(Look::NoModel));
        assert_eq!(Look::NoModel.class(), "unim-voice-nomodel");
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
        assert!(!Look::NoModel.shows_meter());
    }
}
