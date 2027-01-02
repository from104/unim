//! 팝업 서비스 신뢰 판정


pub(super) const POPUP_SERVICE_BUS_NAME: &str = "org.atit.unim.PopupService";

/// 팝업 서비스가 남의 컨텍스트에 대신 부를 수 있는 메서드(팝업 조작 전용).
pub(super) const POPUP_RELAY_METHODS: &[&str] = &[
    "GetHanjaCandidates",
    "SelectHanja",
    "CancelHanja",
    "GetHanjaBookmarkStates",
    "ToggleHanjaBookmark",
    "PopupChangePage",
    "TogglePopupExpand",
    "GetSpecialCharCandidates",
    "SelectSpecialChar",
    "CancelSpecialChar",
];

/// `sender` 가 버스 이름 `name` 을 쥔 진짜 UNIM 프로그램 `program` 인가. 이름은 비어 있으면 아무나 쥘 수
/// 있으므로 실행 파일까지 본다.
pub(crate) async fn is_unim_program(
    conn: &zbus::Connection,
    sender: &zbus::names::UniqueName<'_>,
    name: &'static str,
    program: &str,
) -> bool {
    let Ok(dbus) = zbus::fdo::DBusProxy::new(conn).await else {
        return false;
    };
    let Ok(name) = zbus::names::BusName::try_from(name) else {
        return false;
    };
    match dbus.get_name_owner(name).await {
        Ok(owner) if owner.as_str() == sender.as_str() => {}
        _ => return false,
    }
    let Ok(pid) = dbus.get_connection_unix_process_id(zbus::names::BusName::from(sender.to_owned())).await else {
        return false;
    };
    trusted_program_pid(pid, program)
}

/// `pid` 가 믿을 수 있는 `program` 인가: 이 데몬 자신, 또는 실행 파일 이름이 그것
/// 이고 root 소유(패키지 설치)이거나 데몬과 짝인 설치 위치에 있을 때.
/// 아무 곳에 둔 같은 이름의 프로그램이 이름만 선점한 경우는 믿지 않는다. 진짜 팝업
/// 서비스의 대리 호출은 `POPUP_RELAY_METHODS` 로 범위를 좁히고, 팝업 서비스 자신도
/// 호출자를 확인한다(`unim-popup-service` `PopupServer`).
#[cfg(target_os = "linux")]
fn trusted_program_pid(pid: u32, program: &str) -> bool {
    use std::os::unix::fs::MetadataExt;
    if pid == std::process::id() {
        return true;
    }
    let Ok(exe) = std::fs::read_link(format!("/proc/{pid}/exe")) else {
        return false;
    };
    // 업그레이드로 바뀐 파일은 " (deleted)" 가 붙는다.
    let exe = std::path::PathBuf::from(
        exe.to_string_lossy().trim_end_matches(" (deleted)").to_string(),
    );
    if exe.file_name().and_then(|n| n.to_str()) != Some(program) {
        return false;
    }
    // 데몬과 짝인 설치 위치: 같은 폴더(개발 빌드 target/…), 또는 make install 배치
    // ($PREFIX/libexec/unim-daemon ↔ $PREFIX/bin/unim-popup-service, ~/.local 설치 포함).
    let paired = std::env::current_exe()
        .ok()
        .and_then(|me| me.parent().map(std::path::Path::to_path_buf))
        .is_some_and(|dir| {
            exe == dir.join(program)
                || dir
                    .parent()
                    .is_some_and(|p| exe == p.join("bin").join(program))
        });
    let root_owned = std::fs::metadata(&exe).is_ok_and(|m| m.uid() == 0);
    paired || root_owned
}

#[cfg(not(target_os = "linux"))]
fn trusted_program_pid(pid: u32, _program: &str) -> bool {
    pid == std::process::id()
}

#[cfg(all(test, target_os = "linux"))]
mod popup_trust_tests {
    use super::trusted_program_pid;

    /// 다른 시험의 자식 프로세스로만 쓰인다 — 잠시 살아 있기만 한다.
    #[test]
    #[ignore = "다른 시험이 자식 프로세스로만 띄운다"]
    fn sleeper() {
        std::thread::sleep(std::time::Duration::from_secs(5));
    }

    /// 이 시험 바이너리를 `dir/unim-popup-service` 로 복사해 `sleeper` 만 돌리고 신뢰 여부를 본다.
    fn trusted_when_run_from(dir: &std::path::Path) -> bool {
        let exe = dir.join("unim-popup-service");
        std::fs::copy(std::env::current_exe().expect("current_exe"), &exe).expect("copy");
        // 복사하는 동안 다른 시험 스레드가 fork 하면 그 자식이 쓰기 핸들을 물려받아 exec 가 ETXTBSY 로
        // 실패한다(병렬 시험 경쟁). 그 자식이 exec 해 핸들을 닫을 때까지 잠깐 다시 해 본다.
        let mut tries = 0;
        let mut child = loop {
            match std::process::Command::new(&exe)
                .args(["--ignored", "--exact", "service::popup_trust::popup_trust_tests::sleeper"])
                .stdout(std::process::Stdio::null())
                .spawn()
            {
                Ok(c) => break c,
                // ETXTBSY(26). ErrorKind::ExecutableFileBusy 는 Rust 1.83 부터라(MSRV 1.78) 번호로 본다.
                Err(e) if e.raw_os_error() == Some(26) && tries < 50 => {
                    tries += 1;
                    std::thread::sleep(std::time::Duration::from_millis(20));
                }
                Err(e) => panic!("spawn: {e:?}"),
            }
        };
        std::thread::sleep(std::time::Duration::from_millis(300));
        assert!(child.try_wait().expect("try_wait").is_none(), "자식이 일찍 끝남");
        let trusted = trusted_program_pid(child.id(), "unim-popup-service");
        let _ = child.kill();
        let _ = child.wait();
        let _ = std::fs::remove_file(&exe);
        trusted
    }

    #[test]
    fn self_is_trusted() {
        assert!(trusted_program_pid(std::process::id(), "unim-popup-service"));
    }

    #[test]
    fn same_name_elsewhere_is_not_trusted() {
        // root 로 돌면(CI 컨테이너) 복사본도 root 소유라 패키지 설치본처럼 믿는다 — 판별 불가.
        if std::os::unix::fs::MetadataExt::uid(&std::fs::metadata("/proc/self").expect("proc")) == 0 {
            return;
        }
        let tmp = tempfile::tempdir().expect("tempdir");
        assert!(!trusted_when_run_from(tmp.path()));
    }

    #[test]
    fn installed_layout_is_trusted() {
        // $PREFIX/libexec/<데몬> ↔ $PREFIX/bin/unim-popup-service — 테스트 바이너리 위치를
        // 데몬 자리로 보고 그 짝 위치에서 띄운다.
        let me = std::env::current_exe().expect("current_exe");
        let bin = me.parent().and_then(|d| d.parent()).expect("parent").join("bin");
        let made = !bin.exists();
        std::fs::create_dir_all(&bin).expect("mkdir bin");
        let trusted = trusted_when_run_from(&bin);
        if made {
            let _ = std::fs::remove_dir(&bin);
        }
        assert!(trusted);
    }
}
