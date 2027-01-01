//! popup 모듈 — kind별 popup window 관리.

pub mod hanja;
pub mod special;
pub mod emoji;
pub mod voice;
pub mod voice_logic;
pub mod voice_menu;

use gtk4::prelude::*;
use rust_i18n::t;
use unim_gui_common::popup_dbus::popup_change_page_via_dbus;

const ICON_PREV_PAGE: &str = "◀";
const ICON_NEXT_PAGE: &str = "▶";

/// 격자 팝업의 푸터를 만든다: (상자, ◀ 버튼, 쪽수 글, ▶ 버튼). `label_class` 는 쪽수 글의 CSS 클래스.
fn build_footer(label_class: &str) -> (gtk4::Box, gtk4::Button, gtk4::Label, gtk4::Button) {
    let footer_box = gtk4::Box::new(gtk4::Orientation::Horizontal, 4);
    footer_box.add_css_class("popup-footer-box");
    footer_box.set_halign(gtk4::Align::Fill);

    let prev_page_btn = gtk4::Button::with_label(ICON_PREV_PAGE);
    prev_page_btn.add_css_class("popup-page-btn");
    prev_page_btn.add_css_class("flat");
    prev_page_btn.set_can_focus(false);
    prev_page_btn.set_focusable(false);
    prev_page_btn.set_tooltip_text(Some(&t!("popup_previous_page")));
    prev_page_btn.connect_clicked(|_| {
        popup_change_page_via_dbus(0);
    });
    footer_box.append(&prev_page_btn);

    let footer_label = gtk4::Label::new(None);
    footer_label.add_css_class(label_class);
    footer_label.set_halign(gtk4::Align::Center);
    footer_label.set_hexpand(true);
    footer_box.append(&footer_label);

    let next_page_btn = gtk4::Button::with_label(ICON_NEXT_PAGE);
    next_page_btn.add_css_class("popup-page-btn");
    next_page_btn.add_css_class("flat");
    next_page_btn.set_can_focus(false);
    next_page_btn.set_focusable(false);
    next_page_btn.set_tooltip_text(Some(&t!("popup_next_page")));
    next_page_btn.connect_clicked(|_| {
        popup_change_page_via_dbus(1);
    });
    footer_box.append(&next_page_btn);
    (footer_box, prev_page_btn, footer_label, next_page_btn)
}
