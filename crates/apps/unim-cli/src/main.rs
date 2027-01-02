//! 본체는 `lib.rs` 에 있다. 개발 빌드는 본체를 통째로 링크하고, 배포 빌드(`shared`)는 데몬·cli·XIM·Wayland 가 함께 쓰는
//! 공유 라이브러리(`unim-base`)를 여는 작은 실행 파일이 된다.
#![cfg_attr(feature = "shared", no_std, no_main)]

#[cfg(feature = "shared")]
unim_launch::launch!("unim_base", unim_cli_main);

#[cfg(not(feature = "shared"))]
fn main() -> impl std::process::Termination {
    unim_cli::main()
}
