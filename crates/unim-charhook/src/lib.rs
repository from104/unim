//! 비밀번호 칸에서도 고른 영문 자판이 먹도록, 앱이 메시지를 꺼낼 때 TSF DLL 을 한 번 불러 준다.
//!
//! `unim_tsf.dll` 은 모든 앱에 실리므로 훅 API 를 가져오지 않는다(백신 오탐 이력, 문제 해결 문서
//! §4-W). 훅이 필요한 일만 이 DLL 에 두고, QWERTY 가 아닌 영문 자판을 쓸 때만 불러온다. 백신이 이
//! 파일을 막아도 입력기 본체는 그대로 돈다.
//!
//! 훅은 부른 스레드 하나에만 건다. 메시지를 보고 고치는 일은 모두 부른 쪽의 함수가 하고, 여기서는
//! 아무것도 기억하거나 기록하지 않는다.
//!
//! 내보내는 두 함수의 모양은 바꾸지 않는다. 업데이트 뒤에도 켜져 있던 앱은 옛 TSF DLL 로 새 파일을
//! 부를 수 있다.
#![cfg(windows)]

use std::cell::Cell;

use windows::Win32::Foundation::{LPARAM, LRESULT, WPARAM};
use windows::Win32::System::Threading::GetCurrentThreadId;
use windows::Win32::UI::WindowsAndMessaging::{
    CallNextHookEx, HC_ACTION, HHOOK, MSG, PM_REMOVE, SetWindowsHookExW, UnhookWindowsHookEx,
    WH_GETMESSAGE,
};

/// 앱이 받을 메시지와, 큐에서 꺼냈는지(1) 들여다보기만 했는지(0).
type Callback = unsafe extern "system" fn(msg: *mut MSG, removed: i32);

thread_local! {
    static CALLBACK: Cell<Option<Callback>> = const { Cell::new(None) };
}

/// 이 스레드에 훅을 건다. 돌려주는 값은 [`unim_charhook_remove`] 에 넘길 훅이고, 실패하면 0 이다.
///
/// # Safety
/// `callback` 은 훅을 풀 때까지 살아 있는 함수여야 한다.
#[unsafe(no_mangle)]
pub unsafe extern "system" fn unim_charhook_install(callback: Callback) -> isize {
    let hook = unsafe {
        SetWindowsHookExW(WH_GETMESSAGE, Some(get_message_proc), None, GetCurrentThreadId())
    };
    let Ok(hook) = hook else { return 0 };
    CALLBACK.with(|c| c.set(Some(callback)));
    hook.0 as isize
}

/// 건 스레드에서 훅을 푼다.
///
/// # Safety
/// `hook` 은 같은 스레드에서 [`unim_charhook_install`] 이 돌려준 값이어야 한다.
#[unsafe(no_mangle)]
pub unsafe extern "system" fn unim_charhook_remove(hook: isize) {
    CALLBACK.with(|c| c.set(None));
    let _ = unsafe { UnhookWindowsHookEx(HHOOK(hook as *mut _)) };
}

unsafe extern "system" fn get_message_proc(code: i32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    if code == HC_ACTION.cast_signed()
        && lparam.0 != 0
        && let Some(callback) = CALLBACK.with(Cell::get)
    {
        // GetMessage·PeekMessage 가 앱에 돌려줄 MSG 다. 이 호출이 끝날 때까지 유효하다.
        unsafe { callback(lparam.0 as *mut MSG, i32::from(wparam.0 == PM_REMOVE.0 as usize)) };
    }
    unsafe { CallNextHookEx(None, code, wparam, lparam) }
}
