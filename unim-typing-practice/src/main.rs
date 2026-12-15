//! UNIM 타자 연습 — Slint UI.

mod active_layout;
mod app;
mod corpus;
mod daemon_check;
mod keyboard;
mod logic;
mod portal;
mod practice_engine;
mod text_norm;

use slint::ComponentHandle;

slint::include_modules!();
rust_i18n::i18n!("locales", fallback = "en");

const APP_ID: &str = "io.github.from104.unim.TypingPractice";

fn main() -> Result<(), slint::PlatformError> {
    // 키열 탐색(unim::typefix 시뮬레이터)은 음절 하나에 조합 로그 수만 줄을 남긴다.
    // UNIM_DEVELOP=1 세션에서 띄우면 그 로그 쓰기로 메인 스레드가 수십 초 멈추므로
    // 이 앱에서는 엔진 개발 로그를 끈다. 스레드를 만들기 전이라 안전하다.
    std::env::remove_var("UNIM_DEVELOP");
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

    unim_keymap_common::init_locale();
    rust_i18n::set_locale(unim_keymap_common::detect_locale());
    let font = korean_font_family();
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
            use i_slint_backend_winit::{WinitWindowAccessor, WinitWindowEventResult};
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
    set_app_id();
    ui.global::<I18n>().on_tr(|k| rust_i18n::t!(k.as_str()).to_string().into());
    ui.set_ui_font_family(font.into());
    let _ctrl = app::build(&ui);
    ui.run()
}

/// 창 관리자가 데스크톱 파일(아이콘·이름)과 창을 잇는 데 쓴다. Slint 플랫폼이 만들어진 뒤,
/// 창을 보이기 전에 불러야 한다.
fn set_app_id() {
    let _ = slint::set_xdg_app_id(APP_ID);
}

/// 한글을 그릴 기본 글꼴 — fontconfig(`fc-match :lang=ko`)가 고른 설치된 글꼴의 첫 패밀리.
/// 명시하지 않으면 Skia 의 부재 글꼴 대체가 fontconfig 와 달라 한글이 □로 나올 수 있다
/// (unim-settings 와 같은 방식). 찾지 못하면 빈 문자열 → 시스템 기본.
fn korean_font_family() -> String {
    std::process::Command::new("fc-match")
        .args(["-f", "%{family}", ":lang=ko"])
        .output()
        .ok()
        .filter(|o| o.status.success())
        .and_then(|o| {
            String::from_utf8_lossy(&o.stdout)
                .split(',')
                .next()
                .map(|f| f.trim().to_string())
        })
        .filter(|f| !f.is_empty())
        .unwrap_or_default()
}
