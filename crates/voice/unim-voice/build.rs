//! unim-voice 빌드 스크립트 - Windows 에서 exe 에 VERSIONINFO 를 임베드하고, Linux 배포 빌드에서
//! 음성 엔진 라이브러리를 찾을 자리를 넣는다.
//!
//! Defender 오탐(Bearfoos.B!ml) 대응으로 MSI 에 실리는 다른 PE(unim-tsf, unim-settings,
//! unim-popup-win)와 같은 공유 헬퍼를 쓴다. 버전은 `CARGO_PKG_VERSION` 을 따른다.

#[cfg(windows)]
include!("../../dev/build-support/version_rc.rs");

fn main() {
    // dynamic-backends(배포 빌드): libtranscribe·libggml* 은 `make install-voice` 가 <PREFIX>/lib/unim-voice 에 둔다.
    // `make build-voice` 는 같은 상대 자리인 target/lib/unim-voice 에 링크를 걸어, 빌드 폴더에서도 바로 뜬다.
    if std::env::var_os("CARGO_FEATURE_DYNAMIC_BACKENDS").is_some()
        && std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("linux")
    {
        println!("cargo:rustc-link-arg-bins=-Wl,-rpath,$ORIGIN/../lib/unim-voice");
    }
    #[cfg(windows)]
    {
        embed_version_rc(
            None,
            "UNIM Korean IME - Voice Input",
            "unim-voice.exe",
            "VFT_APP",
        );
    }
}
