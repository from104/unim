//! 엔진이 스스로 권한을 내려놓는다. 되돌릴 수 없다.
//!
//! 엔진은 서비스가 보내 준 모델 파일의 **내용을 해석하기 전에** [`lock_down`] 을 부른다. 그 뒤에는
//! 이미 열린 표준 입출력으로 말하고 계산하는 것만 할 수 있다. 깨진 모델이나 소리가 엔진을 장악해도 파일·네트워크·
//! 다른 프로그램에 손대지 못한다.

/// 파일 열기, 네트워크, 프로그램 실행을 막고 메모리 상한을 건다. 코어 덤프도 끈다.
///
/// 실패하면 엔진은 모델을 올리지 말아야 한다(권한을 쥔 채 돌지 않는다).
///
/// # Errors
/// 운영체제가 받아 주지 않거나 지원하지 않는 운영체제일 때.
pub fn lock_down(max_memory: usize) -> Result<(), String> {
    os::lock_down(max_memory)
}

#[cfg(target_os = "linux")]
mod os {
    use std::collections::BTreeMap;

    use rustix::process::{
        DumpableBehavior, Resource, Rlimit, getrlimit, set_dumpable_behavior, setrlimit,
    };
    use seccompiler::{
        SeccompAction, SeccompCmpArgLen::Dword, SeccompCmpOp, SeccompCondition, SeccompFilter,
        SeccompRule, apply_filter_all_threads,
    };

    type Rules = BTreeMap<i64, Vec<SeccompRule>>;

    /// 계산·스레드·이미 열린 파이프에 필요한 것만. 나머지는 모두 `EPERM`.
    const ALLOW: &[i64] = &[
        libc::SYS_read,
        libc::SYS_readv,
        libc::SYS_write,
        libc::SYS_writev,
        libc::SYS_close,
        libc::SYS_ppoll,
        libc::SYS_brk,
        libc::SYS_munmap,
        libc::SYS_mremap,
        libc::SYS_madvise,
        libc::SYS_clone3, // 아래 첫 필터가 ENOSYS 로 바꾼다
        libc::SYS_exit,
        libc::SYS_exit_group,
        libc::SYS_futex,
        libc::SYS_set_robust_list,
        libc::SYS_rseq,
        libc::SYS_gettid,
        libc::SYS_getpid,
        libc::SYS_sched_yield,
        libc::SYS_sched_getaffinity,
        libc::SYS_rt_sigaction,
        libc::SYS_rt_sigprocmask,
        libc::SYS_rt_sigreturn,
        libc::SYS_sigaltstack,
        libc::SYS_restart_syscall,
        libc::SYS_clock_gettime,
        libc::SYS_clock_nanosleep,
        libc::SYS_nanosleep,
        libc::SYS_getrandom,
    ];

    /// 인자 `i` 를 `mask` 로 가린 값이 `value` 일 때만 허용.
    fn only(i: u8, mask: u64, value: u64) -> Result<Vec<SeccompRule>, seccompiler::BackendError> {
        let c = SeccompCondition::new(i, Dword, SeccompCmpOp::MaskedEq(mask), value)?;
        Ok(vec![SeccompRule::new(vec![c])?])
    }

    fn filter(rules: Rules, other: SeccompAction, listed: SeccompAction) -> Result<(), String> {
        let arch = std::env::consts::ARCH
            .try_into()
            .map_err(|_| "지원하지 않는 CPU".to_string())?;
        let program: seccompiler::BpfProgram = SeccompFilter::new(rules, other, listed, arch)
            .and_then(TryInto::try_into)
            .map_err(|e| e.to_string())?;
        // 이미 떠 있는 읽기 스레드에도 건다. no_new_privs 도 함께 켜진다.
        apply_filter_all_threads(&program).map_err(|e| e.to_string())
    }

