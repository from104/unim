//! 전환 알림 쪽 화면

use super::{SettingsWindow, Tr};
use slint::ComponentHandle;
use unim::config::{
    NotifyConfig, NotifyCorner, NotifyLanguage, NOTIFY_DURATION_MAX,
    NOTIFY_DURATION_MIN,
};
use super::string_model;

/// `engine.notify` → 알림 페이지 컨트롤.
pub(super) fn push_notify_to_ui(ui: &SettingsWindow, n: &NotifyConfig) {
    let tr = ui.global::<Tr>();
    ui.set_notify_enabled(n.enabled);
    ui.set_notify_duration(unim_num::u32_to_f32(n.duration_ms));
    // 콤보 순서: 언어 = 자동/한국어/영어, 모서리 = 자동/우상/우하/좌상/좌하 (GTK 와 동일).
    ui.set_notify_language_options(string_model(vec![
        tr.get_notify_lang_auto(),
        tr.get_notify_lang_ko(),
        tr.get_notify_lang_en(),
    ]));
    ui.set_notify_language_index(match n.language {
        NotifyLanguage::Auto => 0,
        NotifyLanguage::Ko => 1,
        NotifyLanguage::En => 2,
    });
    ui.set_notify_corner_options(string_model(vec![
        tr.get_notify_corner_auto(),
        tr.get_notify_corner_top_right(),
        tr.get_notify_corner_bottom_right(),
        tr.get_notify_corner_top_left(),
        tr.get_notify_corner_bottom_left(),
    ]));
    ui.set_notify_corner_index(match n.corner {
        NotifyCorner::Auto => 0,
        NotifyCorner::TopRight => 1,
        NotifyCorner::BottomRight => 2,
        NotifyCorner::TopLeft => 3,
        NotifyCorner::BottomLeft => 4,
    });
    ui.set_notify_show_text(n.show_text);
    ui.set_notify_ev_atf_corrected(n.event_enabled("atf_corrected"));
    ui.set_notify_ev_atf_suppressed(n.event_enabled("atf_suppressed"));
    ui.set_notify_ev_blacklist_learned(n.event_enabled("blacklist_learned"));
    ui.set_notify_ev_password_enter(n.event_enabled("password_enter"));
    ui.set_notify_ev_password_leave(n.event_enabled("password_leave"));
    ui.set_notify_ev_mode_toggle_suppressed(n.event_enabled("mode_toggle_suppressed"));
    ui.set_notify_ev_mode_changed(n.event_enabled("mode_changed"));
    ui.set_notify_ev_feature_toggled(n.event_enabled("feature_toggled"));
    ui.set_notify_ev_feature_result(n.event_enabled("feature_result"));
}

/// 알림 페이지 컨트롤 → `engine.notify`. 이벤트 스위치는 리스트로 직렬화하되 목록의
/// 미지 원소(향후 이벤트)는 건드리지 않는다.
pub(super) fn pull_notify_from_ui(ui: &SettingsWindow, n: &mut NotifyConfig) {
    n.enabled = ui.get_notify_enabled();
    // Slider 는 float 값을 주므로 반올림 후 정수 범위로 clamp 한다.
    n.duration_ms =
        unim_num::f32_to_u32(ui.get_notify_duration().round()).clamp(NOTIFY_DURATION_MIN, NOTIFY_DURATION_MAX);
    n.language = match ui.get_notify_language_index() {
        1 => NotifyLanguage::Ko,
        2 => NotifyLanguage::En,
        _ => NotifyLanguage::Auto,
    };
    n.corner = match ui.get_notify_corner_index() {
        1 => NotifyCorner::TopRight,
        2 => NotifyCorner::BottomRight,
        3 => NotifyCorner::TopLeft,
        4 => NotifyCorner::BottomLeft,
        _ => NotifyCorner::Auto,
    };
    n.show_text = ui.get_notify_show_text();
    // 설정명 순서 = `NOTIFY_EVENT_NAMES`.
    for (name, on) in [
        ("atf_corrected", ui.get_notify_ev_atf_corrected()),
        ("atf_suppressed", ui.get_notify_ev_atf_suppressed()),
        ("blacklist_learned", ui.get_notify_ev_blacklist_learned()),
        ("password_enter", ui.get_notify_ev_password_enter()),
        ("password_leave", ui.get_notify_ev_password_leave()),
        ("mode_toggle_suppressed", ui.get_notify_ev_mode_toggle_suppressed()),
        ("mode_changed", ui.get_notify_ev_mode_changed()),
        ("feature_toggled", ui.get_notify_ev_feature_toggled()),
        ("feature_result", ui.get_notify_ev_feature_result()),
    ] {
        n.set_event(name, on);
    }
}
