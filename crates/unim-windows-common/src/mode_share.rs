//! 프로세스 간 한/영 상태 공유 저장소 — 세션 로컬 **명명 공유 메모리** 한 칸(`AtomicU64`).
//!
//! `mode_sharing: Global`(모든 앱/창이 같은 한/영 상태) 용이다. TSF/IMM32 DLL 은 호스트 프로세스마다
//! 엔진을 따로 가지므로 "현재 카테고리 + 변경 순번"을 이 칸에 게시하고 다른 프로세스가 읽어 맞춘다.
//! 칸 인코딩·채택 판정은 순수 로직 `unim::mode_share`(Linux 단위 시험). 여기는 Win32 부분만 한다.
//!
//! ## 왜 공유 메모리인가
//! - 디스크 쓰기 0(토글마다 쓰지 않는다), 읽기는 원자 로드 한 번이라 키 경로에 얹어도 비용이 없다.
//! - 팝업 렌더러 파이프 경유는 렌더러가 상주한다는 보장이 없고, 포커스마다 워커 스레드 왕복이 필요하다.
//! - 객체 이름은 `Local\` (세션 네임스페이스). DACL = 모든 사용자(WD) + ALL APPLICATION PACKAGES(AC)
//!   읽기/쓰기, SACL = Low 무결성 라벨 — 팝업 파이프(`PIPE_SDDL`)와 같은 보안 기술자라 Low-IL 호스트
//!   (보호 모드 브라우저 등)와 상승(elevated) 호스트도 열고 쓸 수 있다.
//! - **AppContainer(UWP) 호스트는 공유하지 못한다.** `Local\` 이 `AppContainer` 전용 네임스페이스로
//!   리다이렉트돼 일반 프로세스의 객체가 보이지 않는다(`Global\` 은 `SeCreateGlobalPrivilege` 필요).
//!   그런 프로세스는 만들지 않고 [`Err`] 를 돌려 호출부가 프로세스별 동작(예전 방식)으로 degrade 한다.
//!
//! 칸은 첫 프로세스가 만들고(커널이 0 으로 채움) 마지막 핸들이 닫히면 사라진다 — 그러면 "미게시"로
//! 돌아가 각 프로세스가 `default_category` 로 시작한다. 핸들·뷰는 프로세스 수명 동안 의도적으로 유지한다.

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::OnceLock;

use unim::config::InputCategory;
use unim::mode_share::{next_value, unpack};
use windows::core::PCWSTR;
use windows::Win32::Foundation::{
    CloseHandle, GetLastError, LocalFree, HANDLE, HLOCAL, INVALID_HANDLE_VALUE,
};
use windows::Win32::Security::Authorization::ConvertStringSecurityDescriptorToSecurityDescriptorW;
use windows::Win32::Security::{
    GetTokenInformation, TokenIsAppContainer, PSECURITY_DESCRIPTOR, SECURITY_ATTRIBUTES,
    TOKEN_QUERY,
};
use windows::Win32::System::Memory::{
    CreateFileMappingW, MapViewOfFile, OpenFileMappingW, FILE_MAP_READ, FILE_MAP_WRITE,
    PAGE_READWRITE,
};
use windows::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};

/// 세션 로컬 객체 이름. 형식을 바꾸면(버전 접미사 +1) 옛 DLL 과 칸을 섞지 않는다.
const MAP_NAME: &str = "Local\\unim-mode-share-v1";
/// `unim-popup-win` 파이프와 같은 기술자(모두 + AC 읽기/쓰기, Low 무결성 라벨).
const SDDL: &str = "D:(A;;GRGW;;;WD)(A;;GRGW;;;AC)S:(ML;;NW;;;LW)";

/// 읽은 순간의 공유 칸.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Snapshot {
    /// `None` = 아직 아무도 게시하지 않음.
    pub category: Option<InputCategory>,
    pub seq: u64,
}

struct Slot(*const AtomicU64);
// SAFETY: 가리키는 곳은 프로세스 수명 동안 매핑이 유지되는 공유 메모리 한 워드이고 접근은 원자 연산뿐이다.
unsafe impl Send for Slot {}
unsafe impl Sync for Slot {}

static SLOT: OnceLock<Result<Slot, String>> = OnceLock::new();

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

fn is_app_container() -> bool {
    unsafe {
        let mut token = HANDLE::default();
        if OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &raw mut token).is_err() {
            return false;
        }
        let mut is_ac: u32 = 0;
        let mut ret_len: u32 = 0;
        let ok = GetTokenInformation(
            token,
            TokenIsAppContainer,
            Some((&raw mut is_ac).cast::<core::ffi::c_void>()),
            unim_num::size_u32::<u32>(),
            &raw mut ret_len,
        )
        .is_ok();
        let _ = CloseHandle(token);
        ok && is_ac != 0
    }
}

