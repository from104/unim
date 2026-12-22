//! 모델 내려받기. 앱은 [`download`] 로 진행 이벤트([`DlEvent`])를 받고 멈춤 표를 건다.
//! UNIM 에서는 `unim-voice --download-model <id>` 가 [`download_model`] 로 같은 이벤트를 탭 줄로 쓴다.
//!
//! 동의는 호출한 쪽(설정 앱·`unim-cli voice model download`)이 받는다. 여기서는 받기만 한다.
//! [`download_model`] 의 진행은 표준 출력의 탭 구분 줄 하나가 이벤트 하나다(UI 는 이름만 번역한다):
//! ```text
//! start<TAB><id><TAB><전체 바이트><TAB><이어받기 시작 바이트>
//! progress<TAB><받은 바이트><TAB><전체 바이트>      (250 ms 에 한 번 이하 + 끝에 한 번)
//! verify
//! done<TAB><최종 경로>
//! error<TAB><code>[<TAB><상세>…]   code: unknown-model · busy · no-space(필요·남음) · network(상세) ·
//!                                   http(상태) · checksum · io(상세)
//! ```
//! 종료 코드: 0 완료 · 1 오류 · 2 사용법(알 수 없는 id) · 3 표준 출력이 닫힘(설정 창이 닫힘 — `.part` 는 남긴다).
//!
//! 안전: 항상 `<파일>.part` 에만 쓰고 sha256 이 맞을 때만 이름을 바꾼다. 같은 파일을 동시에 받지 못하게
//! `.part` 에 배타 잠금을 건다(unix flock · Windows `share_mode(0)`). 표준 출력이 닫혔을 때 `println!` 은
//! `panic = "abort"` 라 코어 덤프가 나므로, 모든 줄을 `writeln!` 로 쓰고 실패하면 취소로 본다.

use std::fs::{File, OpenOptions};
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use sha2::{Digest, Sha256};
use crate::catalog::{download_url, legacy_part_path, part_path, CatalogEntry};

/// 진행 줄 최소 간격.
const PROGRESS_EVERY: Duration = Duration::from_millis(250);
/// 한 번에 읽는 크기.
const CHUNK: usize = 256 * 1024;
/// 남은 공간 여유.
const SPACE_MARGIN: u64 = 64 * 1024 * 1024;
/// 연결 제한 · 데이터가 이만큼 안 오면 멈춘 것으로 본다(전체 시간 제한은 없다).
const CONNECT_TIMEOUT: Duration = Duration::from_secs(15);
const STALL_TIMEOUT: Duration = Duration::from_secs(60);
/// [`download`] 가 멈춤 표를 보는 간격. 받기는 작업 스레드가 하고, 부른 스레드는 이 간격으로 표를 본다.
const CANCEL_POLL: Duration = Duration::from_millis(100);

/// 받기 진행. [`download_model`] 은 이 이벤트를 탭 줄 하나씩으로 쓴다([`DlEvent::line`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DlEvent {
    /// 받기 시작. `resume_from` 은 이어받는 바이트(새로 받으면 0).
    Start { id: String, total: u64, resume_from: u64 },
    /// 250 ms 에 한 번 이하, 그리고 파일이 끝날 때 한 번.
    Progress { got: u64, total: u64 },
    /// sha256 확인 중.
    Verify,
    /// 끝. 한 파일 모델은 그 파일, 여러 파일 모델은 모델 폴더.
    Done(PathBuf),
}

impl DlEvent {
    /// 프로토콜 줄(모듈 머리말).
    #[must_use]
    pub fn line(&self) -> String {
        match self {
            Self::Start { id, total, resume_from } => format!("start\t{id}\t{total}\t{resume_from}"),
            Self::Progress { got, total } => format!("progress\t{got}\t{total}"),
            Self::Verify => "verify".into(),
            Self::Done(p) => format!("done\t{}", p.display()),
        }
    }
}

/// 받기 옵션.
#[derive(Debug, Clone, Copy)]
pub struct DlOptions<'a> {
    /// 켜지면 멈춘다(`DlError::Cancelled`, `.part` 는 남겨 다음에 이어받는다). 데이터가 끊겨 있어도
    /// 곧바로 돌아온다(아래 [`download`] 참고).
    pub cancel: Option<&'a AtomicBool>,
    /// HTTP User-Agent. 받는 앱의 이름을 쓴다.
    pub user_agent: &'a str,
}

/// 이벤트를 받는 쪽. 실패하면(쓸 곳이 닫힘 등) 받기를 멈춘다.
type Sink<'a> = dyn FnMut(DlEvent) -> Result<(), DlError> + 'a;

/// 내려받기 실패.
#[derive(Debug, PartialEq, Eq)]
pub enum DlError {
    UnknownModel,
    /// 같은 파일을 다른 프로세스가 받는 중
    Busy,
    NoSpace { need: u64, avail: u64 },
    Network(String),
    Http(u16),
    Checksum,
    Io(String),
    /// 멈춤 표가 켜졌거나 표준 출력이 닫혔다(부모 설정 창이 사라짐). `.part` 는 남긴다.
    Cancelled,
}

impl DlError {
    /// 프로토콜 `error` 줄. 취소(`Cancelled`)는 빈 문자열 — 쓸 곳이 닫혔다.
    #[must_use]
    pub fn line(&self) -> String {
        // 탭·줄바꿈이 섞이면 파싱이 깨진다.
        let clean = |s: &str| s.replace(['\t', '\n', '\r'], " ");
        match self {
            Self::UnknownModel => "error\tunknown-model".into(),
            Self::Busy => "error\tbusy".into(),
            Self::NoSpace { need, avail } => format!("error\tno-space\t{need}\t{avail}"),
            Self::Network(d) => format!("error\tnetwork\t{}", clean(d)),
            Self::Http(s) => format!("error\thttp\t{s}"),
            Self::Checksum => "error\tchecksum".into(),
            Self::Io(d) => format!("error\tio\t{}", clean(d)),
            Self::Cancelled => String::new(),
        }
    }

    /// 프로세스 종료 코드(모듈 머리말 참고).
    #[must_use]
    pub fn exit_code(&self) -> u8 {
        match self {
            Self::UnknownModel => 2,
            Self::Cancelled => 3,
            _ => 1,
        }
    }
}

impl From<io::Error> for DlError {
    fn from(e: io::Error) -> Self {
        if is_disk_full(&e) {
            Self::NoSpace { need: 0, avail: 0 }
        } else {
            Self::Io(e.to_string())
        }
    }
}

