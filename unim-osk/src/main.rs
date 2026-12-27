//! UNIM 화면 키보드 — 마우스·머물기·스위치로 글쇠를 누르고, 지금 자판의 배열을 본다.
//!
//! 글자가 아니라 글쇠를 보낸다. 한글 조합과 자동 교정은 물리 키보드로 칠 때와 똑같이 입력기가 한다.

// Windows: 콘솔 창 없이 GUI 로만 뜬다(unim-settings 와 같다).
#![cfg_attr(windows, windows_subsystem = "windows")]

mod app;
mod click;
mod core;
mod inject;
mod labels;
mod session;
mod settings;
mod window;

use std::process::ExitCode;

use session::Command;

slint::include_modules!();
rust_i18n::i18n!("locales", fallback = "en");

#[cfg(target_os = "linux")]
pub(crate) const APP_ID: &str = "io.github.from104.unim.ScreenKeyboard";

const USAGE: &str = "Usage: unim-osk [OPTION]

On-screen keyboard for UNIM. Without an option it is shown.

Options:
      --show        Show the keyboard
      --hide        Hide it
      --toggle      Show it, or hide it when it is visible
      --background  Start hidden and wait for a text field (needs \"show automatically\")
  -h, --help        Print usage and exit
  -V, --version     Print version and exit
";

struct Args {
    command: Command,
    background: bool,
    /// GNOME 확장이 우리를 띄웠다 — 글쇠를 표준 출력으로 넘긴다.
    pipe: bool,
}

/// 명령줄 옵션. `Err` 는 바로 끝낼 종료 코드.
fn parse(args: impl Iterator<Item = String>) -> Result<Args, ExitCode> {
    let mut out = Args { command: Command::Show, background: false, pipe: false };
    for a in args {
        match a.as_str() {
            "--show" => out.command = Command::Show,
            "--hide" => out.command = Command::Hide,
            "--toggle" => out.command = Command::Toggle,
            "--background" => out.background = true,
            "--gnome-pipe" if cfg!(target_os = "linux") => out.pipe = true,
            "-h" | "--help" => {
                print!("{USAGE}");
                return Err(ExitCode::SUCCESS);
            }
            "-V" | "--version" => {
                println!("unim-osk {}", env!("CARGO_PKG_VERSION"));
                return Err(ExitCode::SUCCESS);
            }
            other => {
                eprintln!("unim-osk: unknown option '{other}'\n\n{USAGE}");
                return Err(ExitCode::from(2));
            }
        }
    }
    Ok(out)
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

fn main() -> ExitCode {
    // 엔진 개발 로그에 글쇠가 남지 않게 끈다.
    // SAFETY: 스레드를 만들기 전, 진입부의 단일 스레드에서만 부른다.
    unsafe { std::env::remove_var("UNIM_DEVELOP") };
    let args = match parse(std::env::args().skip(1)) {
        Ok(a) => a,
        Err(code) => return code,
    };
    // 확장이 띄웠으면 확장과 이어지지 않은 옛 창은 글쇠를 보낼 수 없으니 닫고 대신 뜬다.
    let command = if args.pipe { Command::Hide } else { args.command };
    if (session::send_to_running(command) && !args.pipe) || args.command == Command::Hide {
        return ExitCode::SUCCESS;
    }
    #[cfg(target_os = "linux")]
    if !args.pipe && session::gnome_wayland() {
        let asked = if args.background {
            session::ask_gnome_extension_to_wait()
        } else {
            session::ask_gnome_extension(args.command)
        };
        if asked {
            return ExitCode::SUCCESS;
        }
        eprintln!("[unim-osk] UNIM GNOME 확장이 답하지 않아 배열 보기로만 연다");
    }
    // 이름을 쥔 채로 끝까지 간다. D-Bus 가 없으면 단일 인스턴스 없이 돈다.
    let _instance = match session::start() {
        Ok(i) => Some(i),
        Err(true) if !args.pipe => return ExitCode::SUCCESS,
        Err(_) => None,
    };
    rust_i18n::set_locale(unim_keymap_common::detect_locale());
    if let Err(e) = install_backend().and_then(|()| run(&args).map_err(|e| e.to_string())) {
        eprintln!("[unim-osk] 창을 띄우지 못했다(Linux 에서는 X11 이나 XWayland 가 있어야 한다): {e}");
        return ExitCode::FAILURE;
    }
    ExitCode::SUCCESS
}

fn run(args: &Args) -> Result<(), slint::PlatformError> {
    #[cfg(target_os = "linux")]
    if args.pipe {
        session::watch_stdin();
    }
    let ui = OskWindow::new()?;
    app::set_font(&ui);
    ui.set_version_text(format!("unim-osk {}", env!("CARGO_PKG_VERSION")).into());
    #[cfg(target_os = "linux")]
    let _ = slint::set_xdg_app_id(APP_ID);
    let app = app::start(&ui, args.pipe, args.background);
    let result = slint::run_event_loop_until_quit();
    // 글쇠를 보내는 스레드가 눌린 글쇠를 다 떼고 끝나기를 기다린다.
    drop(app);
    result
}
