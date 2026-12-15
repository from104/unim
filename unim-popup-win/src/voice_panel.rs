//! 톱니 패널 — 마이크 고르기·마이크 볼륨·지금 소리 크기·신호음·연산 장치.
//!
//! Linux `voice_menu.rs`/`voice_panel.js` 와 같은 구성. 키보드 포커스를 가져가는 컨트롤은 쓰지 않는다 —
//! 모든 행은 직접 그린 사각형이고 마우스(발 마우스)만으로 눌린다. 항목 높이 48px 이상.
//! 설정은 UNIM 설정 파일(`engine.voice.*`)에 쓰고 곧바로 음성에 `reload_config` 를 보낸다.
//! 마이크 볼륨은 고른 캡처 장치의 `IAudioEndpointVolume` 을 직접 만진다.
//! 마이크 목록은 `<InstallDir>\unim-voice.exe --list-mics`(줄마다 `id<TAB>name<TAB>default`)로 얻는다.

use std::cell::RefCell;
use std::os::windows::process::CommandExt;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use windows::core::{w, PCWSTR};
use windows::Win32::Foundation::{COLORREF, HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::Media::Audio::Endpoints::IAudioEndpointVolume;
use windows::Win32::Media::Audio::{eCapture, eConsole, IMMDeviceEnumerator, MMDeviceEnumerator};
use windows::Win32::System::Com::{
    CoCreateInstance, CoInitializeEx, CLSCTX_ALL, COINIT_APARTMENTTHREADED,
};
use windows::Win32::UI::Input::KeyboardAndMouse::{GetCapture, ReleaseCapture, SetCapture};
use windows::Win32::UI::WindowsAndMessaging::*;

use crate::logln;
use crate::render;
use crate::voice_bar::{fill_circle, fill_round, rgb};
use crate::voice_logic::{self as logic, MicEntry, Rect, MENU_IDLE_CLOSE_SECS};

const CLASS_NAME: PCWSTR = w!("UNIM_VoicePanelWnd");
const TIMER_IDLE: usize = 0x7811;
const WM_MIC_LIST: u32 = WM_APP + 10;
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

// 논리 px
const PANEL_W: i32 = 340;
const PAD: i32 = 14;
const BORDER: i32 = 2;
const ROW_H: i32 = 48;
const CAP_H: i32 = 32;
const LEVEL_H: i32 = 14;
const MAX_MIC_ROWS: usize = 8;
const GAP: i32 = 8;

const COL_BG: u32 = 0x181825;
const COL_BORDER: u32 = 0x45475a;
const COL_TEXT: u32 = 0xcdd6f4;
const COL_SUB: u32 = 0xa6adc8;
const COL_TRACK: u32 = 0x313244;
const COL_BTN: u32 = 0x45475a;
const COL_ACTIVE: u32 = 0x89b4fa;
const COL_DARK: u32 = 0x11111b;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Kind {
    /// 0 = 시스템 기본, 1.. = 목록
    Mic(usize),
    Slider,
    Beep,
    Backend(usize),
}

struct Item {
    kind: Kind,
    rect: RECT,
}

#[derive(Default)]
struct Panel {
    hwnd: Option<HWND>,
    open: bool,
    mics: Vec<MicEntry>,
    mic_sel: String,
    volume: Option<u32>,
    beep: bool,
    backend: String,
    level: f64,
    scale: f64,
    last_touch: Option<Instant>,
    down: Option<Kind>,
    slider_drag: bool,
    anchor: Option<Rect>,
}

thread_local! {
    static PANEL: RefCell<Panel> = RefCell::new(Panel { scale: 1.0, backend: "auto".into(), ..Default::default() });
}

const BACKENDS: [(&str, &str); 3] = [("auto", "자동"), ("gpu", "GPU"), ("cpu", "CPU")];

/// 연산 장치 버튼 글 — 자동만 UI 언어 따라 바뀐다(Linux `voice_backend_auto` 와 같음).
fn backend_label(i: usize) -> &'static str {
    if i == 0 {
        logic::pick(logic::ui_ko(), "자동", "Auto")
    } else {
        BACKENDS[i].1
    }
}

// ── 입구 ───────────────────────────────────────────────────────────────

pub fn is_open() -> bool {
    PANEL.with(|p| p.borrow().open)
}

