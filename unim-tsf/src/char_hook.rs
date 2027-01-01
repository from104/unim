//! 입력기를 끈 칸(비밀번호 칸 등)에서 앱이 받을 `WM_CHAR` 의 글자를 고른 영문 자판대로 바꾼다.
//!
//! 이런 칸에서는 TSF 가 우리 키 싱크를 부르지 않거나(Win32·WinForms·WPF), 불러도 문서가 없다(Chromium).
//! 그래서 글쇠를 먹지 않고, 앱이 메시지를 꺼낼 때 이 스레드의 `WH_GETMESSAGE` 훅에서 글자 하나만
//! 바꾼다. 메시지 차례가 그대로라 Tab·Enter 와 엇갈리지 않고, 바꾸지 못하면 Windows 자판대로 들어간다.
//!
//! 훅을 거는 일은 별도 DLL(`unim-charhook`)이 한다. 모든 앱에 실리는 이 DLL 이 훅 API 를 가져오면
//! 백신이 오탐하기 쉬워서다(`caret_guard.rs`). QWERTY 면 그 DLL 을 불러오지 않는다.
//!
//! 친 글은 기억하지도 기록하지도 않는다. 단 하나, 방금 눌린 글쇠의 번호만 다음 글쇠까지 둔다.
//! 글자를 낸 글쇠를 알아야 하기 때문이다. 이 파일에서는 글쇠·글자를 로그에 적지 않는다.

use std::cell::{Cell, RefCell};
use std::sync::{Arc, Mutex, OnceLock};

use unim::config::Config;
use unim::input_engine::InputEngine;
use unim::keycode::KeyCode;
use windows::Win32::Foundation::{HWND, WPARAM};
use windows::Win32::System::LibraryLoader::{
    GetProcAddress, LOAD_LIBRARY_SEARCH_DLL_LOAD_DIR, LOAD_LIBRARY_SEARCH_SYSTEM32, LoadLibraryExW,
};
use windows::Win32::UI::TextServices::{ITfThreadMgr, TS_SD_READONLY};
use windows::Win32::UI::WindowsAndMessaging::{
    IsWindowUnicode, MSG, WM_CHAR, WM_KEYDOWN, WM_SYSKEYDOWN,
};
use windows::core::{HSTRING, s};

use crate::compartment;
use crate::key_gate::{CharSource, replaced_char};

/// 훅 DLL 의 이름. MSI 가 두 비트를 한 폴더에 깔아 이름이 다르다.
const HELPER: &str =
    if cfg!(target_pointer_width = "64") { "unim_charhook.dll" } else { "unim_charhook32.dll" };

/// 훅 DLL 이 내보내는 함수. 모양은 `unim-charhook/src/lib.rs` 와 같아야 한다.
type Callback = unsafe extern "system" fn(*mut MSG, i32);
#[derive(Clone, Copy)]
struct Helper {
    install: unsafe extern "system" fn(Callback) -> isize,
    remove: unsafe extern "system" fn(isize),
}

#[derive(Clone)]
struct Target {
    thread_mgr: ITfThreadMgr,
    engine: Arc<Mutex<InputEngine>>,
    config: Arc<Mutex<Config>>,
}

thread_local! {
    static TARGET: RefCell<Option<(isize, Target)>> = const { RefCell::new(None) };
    /// 방금 눌린 글쇠: 가상 키와 스캔 코드.
    static LAST_KEY: Cell<CharSource> = const { Cell::new(CharSource { vk: 0, scan: 0 }) };
}

/// 영문 자판이 글자를 바꾸면 이 스레드에 훅을 걸고, 아니면 푼다. 켜질 때와 설정이 바뀔 때 부른다.
pub fn sync(thread_mgr: &ITfThreadMgr, engine: &Arc<Mutex<InputEngine>>, config: &Arc<Mutex<Config>>) {
    if !crate::snippet_gate::remaps_english(&config.lock().unwrap().engine.english.layout) {
        uninstall(engine);
        return;
    }
    if owned_by(engine) {
        return;
    }
    remove();
    let Some(helper) = helper() else { return };
    let hook = unsafe { (helper.install)(on_message) };
    if hook == 0 {
        crate::register::dbg_log("char_hook: 설치 실패");
        return;
    }
    let target = Target { thread_mgr: thread_mgr.clone(), engine: engine.clone(), config: config.clone() };
    TARGET.with(|t| *t.borrow_mut() = Some((hook, target)));
}

/// 훅 DLL 을 처음 쓸 때 한 번만 불러온다. 걸린 훅이 그 안의 함수를 부르므로 내리지 않는다.
///
/// 파일이 없거나 백신이 막았으면 `None` 이고, 비밀번호 칸은 Windows 자판대로 남는다.
fn helper() -> Option<Helper> {
    static LOADED: OnceLock<Option<Helper>> = OnceLock::new();
    *LOADED.get_or_init(|| {
        let loaded = load_helper();
        if let Err(e) = &loaded {
            crate::register::dbg_log(&format!("char_hook: {HELPER} 없음 hr=0x{:08X}", e.code().0));
        }
        loaded.ok()
    })
}

