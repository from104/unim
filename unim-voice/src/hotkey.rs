//! Windows 전역 단축키.
//!
//! - 상주 모드: [`spawn`] 이 전용 스레드(메시지 루프)에서 `engine.voice.toggle_keys` 를 모두 `RegisterHotKey(MOD_NOREPEAT)`
//!   로 등록하고, `WM_HOTKEY` 를 `Msg::Cmd(Toggle)` 로 넘긴다. 2초마다(SetTimer) 설정 파일 mtime 을 보고
//!   바뀌었으면 다시 등록한다 — 허브의 `reload_config` 는 [`Hotkeys::reload`] 로 같은 일을 바로 시킨다.
//!   결과는 매번 `on_status(ok, failed)` 로 알린다(허브 토스트용).
//! - `--probe-hotkey [조합…]` — 하나씩 등록해 보고 곧 해제한다(S0 탐침, 계획 D4·W0).
//!
//! 이미 다른 앱이 쥐고 있으면 `ERROR_HOT_KEY_ALREADY_REGISTERED`(1409) 로 실패한다.
//! 조합 표기는 엔진의 `InputEngine::parse_atf_hotkey`(Ctrl+Alt+F11 · Super+Shift+A …)를 그대로 쓰고,
//! KeyCode → VK 는 `KeyCode::from_win32_vk` 를 0..=255 로 거꾸로 찾는다(새 표 없음).
//! 출력은 조합마다 한 줄: `hotkey\t<조합>\tok` 또는 `hotkey\t<조합>\tfail <win32 오류 코드>`.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Sender};
use std::time::SystemTime;

use unim::input_engine::InputEngine;
use unim::keycode::KeyCode;
use windows::Win32::Foundation::{GetLastError, LPARAM, WPARAM};
use windows::Win32::System::Threading::GetCurrentThreadId;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    RegisterHotKey, UnregisterHotKey, HOT_KEY_MODIFIERS, MOD_ALT, MOD_CONTROL, MOD_NOREPEAT,
    MOD_SHIFT, MOD_WIN,
};
use windows::Win32::UI::WindowsAndMessaging::{
    GetMessageW, PeekMessageW, PostThreadMessageW, SetTimer, MSG, PM_NOREMOVE, WM_APP, WM_HOTKEY,
    WM_TIMER,
};

use crate::serve::{Cmd, Msg};
use crate::wire::voice_wire::HotkeyFailure;

const HOTKEY_ID: i32 = 0x554E; // "UN"

/// 인자가 없을 때 시험하는 후보 (Windows 기본값 Ctrl+Shift+Insert 를 먼저).
/// `Korean` = 한/영 키(VK_HANGUL) — 기현님 요청으로 Alt+한/영 계열도 시험한다.
const CANDIDATES: [&str; 8] = [
    "Ctrl+Shift+Insert",
    "Alt+Korean",
    "Shift+Korean",
    "Ctrl+Alt+Insert",
    "Ctrl+Alt+F11",
    "Super+Shift+A",
    "Super+Alt+V",
    "Ctrl+Alt+Space",
];

/// `KeyCode` 에 대응하는 가장 낮은 VK. `from_win32_vk` 의 역함수(없으면 None).
fn vk_for(code: KeyCode) -> Option<u32> {
    (0u16..=255)
        .find(|&vk| KeyCode::from_win32_vk(vk) == code)
        .map(u32::from)
}

/// 표기를 (수식키, VK) 로. 실패는 `parse`(표기 오류)·`no-vk`(대응하는 VK 없음).
fn parse_combo(combo: &str) -> Result<(HOT_KEY_MODIFIERS, u32), String> {
    let hk = InputEngine::parse_atf_hotkey(combo).ok_or_else(|| "parse".to_string())?;
    let vk = vk_for(hk.code).ok_or_else(|| "no-vk".to_string())?;
    let mut mods = MOD_NOREPEAT;
    let table: [(bool, HOT_KEY_MODIFIERS); 4] = [
        (hk.mods.control, MOD_CONTROL),
        (hk.mods.alt, MOD_ALT),
        (hk.mods.shift, MOD_SHIFT),
        (hk.mods.super_key, MOD_WIN),
    ];
    for (on, m) in table {
        if on {
            mods |= m;
        }
    }
    Ok((mods, vk))
}

