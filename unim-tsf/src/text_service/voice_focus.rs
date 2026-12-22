//! 음성 입력용 포커스 창 판정

use windows::core::Interface;
use windows::Win32::Foundation::HWND;
use windows::Win32::UI::Input::KeyboardAndMouse::GetFocus;
use windows::Win32::UI::TextServices::ITfDocumentMgr;

use super::doc_kind::process_basename_for_hwnd;

pub(super) fn dbg_log_voice(msg: &str) {
    crate::register::dbg_log(&format!("voice: {msg}"));
}

/// 음성 `focus.hwnd` — 포커스 창의 최상위 창(허브가 `GetForegroundWindow()` 와 비교한다).
/// 포커스 창을 못 얻으면 전경 창을 쓰되, 허브(`voice_hub::foreground_owner_ok`)와 같은 기준으로
/// 이 TSF 연결의 창일 때만이다 — 같은 스레드, 같은 프로세스, 또는 UWP 프레임 호스트
/// (`ApplicationFrameHost.exe`)가 소유한 전경 창. 남의 창이면 엉뚱한 창을 알리게 되므로 0(모름)을
/// 보낸다. 허브는 0 을 "포커스 모름"으로 보고 커밋하지 않는다.
pub(super) fn voice_focus_hwnd(focus_win: HWND) -> u64 {
    use windows::Win32::UI::WindowsAndMessaging::{GetAncestor, GA_ROOT};
    unsafe {
        let root = if focus_win.0.is_null() { HWND::default() } else { GetAncestor(focus_win, GA_ROOT) };
        if !root.0.is_null() {
            return root.0 as u64;
        }
        foreground_if_ours().map_or(0, |fg| fg.0 as u64)
    }
}

/// 전경 창이 이 TSF 연결(스레드·프로세스·UWP 프레임 호스트)의 것이면 그 창.
#[allow(clippy::similar_names, reason = "fg_tid·fg_pid 는 Win32 의 스레드 ID·프로세스 ID 관례 이름이다")]
fn foreground_if_ours() -> Option<HWND> {
    use windows::Win32::System::Threading::{GetCurrentProcessId, GetCurrentThreadId};
    use windows::Win32::UI::WindowsAndMessaging::{GetForegroundWindow, GetWindowThreadProcessId};
    unsafe {
        let fg = GetForegroundWindow();
        if fg.0.is_null() {
            return None;
        }
        let mut fg_pid = 0u32;
        let fg_tid = GetWindowThreadProcessId(fg, Some(&raw mut fg_pid));
        let same_thread = fg_tid == GetCurrentThreadId();
        let same_process = fg_pid != 0 && fg_pid == GetCurrentProcessId();
        // 프로세스 이름 조회(OpenProcess)는 앞의 두 조건이 모두 아닐 때만 한다.
        let base = if same_thread || same_process { None } else { process_basename_for_hwnd(fg) };
        voice_fg_owner_ok(same_thread, same_process, base.as_deref()).then_some(fg)
    }
}

/// 입력기 전환 판정 — 전경 창이 이 스레드 것이거나, 이 스레드의 포커스 창이 전경 창 아래에 있다
/// (UWP: `ApplicationFrameHost` 의 틀 창 아래 `CoreWindow`). 같은 프로세스의 다른 UI 스레드·배경 앱의
/// 비활성화는 여기 걸리지 않는다 — 그 스레드의 `GetFocus()` 는 비어 있다.
pub(super) fn ime_switch_foreground() -> bool {
    use windows::Win32::System::Threading::GetCurrentThreadId;
    use windows::core::{w, PCWSTR};
    use windows::Win32::UI::WindowsAndMessaging::{
        FindWindowExW, GetAncestor, GetForegroundWindow, GetWindowThreadProcessId, GA_ROOT,
    };
    unsafe {
        let fg = GetForegroundWindow();
        if fg.0.is_null() {
            return false;
        }
        if GetWindowThreadProcessId(fg, None) == GetCurrentThreadId() {
            return true;
        }
        let focus = GetFocus();
        if !focus.0.is_null() && GetAncestor(focus, GA_ROOT) == fg {
            return true;
        }
        // UWP: 전경은 ApplicationFrameHost 의 틀 창이고 이 스레드의 CoreWindow 가 그 자식이다. 문서 없는 화면이나
        // 틀의 입력 받는 창이 Win32 포커스를 쥔 동안에는 GetFocus() 가 비어 있어 자식을 직접 찾는다.
        let me = GetCurrentThreadId();
        let mut after: Option<HWND> = None;
        while let Ok(core) =
            FindWindowExW(Some(fg), after, w!("Windows.UI.Core.CoreWindow"), PCWSTR::null())
        {
            if core.0.is_null() {
                break;
            }
            if GetWindowThreadProcessId(core, None) == me {
                return true;
            }
            after = Some(core);
        }
        false
    }
}

/// 전경 창을 음성 `focus.hwnd` 로 받아들일지의 순수 판정 — 같은 스레드·같은 프로세스·UWP 프레임
/// 호스트(소문자 basename) 중 하나면 true.
fn voice_fg_owner_ok(same_thread: bool, same_process: bool, owner_basename: Option<&str>) -> bool {
    same_thread
        || same_process
        || owner_basename.is_some_and(|n| n.eq_ignore_ascii_case("applicationframehost.exe"))
}

/// 음성 `focus.doc` — 문서(칸) 식별값. `ITfDocumentMgr` 포인터에 포커스 자식 창을 섞는다: CUAS(일반
/// Win32 컨트롤)는 스레드의 문서 하나를 여러 EDIT 이 같이 쓰므로 포인터만으로는 칸 이동을 못 가린다.
pub(super) fn voice_doc_id(doc: &ITfDocumentMgr, focus_win: HWND) -> u64 {
    let ptr = doc.as_raw() as usize as u64;
    let win = focus_win.0 as usize as u64;
    ptr ^ win.rotate_left(32)
}

#[cfg(test)]
mod voice_fg_owner_tests {
    use super::voice_fg_owner_ok;

    #[test]
    fn accepts_same_thread_process_or_uwp_frame_host() {
        assert!(voice_fg_owner_ok(true, false, None));
        assert!(voice_fg_owner_ok(false, true, None));
        assert!(voice_fg_owner_ok(false, false, Some("applicationframehost.exe")));
        assert!(!voice_fg_owner_ok(false, false, Some("notepad.exe")));
        assert!(!voice_fg_owner_ok(false, false, None));
    }
}
