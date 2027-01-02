//! unim-cli 빌드 스크립트 — Windows exe 에 VERSIONINFO 를 임베드한다.
//!
//! MSI 에 실리는 다른 PE(unim-tsf, unim-settings, unim-popup-win)와 같은 Defender 오탐
//! 대응(Bearfoos.B!ml, 2026-09-03)이다. 리눅스 빌드에는 아무 일도 하지 않는다.

// 공유 헬퍼: build-support/version_rc.rs 의 embed_version_rc() (버전은 CARGO_PKG_VERSION 추종).
#[cfg(windows)]
include!("../../dev/build-support/version_rc.rs");

fn main() {
    // 배포 빌드의 실행 파일이 공유 라이브러리를 찾는 자리.
    if std::env::var_os("CARGO_FEATURE_SHARED").is_some()
        && std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("linux")
    {
        println!("cargo:rustc-link-arg-bins=-Wl,-rpath,$ORIGIN/../lib/unim");
    }
    #[cfg(windows)]
    {
        embed_version_rc(None, "UNIM Korean IME - Command Line Tool", "unim-cli.exe", "VFT_APP");
    }
}
