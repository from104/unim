//! 음성 인식 모델 내려받기 — `unim-voice --download-model <id>` 를 자식 프로세스로 돌려 진행을 읽는다.
//!
//! 받기 자체(HTTP·sha256·이어받기·잠금)는 unim-voice 가 한다. 여기서는 그 표준 출력의 탭 구분 줄
//! (규약은 unim-asr/src/download.rs 머리말)을 [`DlEvent`] 로 바꿔 콜백에 넘기고, 취소(프로세스 종료)를 맡는다.
//! 설정 앱(GTK·Slint)과 `unim-cli voice model` 이 같은 코드를 쓴다. 툴킷에 의존하지 않는다 —
//! 콜백은 **읽는 스레드에서** 불리므로 UI 갱신은 각 툴킷의 메인 스레드로 넘겨야 한다([`crate::voice_devices::probe_async`] 와 같다).
//!
//! 받은 파일의 이름·폴더·카탈로그는 `unim::voice_models` 가 정한다. 받을 수 있는 모델은 거기 카탈로그의
//! 공개 모델뿐이다 — 그 밖의 id 는 unim-voice 가 `unknown-model` 로 거절한다.

use std::io::{self, BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::{Arc, Mutex};

use unim::config::VoiceModel;

/// 받기 실패 종류 (UI 가 자기 언어로 옮긴다 — `detail` 은 "자세히" 용).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DlErrorCode {
    /// 받을 수 없는 모델 id
    UnknownModel,
    /// 같은 파일을 다른 창·프로세스가 받는 중
    Busy,
    /// 디스크 공간 부족 (`need` 필요 · `avail` 남음, 바이트. 받는 도중 가득 차면 둘 다 0 일 수 있다)
    NoSpace { need: u64, avail: u64 },
    /// 연결 실패·끊김 (`detail` 에 원인)
    Network,
    /// 서버가 거절 (HTTP 상태)
    Http(u16),
    /// 받은 파일의 sha256 이 다르다(받던 파일은 지워졌다) — 다시 받아야 한다
    Checksum,
    /// 파일 쓰기 실패 (`detail` 에 원인)
    Io,
    /// 설치된 unim-voice 가 `--download-model` 을 모른다(옛 버전) — 새 버전으로 올려야 한다
    Outdated,
    /// 위에 없는 코드(앞으로 늘어난 코드를 옛 UI 가 만났을 때)
    Other(String),
}

/// 받는 동안의 사건.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DlEvent {
    /// 시작 — 전체 크기와 이어받기 시작 위치(처음이면 0)
    Start { id: String, total: u64, from: u64 },
    /// 진행 (250 ms 에 한 번 이하)
    Progress { done: u64, total: u64 },
    /// 다 받았고 sha256 을 확인하는 중
    Verifying,
    /// 완료 — 최종 파일 경로
    Done(PathBuf),
    /// 실패 (뒤따라 `Exited` 가 온다)
    Error { code: DlErrorCode, detail: String },
    /// 프로세스가 끝났다(종료 코드; 신호로 죽었으면 -1). 항상 마지막 사건이다.
    Exited(i32),
}

/// 진행 줄 한 개를 해석한다. 모르는 줄은 `None`(앞으로 줄이 늘어도 옛 UI 가 무시한다).
#[must_use]
pub fn parse_line(line: &str) -> Option<DlEvent> {
    let mut it = line.trim_end_matches(['\r', '\n']).split('\t');
    match it.next()? {
        "start" => Some(DlEvent::Start {
            id: it.next()?.to_string(),
            total: it.next()?.parse().ok()?,
            from: it.next()?.parse().ok()?,
        }),
        "progress" => Some(DlEvent::Progress { done: it.next()?.parse().ok()?, total: it.next()?.parse().ok()? }),
        "verify" => Some(DlEvent::Verifying),
        "done" => Some(DlEvent::Done(PathBuf::from(it.next()?))),
        "error" => {
            let code = it.next()?;
            let rest: Vec<&str> = it.collect();
            let num = |i: usize| rest.get(i).and_then(|s| s.parse::<u64>().ok()).unwrap_or(0);
            let (code, detail) = match code {
                "unknown-model" => (DlErrorCode::UnknownModel, String::new()),
                "busy" => (DlErrorCode::Busy, String::new()),
                "no-space" => (DlErrorCode::NoSpace { need: num(0), avail: num(1) }, String::new()),
                "network" => (DlErrorCode::Network, rest.join(" ")),
                "http" => (DlErrorCode::Http(u16::try_from(num(0)).unwrap_or(u16::MAX)), String::new()),
                "checksum" => (DlErrorCode::Checksum, String::new()),
                "io" => (DlErrorCode::Io, rest.join(" ")),
                other => (DlErrorCode::Other(other.to_string()), rest.join(" ")),
            };
            Some(DlEvent::Error { code, detail })
        }
        _ => None,
    }
}

