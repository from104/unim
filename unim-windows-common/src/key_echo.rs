//! 떠 있는 화면 키보드와 숫자패드 팝업에 「이 글쇠가 눌렸다」를 알린다. 제자리에 비추는 데만 쓴다.
//!
//! 글쇠를 새로 엿듣지 않는다. 입력기가 이미 받은 글쇠의 번호만 창 메시지로 보낸다. 비밀번호 칸을 거르는 것은
//! 부르는 쪽의 몫이다. 창 이름은 누구나 흉내 낼 수 있으므로, 우리보다 낮은 권한의 프로세스가 만든 창에는
//! 보내지 않는다(그런 프로세스는 원래 이 글쇠를 볼 수 없다).

use std::cell::RefCell;
use std::time::{Duration, Instant};

use windows::Win32::Foundation::{CloseHandle, HANDLE, HWND, LPARAM, WPARAM};
use windows::Win32::Security::{
    GetSidSubAuthority, GetSidSubAuthorityCount, GetTokenInformation, TOKEN_MANDATORY_LABEL, TOKEN_QUERY,
    TokenIntegrityLevel,
};
use windows::Win32::System::Threading::{
    GetCurrentProcess, OpenProcess, OpenProcessToken, PROCESS_QUERY_LIMITED_INFORMATION,
};
use windows::Win32::UI::Input::KeyboardAndMouse::{MAPVK_VK_TO_VSC_EX, MapVirtualKeyW};
use windows::Win32::UI::WindowsAndMessaging::{
    FindWindowW, GetWindowThreadProcessId, IsWindowVisible, PostMessageW, RegisterWindowMessageW,
};
use windows::core::{PCWSTR, w};

/// 뗀 글쇠에 붙는 표시. 그 아래는 evdev 번호다.
pub const UP: usize = 1 << 16;
const CLASSES: [PCWSTR; 2] = [w!("UnimScreenKeyboard"), w!("UnimKeypadPopup")];
/// 창을 다시 찾는 간격. 글쇠마다 찾지 않는다.
const LOOK_AGAIN: Duration = Duration::from_millis(500);
/// 보통 프로그램의 권한(`SECURITY_MANDATORY_MEDIUM_RID`). 이보다 낮은 창에는 누구도 보내지 않는다.
const MEDIUM: u32 = 0x2000;

thread_local! {
    static WINDOWS: RefCell<(Option<Instant>, Vec<isize>)> = const { RefCell::new((None, Vec::new())) };
}

/// 창 메시지 번호. 보내는 쪽과 받는 쪽이 같은 이름으로 얻는다.
#[must_use]
pub fn message() -> u32 {
    // SAFETY: 상수 문자열을 넘기는 등록 호출.
    unsafe { RegisterWindowMessageW(w!("UnimRealKey")) }
}

/// 받을 창이 떠 있는가. 글쇠마다 부르므로 0.5초 동안은 앞서 찾은 것을 쓴다.
#[must_use]
pub fn watched() -> bool {
    WINDOWS.with_borrow_mut(|(looked, windows)| {
        if looked.is_none_or(|t| t.elapsed() >= LOOK_AGAIN) {
            *looked = Some(Instant::now());
            *windows = find();
        }
        !windows.is_empty()
    })
}

/// `WM_KEYDOWN`·`WM_KEYUP` 의 lParam 에 담긴 글쇠의 자리를 [`watched`] 가 찾은 창에 알린다.
/// WPF 는 Shift 밖의 글쇠에 스캔 코드를 비워 보낸다. 그때는 가상 키(wParam)로 자리를 찾는다.
pub fn send(vk: usize, lparam: isize, up: bool) {
    let lparam = if (lparam >> 16).to_le_bytes()[0] == 0 { place_of(vk) } else { lparam };
    let Some(code) = evdev_code(lparam) else { return };
    let value = usize::from(code) | if up { UP } else { 0 };
    WINDOWS.with_borrow(|(_, windows)| {
        for h in windows {
            // SAFETY: 값만 담은 메시지. 창이 사라졌으면 실패할 뿐이다.
            unsafe {
                let _ = PostMessageW(Some(HWND(*h as *mut _)), message(), WPARAM(value), LPARAM(0));
            }
        }
    });
}

