//! 음성 입력 막대 — 큰 막대(7상태 + 소리 막대)와 작은 막대(마이크·톱니 버튼, 끌어 옮기기).
//!
//! Linux `popup/voice.rs`·GNOME 확장 `voice_bar.js` 와 같은 구성·글·색·시간(`POPUP_SPEC` §12.3.1).
//! 렌더러만 다르다(여기는 GDI, 레이어드 창 전체 불투명도 0.6).
//!
//! **포커스 불변식**: `WS_EX_NOACTIVATE|TOPMOST|TOOLWINDOW|LAYERED`, `WM_MOUSEACTIVATE=MA_NOACTIVATE`,
//! 표시는 `SW_SHOWNOACTIVATE`/`SWP_NOACTIVATE`. 클릭·끌기는 마우스 캡처로만 받는다(키보드 포커스 요청 없음).
//! 큰 막대는 클릭 투과(`WS_EX_TRANSPARENT`)이고, 모델 없음 안내·작은 막대에서만 클릭을 받는다.
//!
//! UI 스레드 전용. `BAR` borrow 를 쥔 채 Win32 창 함수를 부르지 않는다(동기 메시지 재진입 = abort).

use std::cell::RefCell;

use windows::core::{w, PCWSTR};
use windows::Win32::Foundation::{COLORREF, HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::{HMONITOR, HDC, MONITORINFOEXW, GetMonitorInfoW, MONITORINFO, EnumDisplayMonitors, MonitorFromPoint, MONITOR_DEFAULTTONEAREST, HFONT, CreateFontW, FW_NORMAL, DEFAULT_CHARSET, OUT_DEFAULT_PRECIS, CLIP_DEFAULT_PRECIS, CLEARTYPE_QUALITY, DEFAULT_PITCH, FF_DONTCARE, CreateSolidBrush, CreatePen, PS_INSIDEFRAME, PS_NULL, SelectObject, RoundRect, DeleteObject, Ellipse, DT_CENTER, DT_VCENTER, DT_SINGLELINE, DT_NOPREFIX, InvalidateRect, CreateRoundRectRgn, SetWindowRgn, DT_LEFT, DT_TOP, DT_END_ELLIPSIS, TEXTMETRICW, GetTextMetricsW, PAINTSTRUCT, BeginPaint, CreateCompatibleDC, CreateCompatibleBitmap, BitBlt, SRCCOPY, DeleteDC, EndPaint};
use windows::Win32::UI::HiDpi::{GetDpiForMonitor, MDT_EFFECTIVE_DPI};
use windows::Win32::UI::Input::KeyboardAndMouse::{ReleaseCapture, SetCapture};
use windows::Win32::UI::WindowsAndMessaging::{SW_SHOWNORMAL, WNDCLASSEXW, CS_HREDRAW, CS_VREDRAW, LoadCursorW, IDC_ARROW, RegisterClassExW, CreateWindowExW, WS_EX_NOACTIVATE, WS_EX_TOPMOST, WS_EX_TOOLWINDOW, WS_EX_LAYERED, WS_EX_TRANSPARENT, WS_POPUP, SetLayeredWindowAttributes, LWA_ALPHA, SetTimer, KillTimer, ShowWindow, SW_HIDE, GetWindowLongPtrW, GWL_EXSTYLE, SetWindowLongPtrW, SW_SHOWNOACTIVATE, SetWindowPos, HWND_TOPMOST, SWP_NOACTIVATE, SystemParametersInfoW, SPI_GETCLIENTAREAANIMATION, SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS, GetCursorPos, WM_PAINT, GetClientRect, WM_ERASEBKGND, WM_MOUSEACTIVATE, MA_NOACTIVATE, WM_LBUTTONDOWN, WM_MOUSEMOVE, WM_LBUTTONUP, WM_CAPTURECHANGED, WM_TIMER, WM_DISPLAYCHANGE, WM_DPICHANGED, WM_DESTROY, DefWindowProcW};

use crate::logln;
use crate::render;
use crate::voice_logic::{
    self as logic, BarMode, DragTracker, Look, MonitorInfo, Rect, SavedPos, BAR_ALPHA, BAR_WIDTH,
    BOTTOM_MARGIN, BUTTON_GAP, BUTTON_SIZE, DRAG_THRESHOLD, SMALL_BAR_H,
};

const CLASS_NAME: PCWSTR = w!("UNIM_VoiceBarWnd");
const TIMER_TICK: usize = 0x7801;
const TIMER_RESULT: usize = 0x7802;
const TICK_MS: u32 = 80;

// ── 논리 레이아웃(96 DPI) ────────────────────────────────────────────
const BORDER: i32 = 2;
const BIG_PAD_V: i32 = 10;
const BIG_PAD_L: i32 = 14;
const BIG_PAD_R: i32 = 28;
const DOT_AREA: i32 = 68;
const DOT_RADIUS: f64 = 28.0;
const METER_GAP: f64 = 18.0;
const METER_BARS: usize = 7;
const METER_BAR_W: f64 = 7.0;
const METER_SPACING: f64 = 5.0;
const METER_MIN: f64 = 4.0;
const METER_MAX: f64 = 36.0;
const METER_SHAPE: [f64; METER_BARS] = [0.45, 0.7, 0.9, 1.0, 0.9, 0.7, 0.45];
const BIG_H: i32 = BORDER * 2 + BIG_PAD_V * 2 + DOT_AREA;
const SMALL_PAD: i32 = 6;
const TEXT_GAP: i32 = 18;

// 색(0xRRGGBB, Catppuccin Mocha — Linux stylesheet 과 같음)
const COL_BG: u32 = 0x0018_1825;
const COL_BORDER: u32 = 0x0045_475a;
const COL_TEXT: u32 = 0x00cd_d6f4;
const COL_SUB: u32 = 0x00a6_adc8;
const COL_BTN: u32 = 0x0045_475a;
const COL_BTN_PRESSED: u32 = 0x006c_7086;
const COL_ACTIVE: u32 = 0x0089_b4fa;
const COL_ICON_DARK: u32 = 0x0011_111b;

pub(crate) fn rgb(hex: u32) -> COLORREF {
    COLORREF(((hex & 0xff) << 16) | (hex & 0xff00) | ((hex >> 16) & 0xff))
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Hit {
    Mic,
    Gear,
    Other,
}

struct Drag {
    tracker: DragTracker,
    hit: Hit,
    start_cursor: POINT,
    start_center: (i32, i32),
    nomodel: bool,
    micperm: bool,
}

/// 막대 창이 지금 화면에 어떻게 나와 있는가.
#[derive(Default)]
struct BarUi {
    /// 막대 창이 보인다.
    visible: bool,
    /// 마이크 설정 패널이 열려 있다.
    panel_open: bool,
}

struct Bar {
    hwnd: Option<HWND>,
    state: String,
    speaking: bool,
    level: f64,
    result: Option<(Look, String)>,
    mode: BarMode,
    phase: u64,
    small_enabled: bool,
    center: Option<(i32, i32)>,
    saved: Option<SavedPos>,
    rect: Option<Rect>,
    scale: f64,
    drag: Option<Drag>,
    pressed: Option<Hit>,
    ui: BarUi,
    /// 받아쓴 글을 넣을 칸이 없다 — 작은 막대 마이크를 금지 표시 마이크·붉은색으로 그리고 누름을 막는다.
    blocked: bool,
}

impl Default for Bar {
    fn default() -> Self {
        Self {
            hwnd: None,
            state: "idle".into(),
            speaking: false,
            level: 0.0,
            result: None,
            mode: BarMode::Hidden,
            phase: 0,
            small_enabled: false,
            center: None,
            saved: None,
            rect: None,
            scale: 1.0,
            drag: None,
            pressed: None,
            ui: BarUi::default(),
            blocked: false,
        }
    }
}

thread_local! {
    static BAR: RefCell<Bar> = RefCell::new(Bar::default());
}

// ── 공용 헬퍼(톱니 패널도 씀) ──────────────────────────────────────────

/// 가상 화면의 모니터 목록 — 주 모니터가 맨 앞. 좌표·크기는 물리 px.
pub(crate) fn monitors() -> Vec<MonitorInfo> {
    unsafe extern "system" fn cb(
        hmon: HMONITOR,
        _: HDC,
        _: *mut RECT,
        lp: LPARAM,
    ) -> windows::core::BOOL { unsafe {
        let v = &mut *(lp.0 as *mut Vec<(MonitorInfo, bool)>);
        let mut mi = MONITORINFOEXW::default();
        mi.monitorInfo.cbSize = unim_num::size_u32::<MONITORINFOEXW>();
        if GetMonitorInfoW(hmon, (&raw mut mi).cast::<MONITORINFO>()).as_bool() {
            let r = mi.monitorInfo.rcMonitor;
            let len = mi
                .szDevice
                .iter()
                .position(|&c| c == 0)
                .unwrap_or(mi.szDevice.len());
            let name = String::from_utf16_lossy(&mi.szDevice[..len]);
            v.push((
                MonitorInfo {
                    name: if name.is_empty() { None } else { Some(name) },
                    rect: Rect::new(r.left, r.top, r.right - r.left, r.bottom - r.top),
                },
                mi.monitorInfo.dwFlags & 1 != 0,
            ));
        }
        true.into()
    }}
    let mut v: Vec<(MonitorInfo, bool)> = Vec::new();
    unsafe {
        let _ = EnumDisplayMonitors(None, None, Some(cb), LPARAM(&raw mut v as isize));
    }
    v.sort_by_key(|(_, primary)| !*primary);
    v.into_iter().map(|(m, _)| m).collect()
}

/// 점이 놓인 모니터의 배율(96 DPI = 1.0).
pub(crate) fn scale_at(x: i32, y: i32) -> f64 {
    unsafe {
        let hmon = MonitorFromPoint(POINT { x, y }, MONITOR_DEFAULTTONEAREST);
        let (mut dx, mut dy) = (96u32, 96u32);
        match GetDpiForMonitor(hmon, MDT_EFFECTIVE_DPI, &raw mut dx, &raw mut dy) {
            Ok(()) => (f64::from(dx) / 96.0).max(1.0),
            Err(_) => 1.0,
        }
    }
}

/// 아이콘 글리프용 폰트(Segoe MDL2 Assets / Segoe Fluent Icons).
pub(crate) unsafe fn icon_font(px: i32, scale: f64) -> HFONT { unsafe {
    CreateFontW(
        -render::s(px, scale),
        0,
        0,
        0,
        FW_NORMAL.0.cast_signed(),
        0,
        0,
        0,
        DEFAULT_CHARSET,
        OUT_DEFAULT_PRECIS,
        CLIP_DEFAULT_PRECIS,
        CLEARTYPE_QUALITY,
        u32::from(DEFAULT_PITCH.0 | FF_DONTCARE.0),
        w!("Segoe MDL2 Assets"),
    )
}}

pub(crate) const GLYPH_MIC: &str = "\u{E720}";
pub(crate) const GLYPH_GEAR: &str = "\u{E713}";
/// 금지 표시 붙은 마이크(Segoe MDL2 U+EC54) — 넣을 칸이 없을 때.
pub(crate) const GLYPH_MIC_OFF: &str = "\u{EC54}";
/// 넣을 칸이 없을 때의 마이크 색(붉은색 — 금지 표시 글리프와 함께 써 색만으로 알리지 않는다).
const COL_BLOCKED: u32 = 0x00f3_8ba8;
pub(crate) const GLYPH_CHECK: &str = "\u{E73E}";
pub(crate) const GLYPH_WARN: &str = "\u{E7BA}";

pub(crate) unsafe fn fill_round(
    hdc: HDC,
    r: &RECT,
    radius: i32,
    fill: u32,
    border: Option<(u32, i32)>,
) { unsafe {
    let brush = CreateSolidBrush(rgb(fill));
    let (pen, pw) = match border {
        Some((c, w)) => (CreatePen(PS_INSIDEFRAME, w, rgb(c)), w),
        None => (CreatePen(PS_NULL, 0, rgb(fill)), 0),
    };
    let ob = SelectObject(hdc, brush.into());
    let op = SelectObject(hdc, pen.into());
    let _ = pw;
    let _ = RoundRect(
        hdc,
        r.left,
        r.top,
        r.right,
        r.bottom,
        radius * 2,
        radius * 2,
    );
    SelectObject(hdc, ob);
    SelectObject(hdc, op);
    let _ = DeleteObject(brush.into());
    let _ = DeleteObject(pen.into());
}}

pub(crate) unsafe fn fill_circle(hdc: HDC, cx: i32, cy: i32, r: i32, color: u32) { unsafe {
    let brush = CreateSolidBrush(rgb(color));
    let pen = CreatePen(PS_NULL, 0, rgb(color));
    let ob = SelectObject(hdc, brush.into());
    let op = SelectObject(hdc, pen.into());
    let _ = Ellipse(hdc, cx - r, cy - r, cx + r + 1, cy + r + 1);
    SelectObject(hdc, ob);
    SelectObject(hdc, op);
    let _ = DeleteObject(brush.into());
    let _ = DeleteObject(pen.into());
}}

pub(crate) unsafe fn draw_glyph(hdc: HDC, glyph: &str, r: &RECT, color: u32, px: i32, scale: f64) { unsafe {
    let f = icon_font(px, scale);
    let old = SelectObject(hdc, f.into());
    render::draw_text(
        hdc,
        glyph,
        r,
        rgb(color),
        DT_CENTER | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX,
    );
    SelectObject(hdc, old);
    let _ = DeleteObject(f.into());
}}

/// Windows 설정 > 개인 정보 > 마이크를 연다. 막대는 포커스를 받지 않고(NOACTIVATE) 설정 창만 앞에 온다.
pub(crate) fn open_mic_privacy() {
    use windows::core::HSTRING;
    use windows::Win32::UI::Shell::ShellExecuteW;
    // SAFETY: 널이 아닌 UTF-16 문자열 포인터만 전달하는 셸 호출.
    let ok = unsafe {
        let op: HSTRING = "open".into();
        let file: HSTRING = logic::MIC_PRIVACY_URI.into();
        let h = ShellExecuteW(
            None,
            PCWSTR(op.as_ptr()),
            PCWSTR(file.as_ptr()),
            PCWSTR::null(),
            PCWSTR::null(),
            SW_SHOWNORMAL,
        );
        h.0 as usize > 32
    };
    logln!("voice_bar: open ms-settings mic privacy ok={ok}");
}

/// 설정 앱을 띄운다 — 허브와 같은 폴더의 `unim-settings.exe`, 없으면 PATH.
pub(crate) fn open_settings() {
    let local = std::env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(|d| d.join("unim-settings.exe")));
    let mut candidates: Vec<std::path::PathBuf> = Vec::new();
    if let Some(p) = local.filter(|p| p.exists()) {
        candidates.push(p);
    }
    candidates.push("unim-settings.exe".into());
    for exe in candidates {
        match std::process::Command::new(&exe).spawn() {
            Ok(mut child) => {
                logln!("voice_bar: launched {}", exe.display());
                std::thread::spawn(move || {
                    let _ = child.wait();
                });
                return;
            }
            Err(e) => logln!("voice_bar: launch {} failed ({e})", exe.display()),
        }
    }
}

fn state_file() -> Option<std::path::PathBuf> {
    let base = std::env::var_os("LOCALAPPDATA").map(std::path::PathBuf::from);
    logic::state_file_path(base.as_deref())
}

// ── 생성 ───────────────────────────────────────────────────────────────

/// 클래스 등록 + 숨김 막대 HWND 1회 생성(UI 스레드).
pub fn create() -> windows::core::Result<HWND> {
    unsafe {
        let hinstance = windows::Win32::System::LibraryLoader::GetModuleHandleW(None)?;
        let wc = WNDCLASSEXW {
            cbSize: unim_num::size_u32::<WNDCLASSEXW>(),
            style: CS_HREDRAW | CS_VREDRAW,
            lpfnWndProc: Some(wnd_proc),
            hInstance: hinstance.into(),
            hCursor: LoadCursorW(None, IDC_ARROW).unwrap_or_default(),
            lpszClassName: CLASS_NAME,
            ..Default::default()
        };
        if RegisterClassExW(&raw const wc) == 0 {
            logln!(
                "voice_bar: RegisterClassExW failed err={:?}",
                windows::Win32::Foundation::GetLastError()
            );
        }
        let hwnd = CreateWindowExW(
            WS_EX_NOACTIVATE | WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_LAYERED | WS_EX_TRANSPARENT,
            CLASS_NAME,
            w!("unim-voice-bar"),
            WS_POPUP,
            0,
            0,
            10,
            10,
            None,
            None,
            Some(hinstance.into()),
            None,
        )?;
        let _ = SetLayeredWindowAttributes(hwnd, COLORREF(0), BAR_ALPHA, LWA_ALPHA);
        let saved = state_file().and_then(|p| logic::load_pos(&p));
        BAR.with(|b| {
            let mut b = b.borrow_mut();
            b.hwnd = Some(hwnd);
            b.saved = saved;
        });
        logln!("voice_bar: window created hwnd={:?}", hwnd.0);
        Ok(hwnd)
    }
}

// ── 허브가 부르는 입구 ──────────────────────────────────────────────────

pub fn set_state(state: &str) {
    BAR.with(|b| {
        let mut b = b.borrow_mut();
        if state != "listening" {
            b.speaking = false;
        }
        b.state = state.to_string();
    });
    refresh();
}

pub fn set_level(level: f64, speaking: bool) {
    let level = logic::level_value(level);
    let changed = BAR.with(|b| {
        let mut b = b.borrow_mut();
        b.level = level;
        let c = b.speaking != speaking;
        b.speaking = speaking;
        c
    });
    crate::voice_panel::set_level(level);
    if changed {
        refresh();
    }
}

pub fn show_result(look: Look, text: String) {
    let hwnd = BAR.with(|b| {
        let mut b = b.borrow_mut();
        b.result = Some((look, text));
        b.hwnd
    });
    if let Some(h) = hwnd {
        unsafe {
            SetTimer(
                Some(h),
                TIMER_RESULT,
                u32::try_from(logic::hold_for(look).as_millis()).unwrap_or(u32::MAX),
                None,
            );
        }
    }
    refresh();
}

/// 음성 프로세스가 사라졌다 — 큰 막대를 접는다(작은 막대는 설정대로).
pub fn voice_vanished() {
    BAR.with(|b| {
        let mut b = b.borrow_mut();
        b.state = "idle".into();
        b.speaking = false;
        b.result = None;
    });
    crate::voice_panel::set_level(0.0);
    refresh();
}

/// 작은 막대를 늘 띄울지(음성 설치됨 && `engine.voice.bar_visible`).
pub fn set_small_enabled(on: bool) {
    let changed = BAR.with(|b| {
        let mut b = b.borrow_mut();
        let c = b.small_enabled != on;
        b.small_enabled = on;
        c
    });
    if changed {
        refresh();
    }
}

/// 넣을 칸이 없음을 작은 막대 마이크에 표시한다.
pub fn set_blocked(blocked: bool) {
    let hwnd = BAR.with(|b| {
        let mut b = b.borrow_mut();
        let changed = b.blocked != blocked;
        b.blocked = blocked;
        changed.then_some(b.hwnd).flatten()
    });
    if let Some(h) = hwnd {
        unsafe {
            let _ = InvalidateRect(Some(h), None, false);
        }
    }
}

/// 듣는 중·인식 중이면 톱니 패널이 자동으로 닫히지 않는다.
pub fn is_busy() -> bool {
    BAR.with(|b| b.borrow().state != "idle")
}

pub fn current_rect() -> Option<Rect> {
    BAR.with(|b| b.borrow().rect)
}

pub(crate) fn set_panel_open(open: bool) {
    let hwnd = BAR.with(|b| {
        let mut b = b.borrow_mut();
        b.ui.panel_open = open;
        b.hwnd
    });
    if let Some(h) = hwnd {
        unsafe {
            let _ = InvalidateRect(Some(h), None, false);
        }
    }
}

// ── 모양 결정·배치 ──────────────────────────────────────────────────────

fn mode_now() -> (Option<Look>, BarMode) {
    BAR.with(|b| {
        let b = b.borrow();
        let look = logic::look_for(&b.state, b.speaking, b.result.as_ref().map(|r| r.0));
        (look, logic::mode_for(look, b.small_enabled))
    })
}

/// 지금 상태로 모양·자리·타이머를 다시 맞춘다.
fn refresh() {
    let Some(hwnd) = BAR.with(|b| b.borrow().hwnd) else {
        return;
    };
    let (_, mode) = mode_now();
    BAR.with(|b| b.borrow_mut().mode = mode);
    match mode {
        BarMode::Hidden => unsafe {
            let was = BAR.with(|b| std::mem::replace(&mut b.borrow_mut().ui.visible, false));
            BAR.with(|b| b.borrow_mut().rect = None);
            let _ = KillTimer(Some(hwnd), TIMER_TICK);
            if was {
                let _ = ShowWindow(hwnd, SW_HIDE);
            }
            crate::voice_panel::close();
        },
        BarMode::Small | BarMode::Big(_) => unsafe {
            // 클릭을 받는 모양: 작은 막대·모델 없음 안내. 나머지 큰 막대는 투과.
            let clickable = matches!(
                mode,
                BarMode::Small | BarMode::Big(Look::NoModel | Look::MicPermission)
            );
            let ex = GetWindowLongPtrW(hwnd, GWL_EXSTYLE);
            let want = if clickable {
                ex & !isize::try_from(WS_EX_TRANSPARENT.0).unwrap_or(isize::MAX)
            } else {
                ex | isize::try_from(WS_EX_TRANSPARENT.0).unwrap_or(isize::MAX)
            };
            if want != ex {
                SetWindowLongPtrW(hwnd, GWL_EXSTYLE, want);
            }
            place(hwnd, mode);
            if matches!(mode, BarMode::Big(_)) {
                SetTimer(Some(hwnd), TIMER_TICK, TICK_MS, None);
            } else {
                let _ = KillTimer(Some(hwnd), TIMER_TICK);
            }
            let was = BAR.with(|b| std::mem::replace(&mut b.borrow_mut().ui.visible, true));
            if !was {
                let _ = ShowWindow(hwnd, SW_SHOWNOACTIVATE);
            }
            let _ = InvalidateRect(Some(hwnd), None, false);
        },
    }
}

/// 모양의 크기(물리 px).
fn size_for(mode: BarMode, scale: f64) -> (i32, i32) {
    if let BarMode::Big(_) = mode { (render::s(BAR_WIDTH, scale), render::s(BIG_H, scale)) } else {
        let w = 2 * (BORDER + SMALL_PAD) + 2 * BUTTON_SIZE + BUTTON_GAP;
        let h = 2 * (BORDER + SMALL_PAD) + BUTTON_SIZE;
        (render::s(w, scale), render::s(h, scale))
    }
}

unsafe fn place(hwnd: HWND, mode: BarMode) { unsafe {
    let mons = monitors();
    if mons.is_empty() {
        return;
    }
    let (center, saved) = BAR.with(|b| {
        let b = b.borrow();
        (b.center, b.saved.clone())
    });
    // 첫 배치: 기억한 자리(없으면 화면 아래 가운데). 배율은 그 모니터 기준.
    let center = if let Some(c) = center { c } else {
        let probe = logic::global_center(saved.as_ref(), &mons, SMALL_BAR_H, BOTTOM_MARGIN);
        let Some(c) = probe else { return };
        // 기본 자리 계산은 논리 px 상수이므로 배율을 곱해 다시 구한다.
        let sc = scale_at(c.0, c.1);
        let c = logic::global_center(
            saved.as_ref(),
            &mons,
            render::s(SMALL_BAR_H, sc),
            render::s(BOTTOM_MARGIN, sc),
        )
        .unwrap_or(c);
        BAR.with(|b| b.borrow_mut().center = Some(c));
        c
    };
    let scale = scale_at(center.0, center.1);
    let size = size_for(mode, scale);
    let origin = logic::place_origin(center, size, &mons);
    let _ = SetWindowPos(
        hwnd,
        Some(HWND_TOPMOST),
        origin.0,
        origin.1,
        size.0,
        size.1,
        SWP_NOACTIVATE,
    );
    let radius = match mode {
        BarMode::Big(_) => render::s(40, scale),
        _ => render::s(32, scale),
    };
    let rgn = CreateRoundRectRgn(0, 0, size.0 + 1, size.1 + 1, radius * 2, radius * 2);
    let _ = SetWindowRgn(hwnd, Some(rgn), true);
    let rect = Rect::new(origin.0, origin.1, size.0, size.1);
    BAR.with(|b| {
        let mut b = b.borrow_mut();
        b.scale = scale;
        b.rect = Some(rect);
    });
    crate::voice_panel::reposition(rect);
}}

// ── 도색 ────────────────────────────────────────────────────────────────

fn animations_enabled() -> bool {
    let mut on = windows::core::BOOL(1);
    unsafe {
        let _ = SystemParametersInfoW(
            SPI_GETCLIENTAREAANIMATION,
            0,
            Some((&raw mut on).cast::<core::ffi::c_void>()),
            SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0),
        );
    }
    on.as_bool()
}

