//! `--probe-hotkey` — Windows 전역 단축키 Ctrl+Alt+Space 를 등록해 보고 곧 해제한다(S0 탐침, 계획 D4).
//! 이미 다른 앱이 쥐고 있으면 `ERROR_HOT_KEY_ALREADY_REGISTERED`(1409) 로 실패한다.

use windows::Win32::Foundation::GetLastError;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    RegisterHotKey, UnregisterHotKey, MOD_ALT, MOD_CONTROL, MOD_NOREPEAT, VK_SPACE,
};

const HOTKEY_ID: i32 = 0x554E; // "UN"

pub fn probe() -> Result<(), String> {
    // hwnd=None: 이 스레드의 메시지 큐로 WM_HOTKEY 를 받는 등록. 탐침은 등록 성공 여부만 본다.
    let registered = unsafe {
        RegisterHotKey(None, HOTKEY_ID, MOD_CONTROL | MOD_ALT | MOD_NOREPEAT, VK_SPACE.0 as u32)
    };
    match registered {
        Ok(()) => {
            println!("hotkey\tCtrl+Alt+Space\tOK (등록 성공 — 해제하고 끝낸다)");
            let _ = unsafe { UnregisterHotKey(None, HOTKEY_ID) };
            Ok(())
        }
        Err(e) => {
            let code = unsafe { GetLastError().0 };
            println!("hotkey\tCtrl+Alt+Space\tFAIL code={code} ({e})");
            if code == 1409 {
                println!("hotkey\t이미 다른 프로그램이 같은 단축키를 쓰고 있다 (ERROR_HOT_KEY_ALREADY_REGISTERED)");
            }
            Err(format!("RegisterHotKey 실패 (code {code})"))
        }
    }
}