/// 진행률 0~100 (전체 크기가 0 이면 0).
#[must_use]
pub fn percent(done: u64, total: u64) -> u32 {
    if total == 0 {
        0
    } else {
        u32::try_from((u128::from(done.min(total)) * 100) / u128::from(total)).unwrap_or(u32::MAX)
    }
}

/// 십진 MB 로 보인다(GNOME 과 같은 관례): 886381728 → `"886 MB"`, 1.5 GB 이상은 `"1.5 GB"`.
#[must_use]
pub fn format_size(bytes: u64) -> String {
    if bytes >= 1_000_000_000 {
        format!("{:.1} GB", unim_num::u64_to_f64(bytes) / 1e9)
    } else {
        format!("{} MB", (bytes + 500_000) / 1_000_000)
    }
}

/// 돌고 있는 받기. 버리면(`Drop`) 받기는 **계속된다** — 설정 창이 닫혀도 끝까지 받게 두며, 부모가 사라져
/// 표준 출력 쓰기가 실패하면 unim-voice 가 스스로 멈추고(종료 코드 3) `.part` 를 남긴다. 멈추려면 [`DownloadJob::cancel`].
pub struct DownloadJob {
    pub id: VoiceModel,
    child: Arc<Mutex<Option<Child>>>,
}

impl DownloadJob {
    /// `unim-voice --download-model <id>` 를 띄우고 읽는 스레드를 시작한다. `on_event` 는 읽는 스레드에서 불린다.
    ///
    /// 바이너리가 없으면 `Err`(`ErrorKind::NotFound`) — UI 는 "음성 입력 패키지(unim-voice)가 필요하다"를 안내한다.
    ///
    /// # Errors
    ///
    /// 파일·입출력이 실패하면 `io::Error` 를 돌려준다.
    pub fn spawn(id: VoiceModel, on_event: impl FnMut(DlEvent) + Send + 'static) -> io::Result<Self> {
        let mut cmd = crate::voice_devices::voice_command();
        cmd.arg("--download-model").arg(id.as_str());
        Self::spawn_command(id, cmd, on_event)
    }

    fn spawn_command(
        id: VoiceModel,
        mut cmd: Command,
        mut on_event: impl FnMut(DlEvent) + Send + 'static,
    ) -> io::Result<Self> {
        let mut child = cmd.stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::null()).spawn()?;
        let stdout = child.stdout.take();
        let child = Arc::new(Mutex::new(Some(child)));
        let shared = child.clone();
        std::thread::Builder::new().name("unim-voice-download".into()).spawn(move || {
            let mut saw_protocol = false;
            if let Some(so) = stdout {
                for line in BufReader::new(so).lines().map_while(Result::ok) {
                    if let Some(ev) = parse_line(&line) {
                        saw_protocol = true;
                        on_event(ev);
                    }
                }
            }
            // 줄을 다 읽었다 — 곧 끝난다. 종료 코드를 거둔다.
            let code = shared
                .lock()
                .ok()
                .and_then(|mut g| g.take())
                .and_then(|mut c| c.wait().ok())
                .and_then(|s| s.code())
                .unwrap_or(-1);
            // 옛 unim-voice 는 `--download-model` 을 몰라 사용법 오류(2)로 끝나고 프로토콜 줄이 없다.
            if code == 2 && !saw_protocol {
                on_event(DlEvent::Error { code: DlErrorCode::Outdated, detail: String::new() });
            }
            on_event(DlEvent::Exited(code));
        })?;
        Ok(Self { id, child })
    }

    /// 받기를 멈춘다(프로세스 종료). `.part` 는 남아 다음에 이어 받는다. 곧 `Exited` 가 온다.
    pub fn cancel(&self) {
        if let Ok(mut g) = self.child.lock() {
            if let Some(c) = g.as_mut() {
                let _ = c.kill();
            }
        }
    }
}

