//! 본체는 `lib.rs` 에 있다. 개발 빌드는 본체를 통째로 링크하고, 배포 빌드(`shared-gui`)는 창을 가진 앱이 함께 쓰는
//! 공유 라이브러리(`unim-gui`)를 여는 작은 실행 파일이 된다.
#![cfg_attr(windows, windows_subsystem = "windows")]
#![cfg_attr(feature = "shared-gui", no_std, no_main)]

#[cfg(feature = "shared-gui")]
unim_gui_launch::launch!(unim_typing_practice_main);

#[cfg(not(feature = "shared-gui"))]
fn main() -> impl std::process::Termination {
    unim_typing_practice::main()
}
