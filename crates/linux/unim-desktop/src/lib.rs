//! 트레이와 팝업(둘 다 GTK4)의 본체를 한 벌만 담은 공유 라이브러리.
#![cfg(target_os = "linux")]

unim_shared::entries! {
    unim_indicator_main => unim_indicator,
    unim_popup_service_main => unim_popup_service,
}
