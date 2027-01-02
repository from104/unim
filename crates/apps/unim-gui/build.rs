#[cfg(windows)]
include!("../../dev/build-support/version_rc.rs");

fn main() {
    #[cfg(windows)]
    embed_version_rc(None, "UNIM Korean IME - Graphical apps", "unim_gui.dll", "VFT_DLL");
}
