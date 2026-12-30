//! UNIM 화면 키보드 — 마우스·머물기·스위치로 글쇠를 누르고, 지금 자판의 배열을 본다.
//!
//! 글자가 아니라 글쇠를 보낸다. 한글 조합과 자동 교정은 물리 키보드로 칠 때와 똑같이 입력기가 한다.

// Windows: 콘솔 창 없이 GUI 로만 뜬다(unim-settings 와 같다).
#![cfg_attr(windows, windows_subsystem = "windows")]

mod app;
mod click;
mod core;
mod icons;
mod inject;
mod labels;
mod legend;
mod pad;
mod session;
mod settings;
mod window;

use std::process::ExitCode;
use std::sync::OnceLock;

use session::Command;

slint::include_modules!();
rust_i18n::i18n!("locales", fallback = "en");

#[cfg(target_os = "linux")]
pub(crate) const APP_ID: &str = "io.github.from104.unim.ScreenKeyboard";

static PAD: OnceLock<bool> = OnceLock::new();

/// 화면 키보드가 아니라 숫자패드 팝업으로 떴는가.
pub(crate) fn is_pad() -> bool {
    PAD.get().copied().unwrap_or(false)
}

const USAGE: &str = "Usage: unim-osk [OPTION]

On-screen keyboard for UNIM. Without an option it is shown.

Options:
      --show        Show the keyboard
      --hide        Hide it
      --toggle      Show it, or hide it when it is visible
      --pad         Show the layout on a small window while the number pad types Korean
                    (with --show, --hide or --toggle: unfold or fold that window)
      --background  Start hidden and wait for a text field (needs \"show automatically\")
  -h, --help        Print usage and exit
  -V, --version     Print version and exit
";

struct Args {
    command: Command,
    /// 보이기·숨기기를 직접 적었다.
    explicit: bool,
    background: bool,
    /// GNOME 확장이 우리를 띄웠다 — 글쇠를 표준 출력으로 넘긴다.
    pipe: bool,
}

/// 명령줄 옵션. `Err` 는 바로 끝낼 종료 코드.
fn parse(args: impl Iterator<Item = String>) -> Result<Args, ExitCode> {
    let mut out = Args { command: Command::Show, explicit: false, background: false, pipe: false };
    for a in args {
        out.explicit |= matches!(a.as_str(), "--show" | "--hide" | "--toggle");
        match a.as_str() {
            "--show" => out.command = Command::Show,
            "--hide" => out.command = Command::Hide,
            "--toggle" => out.command = Command::Toggle,
            "--pad" => {
                let _ = PAD.set(true);
            }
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
    if is_pad() && (!pad::wanted_by_settings() || (!args.explicit && !args.pipe && stays_running())) {
        return ExitCode::SUCCESS;
    }
    // 확장이 띄웠으면 확장과 이어지지 않은 옛 창은 글쇠를 보낼 수 없으니 닫고 대신 뜬다.
    let command = if args.pipe { Command::Hide } else { args.command };
    let ask = !is_pad() || args.explicit;
    if ask && ((session::send_to_running(command) && !args.pipe) || args.command == Command::Hide) {
        return ExitCode::SUCCESS;
    }
    #[cfg(target_os = "linux")]
    if !args.pipe && session::gnome_wayland() {
        let asked = if args.background || (is_pad() && !args.explicit) {
            session::ask_gnome_extension_to_wait()
        } else {
            session::ask_gnome_extension(args.command)
        };
        // 팝업은 확장이 켜질 때 스스로 띄운다. 여기서 따로 뜨면 둘이 된다.
        if asked || is_pad() {
            return ExitCode::SUCCESS;
        }
        eprintln!("[unim-osk] UNIM GNOME 확장이 답하지 않아 배열 보기로만 연다");
    }
    // 이름을 쥔 채로 끝까지 간다. D-Bus 가 없으면 단일 인스턴스 없이 돈다.
    let _instance = match session::start() {
        Ok(i) => Some(i),
        // 데몬이 거듭 부르는 팝업은 이름을 얻지 못하면 여럿이 뜰 수 있다.
        Err(running) if (running && !args.pipe) || is_pad() => return ExitCode::SUCCESS,
        Err(_) => None,
    };
    rust_i18n::set_locale(unim_keymap_common::detect_locale());
    if let Err(e) = install_backend().and_then(|()| run(&args).map_err(|e| e.to_string())) {
        eprintln!("[unim-osk] 창을 띄우지 못했다(Linux 에서는 X11 이나 XWayland 가 있어야 한다): {e}");
        return ExitCode::FAILURE;
    }
    ExitCode::SUCCESS
}

/// 이미 떠 있고 곧 끝나지도 않는가. 데몬이 다시 시작하면 옛 데몬이 띄운 것이 막 끝나는 참일 수 있다.
fn stays_running() -> bool {
    (0..8).all(|i| {
        if i > 0 {
            std::thread::sleep(std::time::Duration::from_millis(300));
        }
        session::is_running()
    })
}

fn run(args: &Args) -> Result<(), slint::PlatformError> {
    #[cfg(target_os = "linux")]
    if args.pipe {
        session::watch_stdin();
    }
    if is_pad() {
        let ui = PadWindow::new()?;
        app::set_pad_font(&ui);
        #[cfg(target_os = "linux")]
        let _ = slint::set_xdg_app_id(APP_ID);
        let app = pad::start(&ui, args.pipe);
        let result = slint::run_event_loop_until_quit();
        drop(app);
        return result;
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
