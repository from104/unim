//! 화면 키보드를 켜고 끄는 전역 단축키(`engine.screen_keyboard_keys`, 기본 Ctrl+Shift+F12).
//!
//! 전용 스레드가 `RegisterHotKey` 로 쥐고, 눌리면 `unim-osk.exe --toggle` 을 띄운다. 화면 키보드가 이미 떠 있으면
//! 그 프로세스에 전하고 바로 끝난다. 2초마다 설정 파일의 시각을 보고 바뀌었으면 다시 등록한다.
//! 다른 프로그램이 이미 쥔 조합은 등록되지 않으며 기록에 남긴다.

use std::time::SystemTime;

use unim::config::Config;
use unim_windows_common::hotkey::parse_combo;
use windows::Win32::UI::Input::KeyboardAndMouse::{RegisterHotKey, UnregisterHotKey};
use windows::Win32::UI::WindowsAndMessaging::{GetMessageW, MSG, SetTimer, WM_HOTKEY, WM_TIMER};

use crate::logln;
use crate::pad_proc;
use crate::voice_proc::msi_running;

const CHECK_MS: u32 = 2000;

pub fn start() {
    std::thread::spawn(|| {
        let mut seen = stamp();
        let mut held = Vec::new();
        register(&mut held);
        // SAFETY: 창 없이 이 스레드의 메시지 큐만 쓴다.
        unsafe { SetTimer(None, 1, CHECK_MS, None) };
        let mut msg = MSG::default();
        // SAFETY: 살아 있는 MSG 를 넘긴다.
        while unsafe { GetMessageW(&raw mut msg, None, 0, 0) }.0 > 0 {
            match msg.message {
                WM_HOTKEY if !msi_running() => {
                    if let Err(e) = pad_proc::osk("--toggle") {
                        logln!("osk_hotkey: spawn failed ({e})");
                    }
                }
                WM_TIMER => {
                    let now = stamp();
                    if now != seen {
                        seen = now;
                        register(&mut held);
                    }
                }
                _ => {}
            }
        }
    });
}

fn stamp() -> Option<SystemTime> {
    std::fs::metadata(Config::default_config_path()?).and_then(|m| m.modified()).ok()
}

fn register(held: &mut Vec<i32>) {
    // SAFETY: 이 스레드가 등록한 번호만 풀고 등록한다.
    unsafe {
        for id in held.drain(..) {
            let _ = UnregisterHotKey(None, id);
        }
        for (id, combo) in (1..).zip(Config::load_from_default_path().engine.screen_keyboard_keys) {
            let done = parse_combo(combo.trim())
                .map_err(str::to_owned)
                .and_then(|(mods, vk)| RegisterHotKey(None, id, mods, vk).map_err(|e| e.to_string()));
            match done {
                Ok(()) => held.push(id),
                Err(e) => logln!("osk_hotkey: {combo} not registered ({e})"),
            }
        }
    }
}
