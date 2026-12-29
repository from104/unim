//! Windows: 엔진을 `AppContainer` 안에서 띄운다.
//!
//! 권한을 하나도 주지 않은 `AppContainer` 는 네트워크와 사용자의 파일에 닿지 못한다. 이것은 띄울 때만 걸 수 있고
//! 표준 라이브러리의 `Command` 로는 할 수 없어 `CreateProcessW` 를 직접 부른다. 나머지 제한은 엔진이 스스로
//! 건다([`crate::lock_down`]).

use std::ffi::{OsString, c_void};
use std::fs::File;
use std::io;
use std::os::windows::ffi::OsStrExt;
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use std::path::Path;

use windows::Win32::Foundation::{
    ERROR_ALREADY_EXISTS, HANDLE, HANDLE_FLAG_INHERIT, HANDLE_FLAGS, SetHandleInformation,
    WAIT_OBJECT_0,
};
use windows::Win32::Security::Isolation::{
    CreateAppContainerProfile, DeriveAppContainerSidFromAppContainerName,
};
use windows::Win32::Security::{FreeSid, PSID, SECURITY_CAPABILITIES};
use windows::Win32::System::Threading::{
    CREATE_UNICODE_ENVIRONMENT, CreateProcessW, DETACHED_PROCESS, DeleteProcThreadAttributeList,
    EXTENDED_STARTUPINFO_PRESENT, INFINITE, InitializeProcThreadAttributeList,
    LPPROC_THREAD_ATTRIBUTE_LIST, PROC_THREAD_ATTRIBUTE_HANDLE_LIST,
    PROC_THREAD_ATTRIBUTE_SECURITY_CAPABILITIES, PROCESS_INFORMATION, STARTF_USESTDHANDLES,
    STARTUPINFOEXW, TerminateProcess, UpdateProcThreadAttribute, WaitForSingleObject,
};
use windows::core::{PCWSTR, PWSTR, w};

/// 떠 있는 프로세스.
pub struct Contained(OwnedHandle);

impl Contained {
    fn raw(&self) -> HANDLE {
        HANDLE(self.0.as_raw_handle())
    }
    pub fn exited(&self) -> bool {
        // SAFETY: 이 값이 쥔 살아 있는 프로세스 핸들이다.
        unsafe { WaitForSingleObject(self.raw(), 0) == WAIT_OBJECT_0 }
    }
    pub fn kill(&self) {
        // SAFETY: 위와 같다.
        unsafe {
            if TerminateProcess(self.raw(), 1).is_ok() {
                WaitForSingleObject(self.raw(), INFINITE);
            }
        }
    }
}

fn wide(s: impl AsRef<std::ffi::OsStr>) -> Vec<u16> {
    s.as_ref().encode_wide().chain([0]).collect()
}

/// 엔진들이 쓰는 `AppContainer` 의 SID. 프로필이 등록돼 있지 않으면 `CreateProcessW` 가 `ERROR_FILE_NOT_FOUND` 로
/// 실패하므로 처음 한 번 등록한다(사용자마다 `%LOCALAPPDATA%\Packages` 아래 빈 폴더 하나와 레지스트리 항목).
unsafe fn container_sid() -> windows::core::Result<PSID> {
    let name = w!("org.atit.unim.voice-engine");
    let title = w!("UNIM voice engine");
    // SAFETY: 끝에 0 이 붙은 상수 문자열만 넘긴다.
    unsafe {
        match CreateAppContainerProfile(name, title, title, None) {
            Err(e) if e.code() == ERROR_ALREADY_EXISTS.to_hresult() => {
                DeriveAppContainerSidFromAppContainerName(name)
            }
            other => other,
        }
    }
}

/// 자식에게 넘길 핸들만 물려받을 수 있게 바꾼다.
fn inheritable(h: &OwnedHandle) -> io::Result<HANDLE> {
    let raw = HANDLE(h.as_raw_handle());
    // SAFETY: `h` 가 살아 있는 핸들을 쥐고 있다.
    unsafe {
        SetHandleInformation(
            raw,
            HANDLE_FLAG_INHERIT.0,
            HANDLE_FLAGS(HANDLE_FLAG_INHERIT.0),
        )?;
    }
    Ok(raw)
}