pub fn touch() {
    PANEL.with(|p| p.borrow_mut().last_touch = Some(Instant::now()));
}

pub fn set_level(level: f64) {
    let hwnd = PANEL.with(|p| {
        let mut p = p.borrow_mut();
        p.level = level;
        if p.open {
            p.hwnd
        } else {
            None
        }
    });
    if let Some(h) = hwnd {
        unsafe {
            let _ = InvalidateRect(Some(h), None, false);
        }
    }
}

pub fn toggle() {
    logln!("voice_panel: toggle open={}", is_open());
    if is_open() {
        close();
    } else {
        open();
    }
}

pub fn close() {
    let hwnd = PANEL.with(|p| {
        let mut p = p.borrow_mut();
        if !p.open {
            return None;
        }
        p.open = false;
        p.down = None;
        p.slider_drag = false;
        p.hwnd
    });
    if let Some(h) = hwnd {
        unsafe {
            let _ = KillTimer(Some(h), TIMER_IDLE);
            // ReleaseCapture 는 스레드 전체의 캡처를 푼다 — 막대가 누른 채 끌기·클릭 중이면(캡처 주인이 막대)
            // 그 제스처가 통째로 날아가 다음 클릭이 어긋난다. 패널이 쥔 캡처만 푼다.
            if GetCapture() == h {
                let _ = ReleaseCapture();
            }
            let _ = ShowWindow(h, SW_HIDE);
        }
        crate::voice_bar::set_panel_open(false);
    }
}

/// 막대가 움직이거나 크기가 바뀌면 열린 패널을 따라 붙인다.
pub fn reposition(bar: Rect) {
    let hwnd = PANEL.with(|p| {
        let mut p = p.borrow_mut();
        p.anchor = Some(bar);
        if p.open {
            p.hwnd
        } else {
            None
        }
    });
    if let Some(h) = hwnd {
        unsafe { place(h) };
    }
}

fn open() {
    let Some(bar) = crate::voice_bar::current_rect() else {
        return;
    };
    unsafe {
        let hwnd = match ensure_window() {
            Some(h) => h,
            None => return,
        };
        // 설정 읽기.
        let cfg = unim::config::Config::load_from_default_path();
        let v = &cfg.engine.voice;
        let mic = v.microphone.clone();
        let beep = v.beep;
        let backend = v.backend.as_str().to_string();
        let vol = read_volume(&mic);
        PANEL.with(|p| {
            let mut p = p.borrow_mut();
            p.open = true;
            p.mic_sel = mic;
            p.beep = beep;
            p.backend = backend;
            p.volume = vol;
            p.anchor = Some(bar);
            p.last_touch = Some(Instant::now());
        });
        place(hwnd);
        let _ = ShowWindow(hwnd, SW_SHOWNOACTIVATE);
        SetTimer(Some(hwnd), TIMER_IDLE, 1000, None);
        let _ = InvalidateRect(Some(hwnd), None, false);
    }
    crate::voice_bar::set_panel_open(true);
    spawn_mic_list(PANEL.with(|p| p.borrow().hwnd));
}

unsafe fn ensure_window() -> Option<HWND> {
    if let Some(h) = PANEL.with(|p| p.borrow().hwnd) {
        return Some(h);
    }
    let hinstance = windows::Win32::System::LibraryLoader::GetModuleHandleW(None).ok()?;
    let wc = WNDCLASSEXW {
        cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
        style: CS_HREDRAW | CS_VREDRAW,
        lpfnWndProc: Some(wnd_proc),
        hInstance: hinstance.into(),
        hCursor: LoadCursorW(None, IDC_ARROW).unwrap_or_default(),
        lpszClassName: CLASS_NAME,
        ..Default::default()
    };
    if RegisterClassExW(&wc) == 0 {
        logln!(
            "voice_panel: RegisterClassExW failed err={:?}",
            windows::Win32::Foundation::GetLastError()
        );
    }
    let hwnd = CreateWindowExW(
        WS_EX_NOACTIVATE | WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_LAYERED,
        CLASS_NAME,
        w!("unim-voice-panel"),
        WS_POPUP,
        0,
        0,
        10,
        10,
        None,
        None,
        Some(hinstance.into()),
        None,
    )
    .ok()?;
    let _ = SetLayeredWindowAttributes(hwnd, COLORREF(0), 245, LWA_ALPHA);
    PANEL.with(|p| p.borrow_mut().hwnd = Some(hwnd));
    Some(hwnd)
}