/// 한 조합을 등록해 보고 해제한다. 성공 `Ok(())`, 실패 `Err(설명)` (`fail …` 뒤에 붙는 문구).
fn try_register(combo: &str) -> Result<(), String> {
    let (mods, vk) = parse_combo(combo)?;
    // hwnd=None: 이 스레드의 메시지 큐로 WM_HOTKEY 를 받는 등록. 탐침은 등록 성공 여부만 본다.
    match unsafe { RegisterHotKey(None, HOTKEY_ID, mods, vk) } {
        Ok(()) => {
            let _ = unsafe { UnregisterHotKey(None, HOTKEY_ID) };
            Ok(())
        }
        Err(_) => Err(unsafe { GetLastError().0 }.to_string()),
    }
}

pub fn probe(combos: &[String]) -> Result<(), String> {
    let owned: Vec<String>;
    let list: &[String] = if combos.is_empty() {
        owned = CANDIDATES.iter().map(|s| s.to_string()).collect();
        &owned
    } else {
        combos
    };
    for combo in list {
        match try_register(combo) {
            Ok(()) => println!("hotkey\t{combo}\tok"),
            Err(why) => println!("hotkey\t{combo}\tfail {why}"),
        }
    }
    println!("hotkey\t(fail 1409 = 다른 프로그램이 이미 사용 중, parse = 표기 오류)");
    Ok(())
}

// ───────────────────────── 상주 모드 ─────────────────────────

/// 메시지 루프 스레드에 "설정을 지금 다시 읽어 다시 등록하라" 고 알리는 사용자 메시지.
const WM_RELOAD: u32 = WM_APP + 1;
/// 설정 파일 확인 주기(SetTimer, ms).
const POLL_MS: u32 = 2000;
/// 등록 id 묶음의 시작 — 조합마다 하나씩 올린다.
const ID_BASE: i32 = 0x5500;

/// 단축키 스레드 손잡이.
pub struct Hotkeys {
    thread_id: u32,
}

impl Hotkeys {
    /// 설정 파일을 지금 다시 읽어 단축키를 다시 등록하게 한다(허브 `reload_config`).
    pub fn reload(&self) {
        let _ = unsafe { PostThreadMessageW(self.thread_id, WM_RELOAD, WPARAM(0), LPARAM(0)) };
    }
}

/// 설정 파일의 `engine.voice.toggle_keys`. 파일이 없거나 못 읽으면 기본값. 읽기 전용(손상 복구 없음).
fn configured_keys() -> Vec<String> {
    use unim::config::{Config, VoiceConfig};
    Config::default_config_path()
        .and_then(|p| Config::load_from_path(&p).ok())
        .map(|c| c.engine.voice.toggle_keys)
        .unwrap_or_else(|| VoiceConfig::default().toggle_keys)
}

fn config_mtime() -> Option<SystemTime> {
    let p = unim::config::Config::default_config_path()?;
    std::fs::metadata(p).and_then(|m| m.modified()).ok()
}

/// 이전 등록을 풀고 `keys` 를 모두 등록한다. 성공한 조합과 실패한 조합(+Win32 오류, 표기 오류는 0)을 돌려준다.
fn register_all(registered: &mut Vec<i32>, keys: &[String]) -> (Vec<String>, Vec<HotkeyFailure>) {
    for id in registered.drain(..) {
        let _ = unsafe { UnregisterHotKey(None, id) };
    }
    let (mut ok, mut failed) = (Vec::new(), Vec::new());
    for (i, combo) in keys.iter().enumerate() {
        let combo = combo.trim();
        if combo.is_empty() {
            continue;
        }
        let id = ID_BASE + i as i32;
        match parse_combo(combo) {
            Err(_) => failed.push(HotkeyFailure {
                combo: combo.to_string(),
                code: 0,
            }),
            Ok((mods, vk)) => match unsafe { RegisterHotKey(None, id, mods, vk) } {
                Ok(()) => {
                    registered.push(id);
                    ok.push(combo.to_string());
                }
                Err(_) => failed.push(HotkeyFailure {
                    combo: combo.to_string(),
                    code: unsafe { GetLastError().0 },
                }),
            },
        }
    }
    eprintln!(
        "unim-voice: 단축키 등록 {} 개 성공, {} 개 실패 {:?}",
        ok.len(),
        failed.len(),
        failed
    );
    (ok, failed)
}