/// 다른 프로세스(unim-voice `--download-model`)가 이 `.part` 를 받는 중인가 — 받는 쪽이 건 배타 잠금을 떠본다.
/// 파일이 없거나 열 수 없으면 `false`.
#[must_use]
pub fn part_locked(path: &Path) -> bool {
    #[cfg(unix)]
    {
        use rustix::fs::{flock, FlockOperation};
        match std::fs::File::open(path) {
            // 잠금은 파일을 닫으면 풀린다 — 떠보기만 한다.
            Ok(f) => flock(&f, FlockOperation::NonBlockingLockExclusive) == Err(rustix::io::Errno::WOULDBLOCK),
            Err(_) => false,
        }
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        // 받는 쪽은 share_mode(0) 으로 연다 — 우리가 열려다 ERROR_SHARING_VIOLATION(32) 이면 받는 중이다.
        match std::fs::OpenOptions::new().read(true).write(true).share_mode(0).open(path) {
            Ok(_) => false,
            Err(e) => e.raw_os_error() == Some(32),
        }
    }
}

/// 사용자 폴더의 모델을 지운다 — 다른 창·프로세스가 받는 중이면 거절한다([`is_busy`] 로 가린다).
/// 지운 게 있으면 `true`. 지워도 음성 서비스는 건드리지 않는다(쓰는 사람이 있을 수 있다 — 서비스는 켤 때 다시 찾는다).
///
/// # Errors
///
/// 파일·입출력이 실패하면 `io::Error` 를 돌려준다.
pub fn remove_model(m: &VoiceModel) -> io::Result<bool> {
    unim::voice_models::remove_user_copy(m, &part_locked)
}