// ── 마이크 목록(작업 스레드) ────────────────────────────────────────────

/// 작업 스레드가 만든 마이크 목록을 UI 스레드로 넘기는 칸. 메시지에는 포인터를 싣지 않는다 —
/// `WM_APP` 계열 메시지는 같은 데스크톱의 아무 프로세스나 보낼 수 있어, lParam 을 포인터로
/// 믿으면 임의 주소를 해제하게 된다. 창이 먼저 닫혀도 다음 목록이 덮어써 누수가 없다.
static MIC_LIST_SLOT: std::sync::Mutex<Option<Vec<MicEntry>>> = std::sync::Mutex::new(None);

fn spawn_mic_list(hwnd: Option<HWND>) {
    let Some(hwnd) = hwnd else { return };
    let raw = hwnd.0 as isize;
    std::thread::spawn(move || {
        let list = run_list_mics();
        *MIC_LIST_SLOT.lock().unwrap() = Some(list);
        unsafe {
            let _ = PostMessageW(Some(HWND(raw as *mut _)), WM_MIC_LIST, WPARAM(0), LPARAM(0));
        }
    });
}

fn run_list_mics() -> Vec<MicEntry> {
    let Some(exe) = crate::voice_proc::exe_path() else {
        return Vec::new();
    };
    let out = Command::new(exe)
        .arg("--list-mics")
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .creation_flags(CREATE_NO_WINDOW)
        .output();
    match out {
        Ok(o) => logic::parse_mic_list(&String::from_utf8_lossy(&o.stdout)),
        Err(e) => {
            logln!("voice_panel: --list-mics failed ({e})");
            Vec::new()
        }
    }
}

// ── 설정·볼륨 ───────────────────────────────────────────────────────────

fn update_cfg(f: impl FnOnce(&mut unim::config::VoiceConfig)) {
    let mut cfg = unim::config::Config::load_from_default_path();
    f(&mut cfg.engine.voice);
    match cfg.save_to_default_path() {
        Ok(()) => crate::voice_hub::send_reload_config(),
        Err(e) => logln!("voice_panel: config save failed ({e})"),
    }
}

unsafe fn endpoint(id: &str) -> Option<IAudioEndpointVolume> {
    // 스레드당 한 번만 초기화한다. 돌려주는 인터페이스가 함수 밖에서 살아 있어 여기서
    // 풀 수 없고, 매번 부르면 슬라이더를 끌 때마다 초기화 횟수만 쌓인다.
    thread_local! {
        static COM_READY: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    }
    if !COM_READY.with(|c| c.get()) {
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        COM_READY.with(|c| c.set(true));
    }
    let en: IMMDeviceEnumerator = CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL).ok()?;
    let dev = if id.is_empty() {
        en.GetDefaultAudioEndpoint(eCapture, eConsole).ok()?
    } else {
        let wid: Vec<u16> = id.encode_utf16().chain(std::iter::once(0)).collect();
        en.GetDevice(PCWSTR(wid.as_ptr())).ok()?
    };
    dev.Activate::<IAudioEndpointVolume>(CLSCTX_ALL, None).ok()
}

fn read_volume(id: &str) -> Option<u32> {
    unsafe {
        let ep = endpoint(id)?;
        let v = ep.GetMasterVolumeLevelScalar().ok()?;
        Some((v * 100.0).round().clamp(0.0, 100.0) as u32)
    }
}

fn write_volume(id: &str, pct: u32) {
    unsafe {
        if let Some(ep) = endpoint(id) {
            let _ = ep.SetMasterVolumeLevelScalar(pct.min(100) as f32 / 100.0, std::ptr::null());
        }
    }
}

// ── 배치 ───────────────────────────────────────────────────────────────

/// 마이크 행 목록(0 = 시스템 기본). 고른 장치가 목록에 없으면(뽑힘) 한 줄 더한다.
fn mic_rows(p: &Panel) -> Vec<(String, String)> {
    let mut rows = vec![(String::new(), logic::pick(logic::ui_ko(), "시스템 기본", "System default").to_string())];
    for m in p.mics.iter().take(MAX_MIC_ROWS - 1) {
        rows.push((m.id.clone(), m.name.clone()));
    }
    if !p.mic_sel.is_empty() && !rows.iter().any(|r| r.0 == p.mic_sel) {
        rows.push((p.mic_sel.clone(), p.mic_sel.clone()));
    }
    rows
}

