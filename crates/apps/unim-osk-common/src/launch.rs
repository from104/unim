//! 두 창이 뜰 때 똑같이 하는 일.

use std::process::ExitCode;

use crate::session::{self, Command};
use crate::window;

/// 명령줄에서 받은 것.
pub struct Args {
    pub command: Command,
    /// 보이기·숨기기를 직접 적었다.
    pub explicit: bool,
    pub background: bool,
    /// GNOME 확장이 우리를 띄웠다 — 글쇠를 표준 출력으로 넘긴다.
    pub pipe: bool,
}

impl Args {
    /// 떠 있는 창에 명령을 넘기고 끝낼 일이면 참.
    #[must_use]
    pub fn handed_over(&self) -> bool {
        // 확장이 띄웠으면 확장과 이어지지 않은 옛 창은 글쇠를 보낼 수 없으니 닫고 대신 뜬다.
        let command = if self.pipe { Command::Hide } else { self.command };
        (session::send_to_running(command) && !self.pipe) || self.command == Command::Hide
    }
}

/// 말과 그리는 길을 정하고 창을 연다. `open` 은 창이 닫힐 때까지 돌아오지 않는다.
pub fn run(pipe: bool, open: impl FnOnce() -> Result<(), slint::PlatformError>) -> ExitCode {
    rust_i18n::set_locale(unim_keymap_common::detect_locale());
    let opened = install_backend().and_then(|()| {
        #[cfg(target_os = "linux")]
        if pipe {
            session::watch_stdin();
        }
        #[cfg(not(target_os = "linux"))]
        let _ = pipe;
        open().map_err(|e| e.to_string())
    });
    if let Err(e) = opened {
        eprintln!("[unim-osk] 창을 띄우지 못했다(Linux 에서는 X11 이나 XWayland 가 있어야 한다): {e}");
        return ExitCode::FAILURE;
    }
    ExitCode::SUCCESS
}

/// 창 속성을 끼워 넣은 winit 백엔드를 단다. Linux 는 늘 X11(`XWayland`)로 뜬다.
fn install_backend() -> Result<(), String> {
    let builder = i_slint_backend_winit::Backend::builder()
        .with_renderer_name("skia")
        .with_window_attributes_hook(window::attributes);
    #[cfg(target_os = "linux")]
    let builder = {
        use i_slint_backend_winit::winit::platform::x11::EventLoopBuilderExtX11;
        let mut events = i_slint_backend_winit::winit::event_loop::EventLoop::with_user_event();
        events.with_x11();
        builder.with_event_loop_builder(events)
    };
    let backend = builder.build().map_err(|e| e.to_string())?;
    slint::platform::set_platform(Box::new(backend)).map_err(|e| e.to_string())
}

/// 창의 앱 이름을 정한다. 창을 만든 뒤, 띄우기 전에 부른다.
pub fn set_app_id() {
    #[cfg(target_os = "linux")]
    let _ = slint::set_xdg_app_id(crate::APP_ID);
}

/// 화면에 쓸 글꼴 이름: (한글, 영문).
#[must_use]
pub fn fonts() -> (String, String) {
    let korean = unim_keymap_common::fonts::korean_font_family();
    let latin = unim_keymap_common::fonts::latin_font_family(&korean);
    (korean, latin)
}