/// 디스크가 가득 찼는가. `ErrorKind::StorageFull` 은 Rust 1.83 부터라(MSRV 1.78) 원시 오류 번호로 본다.
fn is_disk_full(e: &io::Error) -> bool {
    match e.raw_os_error() {
        #[cfg(unix)]
        Some(28) => true, // ENOSPC
        #[cfg(windows)]
        Some(39 | 112) => true, // ERROR_HANDLE_DISK_FULL · ERROR_DISK_FULL
        _ => false,
    }
}

/// 이벤트 내기 — 받는 쪽이 실패하면 취소.
struct Emitter<'a, 'b> {
    on: &'a mut Sink<'b>,
    cancel: Option<&'a AtomicBool>,
    throttle: Throttle,
    /// 여러 파일 모델: 앞 파일들의 바이트 합과 전체 바이트(진행을 모델 전체 기준으로 낸다)
    offset: u64,
    grand: Option<u64>,
}

impl Emitter<'_, '_> {
    fn emit(&mut self, ev: DlEvent) -> Result<(), DlError> {
        (self.on)(ev)
    }

    fn progress(&mut self, done: u64, total: u64, force: bool) -> Result<(), DlError> {
        if force || self.throttle.due(Instant::now()) {
            let total = self.grand.unwrap_or(total);
            self.emit(DlEvent::Progress { got: done + self.offset, total })?;
        }
        Ok(())
    }

    fn check_cancel(&self) -> Result<(), DlError> {
        if is_cancelled(self.cancel) {
            Err(DlError::Cancelled)
        } else {
            Ok(())
        }
    }
}

fn is_cancelled(c: Option<&AtomicBool>) -> bool {
    c.is_some_and(|c| c.load(Ordering::SeqCst))
}



/// 진행 줄 속도 제한.
struct Throttle {
    last: Option<Instant>,
}

impl Throttle {
    fn due(&mut self, now: Instant) -> bool {
        match self.last {
            Some(t) if now.saturating_duration_since(t) < PROGRESS_EVERY => false,
            _ => {
                self.last = Some(now);
                true
            }
        }
    }
}

/// 이어받기 계획.
#[derive(Debug, PartialEq, Eq)]
enum ResumePlan {
    /// 처음부터
    Fresh,
    /// `bytes=<n>-` 로 이어서
    Range(u64),
    /// 이미 다 받았다 — 확인만
    VerifyOnly,
    /// 크기가 어긋난 `.part` — 비우고 처음부터
    Restart,
}

fn plan_resume(part_len: u64, size: u64) -> ResumePlan {
    match part_len {
        0 => ResumePlan::Fresh,
        n if n < size => ResumePlan::Range(n),
        n if n == size => ResumePlan::VerifyOnly,
        _ => ResumePlan::Restart,
    }
}

/// HTTP 응답 상태에 따른 처리.
#[derive(Debug, PartialEq, Eq)]
enum Action {
    /// 206 — 이어 쓴다
    Append,
    /// 200 — Range 를 무시했다. 비우고 처음부터 쓴다
    TruncateAndWrite,
    /// 416 이고 이미 다 받았다 — 확인만
    VerifyOnly,
    /// 416 인데 크기가 안 맞는다 — 비우고 한 번 더
    TruncateAndRetry,
    Fail(u16),
}

fn on_status(status: u16, part_len: u64, size: u64) -> Action {
    match status {
        206 => Action::Append,
        200 => Action::TruncateAndWrite,
        416 if part_len == size => Action::VerifyOnly,
        416 => Action::TruncateAndRetry,
        s => Action::Fail(s),
    }
}

/// 더 필요한 바이트(여유 포함).
fn need_bytes(size: u64, part_len: u64) -> u64 {
    size.saturating_sub(part_len).saturating_add(SPACE_MARGIN)
}

/// `Content-Range: bytes 123-999/1000` 의 시작.
fn content_range_start(h: &str) -> Option<u64> {
    h.trim().strip_prefix("bytes ")?.split('-').next()?.trim().parse().ok()
}

/// 폴더의 남은 공간(바이트). 알 수 없으면 `None`(Windows 는 확인하지 않는다).
fn free_space(dir: &Path) -> Option<u64> {
    #[cfg(unix)]
    {
        let s = rustix::fs::statvfs(dir).ok()?;
        Some(s.f_bavail.saturating_mul(s.f_frsize))
    }
    #[cfg(not(unix))]
    {
        let _ = dir;
        None
    }
}

/// `.part` 를 연다(없으면 만든다) — 배타 잠금을 못 얻으면 `Busy`.
fn open_locked(path: &Path) -> Result<File, DlError> {
    let mut o = OpenOptions::new();
    o.read(true).write(true).create(true);
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        o.share_mode(0);
    }
    let f = o.open(path).map_err(|e| {
        // ERROR_SHARING_VIOLATION
        if cfg!(windows) && e.raw_os_error() == Some(32) {
            DlError::Busy
        } else {
            DlError::from(e)
        }
    })?;
    #[cfg(unix)]
    {
        use rustix::fs::{flock, FlockOperation};
        if let Err(e) = flock(&f, FlockOperation::NonBlockingLockExclusive) {
            return Err(if e == rustix::io::Errno::WOULDBLOCK { DlError::Busy } else { DlError::Io(e.to_string()) });
        }
    }
    Ok(f)
}

/// 앞 `len` 바이트를 해시에 먹인다(이어받기 전 확인용).
fn hash_prefix<R: Read>(src: &mut R, len: u64, hasher: &mut Sha256) -> io::Result<()> {
    let mut buf = vec![0u8; 1024 * 1024];
    let mut left = len;
    while left > 0 {
        let want = usize::try_from(left.min(buf.len() as u64)).unwrap_or(usize::MAX);
        let n = src.read(&mut buf[..want])?;
        if n == 0 {
            return Err(io::ErrorKind::UnexpectedEof.into());
        }
        hasher.update(&buf[..n]);
        left -= n as u64;
    }
    Ok(())
}

fn hex(bytes: &[u8]) -> String {
    use std::fmt::Write as _;
    bytes.iter().fold(String::with_capacity(64), |mut s, b| {
        let _ = write!(s, "{b:02x}");
        s
    })
}

/// 본문을 읽어 해시·파일에 쓴다. 돌려주는 값은 쓴 뒤 파일 길이(`done`).
fn pump<R: Read, W: Write>(
    src: &mut R,
    dst: &mut W,
    hasher: &mut Sha256,
    mut done: u64,
    total: u64,
    em: &mut Emitter<'_, '_>,
) -> Result<u64, DlError> {
    let mut buf = vec![0u8; CHUNK];
    while done < total {
        em.check_cancel()?;
        let want = usize::try_from((total - done).min(CHUNK as u64)).unwrap_or(usize::MAX);
        let n = match src.read(&mut buf[..want]) {
            Ok(0) => break,
            Ok(n) => n,
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            Err(e) => return Err(DlError::Network(e.to_string())),
        };
        hasher.update(&buf[..n]);
        if let Err(e) = dst.write_all(&buf[..n]) {
            return Err(if is_disk_full(&e) { DlError::NoSpace { need: total - done, avail: 0 } } else { DlError::from(e) });
        }
        done += n as u64;
        em.progress(done, total, false)?;
    }
    Ok(done)
}