fn find() -> Vec<isize> {
    let level = |process| integrity(process).unwrap_or(u32::MAX);
    CLASSES
        .iter()
        // SAFETY: 조회만 하는 호출.
        .filter_map(|class| unsafe { FindWindowW(*class, None) }.ok())
        .filter(|h| {
            // SAFETY: 조회만 하고, 연 핸들은 닫는다.
            unsafe {
                if !IsWindowVisible(*h).as_bool() {
                    return false;
                }
                let mut pid = 0;
                GetWindowThreadProcessId(*h, Some(&raw mut pid));
                let Ok(process) = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) else { return false };
                let theirs = integrity(process);
                let _ = CloseHandle(process);
                theirs.is_some_and(|t| t >= MEDIUM && t >= level(GetCurrentProcess()))
            }
        })
        .map(|h| h.0 as isize)
        .collect()
}

/// 프로세스의 무결성 수준.
fn integrity(process: HANDLE) -> Option<u32> {
    let mut token = HANDLE::default();
    // TOKEN_MANDATORY_LABEL 뒤에 SID 가 이어진다. 정렬을 맞추려고 u64 로 잡는다.
    let mut buffer = [0_u64; 16];
    let mut len = 0;
    // SAFETY: 크기를 맞춘 버퍼이고, 성공했을 때만 그 안의 SID 를 읽는다.
    unsafe {
        OpenProcessToken(process, TOKEN_QUERY, &raw mut token).ok()?;
        let read = GetTokenInformation(
            token,
            TokenIntegrityLevel,
            Some(buffer.as_mut_ptr().cast()),
            unim_num::size_u32::<[u64; 16]>(),
            &raw mut len,
        );
        let _ = CloseHandle(token);
        read.ok()?;
        let sid = (*buffer.as_ptr().cast::<TOKEN_MANDATORY_LABEL>()).Label.Sid;
        let count = *GetSidSubAuthorityCount(sid);
        (count > 0).then(|| *GetSidSubAuthority(sid, u32::from(count) - 1))
    }
}

/// 가상 키가 있는 자리를 lParam 모양(스캔 코드와 확장 비트)으로. 모르면 0.
fn place_of(vk: usize) -> isize {
    // PgUp·End·Home·화살표·Ins·Del, Win·메뉴, 숫자패드 `/`, NumLock. 숫자패드와 스캔 코드가 같아 확장 비트로 가른다.
    let extended = matches!(vk, 0x21..=0x28 | 0x2D | 0x2E | 0x5B..=0x5D | 0x6F | 0x90);
    // 한/영·한자·Pause 는 표에 없거나 다른 글쇠와 겹치는 값으로 나온다.
    match vk {
        0x15 => return 0xF2 << 16,
        0x19 => return 0xF1 << 16,
        0x13 => return 0x45 << 16,
        _ => {}
    }
    let Ok(vk) = u32::try_from(vk) else { return 0 };
    // SAFETY: 자판 표를 조회만 하는 호출.
    let scan = unsafe { MapVirtualKeyW(vk, MAPVK_VK_TO_VSC_EX) };
    let extended = extended || scan >> 8 == 0xE0;
    (isize::from(scan.to_le_bytes()[0]) << 16) | (isize::from(extended) << 24)
}

/// 스캔 코드를 evdev 번호로. 확장 글쇠가 아니면 둘은 같은 표에서 나왔다.
fn evdev_code(lparam: isize) -> Option<u16> {
    let scan = u16::try_from((lparam >> 16) & 0xFF).ok()?;
    if lparam & (1 << 24) == 0 {
        return match scan {
            0x45 => Some(119),
            0xF2 => Some(122),
            0xF1 => Some(123),
            1..=0x58 => Some(scan),
            _ => None,
        };
    }
    Some(match scan {
        0x1C => 96,
        0x1D => 97,
        0x35 => 98,
        0x37 => 99,
        0x38 => 100,
        0x45 => 69,
        0x47..=0x49 => scan - 0x47 + 102,
        0x4B => 105,
        0x4D => 106,
        0x4F..=0x53 => scan - 0x4F + 107,
        0x5B..=0x5D => scan - 0x5B + 125,
        0xF2 => 122,
        0xF1 => 123,
        // 오른쪽 Shift 를 확장으로 알리는 키보드가 있다.
        0x36 => 54,
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scan_codes_become_evdev_codes() {
        let key = |scan: isize, extended: bool| evdev_code((scan << 16) | (isize::from(extended) << 24));
        assert_eq!((key(0x1E, false), key(0x4F, false), key(0x4F, true)), (Some(30), Some(79), Some(107)));
        assert_eq!([0x48, 0x4B, 0x4D, 0x50].map(|s| key(s, true)), [Some(103), Some(105), Some(106), Some(108)]);
        assert_eq!((key(0x53, true), key(0x5C, true), key(0x45, true)), (Some(111), Some(126), Some(69)));
        assert_eq!(key(0, false), None);
    }
}