/// [`remove_model`] 이 "받는 중이라 못 지움" 으로 실패했는가.
#[must_use]
pub fn is_busy(e: &io::Error) -> bool {
    e.kind() == io::ErrorKind::WouldBlock
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(unix)]
    #[test]
    fn part_locked_sees_exclusive_lock() {
        use rustix::fs::{flock, FlockOperation};
        let p = std::env::temp_dir().join(format!("unim-gc-lock-{}", std::process::id()));
        std::fs::write(&p, b"x").unwrap();
        // 같은 시험 프로세스의 다른 시험이 자식 프로세스를 띄우면, fork 와 exec 사이 잠깐 동안 자식이
        // 열린 fd(잠금 포함)를 복제해 쥔다. flock 은 열린 파일 단위라 그동안 잠금 상태가 어긋나 보인다 —
        // 기대 상태가 될 때까지 잠깐 기다려 판정한다(실제 결함이면 2초 안에 바뀌지 않는다).
        let eventually = |want: bool, path: &std::path::Path| {
            (0..100).any(|_| {
                let ok = part_locked(path) == want;
                if !ok {
                    std::thread::sleep(std::time::Duration::from_millis(20));
                }
                ok
            })
        };
        assert!(eventually(false, &p));
        let held = std::fs::File::open(&p).unwrap();
        let mut got = false;
        for _ in 0..100 {
            if flock(&held, FlockOperation::NonBlockingLockExclusive).is_ok() {
                got = true;
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        assert!(got);
        assert!(part_locked(&p));
        drop(held);
        assert!(eventually(false, &p));
        assert!(!part_locked(&p.with_extension("none")));
        let _ = std::fs::remove_file(&p);
    }

    #[test]
    fn parses_every_protocol_line() {
        assert_eq!(
            parse_line("start\tcohere-transcribe-2.0\t1404711296\t100"),
            Some(DlEvent::Start { id: "cohere-transcribe-2.0".into(), total: 1_404_711_296, from: 100 })
        );
        assert_eq!(parse_line("progress\t5\t10\n"), Some(DlEvent::Progress { done: 5, total: 10 }));
        assert_eq!(parse_line("verify"), Some(DlEvent::Verifying));
        assert_eq!(parse_line("done\t/a b/m.gguf"), Some(DlEvent::Done(PathBuf::from("/a b/m.gguf"))));
        let err = |c: DlErrorCode, d: &str| Some(DlEvent::Error { code: c, detail: d.into() });
        assert_eq!(parse_line("error\tunknown-model"), err(DlErrorCode::UnknownModel, ""));
        assert_eq!(parse_line("error\tbusy"), err(DlErrorCode::Busy, ""));
        assert_eq!(parse_line("error\tno-space\t900\t100"), err(DlErrorCode::NoSpace { need: 900, avail: 100 }, ""));
        assert_eq!(parse_line("error\tnetwork\tdns failed"), err(DlErrorCode::Network, "dns failed"));
        assert_eq!(parse_line("error\thttp\t503"), err(DlErrorCode::Http(503), ""));
        assert_eq!(parse_line("error\tchecksum"), err(DlErrorCode::Checksum, ""));
        assert_eq!(parse_line("error\tio\tdisk"), err(DlErrorCode::Io, "disk"));
        assert_eq!(parse_line("error\tfuture"), err(DlErrorCode::Other("future".into()), ""));
    }

    #[test]
    fn ignores_unknown_and_malformed_lines() {
        assert_eq!(parse_line(""), None);
        assert_eq!(parse_line("warning: x"), None);
        assert_eq!(parse_line("progress\tabc\t10"), None);
        assert_eq!(parse_line("start\tx"), None);
    }

    #[test]
    fn percent_and_size_formats() {
        assert_eq!(percent(0, 0), 0);
        assert_eq!(percent(50, 200), 25);
        assert_eq!(percent(300, 200), 100);
        assert_eq!(format_size(886_381_728), "886 MB");
        assert_eq!(format_size(1_404_711_296), "1.4 GB");
        assert_eq!(format_size(1_500_000_000), "1.5 GB");
    }

    #[cfg(unix)]
    fn run_script(script: &str) -> Vec<DlEvent> {
        let (tx, rx) = std::sync::mpsc::channel();
        let mut cmd = Command::new("sh");
        cmd.arg("-c").arg(script);
        let _job = DownloadJob::spawn_command(VoiceModel::CohereTranscribe2, cmd, move |e| {
            let _ = tx.send(e);
        })
        .unwrap();
        let mut v = Vec::new();
        while let Ok(e) = rx.recv_timeout(std::time::Duration::from_secs(5)) {
            let last = matches!(e, DlEvent::Exited(_));
            v.push(e);
            if last {
                break;
            }
        }
        v
    }

    #[cfg(unix)]
    #[test]
    fn child_events_end_with_exit_code() {
        let v = run_script("printf 'start\\tq\\t10\\t0\\nprogress\\t5\\t10\\nverify\\ndone\\t/x\\n'");
        assert_eq!(v.len(), 5);
        assert_eq!(v[3], DlEvent::Done(PathBuf::from("/x")));
        assert_eq!(v[4], DlEvent::Exited(0));
        let v = run_script("printf 'error\\tbusy\\n'; exit 1");
        assert_eq!(v.last(), Some(&DlEvent::Exited(1)));
        assert!(matches!(&v[0], DlEvent::Error { code: DlErrorCode::Busy, .. }));
    }

    /// 옛 unim-voice(옵션을 모름)는 프로토콜 줄 없이 2 로 끝난다.
    #[cfg(unix)]
    #[test]
    fn exit_two_without_protocol_means_outdated() {
        let v = run_script("echo 'error: unexpected argument' >&2; exit 2");
        assert_eq!(v.len(), 2);
        assert!(matches!(&v[0], DlEvent::Error { code: DlErrorCode::Outdated, .. }));
        assert_eq!(v[1], DlEvent::Exited(2));
    }

    #[cfg(unix)]
    #[test]
    fn cancel_kills_the_child() {
        let (tx, rx) = std::sync::mpsc::channel();
        let mut cmd = Command::new("sh");
        cmd.arg("-c").arg("printf 'verify\\n'; exec sleep 30");
        let job = DownloadJob::spawn_command(VoiceModel::CohereTranscribe2, cmd, move |e| {
            let _ = tx.send(e);
        })
        .unwrap();
        assert_eq!(rx.recv_timeout(std::time::Duration::from_secs(5)).unwrap(), DlEvent::Verifying);
        job.cancel();
        assert_eq!(rx.recv_timeout(std::time::Duration::from_secs(5)).unwrap(), DlEvent::Exited(-1));
    }

    #[test]
    fn missing_binary_is_not_found() {
        let cmd = Command::new("unim-voice-definitely-not-installed");
        let r = DownloadJob::spawn_command(VoiceModel::CohereTranscribe2, cmd, |_| {});
        assert_eq!(r.err().map(|e| e.kind()), Some(io::ErrorKind::NotFound));
    }
}
