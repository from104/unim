//! winit 앱(설정·키맵 스튜디오·타자 연습)이 조합 없이 확정된 글을 받게 하는 메시지 훅.
//!
//! TSF 입력기가 조합 없이 글을 넣으면(한글 상태의 기호·숫자·공백, 영문 상태의 글자, 이모지)
//! IMM32 브리지는 `WM_IME_STARTCOMPOSITION` 없이 `WM_IME_ENDCOMPOSITION` → 확정 글이 든
//! `WM_IME_COMPOSITION` 을 보낸다. 키 입력 안에서 넣은 글은 앱 큐로 오고, 키 입력 밖에서 넣은
//! 글(마우스로 고른 이모지)은 큐를 거치지 않고 창에 바로 온다. winit 0.30 은 조합이 시작되지 않은 상태의 확정 글을
//! 버린다. 입력기 쪽에서 조합을 시작했다가 바로 끝내도 브리지가 시작을 알리지 않아 소용없다
//! (win11 실측, 2026-12-23).
//!
//! 그래서 짝 없는 END 뒤의 확정 글에만 START·END 를 둘러 준다. 정상 조합은 winit 이 END 에서
//! 확정 글을 읽고 뒤따르는 COMPOSITION 은 버리므로 손대지 않는다(두 번 들어가지 않게).

use std::cell::Cell;
use std::ffi::c_void;

use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::System::Threading::GetCurrentThreadId;
use windows::Win32::UI::WindowsAndMessaging::{
    CS_IME, CWPSTRUCT, CallNextHookEx, GCL_STYLE, GetClassLongW, GetClassNameW, HC_ACTION, MSG,
    SendMessageW, SetWindowsHookExW, WH_CALLWNDPROC, WM_IME_COMPOSITION, WM_IME_ENDCOMPOSITION,
    WM_IME_STARTCOMPOSITION,
};

/// `WM_IME_COMPOSITION` 의 lParam 비트: 조합 글이 있다 / 확정 글이 있다.
const GCS_COMPSTR: isize = 0x0008;
const GCS_RESULTSTR: isize = 0x0800;

/// IME 메시지로 "짝 없는 확정 글"을 가려낸다. 창은 핸들 값으로 구별한다.
#[derive(Debug, Default, Clone, Copy)]
struct UnpairedCommit {
    /// START 를 보았고 END 를 아직 보지 않은 창.
    composing: Option<usize>,
    /// START 없이 END 가 온 창 — 다음 확정 글을 winit 이 버린다.
    unpaired_end: Option<usize>,
}

impl UnpairedCommit {
    /// 창에 전달되기 직전의 메시지 하나를 반영한다. winit 이 버릴 확정 글이면 `true`.
    fn observe(&mut self, window: usize, message: u32, lparam: isize) -> bool {
        match message {
            WM_IME_STARTCOMPOSITION => {
                *self = Self { composing: Some(window), unpaired_end: None };
                false
            }
            WM_IME_ENDCOMPOSITION => {
                let paired = self.composing == Some(window);
                *self = Self { composing: None, unpaired_end: (!paired).then_some(window) };
                false
            }
            // 조합 글이 함께 오면 winit 이 뒤의 END 에서 한 번 더 확정하므로 넘기지 않는다.
            WM_IME_COMPOSITION if lparam & GCS_RESULTSTR != 0 => {
                self.unpaired_end.take() == Some(window) && lparam & GCS_COMPSTR == 0
            }
            _ => false,
        }
    }
}

thread_local! {
    static STATE: Cell<UnpairedCommit> = const {
        Cell::new(UnpairedCommit { composing: None, unpaired_end: None })
    };
}

/// `DefWindowProc` 가 앱 창의 IME 메시지를 다시 보내는 기본 IME 창(시스템 클래스 `IME`)과 입력기의
/// UI 창(`CS_IME`). 여기로 온 END 를 세면 앱 창의 상태를 덮어쓴다.
fn is_ime_window(window: HWND) -> bool {
    let mut name = [0u16; 8];
    // SAFETY: 지금 메시지를 받는 창이라 핸들이 유효하고, 버퍼 길이는 슬라이스가 넘긴다.
    let (len, style) = unsafe { (GetClassNameW(window, &mut name), GetClassLongW(window, GCL_STYLE)) };
    let name = &name[..usize::try_from(len).unwrap_or(0)];
    name.iter().copied().eq("IME".encode_utf16()) || style & CS_IME.0 != 0
}