/// 받을 것 한 건.
#[derive(Clone)]
struct Spec {
    id: String,
    url: String,
    dir: PathBuf,
    file: String,
    size: u64,
    sha256: String,
    /// 여러 파일 모델의 한 파일이면 (앞 파일 바이트 합, 전체 바이트, 마지막 파일인가).
    /// `start` 줄은 [`run_all`] 이 한 번 쓰고, `done` 줄은 마지막 파일만 쓴다.
    part_of: Option<(u64, u64, bool)>,
}

impl Spec {
    fn of(e: &CatalogEntry, dir: PathBuf) -> Self {
        Self {
            id: e.id.to_string(),
            url: download_url(e),
            dir,
            file: e.file.to_string(),
            size: e.size,
            sha256: e.sha256.to_string(),
            part_of: None,
        }
    }

    /// 모델의 모든 파일(주 파일이 먼저). 한 파일 모델이면 [`Spec::of`] 하나.
    fn all(e: &CatalogEntry, base: PathBuf) -> Vec<Self> {
        let dir = match e.subdir {
            Some(sd) => base.join(sd),
            None => base,
        };
        if e.extra_files.is_empty() {
            return vec![Self::of(e, dir)];
        }
        let grand = crate::catalog::total_size(e);
        let n = e.extra_files.len() + 1;
        let mut offset = 0;
        let mut v = Vec::with_capacity(n);
        let files = std::iter::once((e.file, e.size, e.sha256))
            .chain(e.extra_files.iter().map(|f| (f.name, f.size, f.sha256)));
        for (i, (name, size, sha)) in files.enumerate() {
            v.push(Self {
                id: e.id.to_string(),
                url: crate::catalog::download_url_of(e, name),
                dir: dir.clone(),
                file: name.to_string(),
                size,
                sha256: sha.to_string(),
                part_of: Some((offset, grand, i + 1 == n)),
            });
            offset += size;
        }
        v
    }
}

/// 모델 하나를 받는다 — 여러 파일이면 차례로, 진행은 모델 전체 기준 한 줄기로 보인다.
///
/// 여러 파일 모델은 처음부터 끝까지 모델 폴더의 잠금 파일(`catalog::download_lock_path`)을 쥔다 —
/// 파일 사이에 지우기·다른 다운로드가 끼어들지 못한다. 남은 공간은 모델 전체로 한 번에 본다. 이미 받은
/// 파일을 먼저 세어 진행이 뒤로 가지 않게 하고, `verify` 줄은 마지막 파일에서만 낸다(앞 파일의 확인은
/// 짧고, UI 가 「확인 중」에 멈추지 않게).
fn run_all(specs: &[Spec], on: &mut Sink<'_>, o: &DlOptions) -> Result<(), DlError> {
    let multi = specs.first().is_some_and(|s| s.part_of.is_some());
    if !multi {
        for s in specs {
            run_spec_with(s, on, o)?;
        }
        return Ok(());
    }
    let dir = specs[0].dir.clone();
    std::fs::create_dir_all(&dir).map_err(DlError::from)?;
    let lock_path = dir.join(".download.lock");
    let lock = open_locked(&lock_path)?;
    let final_of = |s: &Spec| s.dir.join(&s.file);
    let complete = |s: &Spec| std::fs::metadata(final_of(s)).is_ok_and(|m| m.is_file() && m.len() == s.size);
    let part_len = |s: &Spec| {
        std::fs::metadata(part_path(&final_of(s), &s.sha256)).map_or(0, |m| m.len().min(s.size))
    };
    let (done, todo): (Vec<&Spec>, Vec<&Spec>) = specs.iter().partition(|s| complete(s));
    if todo.is_empty() {
        return on(DlEvent::Done(dir));
    }
    if let Some(avail) = free_space(&dir) {
        let need = todo.iter().map(|s| s.size - part_len(s)).sum::<u64>().saturating_add(SPACE_MARGIN);
        if avail < need {
            return Err(DlError::NoSpace { need, avail });
        }
    }
    let grand: u64 = specs.iter().map(|s| s.size).sum();
    let mut offset: u64 = done.iter().map(|s| s.size).sum();
    on(DlEvent::Start { id: specs[0].id.clone(), total: grand, resume_from: offset + part_len(todo[0]) })?;
    let n = todo.len();
    for (i, s) in todo.into_iter().enumerate() {
        if is_cancelled(o.cancel) {
            return Err(DlError::Cancelled);
        }
        let mut s = s.clone();
        s.part_of = Some((offset, grand, i + 1 == n));
        run_spec_with(&s, on, o)?;
        offset += s.size;
    }
    // 다 받았으면 잠금 파일을 치운다 — unix 는 쥔 채 지우고, Windows 는 닫아야 지운다.
    #[cfg(windows)]
    drop(lock);
    let _ = std::fs::remove_file(&lock_path);
    #[cfg(not(windows))]
    drop(lock);
    Ok(())
}

/// 신뢰 루트 — 시스템 저장소(회사 TLS 검사 CA 포함)가 우선이고, 읽은 게 하나도 없으면 내장 webpki 루트.
fn root_store(native: Vec<rustls::pki_types::CertificateDer<'static>>) -> rustls::RootCertStore {
    let mut roots = rustls::RootCertStore::empty();
    let (valid, _invalid) = roots.add_parsable_certificates(native);
    if valid == 0 {
        roots.extend(webpki_roots::TLS_SERVER_ROOTS.iter().cloned());
    }
    roots
}

// ring 공급자를 일부러 쓴다(aws-lc-rs 는 Windows CI 에 NASM 이 없다). 지원 중단 안내는 양자내성 알고리즘 얘기라 무관.
// rustls 0.23.48 은 ring 공급자를 만드는 길이 이 함수 하나뿐이라(서명 알고리즘 표·난수원이 비공개) allow 를 둔다.
#[allow(deprecated)]
fn tls_config() -> std::sync::Arc<rustls::ClientConfig> {
    let roots = root_store(rustls_native_certs::load_native_certs().certs);
    let cfg = rustls::ClientConfig::builder_with_provider(rustls::crypto::ring::default_provider().into())
        .with_protocol_versions(&[&rustls::version::TLS12, &rustls::version::TLS13])
        .expect("ring 공급자는 TLS 1.2·1.3 을 다 지원한다")
        .with_root_certificates(roots)
        .with_no_client_auth();
    std::sync::Arc::new(cfg)
}

