//! UNIM 화면 키보드 — 마우스·머물기·스위치로 글쇠를 누르고, 지금 자판의 배열을 본다.
//!
//! 글자가 아니라 글쇠를 보낸다. 한글 조합과 자동 교정은 물리 키보드로 칠 때와 똑같이 입력기가 한다.

// Windows: 콘솔 창 없이 GUI 로만 뜬다(unim-settings 와 같다).
#![cfg_attr(windows, windows_subsystem = "windows")]
mod app;
mod click;
mod faces;
mod gamepad;
mod labels;

use std::process::ExitCode;

use unim_osk_common::launch::{self, Args};
use unim_osk_common::session::{self, Command};

slint::include_modules!();
rust_i18n::i18n!("../unim-osk-common/locales", fallback = "en");
unim_osk_common::slint_cell!(CellView);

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

/// 명령줄 옵션. `Err` 는 바로 끝낼 종료 코드. 참이면 숫자패드 창이다.
fn parse(args: impl Iterator<Item = String>) -> Result<(Args, bool), ExitCode> {
    let mut pad = false;
    let mut out = Args { command: Command::Show, explicit: false, background: false, pipe: false };
    for a in args {
        out.explicit |= matches!(a.as_str(), "--show" | "--hide" | "--toggle");
        match a.as_str() {
            "--show" => out.command = Command::Show,
            "--hide" => out.command = Command::Hide,
            "--toggle" => out.command = Command::Toggle,
            "--pad" => pad = true,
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
    Ok((out, pad))
}

fn main() -> ExitCode {
    // 엔진 개발 로그에 글쇠가 남지 않게 끈다.
    // SAFETY: 스레드를 만들기 전, 진입부의 단일 스레드에서만 부른다.
    unsafe { std::env::remove_var("UNIM_DEVELOP") };
    let (args, pad) = match parse(std::env::args().skip(1)) {
        Ok(a) => a,
        Err(code) => return code,
    };
    // 숫자패드 창은 다른 크레이트지만 실행 파일은 하나다 — 그리는 엔진이 통째로 들어 있어 둘로 나누면 꾸러미가
    // 그만큼 커진다.
    if pad {
        return unim_osk_pad::main(&args);
    }
    if args.handed_over() {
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
        Err(running) if running && !args.pipe => return ExitCode::SUCCESS,
        Err(_) => None,
    };
    launch::run(args.pipe, || open(&args))
}

fn open(args: &Args) -> Result<(), slint::PlatformError> {
    let ui = OskWindow::new()?;
    app::set_font(&ui);
    ui.set_version_text(format!("unim-osk {}", env!("CARGO_PKG_VERSION")).into());
    launch::set_app_id();
    let app = app::start(&ui, args.pipe, args.background);
    let result = slint::run_event_loop_until_quit();
    // 글쇠를 보내는 스레드가 눌린 글쇠를 다 떼고 끝나기를 기다린다.
    drop(app);
    result
}