struct Layout {
    items: Vec<Item>,
    captions: Vec<(&'static str, RECT)>,
    level_rect: RECT,
    height: i32,
}

fn layout(p: &Panel) -> Layout {
    let sc = p.scale.max(1.0);
    let s = |v: i32| render::s(v, sc);
    let x0 = s(BORDER + PAD);
    let x1 = s(PANEL_W) - s(BORDER + PAD);
    let mut y = s(BORDER + PAD / 2);
    let mut items = Vec::new();
    let mut captions = Vec::new();
    let mut cap = |label: &'static str, y: &mut i32| {
        captions.push((
            label,
            RECT {
                left: x0,
                top: *y,
                right: x1,
                bottom: *y + s(CAP_H),
            },
        ));
        *y += s(CAP_H);
    };
    cap(logic::pick(logic::ui_ko(), "마이크", "Microphone"), &mut y);
    for i in 0..mic_rows(p).len() {
        items.push(Item {
            kind: Kind::Mic(i),
            rect: RECT {
                left: x0,
                top: y,
                right: x1,
                bottom: y + s(ROW_H),
            },
        });
        y += s(ROW_H);
    }
    cap(logic::pick(logic::ui_ko(), "마이크 볼륨", "Microphone volume"), &mut y);
    items.push(Item {
        kind: Kind::Slider,
        rect: RECT {
            left: x0,
            top: y,
            right: x1,
            bottom: y + s(ROW_H),
        },
    });
    y += s(ROW_H);
    cap(logic::pick(logic::ui_ko(), "지금 소리 크기", "Current sound level"), &mut y);
    let level_rect = RECT {
        left: x0,
        top: y + s(8),
        right: x1,
        bottom: y + s(8) + s(LEVEL_H),
    };
    y += s(LEVEL_H + 16);
    items.push(Item {
        kind: Kind::Beep,
        rect: RECT {
            left: x0,
            top: y,
            right: x1,
            bottom: y + s(ROW_H),
        },
    });
    y += s(ROW_H);
    cap(logic::pick(logic::ui_ko(), "연산 장치", "Compute device"), &mut y);
    let seg_w = (x1 - x0 - s(GAP) * 2) / 3;
    for i in 0..3 {
        let l = x0 + i as i32 * (seg_w + s(GAP));
        items.push(Item {
            kind: Kind::Backend(i),
            rect: RECT {
                left: l,
                top: y,
                right: l + seg_w,
                bottom: y + s(ROW_H),
            },
        });
    }
    y += s(ROW_H);
    let height = y + s(BORDER + PAD / 2);
    // captions 가 cap 클로저에 빌려진 상태라 여기서 꺼낸다.
    Layout {
        items,
        captions,
        level_rect,
        height,
    }
}

unsafe fn place(hwnd: HWND) {
    let Some(anchor) = PANEL.with(|p| p.borrow().anchor) else {
        return;
    };
    let mons = crate::voice_bar::monitors();
    let sc = crate::voice_bar::scale_at(anchor.x + anchor.w / 2, anchor.y + anchor.h / 2);
    let height = PANEL.with(|p| {
        let mut p = p.borrow_mut();
        p.scale = sc;
        layout(&p).height
    });
    let size = (render::s(PANEL_W, sc), height);
    let origin = logic::menu_origin(&anchor, size, &mons, render::s(GAP, sc));
    let _ = SetWindowPos(
        hwnd,
        Some(HWND_TOPMOST),
        origin.0,
        origin.1,
        size.0,
        size.1,
        SWP_NOACTIVATE,
    );
    let radius = render::s(20, sc);
    let rgn = CreateRoundRectRgn(0, 0, size.0 + 1, size.1 + 1, radius * 2, radius * 2);
    let _ = SetWindowRgn(hwnd, Some(rgn), true);
}

// ── 도색 ────────────────────────────────────────────────────────────────

