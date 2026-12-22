//! Over-The-Spot Preedit 윈도우 모듈
//!
//! `PREEDIT_POSITION` 스타일에서 서버가 직접 X11 윈도우를 생성하여
//! preedit 문자열을 렌더링합니다. `XftFont`를 사용하여 한국어을 렌더링합니다.
//!
//! 중요: Display 연결은 `UnimHandler`에서 관리하고 참조로 전달받음

use std::num::NonZeroU32;
use std::os::raw::{c_int, c_ulong};

use x11rb::protocol::xproto::ConfigureNotifyEvent;
use xim::ServerError;

/// Preedit 윈도우
///
/// Display는 소유하지 않고 참조만 가짐 (`UnimHandler`가 소유)
pub struct PeWindow {
    /// 윈도우 ID
    window: c_ulong,
    /// `XftDraw` 컨텍스트
    xft_draw: *mut x11::xft::XftDraw,
    /// `XftFont`
    xft_font: *mut x11::xft::XftFont,
    /// `XftColor` (검은색)
    xft_color: x11::xft::XftColor,
    /// 현재 preedit 문자열
    preedit: String,
    /// 윈도우 크기
    size: (u16, u16),
    /// 부모 창(앱 창 또는 루트) — 스팟 이동 때 경계 검사에 쓴다
    parent: c_ulong,
    /// 마지막으로 놓은 스팟
    spot: (c_int, c_int),
}

impl PeWindow {
    /// 새 Preedit 윈도우 생성
    pub fn new(
        display: *mut x11::xlib::Display,
        screen: c_int,
        app_win: Option<NonZeroU32>,
        spot_location: &xim::Point,
    ) -> Result<Self, ServerError> {
        let root = unsafe { x11::xlib::XRootWindow(display, screen) };
        let white_pixel = unsafe { x11::xlib::XWhitePixel(display, screen) };
        let black_pixel = unsafe { x11::xlib::XBlackPixel(display, screen) };

        let font_size = 16u16;
        let padding_x = 8u16; // 좌우 여백
        let padding_y = 4u16; // 상하 여백
        let size = (
            unim_num::f32_to_u16(f32::from(font_size) * 1.5) + padding_x * 2, // 한국어 1글자 너비 + 좌우 여백
            font_size + padding_y * 2,                       // 폰트 높이 + 상하 여백
        );

        // 앱 윈도우가 있으면 앱 윈도우를 부모로 사용 (앱 종료 시 자동 삭제)
        let parent = match app_win {
            Some(win) => c_ulong::from(win.get()),
            None => root,
        };
        let (pos_x, pos_y) = place_in_parent(display, parent, (c_int::from(spot_location.x), c_int::from(spot_location.y)), size);

        // 화면 기본 visual·depth·colormap 을 명시한다. CopyFromParent 로 두면
        // 부모(앱 창)가 투명 창(32비트 ARGB visual, 예: Glasslet)일 때 이 창도
        // 32비트가 되고, 아래 XftDrawCreate 의 기본 visual(24비트)과 어긋나
        // RENDER CreatePicture 가 BadMatch → 글자가 안 그려지고 흰 상자만
        // 남는다(기현님 2026-12-02, unim-xim 로그 request 138.4 BadMatch).
        // depth 가 부모와 달라도 되도록 colormap·border_pixel 을 함께 준다.
        let (visual, depth, colormap) = unsafe {
            (
                x11::xlib::XDefaultVisual(display, screen),
                x11::xlib::XDefaultDepth(display, screen),
                x11::xlib::XDefaultColormap(display, screen),
            )
        };
        let mut swa: x11::xlib::XSetWindowAttributes = unsafe { std::mem::zeroed() };
        swa.background_pixel = white_pixel;
        swa.border_pixel = black_pixel;
        swa.override_redirect = x11::xlib::True;
        swa.event_mask = x11::xlib::ExposureMask | x11::xlib::StructureNotifyMask;
        swa.colormap = colormap;

        let window = unsafe {
            x11::xlib::XCreateWindow(
                display,
                parent,
                pos_x,
                pos_y,
                u32::from(size.0),
                u32::from(size.1),
                0,
                depth,
                x11::xlib::InputOutput as u32,
                visual,
                x11::xlib::CWBackPixel
                    | x11::xlib::CWBorderPixel
                    | x11::xlib::CWOverrideRedirect
                    | x11::xlib::CWEventMask
                    | x11::xlib::CWColormap,
                &raw mut swa,
            )
        };

        if window == 0 {
            return Err(ServerError::Internal("XCreateWindow failed".to_string()));
        }

        set_window_hints(display, window);

        // 윈도우 표시
        unsafe {
            x11::xlib::XMapWindow(display, window);
            x11::xlib::XFlush(display);
        }

        // XftDraw 생성 (창과 같은 기본 visual·colormap)
        let xft_draw = unsafe { x11::xft::XftDrawCreate(display, window, visual, colormap) };

        if xft_draw.is_null() {
            unsafe {
                x11::xlib::XDestroyWindow(display, window);
            }
            return Err(ServerError::Internal("XftDrawCreate failed".to_string()));
        }

        let Some(xft_font) = open_font(display, screen) else {
            unsafe {
                x11::xft::XftDrawDestroy(xft_draw);
                x11::xlib::XDestroyWindow(display, window);
            }
            return Err(ServerError::Internal("XftFontOpenName failed".to_string()));
        };

        // XftColor 할당
        let mut xft_color: x11::xft::XftColor = unsafe { std::mem::zeroed() };
        unsafe {
            let color_name = b"black\0";
            x11::xft::XftColorAllocName(
                display,
                visual,
                colormap,
                color_name.as_ptr().cast::<i8>(),
                &raw mut xft_color,
            );
        }

        Ok(Self {
            window,
            xft_draw,
            xft_font,
            xft_color,
            preedit: String::with_capacity(10),
            size,
            parent,
            spot: (c_int::from(spot_location.x), c_int::from(spot_location.y)),
        })
    }

