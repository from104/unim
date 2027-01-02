//! 숫자패드 창: 실제 숫자패드로 글자를 칠 때 자판 배열을 비치는 작은 창으로 보여 준다.
//!
//! 화면 키보드와 다른 창이고 다른 프로세스로 뜨지만, 실행 파일은 `unim-osk --pad` 로 함께 쓴다.

mod keypad;
mod num_lock;
mod pad;

use std::process::ExitCode;

use unim_osk_common::launch::{self, Args};
use unim_osk_common::session;

slint::include_modules!();
rust_i18n::i18n!("../unim-osk-common/locales", fallback = "en");
unim_osk_common::slint_cell!(CellView);

/// 창을 띄우고 끝날 때까지 돈다. 띄울 일이 없거나 이미 떠 있으면 바로 돌아온다.
pub fn main(args: &Args) -> ExitCode {
    unim_osk_common::set_pad();
    if !pad::wanted_by_settings() || (!args.explicit && !args.pipe && stays_running()) {
        return ExitCode::SUCCESS;
    }
    if args.explicit && args.handed_over() {
        return ExitCode::SUCCESS;
    }
    #[cfg(target_os = "linux")]
    if !args.pipe && session::gnome_wayland() {
        let _ = if args.background || !args.explicit {
            session::ask_gnome_extension_to_wait()
        } else {
            session::ask_gnome_extension(args.command)
        };
        // 팝업은 확장이 켜질 때 스스로 띄운다. 여기서 따로 뜨면 둘이 된다.
        return ExitCode::SUCCESS;
    }
    // 데몬이 거듭 부르는 팝업은 이름을 얻지 못하면 여럿이 뜰 수 있다.
    let Ok(_instance) = session::start() else { return ExitCode::SUCCESS };
    launch::run(args.pipe, || open(args.pipe))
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

fn open(pipe: bool) -> Result<(), slint::PlatformError> {
    let ui = PadWindow::new()?;
    pad::set_font(&ui);
    launch::set_app_id();
    let app = pad::start(&ui, pipe);
    let result = slint::run_event_loop_until_quit();
    // 글쇠를 보내는 스레드가 눌린 글쇠를 다 떼고 끝나기를 기다린다.
    drop(app);
    result
}
