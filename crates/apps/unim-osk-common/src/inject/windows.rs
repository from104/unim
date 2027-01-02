//! `SendInput` 으로 글쇠를 보낸다. 표식(`dwExtraInfo`)을 붙이지 않아 TSF 는 물리 키보드로 본다.

use std::time::{Duration, Instant};

use unim::keycode::KeyCode;
use windows::Win32::Foundation::{CloseHandle, ERROR_ACCESS_DENIED, HANDLE};
use windows::Win32::Security::{GetTokenInformation, TOKEN_ELEVATION, TOKEN_QUERY, TokenElevation};
use windows::Win32::System::Threading::{
    GetCurrentProcess, OpenProcess, OpenProcessToken, PROCESS_QUERY_LIMITED_INFORMATION,
};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetKeyState, INPUT, INPUT_0, INPUT_KEYBOARD, KEYBD_EVENT_FLAGS, KEYBDINPUT, KEYEVENTF_EXTENDEDKEY, KEYEVENTF_KEYUP,
    MAPVK_VK_TO_VSC, MapVirtualKeyW, SendInput, VIRTUAL_KEY,
};
use windows::Win32::UI::WindowsAndMessaging::{
    GetForegroundWindow, GetWindowThreadProcessId, MSG, PM_NOREMOVE, PeekMessageW,
};

use super::KeySink;
use crate::core::KeyEvent;

/// 안의 값은 `NumLock` 을 마지막으로 꺼진 것으로 본 때.
#[derive(Default)]
pub struct SendInputSink {
    num_off_seen: Option<Instant>,
}

/// 확장 글쇠(E0 스캔 코드): 화살표·편집 여섯, 오른쪽 조합 글쇠, Win·메뉴, 숫자판 `/`·Enter, `PrtSc`.
fn is_extended(evdev: u16) -> bool {
    matches!(evdev, 96..=100 | 102..=111 | 125..=127)
}

/// evdev 번호의 가상 글쇠. 엔진 표에 있는 것은 그 표를 뒤집어 쓰고, 없는 것(숫자판 등)만 여기 적는다.
fn vk_of(evdev: u16) -> Option<u16> {
    Some(match evdev {
        55 => 0x6A, // *
        69 => 0x90, // NumLock
        70 => 0x91, // ScrollLock
        71..=73 => 0x67 + (evdev - 71),
        74 => 0x6D,
        75..=77 => 0x64 + (evdev - 75),
        78 => 0x6B,
        79..=81 => 0x61 + (evdev - 79),
        82 => 0x60,
        83 => 0x6E,
        96 => 0x0D, // 숫자판 Enter
        98 => 0x6F,
        99 => 0x2C,  // PrtSc
        119 => 0x13, // Pause
        122 => 0x15, // 한/영
        123 => 0x19, // 한자
        125 => 0x5B, // Win
        127 => 0x5D, // 메뉴
        29 => 0xA2,
        42 => 0xA0,
        56 => 0xA4,
        _ => {
            let code = KeyCode::from_evdev_keycode(evdev);
            (code != KeyCode::Unknown)
                .then(|| (1..=0xFE_u16).find(|vk| KeyCode::from_win32_vk(*vk) == code))
                .flatten()?
        }
    })
}

impl KeySink for SendInputSink {
    fn num_lock(&mut self) -> Option<bool> {
        // 방금 켰다면 아직 반영되지 않았을 수 있다. 다시 누르면 도로 꺼진다.
        if self.num_off_seen.is_some_and(|t| t.elapsed() < Duration::from_millis(500)) {
            return Some(true);
        }
        let mut msg = MSG::default();
        // GetKeyState 는 이 스레드가 메시지 큐를 들여다본 때의 상태를 준다. 이 스레드에는 메시지 순환이 없어
        // 읽기 전에 한 번 들여다본다.
        // SAFETY: `msg` 는 살아 있는 지역 변수이고, GetKeyState 는 인자가 값뿐인 조회다. 가장 낮은 비트가 켜짐이다.
        let on = unsafe {
            let _ = PeekMessageW(&raw mut msg, None, 0, 0, PM_NOREMOVE);
            GetKeyState(0x90) & 1 != 0
        };
        self.num_off_seen = (!on).then(Instant::now);
        Some(on)
    }