/// 공유 칸을 새로 만든다(보안 기술자 적용). 이미 있으면 기존 객체가 열리거나 접근 거부가 날 수 있다.
fn create_mapping(name: &[u16]) -> Result<HANDLE, String> {
    let sddl = wide(SDDL);
    let mut psd = PSECURITY_DESCRIPTOR::default();
    // 실패하면 기본 DACL 로 만든다(같은 사용자·같은 무결성끼리는 공유되고, 낮은 무결성 호스트만 못 연다).
    let have_sd = unsafe {
        ConvertStringSecurityDescriptorToSecurityDescriptorW(
            PCWSTR(sddl.as_ptr()),
            1, // SDDL_REVISION_1
            &raw mut psd,
            None,
        )
    }
    .is_ok();
    let sa = SECURITY_ATTRIBUTES {
        nLength: unim_num::size_u32::<SECURITY_ATTRIBUTES>(),
        lpSecurityDescriptor: if have_sd { psd.0 } else { std::ptr::null_mut() },
        bInheritHandle: false.into(),
    };
    let res = unsafe {
        CreateFileMappingW(
            INVALID_HANDLE_VALUE,
            Some(&raw const sa),
            PAGE_READWRITE,
            0,
            unim_num::size_u32::<u64>(),
            PCWSTR(name.as_ptr()),
        )
    }
    .map_err(|e| format!("CreateFileMappingW 실패: {e}"));
    if have_sd {
        // 커널이 기술자를 복사해 갔으므로 바로 놓는다.
        let _ = unsafe { LocalFree(Some(HLOCAL(psd.0))) };
    }
    res
}

fn open_slot() -> Result<Slot, String> {
    if is_app_container() {
        return Err(
            "AppContainer 호스트 — 세션 공유 메모리에 접근할 수 없어 프로세스별 한/영으로 동작"
                .into(),
        );
    }
    let name = wide(MAP_NAME);
    let access = (FILE_MAP_READ | FILE_MAP_WRITE).0;
    // 이미 있으면 **OpenFileMappingW 로 연다**. CreateFileMappingW 는 기존 객체를 열 때도
    // STANDARD_RIGHTS_REQUIRED(DELETE·WRITE_DAC·WRITE_OWNER 포함)를 요구해, GRGW 만 준 DACL 로는
    // 만든 프로세스가 아닌 쪽(다른 무결성·상승 호스트 포함)이 ACCESS_DENIED 로 떨어진다.
    let handle = match unsafe { OpenFileMappingW(access, false, PCWSTR(name.as_ptr())) } {
        Ok(h) => h,
        Err(_) => match create_mapping(&name) {
            Ok(h) => h,
            // 만들기 경합에서 졌다(그 사이 다른 프로세스가 만듦) — 한 번 더 연다.
            Err(create_err) => unsafe { OpenFileMappingW(access, false, PCWSTR(name.as_ptr())) }
                .map_err(|e| format!("공유 칸 열기 실패: create={create_err} open={e}"))?,
        },
    };
    let view = unsafe {
        MapViewOfFile(
            handle,
            FILE_MAP_READ | FILE_MAP_WRITE,
            0,
            0,
            std::mem::size_of::<u64>(),
        )
    };
    if view.Value.is_null() {
        let err = unsafe { GetLastError() };
        let _ = unsafe { CloseHandle(handle) };
        return Err(format!("MapViewOfFile 실패: {err:?}"));
    }
    // 뷰는 페이지 정렬이라 u64 정렬이 보장된다. 핸들·뷰는 프로세스 수명 동안 유지(의도적 leak) —
    // 핸들을 닫으면 뷰가 남아 있어도 이름이 네임스페이스에서 빠져 다른 프로세스가 새 칸을 만든다.
    Ok(Slot(view.Value as *const AtomicU64))
}

fn slot() -> Result<&'static AtomicU64, &'static str> {
    match SLOT.get_or_init(open_slot) {
        Ok(s) => Ok(unsafe { &*s.0 }),
        Err(e) => Err(e.as_str()),
    }
}

/// 공유 칸을 읽는다. 열 수 없으면(AppContainer·권한·실패) 사유를 돌려준다 — 같은 프로세스에서는
/// 매번 같은 사유라, 호출부가 한 번만 로그하면 된다.
///
/// # Errors
///
/// 실패하면 `&'static str` 를 돌려준다.
pub fn read() -> Result<Snapshot, &'static str> {
    let v = slot()?.load(Ordering::Acquire);
    let (category, seq) = unpack(v);
    Ok(Snapshot { category, seq })
}

/// 카테고리를 게시하고 순번을 올린다. 새 순번을 돌려준다.
///
/// # Errors
///
/// 실패하면 `&'static str` 를 돌려준다.
pub fn publish(cat: InputCategory) -> Result<u64, &'static str> {
    let s = slot()?;
    let mut cur = s.load(Ordering::Acquire);
    loop {
        let next = next_value(cur, cat);
        match s.compare_exchange_weak(cur, next, Ordering::AcqRel, Ordering::Acquire) {
            Ok(_) => return Ok(unpack(next).1),
            Err(actual) => cur = actual,
        }
    }
}