/// 프로세스와, 그 표준 입력(쓰는 쪽)·표준 출력·표준 오류(읽는 쪽).
pub fn spawn(
    program: &Path,
    env: &[(&str, OsString)],
    dir: &Path,
) -> io::Result<(Contained, File, File, File)> {
    let (child_in, stdin) = io::pipe()?;
    let (stdout, child_out) = io::pipe()?;
    let (stderr, child_err) = io::pipe()?;
    let child: [OwnedHandle; 3] = [child_in.into(), child_out.into(), child_err.into()];
    let inherit = [
        inheritable(&child[0])?,
        inheritable(&child[1])?,
        inheritable(&child[2])?,
    ];
    let mut startup = STARTUPINFOEXW::default();
    startup.StartupInfo.cb = u32::try_from(size_of::<STARTUPINFOEXW>()).unwrap_or(0);
    startup.StartupInfo.dwFlags = STARTF_USESTDHANDLES;
    startup.StartupInfo.hStdInput = inherit[0];
    startup.StartupInfo.hStdOutput = inherit[1];
    startup.StartupInfo.hStdError = inherit[2];

    let app = wide(program);
    let mut command = wide(format!("\"{}\"", program.display()));
    let dir = wide(dir);
    // 환경 블록은 이름순(대소문자 무시)이어야 한다.
    let mut env: Vec<_> = env.iter().collect();
    env.sort_by_key(|(k, _)| k.to_ascii_uppercase());
    let mut block: Vec<u16> = Vec::new();
    for (k, v) in env {
        block.extend(k.encode_utf16().chain([u16::from(b'=')]));
        block.extend(v.encode_wide().chain([0]));
    }
    block.extend([0, 0]);

    // SAFETY: 넘기는 포인터는 모두 이 함수가 끝날 때까지 사는 지역 변수를 가리킨다. 속성 목록 버퍼는 Windows 가
    // 알려 준 크기이고 8바이트로 정렬돼 있다. SID 는 여기서 받아 여기서 놓는다.
    unsafe {
        let sid = container_sid()?;
        let caps = SECURITY_CAPABILITIES {
            AppContainerSid: sid,
            ..Default::default()
        };
        let mut size = 0;
        let _ = InitializeProcThreadAttributeList(None, 2, None, &raw mut size);
        let mut buffer = vec![0u64; size.div_ceil(8)];
        let list = LPPROC_THREAD_ATTRIBUTE_LIST(buffer.as_mut_ptr().cast());
        let mut info = PROCESS_INFORMATION::default();
        let made = (|| {
            InitializeProcThreadAttributeList(Some(list), 2, None, &raw mut size)?;
            let made = (|| {
                UpdateProcThreadAttribute(
                    list,
                    0,
                    PROC_THREAD_ATTRIBUTE_SECURITY_CAPABILITIES as usize,
                    Some((&raw const caps).cast::<c_void>()),
                    size_of::<SECURITY_CAPABILITIES>(),
                    None,
                    None,
                )?;
                UpdateProcThreadAttribute(
                    list,
                    0,
                    PROC_THREAD_ATTRIBUTE_HANDLE_LIST as usize,
                    Some(inherit.as_ptr().cast()),
                    size_of_val(inherit.as_slice()),
                    None,
                    None,
                )?;
                startup.lpAttributeList = list;
                CreateProcessW(
                    PCWSTR(app.as_ptr()),
                    Some(PWSTR(command.as_mut_ptr())),
                    None,
                    None,
                    true,
                    DETACHED_PROCESS | CREATE_UNICODE_ENVIRONMENT | EXTENDED_STARTUPINFO_PRESENT,
                    Some(block.as_ptr().cast()),
                    PCWSTR(dir.as_ptr()),
                    (&raw const startup).cast(),
                    &raw mut info,
                )
            })();
            DeleteProcThreadAttributeList(list);
            made
        })();
        FreeSid(sid);
        made?;
        drop(OwnedHandle::from_raw_handle(info.hThread.0));
        let process = Contained(OwnedHandle::from_raw_handle(info.hProcess.0));
        // 자식 쪽 끝(`child`)은 여기서 닫힌다. 그래야 엔진이 죽었을 때 읽기가 끝난다.
        Ok((
            process,
            File::from(OwnedHandle::from(stdin)),
            File::from(OwnedHandle::from(stdout)),
            File::from(OwnedHandle::from(stderr)),
        ))
    }
}
