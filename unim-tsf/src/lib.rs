//! UNIM TSF (Text Services Framework) IME DLL
//!
//! Windows 시스템 전역 한국어 입력기 COM 서버.
//! regsvr32로 등록하면 모든 앱에서 한글 입력 가능.

pub mod globals;
/// 플랫폼 중립 키 소비 판정(순수 로직) — Linux 에서도 단위 테스트 가능하도록 cfg 미게이트.
pub mod key_gate;
/// 상황 알림(토스트) 순수 로직 — 게이트·문구·보류 슬롯. Linux 에서도 단위 테스트 가능하도록 cfg 미게이트.
pub mod toast_bridge;
/// 조합 selection 스타일(끝-caret/전체 range) 순수 판정. cfg 미게이트(Linux 시험).
pub mod selection_style;
/// 상용구 TSF 쪽 순수 판정 — 교체 계획·문서 대조·키 소비 판정. cfg 미게이트(Linux 시험).
pub mod snippet_gate;
/// 음성 입력(Windows) TSF 쪽 순수 판정 — 커밋 게이트 순서·키 멈춤 힌트. cfg 미게이트(Linux 시험).
pub mod voice_gate;

#[cfg(windows)]
mod app_tiers;
#[cfg(windows)]
mod auto_typefix;
#[cfg(windows)]
mod caret_guard;
#[cfg(windows)]
mod char_hook;
#[cfg(windows)]
mod class_factory;
#[cfg(windows)]
mod fn_configure;
#[cfg(windows)]
mod compartment;
#[cfg(windows)]
mod composition;
#[cfg(windows)]
mod crash;
#[cfg(windows)]
mod display_attr;
#[cfg(windows)]
mod input_scope;
#[cfg(windows)]
mod key_handler;
#[cfg(windows)]
mod lang_bar;
#[cfg(windows)]
mod mode_sync;
#[cfg(windows)]
mod popup_ipc;
#[cfg(windows)]
mod preedit_window;
#[cfg(windows)]
pub mod register;
#[cfg(windows)]
pub mod settings_dialog;
#[cfg(windows)]
mod sandbox_paths;
#[cfg(windows)]
mod quick_select;
#[cfg(windows)]
mod reconvert;
#[cfg(windows)]
mod synth_input;
#[cfg(windows)]
mod text_service;
#[cfg(windows)]
mod ui_element;
#[cfg(windows)]
mod voice_commit;

#[cfg(windows)]
use std::sync::atomic::{AtomicUsize, Ordering};
#[cfg(windows)]
use windows::core::{IUnknown, Interface, GUID, HRESULT};
#[cfg(windows)]
use windows::core::BOOL;
#[cfg(windows)]
use windows::Win32::Foundation::{E_FAIL, E_INVALIDARG, HMODULE, S_FALSE, S_OK};
#[cfg(windows)]
const CLASS_E_CLASSNOTAVAILABLE: HRESULT = HRESULT(0x8004_0111_u32.cast_signed());

#[cfg(windows)]
static DLL_INSTANCE: std::sync::Mutex<usize> = std::sync::Mutex::new(0);

#[cfg(windows)]
static DLL_REF_COUNT: AtomicUsize = AtomicUsize::new(0);

#[cfg(windows)]
pub fn dll_instance() -> HMODULE {
    HMODULE((*DLL_INSTANCE.lock().unwrap_or_else(std::sync::PoisonError::into_inner)) as *mut core::ffi::c_void)
}

#[cfg(windows)]
pub fn dll_add_ref() {
    DLL_REF_COUNT.fetch_add(1, Ordering::SeqCst);
}

#[cfg(windows)]
pub fn dll_release() {
    DLL_REF_COUNT.fetch_sub(1, Ordering::SeqCst);
}

