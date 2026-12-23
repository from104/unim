//! winit 앱(설정·키맵 스튜디오·타자 연습)이 조합 없이 확정된 글을 받게 하는 메시지 훅.
//!
//! TSF 입력기가 조합 없이 글을 넣으면(한글 상태의 기호·숫자·공백, 영문 상태의 글자, 이모지)
//! IMM32 브리지는 `WM_IME_STARTCOMPOSITION` 없이 `WM_IME_ENDCOMPOSITION` → 확정 글이 든
//! `WM_IME_COMPOSITION` 을 앱 큐에 넣는다. winit 0.30 은 조합이 시작되지 않은 상태의 확정 글을
//! 버린다. 입력기 쪽에서 조합을 시작했다가 바로 끝내도 브리지가 시작을 알리지 않아 소용없다
//! (win11 실측, 2026-12-23).
//!
//! 그래서 짝 없는 END 뒤의 확정 글에만 START·END 를 둘러 준다. 정상 조합은 winit 이 END 에서
//! 확정 글을 읽고 뒤따르는 COMPOSITION 은 버리므로 손대지 않는다(두 번 들어가지 않게).

use std::cell::Cell;
use std::ffi::c_void;

use windows::Win32::Foundation::{LPARAM, LRESULT, WPARAM};
use windows::Win32::System::Threading::GetCurrentThreadId;
use windows::Win32::UI::WindowsAndMessaging::{
    CWPSTRUCT, CallNextHookEx, HC_ACTION, MSG, SendMessageW, SetWindowsHookExW, WH_CALLWNDPROC,
    WM_IME_COMPOSITION, WM_IME_ENDCOMPOSITION, WM_IME_STARTCOMPOSITION,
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
    /// 큐에서 꺼낸 메시지 하나를 반영한다. winit 이 버릴 확정 글이면 `true`.
    fn queued(&mut self, window: usize, message: u32, lparam: isize) -> bool {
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

    /// 큐를 거치지 않고 창에 바로 온 메시지. Microsoft 한국어 입력기는 START 만 큐에 넣고 END 는
    /// 바로 보낸다 — 여기서 조합을 닫지 않으면 뒤이어 UNIM 으로 친 첫 글자를 짝 있는 것으로 본다.
    fn sent(&mut self, window: usize, message: u32) {
        if message == WM_IME_ENDCOMPOSITION && self.composing == Some(window) {
            self.composing = None;
        }
    }
}

thread_local! {
    static STATE: Cell<UnpairedCommit> = const {
        Cell::new(UnpairedCommit { composing: None, unpaired_end: None })
    };
}

/// 이 스레드의 창에 바로 온(`SendMessage`) 메시지를 엿본다.
unsafe extern "system" fn watch_sent(code: i32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    if code == HC_ACTION.cast_signed() {
        // SAFETY: WH_CALLWNDPROC 는 lParam 으로 유효한 CWPSTRUCT 를 준다.
        if let Some(m) = unsafe { (lparam.0 as *const CWPSTRUCT).as_ref() } {
            let mut state = STATE.get();
            state.sent(m.hwnd.0 as usize, m.message);
            STATE.set(state);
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
    // 실패하면 Microsoft 입력기를 쓴 뒤 첫 글자 하나만 빠진다. 스레드가 끝나면 함께 풀린다.
    // SAFETY: 이 프로세스의 함수를 이 스레드에만 건다.
    let _ = unsafe { SetWindowsHookExW(WH_CALLWNDPROC, Some(watch_sent), None, GetCurrentThreadId()) };
    |msg| {
        // SAFETY: winit 이 `PeekMessageW` 로 채운 `MSG` 를 넘긴다.
        let Some(msg) = (unsafe { msg.cast::<MSG>().as_ref() }) else {
            return false;
        };
        let mut state = STATE.get();
        let dropped_by_winit = state.queued(msg.hwnd.0 as usize, msg.message, msg.lParam.0);
        STATE.set(state);
        if !dropped_by_winit {
            return false;
        }
        // 같은 스레드의 창이라 창 프로시저가 바로 불린다(`DispatchMessageW` 와 같다).
        // 끝에 END 를 붙여 winit 의 조합 상태를 원래대로(꺼짐) 돌려 놓는다.
        // SAFETY: 큐에서 꺼낸 메시지의 창 핸들과 인자를 그대로 쓴다.
        unsafe {
            SendMessageW(msg.hwnd, WM_IME_STARTCOMPOSITION, Some(WPARAM(0)), Some(LPARAM(0)));
            SendMessageW(msg.hwnd, WM_IME_COMPOSITION, Some(msg.wParam), Some(msg.lParam));
            SendMessageW(msg.hwnd, WM_IME_ENDCOMPOSITION, Some(WPARAM(0)), Some(LPARAM(0)));
        }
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
        (0..seq.len()).filter(|&i| s.queued(1, seq[i].0, seq[i].1)).collect()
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
        s.queued(1, START.0, START.1);
        s.queued(1, PREEDIT.0, PREEDIT.1);
        s.sent(1, WM_IME_ENDCOMPOSITION);
        s.queued(1, END.0, END.1);
        assert!(s.queued(1, RESULT.0, RESULT.1));

        s.queued(1, START.0, START.1);
        s.sent(2, WM_IME_ENDCOMPOSITION); // 기본 IME 창으로 넘어간 메시지
        s.queued(1, END.0, END.1);
        assert!(!s.queued(1, RESULT.0, RESULT.1));

        s.queued(1, START.0, START.1);
        s.queued(2, END.0, END.1);
        assert!(s.queued(2, RESULT.0, RESULT.1));
    }
}