fn blend(a: u32, b: u32, t: f64) -> u32 {
    let ch = |s: u32| -> f64 { f64::from(s) };
    let mix = |x: u32, y: u32| -> u32 {
        unim_num::f64_to_u32((ch(x) * t + ch(y) * (1.0 - t)).round().clamp(0.0, 255.0))
    };
    (mix((a >> 16) & 0xff, (b >> 16) & 0xff) << 16)
        | (mix((a >> 8) & 0xff, (b >> 8) & 0xff) << 8)
        | mix(a & 0xff, b & 0xff)
}

unsafe fn paint(hdc: HDC, w: i32, h: i32) { unsafe {
    let (mode, look, result, phase, level, scale, pressed, panel_open, blocked) = BAR.with(|b| {
        let b = b.borrow();
        let look = logic::look_for(&b.state, b.speaking, b.result.as_ref().map(|r| r.0));
        (
            b.mode,
            look,
            b.result.clone(),
            b.phase,
            b.level,
            b.scale.max(1.0),
            b.pressed,
            b.ui.panel_open,
            b.blocked,
        )
    });
    let full = RECT {
        left: 0,
        top: 0,
        right: w,
        bottom: h,
    };
    render::fill(hdc, &full, rgb(COL_BG));
    match mode {
        BarMode::Hidden => {}
        BarMode::Small => paint_small(hdc, w, h, scale, pressed, panel_open, blocked),
        BarMode::Big(_) => {
            if let Some(look) = look {
                paint_big(
                    hdc,
                    w,
                    h,
                    scale,
                    look,
                    &result.map(|r| r.1).unwrap_or_default(),
                    phase,
                    level,
                );
            }
        }
    }
}}