    fn key(&mut self, e: KeyEvent) -> Result<(), String> {
        let vk = vk_of(e.code).ok_or("no virtual key")?;
        let mut flags = KEYBD_EVENT_FLAGS(0);
        if is_extended(e.code) {
            flags |= KEYEVENTF_EXTENDEDKEY;
        }
        if !e.down {
            flags |= KEYEVENTF_KEYUP;
        }
        // SAFETY: 인자가 값뿐인 조회.
        let scan = unsafe { MapVirtualKeyW(u32::from(vk), MAPVK_VK_TO_VSC) };
        let input = INPUT {
            r#type: INPUT_KEYBOARD,
            Anonymous: INPUT_0 {
                ki: KEYBDINPUT {
                    wVk: VIRTUAL_KEY(vk),
                    wScan: u16::try_from(scan).unwrap_or(0),
                    dwFlags: flags,
                    time: 0,
                    dwExtraInfo: 0,
                },
            },
        };
        // SAFETY: 크기를 맞춘 구조체 하나를 넘긴다.
        let sent = unsafe { SendInput(&[input], unim_num::size_i32::<INPUT>()) };
        if sent == 1 { Ok(()) } else { Err("SendInput was blocked".into()) }
    }
}

fn elevated(process: HANDLE) -> Option<bool> {
    let mut token = HANDLE::default();
    let mut info = TOKEN_ELEVATION::default();
    let mut len = 0;
    // SAFETY: 유효한 핸들과 크기를 맞춘 버퍼.
    unsafe {
        OpenProcessToken(process, TOKEN_QUERY, &raw mut token).ok()?;
        let ok = GetTokenInformation(
            token,
            TokenElevation,
            Some((&raw mut info).cast()),
            unim_num::size_u32::<TOKEN_ELEVATION>(),
            &raw mut len,
        );
        let _ = CloseHandle(token);
        ok.ok()?;
    }
    Some(info.TokenIsElevated != 0)
}

/// 앞에 있는 창이 관리자 권한이라 글쇠가 들어가지 않는가(UIPI). `SendInput` 은 이때 성공한 척한다.
#[must_use]
pub fn foreground_is_elevated() -> bool {
    // SAFETY: 조회 전용 호출이고 연 핸들은 닫는다.
    unsafe {
        if elevated(GetCurrentProcess()).unwrap_or(false) {
            return false;
        }
        let mut pid = 0;
        GetWindowThreadProcessId(GetForegroundWindow(), Some(&raw mut pid));
        if pid == 0 {
            return false;
        }
        let process = match OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) {
            Ok(p) => p,
            // 거절은 우리보다 높은 권한이라는 뜻이다. 그 밖의 실패는 창이 막 닫힌 것이다.
            Err(e) => return e.code() == ERROR_ACCESS_DENIED.to_hresult(),
        };
        let result = elevated(process);
        let _ = CloseHandle(process);
        // 토큰을 열지 못하면 우리보다 높은 권한이다.
        result.unwrap_or(true)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::board::{Action, BOARDS, Bar, build};

    /// 판에 있는 글쇠는 모두 보낼 수 있다.
    #[test]
    fn every_board_key_has_a_virtual_key() {
        for cell in BOARDS.iter().flat_map(|k| build(*k, &Bar { tools: &[], view_only: false, foot: false, text: &|_| 0.5 }).cells) {
            if let Action::Key(code) = cell.action {
                assert!(vk_of(code).is_some(), "{code}");
            }
        }
    }
}
