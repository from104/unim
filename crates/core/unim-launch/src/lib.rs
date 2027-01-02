//! 배포용 실행 파일의 틀: 본체가 든 공유 라이브러리를 열어 제 진입점을 부르기만 한다.
//!
//! 본체는 `unim-base`(데몬·cli·XIM·Wayland)·`unim-desktop`(트레이·팝업)·`unim-gui`(창을 가진 앱)에 한 벌씩만 있다.
//! 실행 파일이 프로그램마다 따로 있으므로 `/proc/PID/exe`·아이콘·작업 관리자 이름은 그대로다.
//!
//! 실행 파일이 작아야 하므로 `no_std`·`no_main` 으로 쓴다(표준 라이브러리를 넣으면 저마다 300KB 가 는다).
//! Rust 런타임이 하던 준비는 라이브러리 쪽 진입점이 한다(`unim-shared` 의 `run`).
#![no_std]

/// 실행 파일의 C 진입점 `main` 을 만든다. 인자는 라이브러리와 그것이 내보내는 함수의 이름이다.
#[macro_export]
macro_rules! launch {
    ($library:literal, $entry:ident) => {
        #[unsafe(no_mangle)]
        pub extern "C" fn main(_argc: i32, _argv: *const *const u8) -> i32 {
            #[cfg(unix)]
            {
                $crate::open(concat!("lib", $library, ".so\0"), concat!(stringify!($entry), "\0"))
            }
            // Windows 는 보통의 DLL 가져오기로 부른다. DLL 은 실행 파일 폴더에서 먼저 찾고, 없으면 Windows 가 알린다.
            #[cfg(windows)]
            {
                #[link(name = $library, kind = "raw-dylib")]
                unsafe extern "C" {
                    fn $entry() -> i32;
                }
                // SAFETY: 인자가 없는 진입점이다(`unim-shared` 의 `entries!`).
                unsafe { $entry() }
            }
        }

        /// 여는 코드는 패닉하지 않는다. `no_std` 실행 파일이면 있어야 해서 둔다.
        #[panic_handler]
        fn panic(_: &core::panic::PanicInfo<'_>) -> ! {
            unsafe extern "C" {
                safe fn abort() -> !;
            }
            abort()
        }

        /// 최적화하지 않은 빌드는 쓰이지 않는 `core` 코드가 남아 이 이름을 찾는다. 부르는 곳은 없다.
        #[cfg(all(unix, debug_assertions))]
        #[unsafe(no_mangle)]
        extern "C" fn rust_eh_personality() {}
    };
}

// 표준 라이브러리가 없으면 C 런타임도 따로 청해야 한다.
#[cfg(unix)]
#[link(name = "c")]
unsafe extern "C" {}
#[cfg(windows)]
#[link(name = "msvcrt")]
unsafe extern "C" {}

/// 공유 라이브러리 `library` 를 열고 `entry`(둘 다 NUL 로 끝나는 이름)를 부른다. 돌아온 값이 프로세스 종료 코드다.
#[cfg(unix)]
#[must_use]
pub fn open(library: &'static str, entry: &'static str) -> i32 {
    /// 라이브러리를 열지 못했을 때의 종료 코드(셸의 「실행할 수 없음」과 같다).
    const CANNOT_RUN: i32 = 126;
    type Entry = unsafe extern "C" fn() -> i32;

    // 찾는 자리는 실행 파일의 RUNPATH(`$ORIGIN/../lib/unim`)가 정한다 — 앱의 `build.rs`.
    // SAFETY: NUL 로 끝나는 이름을 넘기고, 얻은 주소는 null 이 아닐 때만 그 모양(`unim-shared` 의 `entries!`)대로 부른다.
    unsafe {
        let library = libc::dlopen(library.as_ptr().cast(), libc::RTLD_NOW);
        if !library.is_null() {
            let found = libc::dlsym(library, entry.as_ptr().cast());
            if !found.is_null() {
                return core::mem::transmute::<*mut libc::c_void, Entry>(found)();
            }
        }
        let reason = libc::dlerror();
        if !reason.is_null() {
            for part in [c"unim: ".as_ptr(), reason.cast_const(), c"\n".as_ptr()] {
                libc::write(libc::STDERR_FILENO, part.cast(), libc::strlen(part));
            }
        }
    }
    CANNOT_RUN
}