fn small_rects(scale: f64) -> (RECT, RECT) {
    let s = |v: i32| render::s(v, scale);
    let x0 = s(BORDER + SMALL_PAD);
    let y0 = s(BORDER + SMALL_PAD);
    let mic = RECT {
        left: x0,
        top: y0,
        right: x0 + s(BUTTON_SIZE),
        bottom: y0 + s(BUTTON_SIZE),
    };
    let gx = mic.right + s(BUTTON_GAP);
    let gear = RECT {
        left: gx,
        top: y0,
        right: gx + s(BUTTON_SIZE),
        bottom: y0 + s(BUTTON_SIZE),
    };
    (mic, gear)
}

#[allow(clippy::many_single_char_names, reason = "좌표·크기(x·y·w·h)와 짧은 수식 변수는 관례 이름이 더 읽기 쉽다")]
unsafe fn paint_small(
    hdc: HDC,
    w: i32,
    h: i32,
    scale: f64,
    pressed: Option<Hit>,
    panel_open: bool,
    blocked: bool,
) { unsafe {
    let b = render::s(BORDER, scale);
    let r = RECT {
        left: 0,
        top: 0,
        right: w,
        bottom: h,
    };
    fill_round(hdc, &r, h / 2, COL_BG, Some((COL_BORDER, b)));
    let (mic, gear) = small_rects(scale);
    let mic_glyph = if blocked { GLYPH_MIC_OFF } else { GLYPH_MIC };
    for (rc, hit, glyph) in [(mic, Hit::Mic, mic_glyph), (gear, Hit::Gear, GLYPH_GEAR)] {
        let active = hit == Hit::Gear && panel_open;
        let (bg, fg) = if hit == Hit::Mic && blocked {
            (COL_BTN, COL_BLOCKED)
        } else if active {
            (COL_ACTIVE, COL_ICON_DARK)
        } else if pressed == Some(hit) {
            (COL_BTN_PRESSED, COL_TEXT)
        } else {
            (COL_BTN, COL_TEXT)
        };
        let d = rc.right - rc.left;
        fill_circle(
            hdc,
            i32::midpoint(rc.left, rc.right),
            i32::midpoint(rc.top, rc.bottom),
            d / 2,
            bg,
        );
        draw_glyph(hdc, glyph, &rc, fg, 26, scale);
    }
}}

