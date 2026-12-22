//! unim-voice 빌드 스크립트 - Windows 에서 exe 에 VERSIONINFO 를 임베드한다.
//!
//! Defender 오탐(Bearfoos.B!ml) 대응으로 MSI 에 실리는 다른 PE(unim-tsf, unim-settings,
//! unim-popup-win)와 같은 공유 헬퍼를 쓴다. 버전은 `CARGO_PKG_VERSION` 을 따른다.

#[cfg(windows)]
include!("../build-support/version_rc.rs");

fn main() {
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