    /// 윈도우 정리 (Display는 닫지 않음 - `UnimHandler`가 소유)
    /// 앱이 먼저 종료되어 윈도우가 이미 삭제된 경우에도 안전하게 처리
    pub fn clean(self, display: *mut x11::xlib::Display, screen: c_int) {
        if display.is_null() {
            return;
        }

        unsafe {
            // 현재 에러 핸들러를 저장하고 더미 핸들러로 교체
            let old_handler = x11::xlib::XSetErrorHandler(Some(dummy_error_handler));

            let visual = x11::xlib::XDefaultVisual(display, screen);
            let colormap = x11::xlib::XDefaultColormap(display, screen);

            // Xft 리소스 정리
            x11::xft::XftColorFree(
                display,
                visual,
                colormap,
                (&raw const self.xft_color).cast_mut(),
            );
            x11::xft::XftFontClose(display, self.xft_font);
            x11::xft::XftDrawDestroy(self.xft_draw);

            // 윈도우 삭제 (이미 삭제되었어도 에러 무시)
            x11::xlib::XDestroyWindow(display, self.window);
            x11::xlib::XFlush(display);

            // 에러 핸들러 복원
            x11::xlib::XSetErrorHandler(old_handler);
        }
    }

    /// 윈도우 ID
    pub fn window(&self) -> NonZeroU32 {
        NonZeroU32::new(u32::try_from(self.window).unwrap_or(u32::MAX)).unwrap()
    }

    /// preedit 문자열 설정
    pub fn set_preedit(&mut self, s: &str) {
        self.preedit.clear();
        self.preedit.push_str(s);
    }