#[allow(clippy::many_single_char_names, reason = "좌표·크기(x·y·w·h)와 짧은 수식 변수는 관례 이름이 더 읽기 쉽다")]
#[allow(clippy::too_many_arguments)]
unsafe fn paint_big(
    hdc: HDC,
    w: i32,
    h: i32,
    scale: f64,
    look: Look,
    result_text: &str,
    phase: u64,
    level: f64,
) { unsafe {
    let s = |v: i32| render::s(v, scale);
    let sf = |v: f64| unim_num::f64_to_i32((v * scale).round());
    let color = look.color();
    let b = s(BORDER);
    let r = RECT {
        left: 0,
        top: 0,
        right: w,
        bottom: h,
    };
    fill_round(hdc, &r, h / 2, COL_BG, Some((color, b)));

    let animate = animations_enabled();
    let p = unim_num::u64_to_f64(phase);
    let cy = h / 2;
    let dot_cx = s(BORDER + BIG_PAD_L) + s(DOT_AREA) / 2;
    // 동그라미: 말할 땐 소리 따라 커지고, 준비 중엔 깜빡인다.
    let (grow, dot_color) = if !animate {
        (1.0, color)
    } else if look == Look::Speaking {
        (1.0 + level.min(1.0) * 0.2, color)
    } else if look == Look::Loading {
        let alpha = (140.0 + 115.0 * ((p * 0.3).sin() + 1.0) / 2.0) / 255.0;
        (1.0, blend(color, COL_BG, alpha))
    } else {
        (1.0, color)
    };
    fill_circle(hdc, dot_cx, cy, sf(DOT_RADIUS * grow), dot_color);
    let glyph = match look {
        Look::Done => GLYPH_CHECK,
        Look::Refused | Look::Unclear | Look::NoModel | Look::Notice | Look::MicPermission => {
            GLYPH_WARN
        }
        _ => GLYPH_MIC,
    };
    let ir = RECT {
        left: dot_cx - s(20),
        top: cy - s(20),
        right: dot_cx + s(20),
        bottom: cy + s(20),
    };
    draw_glyph(hdc, glyph, &ir, COL_ICON_DARK, 30, scale);

    let meter_x0 = s(BORDER + BIG_PAD_L) + s(DOT_AREA) + sf(METER_GAP);
    if look.shows_meter() {
        paint_meter(hdc, look, meter_x0, cy, scale, p, level, animate);
    }

    let (title, sub) = big_texts(look, result_text);
    let canvas_w = sf(f64::from(DOT_AREA)
        + METER_GAP
        + unim_num::usize_to_f64(METER_BARS) * METER_BAR_W
        + unim_num::usize_to_f64(METER_BARS - 1) * METER_SPACING);
    let tx = s(BORDER + BIG_PAD_L) + canvas_w + s(TEXT_GAP);
    let tr = w - s(BORDER + BIG_PAD_R);
    let ft = render::make_font(22, scale, true);
    let fs = render::make_font(15, scale, false);
    let th = text_height(hdc, ft);
    let sh = text_height(hdc, fs);
    let gap = s(2);
    let total = th + if sub.is_empty() { 0 } else { gap + sh };
    let top = cy - total / 2;
    let old = SelectObject(hdc, ft.into());
    let rc = RECT {
        left: tx,
        top,
        right: tr,
        bottom: top + th,
    };
    render::draw_text(
        hdc,
        &title,
        &rc,
        rgb(COL_TEXT),
        DT_LEFT | DT_TOP | DT_SINGLELINE | DT_END_ELLIPSIS | DT_NOPREFIX,
    );
    SelectObject(hdc, fs.into());
    let rc = RECT {
        left: tx,
        top: top + th + gap,
        right: tr,
        bottom: top + th + gap + sh,
    };
    render::draw_text(
        hdc,
        &sub,
        &rc,
        rgb(COL_SUB),
        DT_LEFT | DT_TOP | DT_SINGLELINE | DT_END_ELLIPSIS | DT_NOPREFIX,
    );
    SelectObject(hdc, old);
    let _ = DeleteObject(ft.into());
    let _ = DeleteObject(fs.into());
}}

