//! UNIM 타자 연습 — Slint UI.

// Windows: 콘솔 창 없이 GUI 로만 뜬다(unim-settings 와 같다).
#![cfg_attr(windows, windows_subsystem = "windows")]

mod active_layout;
mod app;
mod corpus;
mod daemon_check;
mod keyboard;
mod logic;
mod platform;
mod portal;
mod practice_engine;
mod text_norm;

use slint::ComponentHandle;

slint::include_modules!();
rust_i18n::i18n!("locales", fallback = "en");

#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
const APP_ID: &str = "io.github.from104.unim.TypingPractice";

/// Windows: 조합 없이 확정된 글(한글 상태의 기호·공백, 영문 상태의 글자)을 winit 이 버리지 않게
/// 메시지 훅을 단 winit 백엔드를 쓴다(`unim_windows_common::ime_queue`). 실패하면 기본 백엔드로 진행한다.
#[cfg(windows)]
fn install_backend_with_ime_hook() {
    use i_slint_backend_winit::winit::{event_loop::EventLoop, platform::windows::EventLoopBuilderExtWindows};

    let mut events = EventLoop::with_user_event();
    events.with_msg_hook(unim_windows_common::ime_queue::unpaired_commit_hook());
    let installed = i_slint_backend_winit::Backend::builder()
        .with_renderer_name("skia")
        .with_event_loop_builder(events)
        .build()
        .and_then(|b| {
            slint::platform::set_platform(Box::new(b)).map_err(|e| slint::PlatformError::Other(e.to_string()))
        });
    if let Err(e) = installed {
        eprintln!("[unim-typing-practice] winit 백엔드 준비 실패 — 기본 백엔드로 진행한다: {e}");
    }
}

fn main() -> Result<(), slint::PlatformError> {
    // 키열 탐색(unim::typefix 시뮬레이터)은 음절 하나에 조합 로그 수만 줄을 남긴다.
    // UNIM_DEVELOP=1 세션에서 띄우면 그 로그 쓰기로 메인 스레드가 수십 초 멈추므로
    // 이 앱에서는 엔진 개발 로그를 끈다. 스레드를 만들기 전이라 안전하다.
    // SAFETY: 스레드를 만들기 전, 진입부의 단일 스레드에서만 부른다.
    unsafe { std::env::remove_var("UNIM_DEVELOP") };
    // 창을 띄우기 전에 명령줄 인자를 본다(man 페이지의 --help, 그리고 --version).
    if let Some(arg) = std::env::args().nth(1) {
        match arg.as_str() {
            "-h" | "--help" => {
                println!(
                    "Usage: unim-typing-practice [OPTIONS]\n\n\
                     Typing practice on the active UNIM keymap (WPM, accuracy, error heatmap).\n\n\
                     Options:\n  -h, --help     Print usage and exit\n  -V, --version  Print version and exit"
                );
                return Ok(());
            }
            "-V" | "--version" => {
                println!("unim-typing-practice {}", env!("CARGO_PKG_VERSION"));
                return Ok(());
            }
            other => {
                eprintln!("unim-typing-practice: unknown option '{other}' (see --help)");
                std::process::exit(2);
            }
        }
    }

    #[cfg(windows)]
    if std::env::var("SLINT_BACKEND").is_err() {
        install_backend_with_ime_hook();
    }
    rust_i18n::set_locale(platform::detect_locale());
    let font = platform::korean_font_family();
    if !daemon_check::is_daemon_running() {
        // 데몬이 꺼져 있으면 3단계 안내 창만 띄우고, 닫으면 끝난다.
        let win = InactiveWindow::new()?;
        set_app_id();
        win.global::<I18n>().on_tr(|k| rust_i18n::t!(k.as_str()).to_string().into());
        win.set_ui_font_family(font.into());
        win.on_quit(|| {
            let _ = slint::quit_event_loop();
        });
        {
            // Esc: 도움말이면 닫고, 아니면 창을 닫는다. F1: 도움말.
            use i_slint_backend_winit::winit::event::{ElementState, WindowEvent};
            use i_slint_backend_winit::winit::keyboard::{Key, NamedKey};
            use i_slint_backend_winit::{EventResult as WinitWindowEventResult, WinitWindowAccessor};
            let weak = win.as_weak();
            win.window().on_winit_window_event(move |_, ev| {
                let WindowEvent::KeyboardInput { event, .. } = ev else {
                    return WinitWindowEventResult::Propagate;
                };
                if event.state != ElementState::Pressed {
                    return WinitWindowEventResult::Propagate;
                }
                let Some(w) = weak.upgrade() else { return WinitWindowEventResult::Propagate };
                match event.logical_key {
                    Key::Named(NamedKey::Escape) => {
                        if w.get_help_open() {
                            w.set_help_open(false);
                        } else {
                            let _ = slint::quit_event_loop();
                        }
                        WinitWindowEventResult::PreventDefault
                    }
                    Key::Named(NamedKey::F1) => {
                        w.set_help_open(true);
                        WinitWindowEventResult::PreventDefault
                    }
                    _ => WinitWindowEventResult::Propagate,
                }
            });
        }
        let weak = win.as_weak();
        win.on_start_drag(move || {
            use i_slint_backend_winit::WinitWindowAccessor;
            if let Some(w) = weak.upgrade() {
                w.window().with_winit_window(|ww| {
                    let _ = ww.drag_window();
                });
            }
        });
        return win.run();
    }

    let ui = AppWindow::new()?;
    ui.set_app_version(env!("CARGO_PKG_VERSION").into());
    set_app_id();
    ui.global::<I18n>().on_tr(|k| rust_i18n::t!(k.as_str()).to_string().into());
    ui.set_ui_font_family(font.into());
    let _ctrl = app::build(&ui);
    ui.run()
}

/// 창 관리자가 데스크톱 파일(아이콘·이름)과 창을 잇는 데 쓴다. Slint 플랫폼이 만들어진 뒤,
/// 창을 보이기 전에 불러야 한다. Windows 는 exe 아이콘 리소스를 쓰므로 할 일이 없다.
fn set_app_id() {
    #[cfg(target_os = "linux")]
    let _ = slint::set_xdg_app_id(APP_ID);
}
