//! 사용자 기록 파일을 UWP(AppContainer) 앱에서 가린다 (Windows 전용, 그 밖에서는 아무 일도 하지 않음).
//!
//! TSF 는 UWP 앱 안에서도 엔진을 돌리므로 `%APPDATA%\unim` 폴더에 "ALL APPLICATION PACKAGES"
//! 읽기 권한을 상속으로 준다(설정·자판을 읽어야 한다). 그대로 두면 아무 UWP 앱이나 사용자
//! 사전·억제 단어·이모지 기록까지 읽는다. 그래서 아래 파일에는 같은 SID 의 읽기 **거부**
//! ACE 를 직접 건다. 명시적 거부는 상속된 허용보다 먼저 적용된다.
//!
//! 원자적 저장(tmp 파일 + rename)은 새 파일을 만들어 직접 건 ACE 를 잃으므로, 이 파일들을
//! 쓰는 곳은 쓰기 뒤에 [`protect`] 를 다시 부른다. UWP 앱 안의 엔진은 이 파일들을 못 읽어
//! 없는 것으로 다룬다(사용자 사전·억제 단어·이모지 기록 없이 동작).

use std::path::Path;

/// 가릴 파일 이름(`%APPDATA%\unim\` 바로 아래).
pub const PRIVATE_FILE_NAMES: &[&str] = &[
    "hanja-userdict.json",
    "hanja-userdict.yaml",
    "hanja-bookmarks.json",
    "typefix-userdict.json",
    "typefix-userdict.yaml",
    "typefix-blacklist.json",
    "typefix-blacklist.yaml",
    "emoji-recent.json",
    "emoji-recent.yaml",
    "snippets.toml",
];

/// 파일 이름이 가릴 대상인가.
#[must_use]
pub fn is_private(path: &Path) -> bool {
    path.file_name()
        .and_then(|n| n.to_str())
        .is_some_and(|name| PRIVATE_FILE_NAMES.contains(&name))
}

/// 이름이 가릴 대상이면 `path` 에 UWP 읽기 거부를 건다. 실패는 조용히 넘긴다(기능은 그대로).
pub fn protect_if_private(path: &Path) {
    if is_private(path) {
        protect(path);
    }
}

/// `dir` 아래 가릴 파일 중 있는 것에 모두 거부를 건다.
pub fn protect_all_in(dir: &Path) {
    for name in PRIVATE_FILE_NAMES {
        let p = dir.join(name);
        if p.is_file() {
            protect(&p);
        }
    }
}

/// `path`(파일 또는 폴더)에 "ALL APPLICATION PACKAGES" 읽기 거부 ACE 를 건다. 폴더면 하위로 상속한다.
#[cfg(windows)]
pub fn protect(path: &Path) {
    use std::ffi::c_void;
    use std::os::windows::ffi::OsStrExt;
    use windows::core::{PCWSTR, PWSTR};
    use windows::Win32::Foundation::{LocalFree, ERROR_SUCCESS, HLOCAL};
    use windows::Win32::Security::Authorization::{
        GetNamedSecurityInfoW, SetEntriesInAclW, SetNamedSecurityInfoW, DENY_ACCESS,
        EXPLICIT_ACCESS_W, SE_FILE_OBJECT, TRUSTEE_IS_GROUP, TRUSTEE_IS_SID, TRUSTEE_W,
    };
    use windows::Win32::Security::{
        CreateWellKnownSid, WinBuiltinAnyPackageSid, ACE_FLAGS, ACL, DACL_SECURITY_INFORMATION,
        NO_INHERITANCE, PSECURITY_DESCRIPTOR, PSID, SUB_CONTAINERS_AND_OBJECTS_INHERIT,
    };
    use windows::Win32::Storage::FileSystem::FILE_GENERIC_READ;

    unsafe {
        let mut sid_buf = [0u8; 64];
        // 버퍼 길이(64)는 u32 에 들어간다. 못 바꾸면 0 → CreateWellKnownSid 가 실패해 아무것도 안 한다.
        let mut sid_len = u32::try_from(sid_buf.len()).unwrap_or(0);
        let sid = PSID(sid_buf.as_mut_ptr().cast::<c_void>());
        if CreateWellKnownSid(WinBuiltinAnyPackageSid, None, Some(sid), &raw mut sid_len).is_err() {
            return;
        }
        let mut wpath: Vec<u16> = path.as_os_str().encode_wide().collect();
        wpath.push(0);

        let mut old_dacl: *mut ACL = std::ptr::null_mut();
        let mut psd = PSECURITY_DESCRIPTOR::default();
        let rc = GetNamedSecurityInfoW(
            PCWSTR(wpath.as_ptr()),
            SE_FILE_OBJECT,
            DACL_SECURITY_INFORMATION,
            None,
            None,
            Some(&raw mut old_dacl),
            None,
            &raw mut psd,
        );
        if rc != ERROR_SUCCESS {
            return;
        }
        let inherit: ACE_FLAGS = if path.is_dir() {
            SUB_CONTAINERS_AND_OBJECTS_INHERIT
        } else {
            NO_INHERITANCE
        };
        let ea = EXPLICIT_ACCESS_W {
            grfAccessPermissions: FILE_GENERIC_READ.0,
            grfAccessMode: DENY_ACCESS,
            grfInheritance: inherit,
            Trustee: TRUSTEE_W {
                pMultipleTrustee: std::ptr::null_mut(),
                MultipleTrusteeOperation: windows::Win32::Security::Authorization::MULTIPLE_TRUSTEE_OPERATION::default(),
                TrusteeForm: TRUSTEE_IS_SID,
                TrusteeType: TRUSTEE_IS_GROUP,
                ptstrName: PWSTR(sid.0.cast::<u16>()),
            },
        };
        // NULL DACL(모두 허용)에 거부 하나만 넣으면 허용이 하나도 없는 DACL 이 되어 소유자도 막힌다.
        if old_dacl.is_null() {
            if !psd.0.is_null() {
                let _ = LocalFree(Some(HLOCAL(psd.0)));
            }
            return;
        }
        let old = Some(old_dacl.cast_const());
        let mut new_dacl: *mut ACL = std::ptr::null_mut();
        if SetEntriesInAclW(Some(&[ea]), old, &raw mut new_dacl) == ERROR_SUCCESS {
            let _ = SetNamedSecurityInfoW(
                PCWSTR(wpath.as_ptr()),
                SE_FILE_OBJECT,
                DACL_SECURITY_INFORMATION,
                None,
                None,
                Some(new_dacl.cast_const()),
                None,
            );
        }
        if !new_dacl.is_null() {
            let _ = LocalFree(Some(HLOCAL(new_dacl.cast::<c_void>())));
        }
        if !psd.0.is_null() {
            let _ = LocalFree(Some(HLOCAL(psd.0)));
        }
    }
}

/// Windows 밖에서는 할 일이 없다.
#[cfg(not(windows))]
pub fn protect(_path: &Path) {}