/// 소리 크기 막대들. `p` 는 움직임 박자.
#[allow(clippy::too_many_arguments)]
unsafe fn paint_meter(
    hdc: HDC,
    look: Look,
    meter_x0: i32,
    cy: i32,
    scale: f64,
    p: f64,
    level: f64,
    animate: bool,
) { unsafe {
    let sf = |v: f64| unim_num::f64_to_i32((v * scale).round());
    let color = look.color();
    let brush = CreateSolidBrush(rgb(color));
    let pen = CreatePen(PS_NULL, 0, rgb(color));
    let ob = SelectObject(hdc, brush.into());
    let op = SelectObject(hdc, pen.into());
    for (i, shape) in METER_SHAPE.iter().enumerate() {
        let fi = unim_num::usize_to_f64(i);
        let bh = if !animate {
            METER_MIN + (METER_MAX - METER_MIN) * 0.3 * shape
        } else if look == Look::Processing {
            METER_MIN
                + f64::midpoint((p * 0.5 - (fi - 3.0).abs() * 0.9).sin(), 1.0) * (METER_MAX * 0.55)
        } else {
            let jitter = 0.75 + 0.25 * (p * 0.9 + fi * 1.7).sin();
            let floor = 0.08 + 0.04 * (p * 0.35 + fi).sin();
            METER_MIN + level.max(floor) * shape * jitter * (METER_MAX - METER_MIN)
        };
        let x = meter_x0 + sf(fi * (METER_BAR_W + METER_SPACING));
        let bw = sf(METER_BAR_W);
        let hh = sf(bh);
        let _ = RoundRect(
            hdc,
            x,
            cy - hh / 2,
            x + bw + 1,
            cy - hh / 2 + hh + 1,
            bw,
            bw,
        );
    }
    SelectObject(hdc, ob);
    SelectObject(hdc, op);
    let _ = DeleteObject(brush.into());
    let _ = DeleteObject(pen.into());
}}

