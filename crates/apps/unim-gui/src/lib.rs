//! 창을 가진 앱 넷의 본체와 그리는 엔진(Slint·Skia)을 한 벌만 담은 공유 라이브러리.
//!
//! 앱마다 따로 링크하면 같은 엔진이 실행 파일 수만큼 겹친다. 배포판은 이 라이브러리 하나와, 그것을 여는 작은 실행
//! 파일(`unim-launch`)로 나뉜다.

unim_shared::entries! {
    unim_keymap_studio_main => unim_keymap_studio,
    unim_osk_main => unim_osk,
    unim_settings_main => unim_settings,
    unim_typing_practice_main => unim_typing_practice,
}