fn agent(o: &DlOptions) -> ureq::Agent {
    ureq::AgentBuilder::new()
        .tls_config(tls_config())
        .timeout_connect(CONNECT_TIMEOUT)
        .timeout_read(STALL_TIMEOUT)
        .redirects(10)
        .try_proxy_from_env(true)
        .user_agent(o.user_agent)
        .build()
}

/// 탭 줄을 `out` 에 쓰는 받는 쪽. 쓰기가 실패하면 취소.
fn line_sink<W: Write>(out: &mut W) -> impl FnMut(DlEvent) -> Result<(), DlError> + '_ {
    move |ev| writeln!(out, "{}", ev.line()).and_then(|()| out.flush()).map_err(|_| DlError::Cancelled)
}

#[cfg(test)]
fn run_spec<W: Write>(spec: &Spec, out: &mut W) -> Result<(), DlError> {
    run_spec_with(spec, &mut line_sink(out), &DlOptions { cancel: None, user_agent: "unim-asr-test" })
}

/// 받을 준비가 끝난 상태.
struct Opened {
    /// 이미 받은 앞부분까지 넣은 해시
    hasher: Sha256,
    /// 응답 본문. `None` 이면 이미 다 받아 확인만 하면 된다.
    body: Option<Box<dyn Read + Send + Sync>>,
    /// 이어 받는 위치(바이트)
    resumed: u64,
}

/// 요청을 보내 본문을 연다. 조각이 맞지 않거나 서버가 이어받기를 거절하면 비우고 한 번 더 한다.
fn open_body(
    spec: &Spec,
    o: &DlOptions,
    file: &mut std::fs::File,
    mut part_len: u64,
    em: &Emitter<'_, '_>,
) -> Result<Opened, DlError> {
    let agent = agent(o);
    let mut attempt = 0;
    loop {
        if plan_resume(part_len, spec.size) == ResumePlan::Restart {
            file.set_len(0).map_err(DlError::from)?;
            part_len = 0;
        }
        let mut hasher = Sha256::new();
        if part_len > 0 {
            file.seek(SeekFrom::Start(0)).map_err(DlError::from)?;
            hash_prefix(file, part_len, &mut hasher).map_err(DlError::from)?;
        }
        if plan_resume(part_len, spec.size) == ResumePlan::VerifyOnly {
            return Ok(Opened { hasher, body: None, resumed: part_len });
        }
        let mut req = agent.get(&spec.url);
        if part_len > 0 {
            req = req.set("Range", &format!("bytes={part_len}-"));
        }
        em.check_cancel()?;
        let (status, resp) = match req.call() {
            Ok(r) => (r.status(), Some(r)),
            Err(ureq::Error::Status(s, r)) => (s, Some(r)),
            Err(ureq::Error::Transport(t)) => return Err(DlError::Network(t.to_string())),
        };
        match on_status(status, part_len, spec.size) {
            Action::Append => {
                let r = resp.expect("응답이 있다");
                // 서버가 다른 위치부터 보내면 이어 붙일 수 없다 — 처음부터 다시.
                let start = r.header("Content-Range").and_then(content_range_start);
                if start != Some(part_len) {
                    file.set_len(0).map_err(DlError::from)?;
                    part_len = 0;
                    attempt += 1;
                    if attempt > 1 {
                        return Err(DlError::Network("서버가 이어받기 위치를 잘못 보냄".into()));
                    }
                    continue;
                }
                return Ok(Opened { hasher, body: Some(Box::new(r.into_reader())), resumed: part_len });
            }
            Action::TruncateAndWrite => {
                file.set_len(0).map_err(DlError::from)?;
                let body = resp.expect("응답이 있다").into_reader();
                return Ok(Opened { hasher: Sha256::new(), body: Some(Box::new(body)), resumed: 0 });
            }
            Action::VerifyOnly => return Ok(Opened { hasher, body: None, resumed: part_len }),
            Action::TruncateAndRetry => {
                attempt += 1;
                if attempt > 1 {
                    return Err(DlError::Http(status));
                }
                file.set_len(0).map_err(DlError::from)?;
                part_len = 0;
            }
            Action::Fail(s) => return Err(DlError::Http(s)),
        }
    }
}

fn run_spec_with(spec: &Spec, on: &mut Sink<'_>, o: &DlOptions) -> Result<(), DlError> {
    let (offset, grand, last) = match spec.part_of {
        Some((o, g, l)) => (o, Some(g), l),
        None => (0, None, true),
    };
    let mut em = Emitter { on, cancel: o.cancel, throttle: Throttle { last: None }, offset, grand };
    em.check_cancel()?;
    std::fs::create_dir_all(&spec.dir).map_err(DlError::from)?;
    let final_path = spec.dir.join(&spec.file);
    // 이미 받았다 — 크기만 믿는다(다시 해시하면 2초쯤 걸린다). 완성본은 이름 바꾸기로만 생기고 그 전에 sha256 을
    // 확인하므로 크기가 맞는 파일은 우리가 받은 것으로 본다. 카탈로그 핀(커밋·해시)이 바뀌면 크기도 함께 바뀐다.
    if std::fs::metadata(&final_path).is_ok_and(|m| m.is_file() && m.len() == spec.size) {
        if !last {
            return em.progress(spec.size, spec.size, true);
        }
        return em.emit(DlEvent::Done(done_path(spec)));
    }
    // 해시를 넣은 이름 — 핀이 바뀌면 옛 조각을 이어받지 않는다.
    let part = part_path(&final_path, &spec.sha256);
    // 해시 없는 옛 이름의 조각은 쓸모없다. 지워 둔다(누가 받는 중이면 Windows 는 실패하고 unix 는 이름만 사라진다 — 무해).
    let _ = std::fs::remove_file(legacy_part_path(&final_path));
    let mut file = open_locked(&part)?;
    let part_len = file.metadata().map_err(DlError::from)?.len();

    if let Some(avail) = free_space(&spec.dir) {
        let need = need_bytes(spec.size, part_len);
        if avail < need {
            return Err(DlError::NoSpace { need, avail });
        }
    }

    let Opened { mut hasher, body, resumed: part_len } = open_body(spec, o, &mut file, part_len, &em)?;

    if spec.part_of.is_none() {
        em.emit(DlEvent::Start { id: spec.id.clone(), total: spec.size, resume_from: part_len })?;
    }
    if let Some(mut r) = body {
        file.seek(SeekFrom::Start(part_len)).map_err(DlError::from)?;
        let got = pump(&mut r, &mut file, &mut hasher, part_len, spec.size, &mut em)?;
        if got < spec.size {
            return Err(DlError::Network("연결이 중간에 끊김".into()));
        }
        em.progress(got, spec.size, true)?;
    } else {
        em.progress(spec.size, spec.size, true)?;
    }
    if last {
        em.emit(DlEvent::Verify)?;
    }
    let digest = hex(&hasher.finalize());
    if !digest.eq_ignore_ascii_case(&spec.sha256) {
        // unix 는 잠금을 쥔 채 지운다(그 사이 다른 프로세스가 끼어들지 못하게). Windows 는 열린 파일을 못 지운다.
        #[cfg(windows)]
        drop(file);
        let _ = std::fs::remove_file(&part);
        return Err(DlError::Checksum);
    }
    file.sync_all().map_err(DlError::from)?;
    // Windows 는 닫아야 이름을 바꾼다. unix 는 잠금을 쥔 채 바꾸고 나서 놓는다.
    #[cfg(windows)]
    drop(file);
    std::fs::rename(&part, &final_path).map_err(DlError::from)?;
    if !last {
        return Ok(());
    }
    em.emit(DlEvent::Done(done_path(spec)))
}