/// 큰 막대에 쓸 제목과 부제.
fn big_texts(look: Look, result_text: &str) -> (String, String) {
    match look {
        Look::Done => (look.texts().0.to_string(), logic::shorten(result_text)),
        Look::Notice | Look::MicPermission => {
            let mut it = result_text.splitn(2, '\n');
            (
                it.next().unwrap_or("").to_string(),
                it.next().unwrap_or("").to_string(),
            )
        }
        _ => {
            let (t, sb) = look.texts();
            (t.to_string(), sb.to_string())
        }
    }
}

unsafe fn text_height(hdc: HDC, font: HFONT) -> i32 { unsafe {
    let old = SelectObject(hdc, font.into());
    let mut tm = TEXTMETRICW::default();
    let _ = GetTextMetricsW(hdc, &raw mut tm);
    SelectObject(hdc, old);
    tm.tmHeight
}}

// ── 마우스 ──────────────────────────────────────────────────────────────

fn hit_test(x: i32, y: i32) -> Hit {
    let (mode, scale) = BAR.with(|b| {
        let b = b.borrow();
        (b.mode, b.scale.max(1.0))
    });
    if mode != BarMode::Small {
        return Hit::Other;
    }
    let (mic, gear) = small_rects(scale);
    let inside = |r: &RECT| x >= r.left && x < r.right && y >= r.top && y < r.bottom;
    if inside(&mic) {
        Hit::Mic
    } else if inside(&gear) {
        Hit::Gear
    } else {
        Hit::Other
    }
}