fn load_helper() -> windows::core::Result<Helper> {
    // 앱 폴더의 같은 이름 파일을 집지 않도록 이 DLL 옆의 절대 경로로만 부른다.
    let path = std::path::PathBuf::from(crate::register::get_dll_path()?).with_file_name(HELPER);
    let flags = LOAD_LIBRARY_SEARCH_DLL_LOAD_DIR | LOAD_LIBRARY_SEARCH_SYSTEM32;
    unsafe {
        let module = LoadLibraryExW(&HSTRING::from(path.as_path()), None, flags)?;
        let install = GetProcAddress(module, s!("unim_charhook_install"));
        let remove = GetProcAddress(module, s!("unim_charhook_remove"));
        let (Some(install), Some(remove)) = (install, remove) else {
            return Err(windows::core::Error::from_thread());
        };
        Ok(Helper {
            install: std::mem::transmute::<
                unsafe extern "system" fn() -> isize,
                unsafe extern "system" fn(Callback) -> isize,
            >(install),
            remove: std::mem::transmute::<
                unsafe extern "system" fn() -> isize,
                unsafe extern "system" fn(isize),
            >(remove),
        })
    }
}

/// `engine` 의 입력기가 건 훅을 푼다. 같은 스레드에서 나중에 켜진 입력기의 훅은 그대로 둔다.
pub fn uninstall(engine: &Arc<Mutex<InputEngine>>) {
    if owned_by(engine) {
        remove();
    }
}

fn owned_by(engine: &Arc<Mutex<InputEngine>>) -> bool {
    TARGET
        .try_with(|t| t.borrow().as_ref().is_some_and(|(_, t)| Arc::ptr_eq(&t.engine, engine)))
        .unwrap_or(false)
}

fn remove() {
    LAST_KEY.with(|k| k.set(CharSource::default()));
    // 빌림을 푼 뒤에 해제한다(COM 참조를 놓을 때 재진입할 수 있다).
    let old = TARGET.try_with(|t| t.borrow_mut().take()).ok().flatten();
    if let Some((hook, _)) = &old
        && let Some(helper) = helper()
    {
        unsafe { (helper.remove)(*hook) };
    }
}

/// 훅 DLL 이 메시지마다 부른다.
unsafe extern "system" fn on_message(msg: *mut MSG, removed: i32) {
    // 훅 DLL 이 살아 있는 MSG 를 넘기고, 이 호출이 끝날 때까지 유효하다.
    let msg = unsafe { &mut *msg };
    match msg.message {
        // 들여다보기만 한 글쇠는 아직 글자를 내지 않았다.
        WM_KEYDOWN | WM_SYSKEYDOWN if removed != 0 => {
            LAST_KEY.with(|k| k.set(CharSource::from_message(msg.wParam.0, msg.lParam.0)));
        }
        // 꺼내지 않고 들여다보기만 한 메시지도 바꾼다. 글쇠에서 글자를 찾으므로 여러 번 불려도 같다.
        WM_CHAR => {
            if let Some(ch) = remap(msg) {
                msg.wParam = WPARAM(usize::from(ch));
            }
        }
        _ => {}
    }
}

/// 이 `WM_CHAR` 에 넣을 글자. 바꾸지 않을 것이면 `None`.
///
/// 앱이 메시지를 꺼내는 동안 불리므로 락을 기다리지 않는다.
fn remap(msg: &MSG) -> Option<u16> {
    let key = LAST_KEY.with(Cell::get);
    // COM 을 부르는 동안 재진입할 수 있으므로 값만 꺼내고 빌림을 푼다.
    // 스레드가 끝나는 중이면 TARGET 이 이미 사라졌을 수 있다. 그때는 글자를 그대로 둔다.
    let t = TARGET.try_with(|t| t.borrow().as_ref().map(|(_, t)| t.clone())).ok().flatten()?;
    if !crate::snippet_gate::remaps_english(&t.config.try_lock().ok()?.engine.english.layout) {
        return None;
    }
    // COM 조회는 엔진 락 밖에서 한다.
    let off = ime_off(&t.thread_mgr, msg.hwnd);
    let engine = t.engine.try_lock().ok()?;
    if !off && !engine.content_purpose().should_block_hangul() {
        return None;
    }
    let modifiers = unim_windows_common::modifier::modifier_state_live();
    let ch = engine.english_key_char(KeyCode::from_win32_vk(key.vk), modifiers);
    let unicode = unsafe { IsWindowUnicode(msg.hwnd) }.as_bool();
    replaced_char(key, CharSource::scan_of(msg.lParam.0), msg.wParam.0, modifiers, ch, unicode)
}

/// 지금 포커스가 입력기를 끈 글 칸에 있는가. 켜진 칸의 글자는 평소 경로가 이미 바꿔 넣었다.
fn ime_off(thread_mgr: &ITfThreadMgr, hwnd: HWND) -> bool {
    let context = unsafe { thread_mgr.GetFocus() }
        .and_then(|doc| unsafe { doc.GetTop() })
        .ok();
    if !compartment::context_keyboard_disabled(context.as_ref()) {
        return false;
    }
    // Chromium 은 글 칸이 아닌 본문에서도 입력기를 끈다. 본문의 글쇠는 사이트 단축키라 그대로 둔다.
    // 본문의 빈 문서는 읽기 전용으로, 비밀번호 칸의 문서는 쓸 수 있는 것으로 나온다(Edge 실측).
    if crate::reconvert::window_class(hwnd).starts_with("Chrome_") {
        return context
            .and_then(|c| unsafe { c.GetStatus() }.ok())
            .is_some_and(|s| s.dwDynamicFlags & TS_SD_READONLY == 0);
    }
    true
}