/// # Safety
///
/// OS 로더가 DLL 진입점 규약대로 부른다. 인자는 그 규약이 보장하는 유효한 핸들·포인터여야 하며, 다른 곳에서 직접 부르지 않는다.
#[cfg(windows)]
#[unsafe(no_mangle)]
pub unsafe extern "system" fn DllMain(
    hinst_dll: HMODULE,
    fdw_reason: u32,
    _lpv_reserved: *mut core::ffi::c_void,
) -> BOOL {
    if fdw_reason == 1 {
        // DLL_PROCESS_ATTACH
        *DLL_INSTANCE.lock().unwrap_or_else(std::sync::PoisonError::into_inner) = hinst_dll.0 as usize;
        // I9 — 크래시 리포팅: panic=abort 하에서 abort 직전에 호출되는 panic hook 을
        // 1회 설치한다. 이로써 COM 경계 너머 패닉이 호스트 앱을 조용히 종료시키기
        // 전에 %APPDATA%\unim\crash\ 에 크래시 마커를 남겨 장애를 UNIM 에 귀속·가시화한다.
        // set_hook 은 경량(RwLock+Box 할당)이라 로더 락 하에서 안전하며, 실제 파일 I/O 는
        // 패닉 시점에만 실행된다. (crate::crash 모듈 문서 참조)
        crash::install_panic_hook();
    }
    BOOL(1)
}

/// # Safety
///
/// COM 런타임이 COM 규약대로 부른다. 인자는 그 규약이 보장하는 유효한 핸들·포인터여야 하며, 다른 곳에서 직접 부르지 않는다.
#[cfg(windows)]
#[unsafe(no_mangle)]
pub unsafe extern "system" fn DllGetClassObject(
    rclsid: *const GUID,
    riid: *const GUID,
    ppv: *mut *mut core::ffi::c_void,
) -> HRESULT { unsafe {
    if ppv.is_null() {
        return E_INVALIDARG;
    }
    *ppv = std::ptr::null_mut();

    if *rclsid != globals::UNIM_CLSID {
        return CLASS_E_CLASSNOTAVAILABLE;
    }

    let factory = class_factory::UnimClassFactory::new();
    let unknown: IUnknown = factory.into();
    unknown.query(&raw const *riid, ppv)
}}

#[cfg(windows)]
#[unsafe(no_mangle)]
pub extern "system" fn DllCanUnloadNow() -> HRESULT {
    // 언로드를 허락하지 않는다. DLL_REF_COUNT 는 ActivateEx/Deactivate 만 세고, 살아 있는
    // COM 객체(클래스 팩터리·언어바 버튼·열거자)와 분리 실행 중인 스레드(popup_ipc reader·
    // 역채널·beep)는 세지 않는다. 0 일 때 S_OK 를 주면 그 코드가 도는 중에 DLL 이 내려가
    // 호스트 앱이 죽는다. 상주 비용은 프로세스 수명 동안의 코드 페이지뿐이다.
    let _ = DLL_REF_COUNT.load(Ordering::SeqCst);
    S_FALSE
}

/// # Safety
///
/// COM 런타임이 COM 규약대로 부른다. 인자는 그 규약이 보장하는 유효한 핸들·포인터여야 하며, 다른 곳에서 직접 부르지 않는다.
#[cfg(windows)]
#[unsafe(no_mangle)]
pub unsafe extern "system" fn DllRegisterServer() -> HRESULT {
    match register::register_server() {
        Ok(()) => S_OK,
        Err(_) => E_FAIL,
    }
}

/// # Safety
///
/// COM 런타임이 COM 규약대로 부른다. 인자는 그 규약이 보장하는 유효한 핸들·포인터여야 하며, 다른 곳에서 직접 부르지 않는다.
#[cfg(windows)]
#[unsafe(no_mangle)]
pub unsafe extern "system" fn DllUnregisterServer() -> HRESULT {
    match register::unregister_server() {
        Ok(()) => S_OK,
        Err(_) => E_FAIL,
    }
}
