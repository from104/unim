//! 창을 가진 앱 넷의 본체와 그리는 엔진(Slint·Skia)을 한 벌만 담은 공유 라이브러리.
//!
//! 앱마다 따로 링크하면 같은 엔진이 실행 파일 수만큼 겹친다. 배포판은 이 라이브러리 하나와, 그것을 여는 작은 실행
//! 파일(`unim-gui-launch`)로 나뉜다. 내보내는 것은 아래 C 함수뿐이라 Rust ABI 나 DLL 의 내보내기 수 제한과 상관없다.
//! 한 프로세스는 이 가운데 하나만 부른다.

use std::io::Write;
use std::process::{ExitCode, Termination};

macro_rules! entries {
    ($($name:ident => $app:ident),* $(,)?) => {$(
        #[unsafe(no_mangle)]
        extern "C" fn $name() -> i32 {
            run($app::main)
        }
    )*};
}

entries! {
    unim_keymap_studio_main => unim_keymap_studio,
    unim_osk_main => unim_osk,
    unim_settings_main => unim_settings,
    unim_typing_practice_main => unim_typing_practice,
}

/// 앱의 `main` 을 부른다. 실행 파일이 `no_main` 이라 Rust 런타임이 하던 준비와 마무리를 여기서 한다.
fn run<T: Termination>(app: fn() -> T) -> i32 {
    // 런타임과 같이 SIGPIPE 를 무시한다. 그러지 않으면 읽는 쪽이 닫힌 파이프에 쓰다가 프로세스가 죽는다.
    // SAFETY: 스레드를 만들기 전에 표준 상수로 부른다.
    #[cfg(unix)]
    unsafe {
        libc::signal(libc::SIGPIPE, libc::SIG_IGN);
    }
    let code = app().report();
    let _ = std::io::stdout().flush();
    // `ExitCode` 의 값을 꺼내는 길이 아직 안정판에 없다.
    (0..=u8::MAX).find(|&n| ExitCode::from(n) == code).map_or(1, i32::from)
}
