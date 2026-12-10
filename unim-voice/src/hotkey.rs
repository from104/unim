//! `--probe-hotkey [조합…]` — Windows 전역 단축키를 하나씩 등록해 보고 곧 해제한다(S0 탐침, 계획 D4·W0).
//! 이미 다른 앱이 쥐고 있으면 `ERROR_HOT_KEY_ALREADY_REGISTERED`(1409) 로 실패한다.
//! 조합 표기는 엔진의 `InputEngine::parse_atf_hotkey`(Ctrl+Alt+F11 · Super+Shift+A …)를 그대로 쓰고,
//! KeyCode → VK 는 `KeyCode::from_win32_vk` 를 0..=255 로 거꾸로 찾는다(새 표 없음).
//! 출력은 조합마다 한 줄: `hotkey\t<조합>\tok` 또는 `hotkey\t<조합>\tfail <win32 오류 코드>`.

use unim::input_engine::InputEngine;
use unim::keycode::KeyCode;
use windows::Win32::Foundation::GetLastError;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    RegisterHotKey, UnregisterHotKey, HOT_KEY_MODIFIERS, MOD_ALT, MOD_CONTROL, MOD_NOREPEAT, MOD_SHIFT, MOD_WIN,
};

const HOTKEY_ID: i32 = 0x554E; // "UN"

/// 인자가 없을 때 시험하는 후보 (계획 §5 P3: 1순위 Ctrl+Alt+Insert).
const CANDIDATES: [&str; 5] = [
    "Ctrl+Alt+Insert",
    "Ctrl+Alt+F11",
    "Super+Shift+A",
    "Super+Alt+V",
    "Ctrl+Alt+Space",
];

/// `KeyCode` 에 대응하는 가장 낮은 VK. `from_win32_vk` 의 역함수(없으면 None).
fn vk_for(code: KeyCode) -> Option<u32> {
    (0u16..=255).find(|&vk| KeyCode::from_win32_vk(vk) == code).map(u32::from)
}

/// 한 조합을 등록해 보고 해제한다. 성공 `Ok(())`, 실패 `Err(설명)` (`fail …` 뒤에 붙는 문구).
fn try_register(combo: &str) -> Result<(), String> {
    let hk = InputEngine::parse_atf_hotkey(combo).ok_or_else(|| "parse".to_string())?;
    let vk = vk_for(hk.code).ok_or_else(|| "no-vk".to_string())?;
    let mut mods = MOD_NOREPEAT;
    let table: [(bool, HOT_KEY_MODIFIERS); 4] =
        [(hk.ctrl, MOD_CONTROL), (hk.alt, MOD_ALT), (hk.shift, MOD_SHIFT), (hk.super_key, MOD_WIN)];
    for (on, m) in table {
        if on {
            mods |= m;
        }
    }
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