unsafe fn paint(hdc: HDC, w: i32, h: i32) {
    PANEL.with(|p| {
        let p = p.borrow();
        let sc = p.scale.max(1.0);
        let s = |v: i32| render::s(v, sc);
        let full = RECT {
            left: 0,
            top: 0,
            right: w,
            bottom: h,
        };
        fill_round(hdc, &full, s(20), COL_BG, Some((COL_BORDER, s(BORDER))));
        let lay = layout(&p);

        let fcap = render::make_font(14, sc, true);
        let frow = render::make_font(16, sc, false);
        let old = SelectObject(hdc, fcap.into());
        for (label, rc) in &lay.captions {
            render::draw_text(
                hdc,
                label,
                rc,
                rgb(COL_SUB),
                DT_LEFT | DT_BOTTOM | DT_SINGLELINE | DT_NOPREFIX,
            );
        }
        SelectObject(hdc, frow.into());
        let rows = mic_rows(&p);
        for it in &lay.items {
            let r = it.rect;
            let cy = (r.top + r.bottom) / 2;
            match it.kind {
                Kind::Mic(i) => {
                    let sel = rows.get(i).is_some_and(|row| row.0 == p.mic_sel);
                    radio(hdc, r.left + s(14), cy, s(11), sel);
                    let tr = RECT {
                        left: r.left + s(36),
                        top: r.top,
                        right: r.right,
                        bottom: r.bottom,
                    };
                    let label = rows.get(i).map(|row| row.1.as_str()).unwrap_or("");
                    render::draw_text(
                        hdc,
                        label,
                        &tr,
                        rgb(COL_TEXT),
                        DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS | DT_NOPREFIX,
                    );
                }
                Kind::Slider => {
                    let (tl, trr) = slider_span(&r, sc);
                    let track_h = s(10);
                    let tr = RECT {
                        left: tl,
                        top: cy - track_h / 2,
                        right: trr,
                        bottom: cy + track_h / 2,
                    };
                    fill_round(hdc, &tr, track_h / 2, COL_BTN, None);
                    match p.volume {
                        Some(v) => {
                            let fx = tl + (trr - tl) * v as i32 / 100;
                            let fr = RECT {
                                left: tl,
                                top: tr.top,
                                right: fx.max(tl + track_h),
                                bottom: tr.bottom,
                            };
                            fill_round(hdc, &fr, track_h / 2, COL_ACTIVE, None);
                            fill_circle(hdc, fx, cy, s(14), COL_TEXT);
                            let pr = RECT {
                                left: trr + s(14),
                                top: r.top,
                                right: r.right,
                                bottom: r.bottom,
                            };
                            render::draw_text(
                                hdc,
                                &format!("{v}%"),
                                &pr,
                                rgb(COL_TEXT),
                                DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX,
                            );
                        }
                        None => {
                            let pr = RECT {
                                left: trr + s(14),
                                top: r.top,
                                right: r.right,
                                bottom: r.bottom,
                            };
                            render::draw_text(
                                hdc,
                                "—",
                                &pr,
                                rgb(COL_SUB),
                                DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX,
                            );
                        }
                    }
                }
                Kind::Beep => {
                    let tr = RECT {
                        left: r.left + s(6),
                        top: r.top,
                        right: r.right - s(80),
                        bottom: r.bottom,
                    };
                    render::draw_text(
                        hdc,
                        logic::pick(logic::ui_ko(), "신호음", "Beep sounds"),
                        &tr,
                        rgb(COL_TEXT),
                        DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX,
                    );
                    let (sw, sh) = (s(64), s(32));
                    let sr = RECT {
                        left: r.right - sw,
                        top: cy - sh / 2,
                        right: r.right,
                        bottom: cy - sh / 2 + sh,
                    };
                    fill_round(
                        hdc,
                        &sr,
                        sh / 2,
                        if p.beep { COL_ACTIVE } else { COL_BTN },
                        None,
                    );
                    let kx = if p.beep {
                        sr.right - sh / 2
                    } else {
                        sr.left + sh / 2
                    };
                    fill_circle(
                        hdc,
                        kx,
                        cy,
                        sh / 2 - s(4),
                        if p.beep { COL_DARK } else { COL_TEXT },
                    );
                }
                Kind::Backend(i) => {
                    let value = BACKENDS[i].0;
                    let label = backend_label(i);
                    let sel = p.backend == value;
                    let rr = RECT {
                        left: r.left,
                        top: r.top + s(4),
                        right: r.right,
                        bottom: r.bottom - s(4),
                    };
                    fill_round(
                        hdc,
                        &rr,
                        s(12),
                        if sel { COL_ACTIVE } else { COL_BTN },
                        None,
                    );
                    render::draw_text(
                        hdc,
                        label,
                        &rr,
                        rgb(if sel { COL_DARK } else { COL_TEXT }),
                        DT_CENTER | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX,
                    );
                }
            }
        }
        SelectObject(hdc, old);
        let _ = DeleteObject(fcap.into());
        let _ = DeleteObject(frow.into());

        // 지금 소리 크기.
        let lr = lay.level_rect;
        fill_round(hdc, &lr, (lr.bottom - lr.top) / 2, COL_TRACK, None);
        let fw = ((lr.right - lr.left) as f64 * p.level.clamp(0.0, 1.0)) as i32;
        if fw > 0 {
            let fr = RECT {
                left: lr.left,
                top: lr.top,
                right: lr.left + fw.max(lr.bottom - lr.top),
                bottom: lr.bottom,
            };
            fill_round(hdc, &fr, (lr.bottom - lr.top) / 2, COL_ACTIVE, None);
        }
    });
}