/// `done` 줄의 경로 — 한 파일 모델은 그 파일, 여러 파일 모델은 모델 폴더.
fn done_path(spec: &Spec) -> PathBuf {
    match spec.part_of {
        Some(_) => spec.dir.clone(),
        None => spec.dir.join(&spec.file),
    }
}

/// 카탈로그 모델 `e` 를 `base`(모델 폴더)에 받는다. 진행은 `on` 으로 낸다(부른 스레드에서). 돌려주는 값은
/// [`DlEvent::Done`] 의 경로다(한 파일 모델은 그 파일, 여러 파일 모델은 모델 폴더).
///
/// 받기는 작업 스레드가 하고(읽기 시간 제한 60초 그대로), 부른 스레드는 0.1초마다 멈춤 표를 본다. 멈추면
/// 작업 스레드에 알리고 곧바로 `Cancelled` 로 돌아온다. 데이터가 오는 중이면 작업 스레드는 다음 조각에서
/// 멈추고 `.part` 잠금을 놓는다. 회선이 끊겨 읽기에 묶여 있으면 시간 제한까지 잠금을 쥐므로, 그동안 같은
/// 모델을 다시 받으면 `Busy` 다.
///
/// # Errors
///
/// 실패하면 `DlError` 를 돌려준다.
pub fn download(
    e: &CatalogEntry,
    base: &Path,
    o: &DlOptions,
    on: &mut dyn FnMut(DlEvent),
) -> Result<PathBuf, DlError> {
    download_specs(Spec::all(e, base.to_path_buf()), o, on)
}

fn download_specs(specs: Vec<Spec>, o: &DlOptions, on: &mut dyn FnMut(DlEvent)) -> Result<PathBuf, DlError> {
    use std::sync::mpsc::{channel, RecvTimeoutError};
    use std::sync::Arc;

    let stop = Arc::new(AtomicBool::new(false));
    let user_agent = o.user_agent.to_string();
    let (tx, rx) = channel::<DlEvent>();
    let worker = {
        let stop = stop.clone();
        std::thread::Builder::new()
            .name("unim-asr-download".into())
            .spawn(move || {
                let opts = DlOptions { cancel: Some(&stop), user_agent: &user_agent };
                let mut sink = |ev: DlEvent| tx.send(ev).map_err(|_| DlError::Cancelled);
                run_all(&specs, &mut sink, &opts)
            })
            .map_err(|e| DlError::Io(e.to_string()))?
    };
    let mut done = None;
    loop {
        if is_cancelled(o.cancel) {
            stop.store(true, Ordering::SeqCst);
            // 데이터가 오는 중이면 작업 스레드가 곧 끝나 잠금을 놓는다. 잠깐만 기다리고 떼어 둔다.
            let until = Instant::now() + Duration::from_secs(1);
            while Instant::now() < until && !worker.is_finished() {
                let _ = rx.recv_timeout(Duration::from_millis(20));
            }
            return Err(DlError::Cancelled);
        }
        match rx.recv_timeout(CANCEL_POLL) {
            Ok(ev) => {
                if let DlEvent::Done(p) = &ev {
                    done = Some(p.clone());
                }
                on(ev);
            }
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => break,
        }
    }
    worker.join().map_err(|_| DlError::Io("받기 스레드가 멈췄다".into()))??;
    done.ok_or_else(|| DlError::Io("끝 이벤트 없이 끝났다".into()))
}

/// [`download`] 를 탭 구분 줄로 `out` 에 쓴다(모듈 머리말). UNIM `unim-voice --download-model` 이 쓴다.
/// 실패하면 `error` 줄은 쓰지 않고 돌려준다 — 부르는 쪽이 [`DlError::line`] 을 쓴다.
///
/// # Errors
///
/// 실패하면 `DlError` 를 돌려준다.
pub fn download_model<W: Write>(e: &CatalogEntry, base: PathBuf, out: &mut W) -> Result<(), DlError> {
    let o = DlOptions { cancel: None, user_agent: concat!("unim-voice/", env!("CARGO_PKG_VERSION")) };
    run_all(&Spec::all(e, base), &mut line_sink(out), &o)
}

#[cfg(test)]
const TEST_OPTS: DlOptions<'static> = DlOptions { cancel: None, user_agent: "unim-asr-test" };

#[cfg(test)]
mod tests {
    use std::io::{BufRead, BufReader};
    use std::net::TcpListener;

    use super::*;

