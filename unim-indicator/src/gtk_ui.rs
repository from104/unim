//! GTK4 메인 루프 호스트 — 트레이 백그라운드를 살아있게 한다.
//!
//! 트레이 메뉴 "설정" 클릭 시 `GuiAction::OpenSettings` 가 수신되며,
//! 별도 `unim-settings` 프로세스를 spawn 한다. (한 책임, 한 프로세스 원칙)
//! "도움말" 은 `GuiAction::OpenHelp` 로 와서 오프라인 매뉴얼을 기본 브라우저로 연다.

use std::sync::mpsc::Receiver;
use std::sync::{Arc, RwLock};
use std::time::Duration;

use adw::prelude::*;
use gtk4::glib;
use libadwaita as adw;

use rust_i18n::t;
use unim::status::InputCategory;
use unim::unim_log;
use unim_gui_common::types::{GuiAction, IndicatorState};

/// 트레이 host — GTK 메인 루프 유지 + `OpenSettings` → unim-settings spawn.
pub fn run_tray_host(popup_rx: Receiver<GuiAction>, state: Arc<RwLock<IndicatorState>>) {
    let app = adw::Application::builder()
        .application_id("io.github.from104.unim.Indicator")
        .flags(gtk4::gio::ApplicationFlags::NON_UNIQUE)
        .build();

    app.connect_activate(move |app| {
        adw::StyleManager::default().set_color_scheme(adw::ColorScheme::Default);

        // gio::Application::hold() 는 ApplicationHoldGuard(RAII) 반환.
        // guard 가 drop 되면 즉시 release → hold count 0 → 1초 idle 후 GTK quit.
        // 트레이 호스트는 process lifetime 동안 영구 hold 가 필요하므로 forget.
        std::mem::forget(app.hold());
        unim_log!("INDICATOR", "[GUI] GTK Application activated (tray-host mode)");
    });

    // popup_rx 는 한 번만 활성화 — Receiver 를 timeout 클로저로 이동.
    let rx_cell: std::cell::RefCell<Option<Receiver<GuiAction>>> =
        std::cell::RefCell::new(Some(popup_rx));
    glib::timeout_add_local(Duration::from_millis(100), move || {
        if let Some(rx) = rx_cell.borrow().as_ref() {
            while let Ok(action) = rx.try_recv() {
                match action {
                    GuiAction::OpenSettings => spawn_settings(),
                    // 트레이는 툴킷 무관이라 여는 일만 여기서 한다. 이 크레이트에는
                    // build.rs 가 없어 UNIM_DATADIR 주입이 없으므로 `None` 을 넘기고,
                    // gui-common 이 자체 build.rs 로 받은 값 + /usr → /usr/local →
                    // 개발 폴백 순회에 맡긴다.
                    GuiAction::Restart => confirm_restart(&state),
                    GuiAction::OpenHelp => unim_gui_common::help::open_help(None),
                    // 그 외 액션은 트레이/DBus watcher가 별도 처리.
                    _ => {}
                }
            }
        }
        glib::ControlFlow::Continue
    });

    app.run_with_args::<String>(&[]);
}

thread_local! {
    /// 다시 시작하는 중. 끝날 때까지 메뉴를 또 눌러도 겹쳐 돌지 않는다.
    static RESTARTING: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    /// 떠 있는 확인 창. 메뉴를 거듭 눌러도 하나만 띄운다.
    static RESTART_DIALOG: std::cell::RefCell<Option<adw::MessageDialog>> = const { std::cell::RefCell::new(None) };
}

/// 다시 시작할지 묻는다. GTK·Qt 입력 모듈은 바뀐 데몬에 다시 붙지 못해, 열려 있는 앱에서 한글이 끊긴다.
fn confirm_restart(state: &Arc<RwLock<IndicatorState>>) {
    if RESTARTING.get() {
        return;
    }
    if let Some(dialog) = RESTART_DIALOG.with_borrow(Clone::clone) {
        dialog.present();
        return;
    }
    let dialog = adw::MessageDialog::new(gtk4::Window::NONE, Some(&t!("restart_heading")), Some(&t!("restart_body")));
    dialog.add_response("cancel", &t!("restart_cancel"));
    dialog.add_response("restart", &t!("restart_confirm"));
    dialog.set_response_appearance("restart", adw::ResponseAppearance::Suggested);
    dialog.set_default_response(Some("cancel"));
    dialog.set_close_response("cancel");
    let state = Arc::clone(state);
    dialog.connect_response(None, move |_, response| {
        RESTART_DIALOG.set(None);
        if response == "restart" {
            RESTARTING.set(true);
            let korean = state.read().is_ok_and(|s| s.category == InputCategory::Korean);
            glib::spawn_future_local(async move {
                // 성공하면 이 프로세스가 새로 시작돼 돌아오지 않는다.
                let error = match gtk4::gio::spawn_blocking(move || crate::restart::run(korean)).await {
                    Ok(Ok(())) => return,
                    Ok(Err(e)) => e.to_string(),
                    Err(_) => "panic".to_owned(),
                };
                RESTARTING.set(false);
                unim_log!("INDICATOR", "[Restart] 실패: {}", error);
                let failed = adw::MessageDialog::new(gtk4::Window::NONE, Some(&t!("restart_failed")), Some(&error));
                failed.add_response("ok", "OK");
                failed.present();
            });
        }
    });
    dialog.present();
    RESTART_DIALOG.set(Some(dialog));
}

fn spawn_settings() {
    match std::process::Command::new("unim-settings").spawn() {
        Ok(_) => unim_log!("INDICATOR", "unim-settings spawn"),
        Err(e) => unim_log!("INDICATOR", "unim-settings spawn 실패: {}", e),
    }
}