unsafe fn radio(hdc: HDC, cx: i32, cy: i32, r: i32, selected: bool) {
    fill_circle(hdc, cx, cy, r, COL_BTN);
    if selected {
        fill_circle(hdc, cx, cy, r - r / 3, COL_ACTIVE);
    }
}

/// 슬라이더 트랙의 가로 범위(오른쪽에 % 글자 자리를 남긴다).
fn slider_span(r: &RECT, sc: f64) -> (i32, i32) {
    (r.left + render::s(16, sc), r.right - render::s(64, sc))
}

// ── 마우스 ──────────────────────────────────────────────────────────────

fn lparam_xy(lp: LPARAM) -> (i32, i32) {
    (
        (lp.0 & 0xffff) as i16 as i32,
        ((lp.0 >> 16) & 0xffff) as i16 as i32,
    )
}

fn hit(x: i32, y: i32) -> Option<Kind> {
    PANEL.with(|p| {
        let p = p.borrow();
        layout(&p)
            .items
            .iter()
            .find(|it| {
                x >= it.rect.left && x < it.rect.right && y >= it.rect.top && y < it.rect.bottom
            })
            .map(|it| it.kind)
    })
}

fn slider_value_at(x: i32) -> Option<u32> {
    PANEL.with(|p| {
        let p = p.borrow();
        let sc = p.scale.max(1.0);
        let lay = layout(&p);
        let it = lay.items.iter().find(|i| i.kind == Kind::Slider)?;
        let (l, r) = slider_span(&it.rect, sc);
        if r <= l {
            return None;
        }
        Some(
            (((x - l) as f64 / (r - l) as f64) * 100.0)
                .round()
                .clamp(0.0, 100.0) as u32,
        )
    })
}

unsafe fn set_volume_from_x(hwnd: HWND, x: i32) {
    let Some(v) = slider_value_at(x) else { return };
    let mic = PANEL.with(|p| {
        let mut p = p.borrow_mut();
        p.volume = Some(v);
        p.mic_sel.clone()
    });
    write_volume(&mic, v);
    let _ = InvalidateRect(Some(hwnd), None, false);
}

unsafe fn on_down(hwnd: HWND, lp: LPARAM) {
    touch();
    let (x, y) = lparam_xy(lp);
    let k = hit(x, y);
    PANEL.with(|p| p.borrow_mut().down = k);
    if k == Some(Kind::Slider) {
        PANEL.with(|p| p.borrow_mut().slider_drag = true);
        SetCapture(hwnd);
        set_volume_from_x(hwnd, x);
    }
}

unsafe fn on_move(hwnd: HWND, lp: LPARAM) {
    if PANEL.with(|p| p.borrow().slider_drag) {
        touch();
        set_volume_from_x(hwnd, lparam_xy(lp).0);
    }
}