    fn tmp(tag: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("unim-dl-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    fn body_bytes(n: usize) -> Vec<u8> {
        (0..n).map(|i| u8::try_from(i * 31 % 251).unwrap_or(u8::MAX)).collect()
    }

    fn sha(b: &[u8]) -> String {
        hex(&Sha256::digest(b))
    }

    /// 한 번에 한 연결씩 받는 시험용 HTTP 서버. `honor_range=false` 면 Range 를 무시하고 200 으로 다 보낸다.
    fn serve(body: Vec<u8>, honor_range: bool) -> String {
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = l.local_addr().unwrap();
        std::thread::spawn(move || {
            for stream in l.incoming() {
                let Ok(mut s) = stream else { break };
                let mut r = BufReader::new(s.try_clone().unwrap());
                let mut range = None;
                loop {
                    let mut line = String::new();
                    if r.read_line(&mut line).unwrap_or(0) == 0 || line.trim().is_empty() {
                        break;
                    }
                    if let Some(v) = line.to_ascii_lowercase().strip_prefix("range: bytes=") {
                        range = v.trim().trim_end_matches('-').parse::<usize>().ok();
                    }
                }
                let (head, data) = match range {
                    Some(from) if honor_range && from < body.len() => (
                        format!(
                            "HTTP/1.1 206 Partial Content\r\nContent-Range: bytes {from}-{}/{}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                            body.len() - 1,
                            body.len(),
                            body.len() - from
                        ),
                        &body[from..],
                    ),
                    Some(_) if honor_range => (
                        "HTTP/1.1 416 Range Not Satisfiable\r\nContent-Length: 0\r\nConnection: close\r\n\r\n".to_string(),
                        &body[..0],
                    ),
                    _ => (
                        format!("HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", body.len()),
                        &body[..],
                    ),
                };
                let _ = s.write_all(head.as_bytes());
                let _ = s.write_all(data);
            }
        });
        format!("http://{addr}/m.gguf")
    }

    fn spec(dir: &Path, url: String, body: &[u8]) -> Spec {
        Spec { id: "t".into(), url, dir: dir.to_path_buf(), file: "m.gguf".into(), size: body.len() as u64, sha256: sha(body), part_of: None }
    }

    /// 시험용 `.part` 경로(해시 앞 8자가 이름에 들어간다).
    fn tpart(d: &Path, body: &[u8]) -> PathBuf {
        part_path(&d.join("m.gguf"), &sha(body))
    }

    fn lines(out: &[u8]) -> Vec<String> {
        String::from_utf8_lossy(out).lines().map(String::from).collect()
    }

    #[test]
    fn fresh_download_verifies_and_renames() {
        let d = tmp("fresh");
        let body = body_bytes(3 * CHUNK + 777);
        let sp = spec(&d, serve(body.clone(), true), &body);
        let mut out = Vec::new();
        run_spec(&sp, &mut out).unwrap();
        assert_eq!(std::fs::read(d.join("m.gguf")).unwrap(), body);
        assert!(!tpart(&d, &body).exists());
        let l = lines(&out);
        assert_eq!(l[0], format!("start\tt\t{}\t0", body.len()));
        assert!(l.contains(&"verify".to_string()));
        assert_eq!(l.last().unwrap(), &format!("done\t{}", d.join("m.gguf").display()));
        // 이미 있으면 바로 done
        let mut out2 = Vec::new();
        run_spec(&sp, &mut out2).unwrap();
        assert_eq!(lines(&out2).len(), 1);
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn resumes_from_part_with_range() {
        let d = tmp("resume");
        let body = body_bytes(2 * CHUNK + 5);
        let sp = spec(&d, serve(body.clone(), true), &body);
        std::fs::write(tpart(&d, &body), &body[..CHUNK + 100]).unwrap();
        let mut out = Vec::new();
        run_spec(&sp, &mut out).unwrap();
        assert_eq!(std::fs::read(d.join("m.gguf")).unwrap(), body);
        assert_eq!(lines(&out)[0], format!("start\tt\t{}\t{}", body.len(), CHUNK + 100));
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn server_ignoring_range_restarts() {
        let d = tmp("norange");
        let body = body_bytes(CHUNK + 9);
        let sp = spec(&d, serve(body.clone(), false), &body);
        std::fs::write(tpart(&d, &body), &body[..1000]).unwrap();
        let mut out = Vec::new();
        run_spec(&sp, &mut out).unwrap();
        assert_eq!(std::fs::read(d.join("m.gguf")).unwrap(), body);
        assert_eq!(lines(&out)[0], format!("start\tt\t{}\t0", body.len()));
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn complete_part_is_verified_without_network() {
        let d = tmp("verifyonly");
        let body = body_bytes(5000);
        // 서버가 없는 주소 — 접속하면 실패한다.
        let sp = spec(&d, "http://127.0.0.1:1/x".into(), &body);
        std::fs::write(tpart(&d, &body), &body).unwrap();
        let mut out = Vec::new();
        run_spec(&sp, &mut out).unwrap();
        assert_eq!(std::fs::read(d.join("m.gguf")).unwrap(), body);
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn multi_file_model_reports_one_progress_stream() {
        let d = tmp("multi");
        let b1 = body_bytes(2 * CHUNK + 5);
        let b2 = body_bytes(1000);
        let grand = (b1.len() + b2.len()) as u64;
        let mut s1 = spec(&d, serve(b1.clone(), true), &b1);
        s1.file = "enc.onnx".into();
        s1.part_of = Some((0, grand, false));
        let mut s2 = spec(&d, serve(b2.clone(), true), &b2);
        s2.file = "tokens.txt".into();
        s2.part_of = Some((b1.len() as u64, grand, true));
        let mut out = Vec::new();
        run_all(&[s1, s2], &mut line_sink(&mut out), &TEST_OPTS).unwrap();
        assert_eq!(std::fs::read(d.join("enc.onnx")).unwrap(), b1);
        assert_eq!(std::fs::read(d.join("tokens.txt")).unwrap(), b2);
        let l = lines(&out);
        assert_eq!(l[0], format!("start\tt\t{grand}\t0"));
        assert_eq!(l.iter().filter(|x| x.starts_with("start")).count(), 1);
        assert_eq!(l.iter().filter(|x| x.starts_with("done")).count(), 1);
        assert!(l.contains(&format!("progress\t{grand}\t{grand}")));
        for p in l.iter().filter(|x| x.starts_with("progress")) {
            assert!(p.ends_with(&format!("\t{grand}")), "{p}");
        }
        assert_eq!(l.last().unwrap(), &format!("done\t{}", d.display()));
        let _ = std::fs::remove_dir_all(&d);
    }

    /// 둘째 파일만 있고 첫째가 없을 때: 진행이 뒤로 가지 않고, 다 있으면 `done` 한 줄뿐이다.
    #[test]
    fn multi_file_resume_is_monotonic_and_complete_is_done_only() {
        let d = tmp("multi-resume");
        let b1 = body_bytes(2 * CHUNK + 5);
        let b2 = body_bytes(3 * CHUNK);
        let grand = (b1.len() + b2.len()) as u64;
        let mk = |b: &Vec<u8>, f: &str| {
            let mut s = spec(&d, serve(b.clone(), true), b);
            s.file = f.into();
            s.part_of = Some((0, grand, false));
            s
        };
        let specs = [mk(&b1, "enc.onnx"), mk(&b2, "tokens.txt")];
        std::fs::write(d.join("tokens.txt"), &b2).unwrap();
        let mut out = Vec::new();
        run_all(&specs, &mut line_sink(&mut out), &TEST_OPTS).unwrap();
        let l = lines(&out);
        assert_eq!(l[0], format!("start\tt\t{grand}\t{}", b2.len()));
        let mut last = b2.len() as u64;
        for p in l.iter().filter(|x| x.starts_with("progress")) {
            let v: u64 = p.split('\t').nth(1).unwrap().parse().unwrap();
            assert!(v >= last, "진행이 뒤로 감: {l:?}");
            last = v;
        }
        assert_eq!(l.iter().filter(|x| *x == "verify").count(), 1, "{l:?}");
        assert_eq!(std::fs::read(d.join("enc.onnx")).unwrap(), b1);
        assert!(!d.join(".download.lock").exists(), "다 받으면 잠금 파일을 치운다");
        // 다 받은 뒤 다시 부르면 done 한 줄
        let mut out2 = Vec::new();
        run_all(&specs, &mut line_sink(&mut out2), &TEST_OPTS).unwrap();
        assert_eq!(lines(&out2), [format!("done\t{}", d.display())]);
        let _ = std::fs::remove_dir_all(&d);
    }

    /// 다른 프로세스가 같은 모델을 받는 중(잠금)이면 `start` 를 내기 전에 busy.
    #[test]
    fn multi_file_lock_is_held_for_whole_model() {
        let d = tmp("multi-lock");
        let b = body_bytes(100);
        let mut s = spec(&d, "http://127.0.0.1:1/x".into(), &b);
        s.part_of = Some((0, 100, true));
        let _held = open_locked(&d.join(".download.lock")).unwrap();
        let mut out = Vec::new();
        assert!(matches!(run_all(&[s], &mut line_sink(&mut out), &TEST_OPTS), Err(DlError::Busy)));
        assert_eq!(out, [] as [u8; 0]);
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn catalog_multi_file_specs_share_subdir() {
        let e = crate::catalog::entries().find(|e| !e.extra_files.is_empty()).unwrap();
        let v = Spec::all(e, PathBuf::from("/m"));
        assert_eq!(v.len(), e.extra_files.len() + 1);
        assert!(v.iter().all(|s| s.dir == PathBuf::from("/m").join(e.subdir.unwrap())));
        assert!(v.last().unwrap().part_of.unwrap().2);
        assert!(v.iter().all(|s| s.url.contains(e.commit) && s.url.ends_with(&s.file)));
    }

    #[test]
    fn checksum_mismatch_deletes_part() {
        let d = tmp("badsum");
        let body = body_bytes(4000);
        let mut sp = spec(&d, serve(body.clone(), true), &body);
        sp.sha256 = "0".repeat(64);
        let mut out = Vec::new();
        assert_eq!(run_spec(&sp, &mut out), Err(DlError::Checksum));
        assert!(!tpart(&d, &body).exists() && !d.join("m.gguf").exists());
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn http_error_status_is_reported() {
        let d = tmp("http404");
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = l.local_addr().unwrap();
        std::thread::spawn(move || {
            if let Ok((mut s, _)) = l.accept() {
                let mut buf = [0u8; 1024];
                let _ = s.read(&mut buf);
                let _ = s.write_all(b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n");
            }
        });
        let body = body_bytes(100);
        let sp = spec(&d, format!("http://{addr}/x"), &body);
        let mut out = Vec::new();
        assert_eq!(run_spec(&sp, &mut out), Err(DlError::Http(404)));
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn root_store_falls_back_to_webpki_when_native_empty() {
        assert!(!root_store(Vec::new()).is_empty());
        // 못 읽는 인증서만 있어도(유효 0개) 되돌아간다
        let junk = rustls::pki_types::CertificateDer::from(vec![1u8, 2, 3]);
        assert!(!root_store(vec![junk]).is_empty());
    }

    #[test]
    fn stale_part_with_other_hash_or_legacy_name_is_not_resumed() {
        let d = tmp("stale");
        let body = body_bytes(CHUNK + 9);
        let sp = spec(&d, serve(body.clone(), true), &body);
        std::fs::write(d.join("m.gguf.deadbeef.part"), &body[..1000]).unwrap();
        std::fs::write(d.join("m.gguf.part"), &body[..1000]).unwrap();
        let mut out = Vec::new();
        run_spec(&sp, &mut out).unwrap();
        assert_eq!(lines(&out)[0], format!("start\tt\t{}\t0", body.len()));
        assert!(!d.join("m.gguf.part").exists(), "옛 이름 조각은 치운다");
        let _ = std::fs::remove_dir_all(&d);
    }

    #[cfg(unix)]
    #[test]
    fn second_download_of_same_file_is_busy() {
        let d = tmp("busy");
        let body = body_bytes(100);
        let sp = spec(&d, "http://127.0.0.1:1/x".into(), &body);
        let _held = open_locked(&tpart(&d, &body)).unwrap();
        let mut out = Vec::new();
        assert_eq!(run_spec(&sp, &mut out), Err(DlError::Busy));
        assert_eq!(DlError::Busy.line(), "error\tbusy");
        let _ = std::fs::remove_dir_all(&d);
    }

    /// 표준 출력이 닫히면(설정 창이 닫힘) 패닉·중단 없이 취소로 끝나고 `.part` 는 남는다.
    struct Broken;
    impl Write for Broken {
        fn write(&mut self, _: &[u8]) -> io::Result<usize> {
            Err(io::ErrorKind::BrokenPipe.into())
        }
        fn flush(&mut self) -> io::Result<()> {
            Err(io::ErrorKind::BrokenPipe.into())
        }
    }

    #[test]
    fn broken_stdout_cancels_and_keeps_part() {
        let d = tmp("broken");
        let body = body_bytes(2 * CHUNK);
        let sp = spec(&d, serve(body.clone(), true), &body);
        assert_eq!(run_spec(&sp, &mut Broken), Err(DlError::Cancelled));
        assert!(!d.join("m.gguf").exists());
        assert_eq!(DlError::Cancelled.exit_code(), 3);
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn resume_plan_and_status_actions() {
        assert_eq!(plan_resume(0, 10), ResumePlan::Fresh);
        assert_eq!(plan_resume(4, 10), ResumePlan::Range(4));
        assert_eq!(plan_resume(10, 10), ResumePlan::VerifyOnly);
        assert_eq!(plan_resume(11, 10), ResumePlan::Restart);
        assert_eq!(on_status(206, 4, 10), Action::Append);
        assert_eq!(on_status(200, 4, 10), Action::TruncateAndWrite);
        assert_eq!(on_status(416, 10, 10), Action::VerifyOnly);
        assert_eq!(on_status(416, 4, 10), Action::TruncateAndRetry);
        assert_eq!(on_status(503, 0, 10), Action::Fail(503));
        assert_eq!(need_bytes(1000, 400), 600 + SPACE_MARGIN);
        assert_eq!(need_bytes(1000, 2000), SPACE_MARGIN);
        assert_eq!(content_range_start("bytes 123-999/1000"), Some(123));
        assert_eq!(content_range_start("items 1-2"), None);
    }

    #[test]
    fn throttle_limits_progress_lines() {
        let mut t = Throttle { last: None };
        let t0 = Instant::now();
        assert!(t.due(t0));
        assert!(!t.due(t0 + Duration::from_millis(100)));
        assert!(t.due(t0 + Duration::from_millis(300)));
    }

    #[test]
    fn hash_of_prefix_plus_rest_equals_hash_of_whole() {
        let body = body_bytes(3_000_000);
        let mut h = Sha256::new();
        hash_prefix(&mut &body[..], 1_234_567, &mut h).unwrap();
        h.update(&body[1_234_567..]);
        assert_eq!(hex(&h.finalize()), sha(&body));
    }

    #[test]
    fn error_lines_follow_protocol() {
        assert_eq!(DlError::NoSpace { need: 5, avail: 2 }.line(), "error\tno-space\t5\t2");
        assert_eq!(DlError::Http(503).line(), "error\thttp\t503");
        assert_eq!(DlError::Network("a\tb\nc".into()).line(), "error\tnetwork\ta b c");
        assert_eq!(DlError::UnknownModel.exit_code(), 2);
        assert_eq!(DlError::Checksum.exit_code(), 1);
    }

    #[test]
    fn unknown_and_old_ids_are_not_downloadable() {
        use crate::catalog::catalog_entry;
        use crate::VoiceModel;
        // qwen3-asr-0.6b 는 0.5.0 전에 빠졌다가 2026-12-19 기본판으로 다시 들어왔다.
        for id in ["auto", "nope", "whisper-turbo", "zipformer-korean-2024-06-24", "dolphin-small-2025-04-02"] {
            assert!(VoiceModel::parse(id).as_ref().and_then(catalog_entry).is_none(), "{id}");
        }
    }

    /// 머리를 받고 아무것도 보내지 않는 서버(끊긴 회선 흉내). `send_head=false` 면 머리도 안 보낸다.
    fn serve_stalled(len: usize, send_head: bool) -> String {
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = l.local_addr().unwrap();
        std::thread::spawn(move || {
            for stream in l.incoming() {
                let Ok(mut s) = stream else { break };
                if send_head {
                    let _ = write!(s, "HTTP/1.1 200 OK\r\nContent-Length: {len}\r\nConnection: close\r\n\r\n");
                }
                std::thread::spawn(move || {
                    std::thread::sleep(Duration::from_secs(30));
                    drop(s);
                });
            }
        });
        format!("http://{addr}/m.gguf")
    }

    fn opts(c: &AtomicBool) -> DlOptions<'_> {
        DlOptions { cancel: Some(c), user_agent: "unim-asr-test" }
    }

    #[test]
    fn events_and_returned_path() {
        let d = tmp("events");
        let body = body_bytes(CHUNK + 5);
        let sp = spec(&d, serve(body.clone(), true), &body);
        let mut evs = Vec::new();
        let c = AtomicBool::new(false);
        run_spec_with(&sp, &mut |e| {
            evs.push(e);
            Ok(())
        }, &opts(&c))
        .unwrap();
        assert_eq!(evs[0], DlEvent::Start { id: "t".into(), total: body.len() as u64, resume_from: 0 });
        assert!(evs.contains(&DlEvent::Verify));
        assert_eq!(evs.last(), Some(&DlEvent::Done(d.join("m.gguf"))));
        // download_specs(작업 스레드)도 같은 이벤트와 경로를 낸다 — 이미 받았으니 Done 하나.
        let mut evs2 = Vec::new();
        let got = download_specs(vec![sp.clone()], &opts(&c), &mut |e| evs2.push(e)).unwrap();
        assert_eq!(got, d.join("m.gguf"));
        assert_eq!(evs2, vec![DlEvent::Done(d.join("m.gguf"))]);
        let _ = std::fs::remove_file(d.join("m.gguf"));
        let mut evs3 = Vec::new();
        let got = download_specs(vec![sp], &opts(&c), &mut |e| evs3.push(e)).unwrap();
        assert_eq!(got, d.join("m.gguf"));
        // 진행 이벤트 수는 250 ms 속도 제한 때문에 실행마다 다를 수 있다 — 나머지와 마지막 진행만 견준다.
        let skel = |v: &[DlEvent]| v.iter().filter(|e| !matches!(e, DlEvent::Progress { .. })).cloned().collect::<Vec<_>>();
        let last_progress = |v: &[DlEvent]| v.iter().rev().find(|e| matches!(e, DlEvent::Progress { .. })).cloned();
        assert_eq!(skel(&evs3), skel(&evs));
        assert_eq!(last_progress(&evs3), last_progress(&evs));
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn cancel_mid_download_keeps_part() {
        let d = tmp("cancel");
        let body = body_bytes(4 * CHUNK);
        let sp = spec(&d, serve(body.clone(), true), &body);
        let c = AtomicBool::new(false);
        let r = run_spec_with(&sp, &mut |e| {
            if matches!(e, DlEvent::Progress { .. }) {
                c.store(true, Ordering::SeqCst);
            }
            Ok(())
        }, &opts(&c));
        assert_eq!(r, Err(DlError::Cancelled));
        assert!(tpart(&d, &body).exists());
        assert!(!d.join("m.gguf").exists());
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn cancel_is_seen_while_body_stalls() {
        let d = tmp("stall-body");
        let body = body_bytes(1000);
        let sp = spec(&d, serve_stalled(body.len(), true), &body);
        let c = std::sync::Arc::new(AtomicBool::new(false));
        let c2 = c.clone();
        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(300));
            c2.store(true, Ordering::SeqCst);
        });
        let t0 = Instant::now();
        let r = download_specs(vec![sp], &opts(&c), &mut |_| {});
        assert_eq!(r, Err(DlError::Cancelled));
        assert!(t0.elapsed() < Duration::from_secs(5), "{:?}", t0.elapsed());
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn cancel_is_seen_while_waiting_for_headers() {
        let d = tmp("stall-head");
        let body = body_bytes(1000);
        let sp = spec(&d, serve_stalled(body.len(), false), &body);
        let c = std::sync::Arc::new(AtomicBool::new(false));
        let c2 = c.clone();
        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(300));
            c2.store(true, Ordering::SeqCst);
        });
        let t0 = Instant::now();
        let r = download_specs(vec![sp], &opts(&c), &mut |_| {});
        assert_eq!(r, Err(DlError::Cancelled));
        assert!(t0.elapsed() < Duration::from_secs(5), "{:?}", t0.elapsed());
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn event_lines_match_protocol() {
        assert_eq!(DlEvent::Start { id: "m".into(), total: 9, resume_from: 3 }.line(), "start\tm\t9\t3");
        assert_eq!(DlEvent::Progress { got: 4, total: 9 }.line(), "progress\t4\t9");
        assert_eq!(DlEvent::Verify.line(), "verify");
        assert_eq!(DlEvent::Done(PathBuf::from("/a/b")).line(), "done\t/a/b");
    }
}