    #[allow(clippy::cast_sign_loss)] // 양수 상수
    pub fn lock_down(max_memory: usize) -> Result<(), String> {
        let limit = |v: u64| Rlimit {
            current: Some(v),
            maximum: Some(v),
        };
        setrlimit(Resource::Core, limit(0)).map_err(|e| e.to_string())?;
        // 이미 더 낮은 상한이 걸려 있으면 올릴 수 없으므로 그대로 쓴다.
        let now = getrlimit(Resource::Data).maximum.unwrap_or(u64::MAX);
        setrlimit(Resource::Data, limit(now.min(max_memory as u64))).map_err(|e| e.to_string())?;
        // 같은 사용자의 다른 프로그램이 ptrace·/proc/<pid>/mem 으로 목소리를 읽지 못하게 한다.
        set_dumpable_behavior(DumpableBehavior::NotDumpable).map_err(|e| e.to_string())?;

        // 띄운 쪽에서 새어 온 파일·소켓을 닫는다. 엔진이 쓰는 것은 표준 입출력뿐이다.
        // SAFETY: 표준 입출력(0~2) 밖의 번호만 닫는다. 이 함수를 부르는 엔진은 다른 파일을 쥐고 있지 않다.
        if unsafe { libc::close_range(3, libc::c_uint::MAX, 0) } != 0 {
            return Err(std::io::Error::last_os_error().to_string());
        }

        let errno = |e: i32| SeccompAction::Errno(e as u32);
        // clone3 의 인자는 필터가 볼 수 없다. 없는 척하면 glibc 가 clone 으로 바꿔 부른다.
        filter(
            Rules::from([(libc::SYS_clone3, vec![])]),
            SeccompAction::Allow,
            errno(libc::ENOSYS),
        )?;
        let build = || -> Result<Rules, seccompiler::BackendError> {
            let mut r: Rules = ALLOW.iter().map(|n| (*n, vec![])).collect();
            let thread = libc::CLONE_THREAD as u64;
            r.insert(libc::SYS_clone, only(0, thread, thread)?); // 스레드만, 새 프로세스는 안 됨
            let exec = libc::PROT_EXEC as u64;
            // 실행할 수 있는 메모리는 안 됨. 공유 매핑과 아래로 자라는 매핑은
            // RLIMIT_DATA 에 잡히지 않으므로 안 됨.
            let uncounted = (libc::MAP_SHARED | libc::MAP_GROWSDOWN) as u64;
            r.insert(
                libc::SYS_mmap,
                vec![SeccompRule::new(vec![
                    SeccompCondition::new(2, Dword, SeccompCmpOp::MaskedEq(exec), 0)?,
                    SeccompCondition::new(3, Dword, SeccompCmpOp::MaskedEq(uncounted), 0)?,
                ])?],
            );
            r.insert(libc::SYS_mprotect, only(2, exec, 0)?);
            let name = libc::PR_SET_NAME as u64;
            r.insert(libc::SYS_prctl, only(0, u64::from(u32::MAX), name)?);
            Ok(r)
        };
        filter(
            build().map_err(|e| e.to_string())?,
            errno(libc::EPERM),
            SeccompAction::Allow,
        )
    }
}

#[cfg(windows)]
mod os {
    use std::ffi::c_void;

    use windows::Win32::Foundation::HANDLE;
    use windows::Win32::Security::{GetTokenInformation, TokenIsAppContainer};
    use windows::Win32::System::Diagnostics::Debug::{
        SEM_FAILCRITICALERRORS, SEM_NOGPFAULTERRORBOX, SetErrorMode,
    };
    use windows::Win32::System::ErrorReporting::{WER_FAULT_REPORTING_FLAG_NOHEAP, WerSetFlags};
    use windows::Win32::System::JobObjects::{
        AssignProcessToJobObject, CreateJobObjectW, JOB_OBJECT_LIMIT_ACTIVE_PROCESS,
        JOB_OBJECT_LIMIT_DIE_ON_UNHANDLED_EXCEPTION, JOB_OBJECT_LIMIT_PROCESS_MEMORY,
        JOBOBJECT_EXTENDED_LIMIT_INFORMATION, JobObjectExtendedLimitInformation,
        SetInformationJobObject,
    };
    use windows::Win32::System::Threading::{
        GetCurrentProcess, PROCESS_MITIGATION_POLICY, ProcessChildProcessPolicy,
        ProcessDynamicCodePolicy, ProcessExtensionPointDisablePolicy, ProcessImageLoadPolicy,
        SetProcessMitigationPolicy,
    };
    use windows::core::PCWSTR;