fn lparam_xy(lp: LPARAM) -> (i32, i32) {
    (
        unim_num::get_x_lparam(lp.0),
        unim_num::get_y_lparam(lp.0),
    )
}

unsafe fn on_lbutton_down(hwnd: HWND, lp: LPARAM) { unsafe {
    let (x, y) = lparam_xy(lp);
    let hit = hit_test(x, y);
    let mut cur = POINT::default();
    let _ = GetCursorPos(&raw mut cur);
    let nomodel = matches!(BAR.with(|b| b.borrow().mode), BarMode::Big(Look::NoModel));
    let micperm = matches!(
        BAR.with(|b| b.borrow().mode),
        BarMode::Big(Look::MicPermission)
    );
    BAR.with(|b| {
        let mut b = b.borrow_mut();
        let start_center = b
            .center
            .or_else(|| b.rect.map(|r| (r.x + r.w / 2, r.y + r.h / 2)))
            .unwrap_or((0, 0));
        b.drag = Some(Drag {
            tracker: DragTracker::default(),
            hit,
            start_cursor: cur,
            start_center,
            nomodel,
            micperm,
        });
        b.pressed = Some(hit);
    });
    crate::voice_panel::touch();
    SetCapture(hwnd);
    let _ = InvalidateRect(Some(hwnd), None, false);
}}

unsafe fn on_mouse_move(hwnd: HWND) { unsafe {
    let mut cur = POINT::default();
    let _ = GetCursorPos(&raw mut cur);
    let moved = BAR.with(|b| {
        let mut b = b.borrow_mut();
        let scale = b.scale.max(1.0);
        let d = b.drag.as_mut()?;
        let (dx, dy) = (
            f64::from(cur.x - d.start_cursor.x),
            f64::from(cur.y - d.start_cursor.y),
        );
        if d.tracker.update(dx, dy, DRAG_THRESHOLD * scale) {
            Some((d.start_center.0 + unim_num::f64_to_i32(dx), d.start_center.1 + unim_num::f64_to_i32(dy)))
        } else {
            None
        }
    });
    if let Some(wanted) = moved {
        // 끄는 동안 패널이 입력 없음으로 닫히지 않게 한다(끌기 중 닫힘 → 캡처 해제 → 제스처 소실 방지).
        crate::voice_panel::touch();
        // 화면 밖으로 못 나가게 고정한 결과를 중심으로 되돌려 둔다.
        let mons = monitors();
        let (mode, scale) = BAR.with(|b| {
            let b = b.borrow();
            (b.mode, b.scale.max(1.0))
        });
        let size = size_for(mode, scale);
        let origin = logic::place_origin(wanted, size, &mons);
        let c = (origin.0 + size.0 / 2, origin.1 + size.1 / 2);
        BAR.with(|b| b.borrow_mut().center = Some(c));
        place(hwnd, mode);
    }
}}