    /// 다시 그리기
    pub fn redraw(&mut self, display: *mut x11::xlib::Display) {
        if display.is_null() {
            return;
        }

        if self.preedit.is_empty() {
            unsafe {
                x11::xlib::XClearWindow(display, self.window);
                x11::xlib::XFlush(display);
            }
            return;
        }

        let text_bytes = self.preedit.as_bytes();
        let padding_x = 6;
        let padding_y = 4;

        // 텍스트 크기 측정
        let (text_width, text_height) = unsafe {
            let mut extents: x11::xrender::XGlyphInfo = std::mem::zeroed();
            x11::xft::XftTextExtentsUtf8(
                display,
                self.xft_font,
                text_bytes.as_ptr(),
                i32::try_from(text_bytes.len()).unwrap_or(i32::MAX),
                &raw mut extents,
            );
            (extents.width as u16, extents.height as u16)
        };

        // 윈도우 크기를 텍스트에 맞게 조정
        let new_width = text_width + u16::try_from(padding_x * 2).unwrap_or(u16::MAX);
        let new_height = text_height.max(16) + u16::try_from(padding_y * 2).unwrap_or(u16::MAX);

        if new_width != self.size.0 || new_height != self.size.1 {
            self.size = (new_width, new_height);
            unsafe {
                x11::xlib::XResizeWindow(display, self.window, u32::from(new_width), u32::from(new_height));
            }
            // 넓어지면 오른쪽·아래 경계 보정이 달라진다.
            self.place(display);
        }

        unsafe {
            x11::xlib::XClearWindow(display, self.window);
        }

        // 텍스트 그리기 (가운데 정렬)
        let x_pos = padding_x;
        let y_pos = i32::from(self.size.1) - padding_y - 2;

        unsafe {
            x11::xft::XftDrawStringUtf8(
                self.xft_draw,
                &raw const self.xft_color,
                self.xft_font,
                x_pos,
                y_pos,
                text_bytes.as_ptr(),
                i32::try_from(text_bytes.len()).unwrap_or(i32::MAX),
            );
            x11::xlib::XFlush(display);
        }
    }

    /// 스팟이 바뀌었으면 창을 새 스팟으로 옮긴다.
    ///
    /// 조합이 음절을 넘어 이어질 때(한 → 한ㄱ: "한" 확정 + "ㄱ" 조합) 창은 지우지 않고
    /// 재사용한다. 그동안 앱은 확정으로 커서를 옮기고 새 스팟을 보내는데, 창을 옮기지
    /// 않으면 새 자모가 이미 확정된 글자 위(단어 첫 자리)에 계속 그려진다 — 확정된
    /// 글자가 가려지고 조합 중인 자모는 엉뚱한 자리에 보인다.
    pub fn move_to(&mut self, display: *mut x11::xlib::Display, spot: &xim::Point) {
        let spot = (c_int::from(spot.x), c_int::from(spot.y));
        if display.is_null() || spot == self.spot {
            return;
        }
        self.spot = spot;
        self.place(display);
    }

    /// 지금 스팟·크기로 창 위치를 다시 잡는다(크기가 바뀌면 경계 보정도 바뀐다).
    fn place(&self, display: *mut x11::xlib::Display) {
        let (x, y) = place_in_parent(display, self.parent, self.spot, self.size);
        unsafe {
            x11::xlib::XMoveWindow(display, self.window, x, y);
            // 앱 창 안의 자식 창들 사이에서만 올린다. 루트가 부모면 다른 최상위 창·팝업
            // 위로 올라가므로 하지 않는다.
            let root = x11::xlib::XDefaultRootWindow(display);
            if self.parent != root {
                x11::xlib::XRaiseWindow(display, self.window);
            }
            x11::xlib::XFlush(display);
        }
    }

    /// Expose 이벤트 처리
    pub fn expose(&mut self, display: *mut x11::xlib::Display) {
        self.redraw(display);
    }

    /// `ConfigureNotify` 이벤트 처리
    pub fn configure_notify(&mut self, e: ConfigureNotifyEvent, display: *mut x11::xlib::Display) {
        self.size = (e.width, e.height);
        self.redraw(display);
    }

    /// 새로고침
    pub fn refresh(&mut self, display: *mut x11::xlib::Display) {
        self.redraw(display);
    }
}