/// 확정 글 메시지를 START·END 로 둘러 창에 보낸다. 끝의 END 가 winit 의 조합 상태를 꺼 놓는다.
/// 보내는 동안 [`watch_sent`] 가 다시 불리지만 짝이 맞는 조합이라 아무것도 하지 않는다.
fn deliver_as_composition(window: HWND, wparam: WPARAM, lparam: LPARAM) {
    // SAFETY: 이 스레드의 창이 지금 받는 메시지의 핸들과 인자를 그대로 쓴다.
    unsafe {
        SendMessageW(window, WM_IME_STARTCOMPOSITION, Some(WPARAM(0)), Some(LPARAM(0)));
        SendMessageW(window, WM_IME_COMPOSITION, Some(wparam), Some(lparam));
        SendMessageW(window, WM_IME_ENDCOMPOSITION, Some(WPARAM(0)), Some(LPARAM(0)));
    }
}

/// 이 스레드의 창에 바로 온(`SendMessage`) 메시지를 창보다 먼저 본다. 여기서는 메시지를 가로챌 수
/// 없지만, 뒤이어 도착하는 원래 확정 글은 조합이 끝난 뒤라 winit 이 버린다(두 번 들어가지 않는다).
///
/// Microsoft 한국어 입력기는 START 만 큐에 넣고 END 는 바로 보낸다. 여기서 조합을 닫지 않으면
/// 뒤이어 UNIM 으로 친 첫 글자를 짝 있는 것으로 본다.
unsafe extern "system" fn watch_sent(code: i32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    if code == HC_ACTION.cast_signed() {
        // SAFETY: WH_CALLWNDPROC 는 lParam 으로 유효한 CWPSTRUCT 를 준다.
        if let Some(m) = unsafe { (lparam.0 as *const CWPSTRUCT).as_ref() }
            && matches!(
                m.message,
                WM_IME_STARTCOMPOSITION | WM_IME_ENDCOMPOSITION | WM_IME_COMPOSITION
            )
            && !is_ime_window(m.hwnd)
        {
            let mut state = STATE.get();
            let dropped_by_winit = state.observe(m.hwnd.0 as usize, m.message, m.lParam.0);
            STATE.set(state);
            if dropped_by_winit {
                deliver_as_composition(m.hwnd, m.wParam, m.lParam);
            }
        }
    }
    // SAFETY: 받은 인자를 그대로 다음 훅에 넘긴다.
    unsafe { CallNextHookEx(None, code, wparam, lparam) }
}