unsafe fn on_lbutton_up(hwnd: HWND) { unsafe {
    // drag 를 먼저 꺼낸 뒤 캡처를 푼다 — ReleaseCapture 가 곧바로 WM_CAPTURECHANGED 를 보내
    // 그 처리기가 drag 를 비우므로, 순서가 바뀌면 클릭·끌기 저장이 모두 사라진다(VM 실측).
    let taken = BAR.with(|b| {
        let mut b = b.borrow_mut();
        b.pressed = None;
        b.drag.take()
    });
    let _ = ReleaseCapture();
    let Some(d) = taken else {
        return;
    };
    let _ = InvalidateRect(Some(hwnd), None, false);
    if d.tracker.is_dragging() {
        save_position();
        return;
    }
    // 마이크 권한 안내: 어디를 눌러도 Windows 마이크 개인 정보 설정을 연다.
    if d.micperm {
        open_mic_privacy();
        BAR.with(|b| b.borrow_mut().result = None);
        let _ = KillTimer(Some(hwnd), TIMER_RESULT);
        refresh();
        return;
    }
    // 모델 없음 안내: 어디를 눌러도 설정을 연다.
    if d.nomodel {
        open_settings();
        BAR.with(|b| b.borrow_mut().result = None);
        let _ = KillTimer(Some(hwnd), TIMER_RESULT);
        refresh();
        return;
    }
    logln!("voice_bar: up hit={:?} panel_open={}", d.hit, crate::voice_panel::is_open());
    match d.hit {
        Hit::Mic if BAR.with(|b| b.borrow().blocked) => {
            // 작은 막대는 꺼져 있을 때만 보이니 이 누름은 늘 "켜기"다 — 넣을 칸이 없으면 켜지 않고 알린다.
            logln!("voice_bar: mic pressed without a text field — not started");
            show_result(Look::Notice, logic::no_target_notice().to_string());
        }
        Hit::Mic => {
            if !crate::voice_hub::send_voice_cmd(crate::protocol::voice_wire::action::TOGGLE) {
                show_result(
                    Look::Notice,
                    logic::voice_unavailable_notice().to_string(),
                );
            }
        }
        Hit::Gear => crate::voice_panel::toggle(),
        Hit::Other => {}
    }
}}

fn save_position() {
    let Some(center) = BAR.with(|b| b.borrow().center) else {
        return;
    };
    let mons = monitors();
    let Some(pos) = logic::to_saved(center, &mons) else {
        return;
    };
    BAR.with(|b| b.borrow_mut().saved = Some(pos.clone()));
    if let Some(path) = state_file() {
        match logic::save_pos(&path, &pos) {
            Ok(()) => logln!(
                "voice_bar: position saved ({},{}) {:?}",
                pos.x,
                pos.y,
                pos.monitor
            ),
            Err(e) => logln!("voice_bar: position save failed ({e})"),
        }
    }
}

extern "system" fn wnd_proc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    unsafe {
        match msg {
            WM_PAINT => {
                let mut ps = PAINTSTRUCT::default();
                let hdc = BeginPaint(hwnd, &raw mut ps);
                if !hdc.is_invalid() {
                    let mut rc = RECT::default();
                    let _ = GetClientRect(hwnd, &raw mut rc);
                    let (w, h) = (rc.right - rc.left, rc.bottom - rc.top);
                    let mem = CreateCompatibleDC(Some(hdc));
                    let bmp = CreateCompatibleBitmap(hdc, w, h);
                    let old = SelectObject(mem, bmp.into());
                    paint(mem, w, h);
                    let _ = BitBlt(hdc, 0, 0, w, h, Some(mem), 0, 0, SRCCOPY);
                    SelectObject(mem, old);
                    let _ = DeleteObject(bmp.into());
                    let _ = DeleteDC(mem);
                    let _ = EndPaint(hwnd, &raw const ps);
                }
                LRESULT(0)
            }
            WM_ERASEBKGND => LRESULT(1),
            // 포커스·활성화 절대 불가.
            WM_MOUSEACTIVATE => LRESULT(isize::try_from(MA_NOACTIVATE).unwrap_or(isize::MAX)),
            WM_LBUTTONDOWN => {
                on_lbutton_down(hwnd, lparam);
                LRESULT(0)
            }
            WM_MOUSEMOVE => {
                on_mouse_move(hwnd);
                LRESULT(0)
            }
            WM_LBUTTONUP => {
                on_lbutton_up(hwnd);
                LRESULT(0)
            }
            WM_CAPTURECHANGED => {
                // 캡처를 잃으면(다른 창이 가져감) 끌기·눌림을 취소한다.
                BAR.with(|b| {
                    let mut b = b.borrow_mut();
                    b.drag = None;
                    b.pressed = None;
                });
                LRESULT(0)
            }
            WM_TIMER => {
                match wparam.0 {
                    TIMER_TICK => {
                        BAR.with(|b| b.borrow_mut().phase += 1);
                        let _ = InvalidateRect(Some(hwnd), None, false);
                    }
                    TIMER_RESULT => {
                        let _ = KillTimer(Some(hwnd), TIMER_RESULT);
                        BAR.with(|b| b.borrow_mut().result = None);
                        refresh();
                    }
                    _ => {}
                }
                LRESULT(0)
            }
            // 모니터 구성이 바뀌면 기억한 자리를 다시 풀어 안쪽으로 당긴다.
            WM_DISPLAYCHANGE => {
                BAR.with(|b| b.borrow_mut().center = None);
                refresh();
                LRESULT(0)
            }
            // WM_DPICHANGED: 배율은 자리마다 우리가 계산한다 — 시스템의 자동 크기 변경을 막는다.
            // WM_DESTROY: 이 창의 파괴가 프로세스를 끝내면 안 된다.
            WM_DPICHANGED | WM_DESTROY => LRESULT(0),
            _ => DefWindowProcW(hwnd, msg, wparam, lparam),
        }
    }
}