    fn size<T>() -> u32 {
        u32::try_from(size_of::<T>()).unwrap_or(0)
    }

    pub fn lock_down(max_memory: usize) -> Result<(), String> {
        // SAFETY: 모두 자기 프로세스에 대한 호출이다. 넘기는 포인터는 이 함수의 지역 변수를 가리키고
        // 크기는 그 형의 크기다.
        unsafe {
            // 네트워크와 파일은 띄우는 쪽이 AppContainer 로 막는다(contain.rs). 그렇게 뜨지 않았으면 돌지 않는다.
            let mut contained = 0u32;
            let mut len = 0;
            GetTokenInformation(
                HANDLE(-4isize as *mut c_void), // GetCurrentProcessToken()
                TokenIsAppContainer,
                Some((&raw mut contained).cast()),
                size::<u32>(),
                &raw mut len,
            )
            .map_err(|e| e.to_string())?;
            if contained == 0 {
                return Err("AppContainer 밖에서 떴다".into());
            }
            inner(max_memory).map_err(|e| e.to_string())
        }
    }

    unsafe fn inner(max_memory: usize) -> windows::core::Result<()> {
        unsafe {
            // 죽어도 오류 창과 덤프(목소리가 들어 있다)를 남기지 않는다.
            SetErrorMode(SEM_FAILCRITICALERRORS | SEM_NOGPFAULTERRORBOX);
            // abort(__fastfail)는 위 설정을 거치지 않고 오류 보고로 간다. 보고에서 힙(소리)을 뺀다.
            WerSetFlags(WER_FAULT_REPORTING_FLAG_NOHEAP)?;

            let mut limits = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
            limits.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_ACTIVE_PROCESS
                | JOB_OBJECT_LIMIT_PROCESS_MEMORY
                | JOB_OBJECT_LIMIT_DIE_ON_UNHANDLED_EXCEPTION;
            limits.BasicLimitInformation.ActiveProcessLimit = 1;
            limits.ProcessMemoryLimit = max_memory;
            let job = CreateJobObjectW(None, PCWSTR::null())?; // 프로세스가 끝날 때까지 둔다
            SetInformationJobObject(
                job,
                JobObjectExtendedLimitInformation,
                (&raw const limits).cast::<c_void>(),
                size::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>(),
            )?;
            AssignProcessToJobObject(job, GetCurrentProcess())?;

            // 각 정책은 비트 깃발 하나짜리 구조체(u32)다.
            let policies: [(PROCESS_MITIGATION_POLICY, u32); 4] = [
                (ProcessChildProcessPolicy, 1),          // NoChildProcessCreation
                (ProcessDynamicCodePolicy, 1),           // ProhibitDynamicCode
                (ProcessExtensionPointDisablePolicy, 1), // DisableExtensionPoints
                (ProcessImageLoadPolicy, 0b111),         // NoRemote | NoLowLabel | PreferSystem32
            ];
            for (policy, flags) in policies {
                SetProcessMitigationPolicy(policy, (&raw const flags).cast(), size_of::<u32>())?;
            }
            Ok(())
        }
    }
}

#[cfg(not(any(target_os = "linux", windows)))]
mod os {
    pub fn lock_down(_: usize) -> Result<(), String> {
        Err("이 운영체제의 권한 줄이기는 아직 없다".into())
    }
}