/// winit `EventLoopBuilderExtWindows::with_msg_hook` 에 넘길 훅. 직접 처리한 메시지면 `true`.
///
/// 이벤트 루프를 돌릴 스레드에서 한 번 부른다. 훅이 받는 포인터는 디스패치 직전의 유효한 `MSG`
/// 여야 한다(winit 이 보장한다).
pub fn unpaired_commit_hook() -> impl FnMut(*const c_void) -> bool + 'static {
    // 실패하면 마우스로 고른 이모지가 빠진다(키로 친 글은 큐로 온다). 스레드가 끝나면 함께 풀린다.
    // SAFETY: 이 프로세스의 함수를 이 스레드에만 건다.
    let _ = unsafe { SetWindowsHookExW(WH_CALLWNDPROC, Some(watch_sent), None, GetCurrentThreadId()) };
    |msg| {
        // SAFETY: winit 이 `PeekMessageW` 로 채운 `MSG` 를 넘긴다.
        let Some(msg) = (unsafe { msg.cast::<MSG>().as_ref() }) else {
            return false;
        };
        let mut state = STATE.get();
        let dropped_by_winit = state.observe(msg.hwnd.0 as usize, msg.message, msg.lParam.0);
        STATE.set(state);
        if !dropped_by_winit {
            return false;
        }
        deliver_as_composition(msg.hwnd, msg.wParam, msg.lParam);
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const START: (u32, isize) = (WM_IME_STARTCOMPOSITION, 0);
    const END: (u32, isize) = (WM_IME_ENDCOMPOSITION, 0);
    const PREEDIT: (u32, isize) = (WM_IME_COMPOSITION, 0x6018);
    const RESULT: (u32, isize) = (WM_IME_COMPOSITION, GCS_RESULTSTR);

    /// 훅이 직접 넘겨야 하는 메시지의 자리.
    fn delivered(seq: &[(u32, isize)]) -> Vec<usize> {
        let mut s = UnpairedCommit::default();
        (0..seq.len()).filter(|&i| s.observe(1, seq[i].0, seq[i].1)).collect()
    }

    /// win11 에서 잰 순서: 조합 없이 친 글만 살리고 정상 조합의 확정은 건드리지 않는다.
    #[test]
    fn only_unpaired_commits_are_delivered() {
        // 한글 `.` 하나, 영문 `a` `b`
        assert_eq!(delivered(&[END, RESULT]), [1]);
        assert_eq!(delivered(&[END, RESULT, END, RESULT]), [1, 3]);
        // `가` `.` — `가.` 은 winit 이 END 에서 읽는다
        assert_eq!(delivered(&[START, PREEDIT, PREEDIT, END, RESULT]), [0usize; 0]);
        // `가나` Space Space — 음절 넘김 확정, 조합 끝, 조합 없는 공백
        assert_eq!(
            delivered(&[START, PREEDIT, RESULT, PREEDIT, END, RESULT, END, RESULT]),
            [7]
        );
        // 조합 글이 함께 온 확정은 winit 이 END 에서 다시 읽는다
        assert_eq!(delivered(&[END, (WM_IME_COMPOSITION, GCS_RESULTSTR | GCS_COMPSTR)]), [0usize; 0]);
    }

    /// Microsoft 입력기의 END 는 바로 온다. 그 뒤 UNIM 의 첫 글자도 살린다. 다른 창의 조합은 섞이지 않는다.
    #[test]
    fn sent_end_and_other_windows() {
        let mut s = UnpairedCommit::default();
        s.observe(1, START.0, START.1);
        s.observe(1, PREEDIT.0, PREEDIT.1);
        s.observe(1, END.0, END.1);
        s.observe(1, END.0, END.1);
        assert!(s.observe(1, RESULT.0, RESULT.1));

        s.observe(1, START.0, START.1);
        s.observe(2, END.0, END.1);
        assert!(s.observe(2, RESULT.0, RESULT.1));
    }

    /// 창에 바로 온 짝 없는 확정은 조합 하나로 둘러 먼저 전하고, 짝 있는 확정에는 아무것도 끼지 않는다.
    #[test]
    fn sent_commit_is_wrapped() {
        use windows::Win32::UI::WindowsAndMessaging::{
            CreateWindowExW, DefWindowProcW, DestroyWindow, RegisterClassW, WINDOW_EX_STYLE,
            WNDCLASSW, WS_POPUP,
        };
        use windows::core::w;

        thread_local! {
            static SEEN: std::cell::RefCell<Vec<u32>> = const { std::cell::RefCell::new(Vec::new()) };
        }
        unsafe extern "system" fn record(h: HWND, m: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
            if (WM_IME_STARTCOMPOSITION..=WM_IME_COMPOSITION).contains(&m) {
                SEEN.with_borrow_mut(|v| v.push(m));
            }
            // winit 처럼 COMPOSITION 만 기본 처리로 넘기지 않는다.
            if m == WM_IME_COMPOSITION {
                return LRESULT(0);
            }
            unsafe { DefWindowProcW(h, m, wp, lp) }
        }

        let _hook = unpaired_commit_hook();
        let class = WNDCLASSW {
            lpfnWndProc: Some(record),
            lpszClassName: w!("UnimImeQueueTest"),
            ..Default::default()
        };
        // SAFETY: 시험용 창을 이 스레드에서 만들고 없앤다.
        let window = unsafe {
            RegisterClassW(&raw const class);
            CreateWindowExW(
                WINDOW_EX_STYLE(0), class.lpszClassName, None, WS_POPUP, 0, 0, 1, 1, None, None, None, None,
            )
        }
        .unwrap();
        let send = |seq: &[(u32, isize)]| {
            for &(m, lp) in seq {
                // SAFETY: 위에서 만든 창이다.
                unsafe { SendMessageW(window, m, Some(WPARAM(0)), Some(LPARAM(lp))) };
            }
            SEEN.take()
        };
        let (start, end, comp) = (START.0, END.0, WM_IME_COMPOSITION);
        let once = [end, start, comp, end, comp];
        assert_eq!(send(&[END, RESULT, END, RESULT]), [once, once].concat());
        assert_eq!(send(&[START, PREEDIT, END, RESULT]), [start, comp, end, comp]);
        // SAFETY: 위에서 만든 창이다.
        unsafe { DestroyWindow(window) }.unwrap();
    }
}
