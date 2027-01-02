// Windows 아이콘·VERSIONINFO 임베드: build-support/version_rc.rs 의 embed_version_rc()
// (unim-settings/build.rs 와 같은 방식, 버전은 CARGO_PKG_VERSION 을 따른다).
#[cfg(windows)]
include!("../../dev/build-support/version_rc.rs");

fn main() {
    let config =
        slint_build::CompilerConfiguration::new().with_bundled_translations("translations");
    slint_build::compile_with_config("ui/studio.slint", config).expect("slint compile failed");

    // Slint(winit/렌더러) 초기화가 Windows 기본 1MB 메인 스레드 스택을 넘을 수 있다
    // (설정 앱에서 확인된 문제). MSVC 링커에 16MB 스택을 요청한다.
    if std::env::var("CARGO_CFG_TARGET_ENV").as_deref() == Ok("msvc") {
        println!("cargo:rustc-link-arg-bins=/STACK:16777216");
    }

    // 작업표시줄·탐색기·바로가기 아이콘은 exe 의 아이콘 리소스에서 온다.
    #[cfg(windows)]
    embed_version_rc(
        Some("../../../packaging/windows/assets/unim-keymap-studio.ico"),
        "UNIM Keymap Studio",
        "unim-keymap-studio.exe",
        "VFT_APP",
    );
}
