//! unim-cli 빌드 스크립트 — Windows exe 에 VERSIONINFO 를 임베드한다.
//!
//! MSI 에 실리는 다른 PE(unim-tsf, unim-settings, unim-popup-win)와 같은 Defender 오탐
//! 대응(Bearfoos.B!ml, 2026-09-03)이다. 리눅스 빌드에는 아무 일도 하지 않는다.

// 공유 헬퍼: build-support/version_rc.rs 의 embed_version_rc() (버전은 CARGO_PKG_VERSION 추종).
#[cfg(windows)]
include!("../../dev/build-support/version_rc.rs");

fn main() {
    #[cfg(windows)]
    {
        embed_version_rc(None, "UNIM Korean IME - Command Line Tool", "unim-cli.exe", "VFT_APP");
    }
}