unsafe fn on_up(hwnd: HWND, lp: LPARAM) {
    touch();
    let (x, y) = lparam_xy(lp);
    let (down, was_drag) = PANEL.with(|p| {
        let mut p = p.borrow_mut();
        let r = (p.down.take(), p.slider_drag);
        p.slider_drag = false;
        r
    });
    if was_drag {
        let _ = ReleaseCapture();
        return;
    }
    let up = hit(x, y);
    if down.is_none() || down != up {
        return;
    }
    match down {
        Some(Kind::Mic(i)) => {
            let id = PANEL.with(|p| mic_rows(&p.borrow()).get(i).map(|r| r.0.clone()));
            if let Some(id) = id {
                let vol = read_volume(&id);
                PANEL.with(|p| {
                    let mut p = p.borrow_mut();
                    p.mic_sel = id.clone();
                    p.volume = vol;
                });
                update_cfg(|v| v.microphone = id);
            }
        }
        Some(Kind::Beep) => {
            let on = PANEL.with(|p| {
                let mut p = p.borrow_mut();
                p.beep = !p.beep;
                p.beep
            });
            update_cfg(|v| v.beep = on);
        }
        Some(Kind::Backend(i)) => {
            let value = BACKENDS[i].0;
            PANEL.with(|p| p.borrow_mut().backend = value.to_string());
            if let Some(b) = unim::config::VoiceBackend::parse(value) {
                update_cfg(|v| v.backend = b);
            }
        }
        _ => {}
    }
    let _ = InvalidateRect(Some(hwnd), None, false);
}

extern "system" fn wnd_proc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    unsafe {
        match msg {
            WM_PAINT => {
                let mut ps = PAINTSTRUCT::default();
                let hdc = BeginPaint(hwnd, &mut ps);
                if !hdc.is_invalid() {
                    let mut rc = RECT::default();
                    let _ = GetClientRect(hwnd, &mut rc);
                    let (w, h) = (rc.right - rc.left, rc.bottom - rc.top);
                    let mem = CreateCompatibleDC(Some(hdc));
                    let bmp = CreateCompatibleBitmap(hdc, w, h);
                    let old = SelectObject(mem, bmp.into());
                    paint(mem, w, h);
                    let _ = BitBlt(hdc, 0, 0, w, h, Some(mem), 0, 0, SRCCOPY);
                    SelectObject(mem, old);
                    let _ = DeleteObject(bmp.into());
                    let _ = DeleteDC(mem);
                    let _ = EndPaint(hwnd, &ps);
                }
                LRESULT(0)
            }
            WM_ERASEBKGND => LRESULT(1),
            WM_MOUSEACTIVATE => LRESULT(MA_NOACTIVATE as isize),
            WM_LBUTTONDOWN => {
                on_down(hwnd, lparam);
                LRESULT(0)
            }
            WM_MOUSEMOVE => {
                on_move(hwnd, lparam);
                LRESULT(0)
            }
            WM_LBUTTONUP => {
                on_up(hwnd, lparam);
                LRESULT(0)
            }
            WM_CAPTURECHANGED => {
                PANEL.with(|p| {
                    let mut p = p.borrow_mut();
                    p.slider_drag = false;
                    p.down = None;
                });
                LRESULT(0)
            }
            WM_TIMER if wparam.0 == TIMER_IDLE => {
                // 입력 없이 오래되면 닫는다(듣는 중에는 소리 크기를 보며 조절하니 안 닫는다).
                let idle = PANEL
                    .with(|p| p.borrow().last_touch.map(|t| t.elapsed()))
                    .unwrap_or(Duration::ZERO);
                if !crate::voice_bar::is_busy() && idle.as_secs() >= MENU_IDLE_CLOSE_SECS {
                    logln!("voice_panel: idle close after {}s", idle.as_secs());
                    close();
                }
                LRESULT(0)
            }
            WM_MIC_LIST => {
                let Some(list) = MIC_LIST_SLOT.lock().unwrap().take() else {
                    return LRESULT(0);
                };
                logln!("voice_panel: mic list n={}", list.len());
                let open = PANEL.with(|p| {
                    let mut p = p.borrow_mut();
                    p.mics = list;
                    p.open
                });
                if open {
                    place(hwnd); // 행 수가 바뀌면 높이도 바뀐다.
                    let _ = InvalidateRect(Some(hwnd), None, false);
                }
                LRESULT(0)
            }
            WM_DESTROY => LRESULT(0),
            _ => DefWindowProcW(hwnd, msg, wparam, lparam),
        }
    }
}
