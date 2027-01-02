//! 데몬·cli·XIM·Wayland 프런트의 본체와 입력 엔진을 한 벌만 담은 공유 라이브러리.
//!
//! 데스크톱 라이브러리(GTK 등)에 기대는 것은 넣지 않는다. 데몬과 cli 까지 그것을 싣게 된다.
#![cfg(target_os = "linux")]

unim_shared::entries! {
    unim_cli_main => unim_cli,
    unim_daemon_main => unim_daemon,
    unim_wayland_main => unim_wayland,
    unim_xim_main => unim_xim,
}