/// 스팟 좌표를 부모 창 안에 들어오도록 보정한다.
///
/// 오른쪽을 넘으면 왼쪽으로 당기고, 아래를 넘으면 커서 위로 올린다. 음수는 0.
fn place_in_parent(
    display: *mut x11::xlib::Display,
    parent: c_ulong,
    spot: (c_int, c_int),
    size: (u16, u16),
) -> (c_int, c_int) {
    const FONT_SIZE: c_int = 16;
    let (mut pos_x, mut pos_y) = spot;
    // 부모 창 크기. 실패(창이 이미 없음 등)하면 경계 검사를 건너뛴다.
    let (parent_width, parent_height) = unsafe {
        let old_handler = x11::xlib::XSetErrorHandler(Some(dummy_error_handler));
        let mut attrs: x11::xlib::XWindowAttributes = std::mem::zeroed();
        let ok = x11::xlib::XGetWindowAttributes(display, parent, &raw mut attrs) != 0;
        x11::xlib::XSetErrorHandler(old_handler);
        if ok {
            (attrs.width as c_int, attrs.height as c_int)
        } else {
            (10000, 10000)
        }
    };
    if pos_x + c_int::from(size.0) > parent_width {
        pos_x = parent_width - c_int::from(size.0);
    }
    if pos_y + c_int::from(size.1) > parent_height {
        pos_y = pos_y - c_int::from(size.1) - FONT_SIZE;
    }
    (pos_x.max(0), pos_y.max(0))
}

/// X11 에러 무시용 더미 핸들러
unsafe extern "C" fn dummy_error_handler(
    _display: *mut x11::xlib::Display,
    _event: *mut x11::xlib::XErrorEvent,
) -> c_int {
    // 에러 무시 (앱 종료 시 윈도우가 이미 삭제되었을 수 있음)
    0
}

/// 창 종류(팝업)와 `WM_CLASS` 를 붙인다.
fn set_window_hints(display: *mut x11::xlib::Display, window: c_ulong) {
    // _NET_WM_WINDOW_TYPE 설정
    unsafe {
        let window_type_atom = x11::xlib::XInternAtom(
            display,
            c"_NET_WM_WINDOW_TYPE".as_ptr(),
            x11::xlib::False,
        );
        let popup_atom = x11::xlib::XInternAtom(
            display,
            c"_NET_WM_WINDOW_TYPE_POPUP_MENU".as_ptr(),
            x11::xlib::False,
        );
        let xa_atom = 4u64;

        x11::xlib::XChangeProperty(
            display,
            window,
            window_type_atom,
            xa_atom,
            32,
            x11::xlib::PropModeReplace,
            (&raw const popup_atom).cast::<u8>(),
            1,
        );
    }

    // WM_CLASS 설정
    unsafe {
        let wm_class: &[u8] = b"unim\0unim\0";
        let xa_string = 31u64;
        let xa_wm_class = x11::xlib::XInternAtom(
            display,
            c"WM_CLASS".as_ptr(),
            x11::xlib::False,
        );
        x11::xlib::XChangeProperty(
            display,
            window,
            xa_wm_class,
            xa_string,
            8,
            x11::xlib::PropModeReplace,
            wm_class.as_ptr(),
            i32::try_from(wm_class.len() - 1).unwrap_or(i32::MAX),
        );
    }
}

/// 조합 글을 그릴 글꼴을 연다. `D2Coding` 이 없으면 고정폭 글꼴로 대신한다.
fn open_font(display: *mut x11::xlib::Display, screen: c_int) -> Option<*mut x11::xft::XftFont> {
    // XftFont 로드
    let xft_font = unsafe {
        let font_pattern = b"D2Coding:size=14\0";
        x11::xft::XftFontOpenName(display, screen, font_pattern.as_ptr().cast::<i8>())
    };

    let xft_font = if xft_font.is_null() {
        unsafe {
            let fallback = b"monospace:size=14\0";
            x11::xft::XftFontOpenName(display, screen, fallback.as_ptr().cast::<i8>())
        }
    } else {
        xft_font
    };

    (!xft_font.is_null()).then_some(xft_font)
}
