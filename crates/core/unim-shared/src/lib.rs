//! 여러 실행 파일의 본체를 담는 공유 라이브러리(`unim-base`·`unim-desktop`·`unim-gui`)가 함께 쓰는 진입점 틀.
//!
//! 내보내는 것은 C 함수뿐이라 Rust ABI 나 DLL 의 내보내기 수 제한과 상관없다. 여는 쪽은 `unim-launch`.
//! 한 프로세스는 진입점 가운데 하나만 부른다.

use std::io::Write;
use std::process::{ExitCode, Termination};

/// `이름 => 크레이트` 마다 그 크레이트의 `main` 을 부르는 C 함수를 내보낸다.
#[macro_export]
macro_rules! entries {
    ($($name:ident => $app:ident),* $(,)?) => {$(
        #[unsafe(no_mangle)]
        extern "C" fn $name() -> i32 {
            $crate::run($app::main)
        }
    )*};
}

/// 앱의 `main` 을 부른다. 실행 파일이 `no_main` 이라 Rust 런타임이 하던 준비와 마무리를 여기서 한다.
#[must_use]
pub fn run<T: Termination>(app: fn() -> T) -> i32 {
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