/// 허브가 알린 "넣을 칸 있음"(`voice_gate`). 허브가 안 알리면(옛 허브·연결 전) 막지 않는다.
static TARGET_READY: AtomicBool = AtomicBool::new(true);
/// 듣는 중·인식 중인가. 그때의 단축키는 끄기라 늘 통과한다. 모델 읽는 중(Loading)은 아니다 —
/// 그때 받은 토글은 읽기가 끝난 뒤 켜기로 처리되기 때문이다.
static VOICE_ACTIVE: AtomicBool = AtomicBool::new(false);

pub fn set_target_ready(ready: bool) {
    TARGET_READY.store(ready, Ordering::SeqCst);
}

pub fn set_voice_active(active: bool) {
    VOICE_ACTIVE.store(active, Ordering::SeqCst);
}

/// 단축키 스레드를 띄운다. `tx` 로 `Toggle` 을 보내고, 등록할 때마다 `on_status(ok, failed)` 를 부른다
/// (시작 직후 한 번, 그 뒤 설정이 바뀌어 다시 등록할 때마다).
pub fn spawn(
    tx: Sender<Msg>,
    on_status: Box<dyn Fn(Vec<String>, Vec<HotkeyFailure>) + Send>,
    on_blocked: Box<dyn Fn() + Send>,
) -> Result<Hotkeys, String> {
    let (id_tx, id_rx) = mpsc::channel::<u32>();
    std::thread::Builder::new()
        .name("unim-voice-hotkey".into())
        .spawn(move || {
            // 메시지 큐를 먼저 만들어 둔다 — 다른 스레드의 PostThreadMessage 가 실패하지 않게.
            let mut msg = MSG::default();
            let _ = unsafe { PeekMessageW(&mut msg, None, 0, 0, PM_NOREMOVE) };
            let _ = id_tx.send(unsafe { GetCurrentThreadId() });
            let mut registered = Vec::new();
            let mut mtime = config_mtime();
            let (ok, failed) = register_all(&mut registered, &configured_keys());
            on_status(ok, failed);
            unsafe { SetTimer(None, 1, POLL_MS, None) };
            while unsafe { GetMessageW(&mut msg, None, 0, 0) }.0 > 0 {
                match msg.message {
                    WM_HOTKEY => {
                        let ready = TARGET_READY.load(Ordering::SeqCst);
                        let active = VOICE_ACTIVE.load(Ordering::SeqCst);
                        if crate::pipe_logic::hotkey_passes(ready, active) {
                            let _ = tx.send(Msg::Cmd(Cmd::Toggle));
                        } else {
                            eprintln!("unim-voice: 넣을 칸이 없어 단축키 켜기 무시");
                            // 파이프 쓰기가 막혀도 단축키 스레드가 서지 않게 따로 보낸다.
                            on_blocked();
                        }
                    }
                    WM_TIMER => {
                        crate::logfile::maybe_rotate();
                        let now = config_mtime();
                        if now != mtime {
                            mtime = now;
                            let (ok, failed) = register_all(&mut registered, &configured_keys());
                            on_status(ok, failed);
                        }
                    }
                    WM_RELOAD => {
                        mtime = config_mtime();
                        let (ok, failed) = register_all(&mut registered, &configured_keys());
                        on_status(ok, failed);
                    }
                    _ => {}
                }
            }
            eprintln!("unim-voice: 단축키 메시지 루프가 끝남");
        })
        .map_err(|e| format!("단축키 스레드를 만들지 못함: {e}"))?;
    let thread_id = id_rx
        .recv()
        .map_err(|_| "단축키 스레드가 시작하지 못함".to_string())?;
    Ok(Hotkeys { thread_id })
}
