//! DLL 에 VERSIONINFO 를 넣는다(`build-support/version_rc.rs`).

#[cfg(windows)]
include!("../../dev/build-support/version_rc.rs");

fn main() {
    #[cfg(windows)]
    embed_version_rc(
        None,
        "UNIM Korean IME - English layout helper for password fields",
        "unim_charhook.dll",
        "VFT_DLL",
    );
}
