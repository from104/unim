//! 모델 내려받기 — `unim-voice --download-model <id>`.
//!
//! 동의는 호출한 쪽(설정 앱·`unim-cli voice model download`)이 받는다. 여기서는 받기만 한다.
//! 진행은 표준 출력의 탭 구분 줄 하나가 이벤트 하나다(UI 는 이름만 번역한다):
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
//! `.part` 에 배타 잠금을 건다(unix flock · Windows share_mode(0)). 표준 출력이 닫혔을 때 `println!` 은
//! `panic = "abort"` 라 코어 덤프가 나므로, 모든 줄을 `writeln!` 로 쓰고 실패하면 취소로 본다.

use std::fs::{File, OpenOptions};
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::time::{Duration, Instant};

use sha2::{Digest, Sha256};
use unim::config::VoiceModel;
use unim::voice_models::{catalog_entry, download_url, legacy_part_path, part_path, user_dir, CatalogEntry};

/// 진행 줄 최소 간격.
const PROGRESS_EVERY: Duration = Duration::from_millis(250);
/// 한 번에 읽는 크기.
const CHUNK: usize = 256 * 1024;
/// 남은 공간 여유.
const SPACE_MARGIN: u64 = 64 * 1024 * 1024;
/// 연결 제한 · 데이터가 이만큼 안 오면 멈춘 것으로 본다(전체 시간 제한은 없다).
const CONNECT_TIMEOUT: Duration = Duration::from_secs(15);
const STALL_TIMEOUT: Duration = Duration::from_secs(60);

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
    /// 표준 출력이 닫혔다 — 부모(설정 창)가 사라졌다. `.part` 는 남긴다.
    Cancelled,
}

impl DlError {
    /// 프로토콜 `error` 줄.
    fn line(&self) -> String {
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

    fn exit_code(&self) -> u8 {
        match self {
            Self::UnknownModel => 2,
            Self::Cancelled => 3,
            _ => 1,
        }
    }
}

fn io_err(e: io::Error) -> DlError {
    if is_disk_full(&e) {
        DlError::NoSpace { need: 0, avail: 0 }
    } else {
        DlError::Io(e.to_string())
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

/// 표준 출력 줄 쓰기 — 실패하면 취소.
struct Emitter<'a, W: Write> {
    out: &'a mut W,
    throttle: Throttle,
}

impl<W: Write> Emitter<'_, W> {
    fn line(&mut self, s: &str) -> Result<(), DlError> {
        writeln!(self.out, "{s}").and_then(|_| self.out.flush()).map_err(|_| DlError::Cancelled)
    }

    fn progress(&mut self, done: u64, total: u64, force: bool) -> Result<(), DlError> {
        if force || self.throttle.due(Instant::now()) {
            self.line(&format!("progress\t{done}\t{total}"))?;
        }
        Ok(())
    }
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
            io_err(e)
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
        let want = left.min(buf.len() as u64) as usize;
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
fn pump<R: Read, W: Write, O: Write>(
    src: &mut R,
    dst: &mut W,
    hasher: &mut Sha256,
    mut done: u64,
    total: u64,
    em: &mut Emitter<'_, O>,
) -> Result<u64, DlError> {
    let mut buf = vec![0u8; CHUNK];
    while done < total {
        let want = (total - done).min(CHUNK as u64) as usize;
        let n = match src.read(&mut buf[..want]) {
            Ok(0) => break,
            Ok(n) => n,
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            Err(e) => return Err(DlError::Network(e.to_string())),
        };
        hasher.update(&buf[..n]);
        if let Err(e) = dst.write_all(&buf[..n]) {
            return Err(if is_disk_full(&e) { DlError::NoSpace { need: total - done, avail: 0 } } else { io_err(e) });
        }
        done += n as u64;
        em.progress(done, total, false)?;
    }
    Ok(done)
}

/// 받을 것 한 건.
struct Spec {
    id: String,
    url: String,
    dir: PathBuf,
    file: String,
    size: u64,
    sha256: String,
}

impl Spec {
    fn of(e: &CatalogEntry, dir: PathBuf) -> Self {
        Self {
            id: e.id.as_str().to_string(),
            url: download_url(e),
            dir,
            file: e.file.to_string(),
            size: e.size,
            sha256: e.sha256.to_string(),
        }
    }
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

fn agent() -> ureq::Agent {
    ureq::AgentBuilder::new()
        .tls_config(tls_config())
        .timeout_connect(CONNECT_TIMEOUT)
        .timeout_read(STALL_TIMEOUT)
        .redirects(10)
        .try_proxy_from_env(true)
        .user_agent(concat!("unim-voice/", env!("CARGO_PKG_VERSION")))
        .build()
}

fn run_spec<W: Write>(spec: &Spec, out: &mut W) -> Result<(), DlError> {
    let mut em = Emitter { out, throttle: Throttle { last: None } };
    std::fs::create_dir_all(&spec.dir).map_err(io_err)?;
    let final_path = spec.dir.join(&spec.file);
    // 이미 받았다 — 크기만 믿는다(다시 해시하면 2초쯤 걸린다). 완성본은 이름 바꾸기로만 생기고 그 전에 sha256 을
    // 확인하므로 크기가 맞는 파일은 우리가 받은 것으로 본다. 카탈로그 핀(커밋·해시)이 바뀌면 크기도 함께 바뀐다.
    if std::fs::metadata(&final_path).map(|m| m.is_file() && m.len() == spec.size).unwrap_or(false) {
        return em.line(&format!("done\t{}", final_path.display()));
    }
    // 해시를 넣은 이름 — 핀이 바뀌면 옛 조각을 이어받지 않는다.
    let part = part_path(&final_path, &spec.sha256);
    // 해시 없는 옛 이름의 조각은 쓸모없다. 지워 둔다(누가 받는 중이면 Windows 는 실패하고 unix 는 이름만 사라진다 — 무해).
    let _ = std::fs::remove_file(legacy_part_path(&final_path));
    let mut file = open_locked(&part)?;
    let mut part_len = file.metadata().map_err(io_err)?.len();

    if let Some(avail) = free_space(&spec.dir) {
        let need = need_bytes(spec.size, part_len);
        if avail < need {
            return Err(DlError::NoSpace { need, avail });
        }
    }

    let agent = agent();
    let mut hasher: Sha256;
    let mut verify_only = false;
    let mut attempt = 0;
    // 받을 때 응답 본문
    let mut body: Option<Box<dyn Read + Send + Sync>> = None;
    loop {
        if plan_resume(part_len, spec.size) == ResumePlan::Restart {
            file.set_len(0).map_err(io_err)?;
            part_len = 0;
        }
        hasher = Sha256::new();
        if part_len > 0 {
            file.seek(SeekFrom::Start(0)).map_err(io_err)?;
            hash_prefix(&mut file, part_len, &mut hasher).map_err(io_err)?;
        }
        if plan_resume(part_len, spec.size) == ResumePlan::VerifyOnly {
            verify_only = true;
            break;
        }
        let mut req = agent.get(&spec.url);
        if part_len > 0 {
            req = req.set("Range", &format!("bytes={part_len}-"));
        }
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
                    file.set_len(0).map_err(io_err)?;
                    part_len = 0;
                    attempt += 1;
                    if attempt > 1 {
                        return Err(DlError::Network("서버가 이어받기 위치를 잘못 보냄".into()));
                    }
                    continue;
                }
                body = Some(Box::new(r.into_reader()));
            }
            Action::TruncateAndWrite => {
                file.set_len(0).map_err(io_err)?;
                part_len = 0;
                hasher = Sha256::new();
                body = Some(Box::new(resp.expect("응답이 있다").into_reader()));
            }
            Action::VerifyOnly => verify_only = true,
            Action::TruncateAndRetry => {
                attempt += 1;
                if attempt > 1 {
                    return Err(DlError::Http(status));
                }
                file.set_len(0).map_err(io_err)?;
                part_len = 0;
                continue;
            }
            Action::Fail(s) => return Err(DlError::Http(s)),
        }
        break;
    }

    em.line(&format!("start\t{}\t{}\t{}", spec.id, spec.size, part_len))?;
    if let Some(mut r) = body {
        file.seek(SeekFrom::Start(part_len)).map_err(io_err)?;
        let got = pump(&mut r, &mut file, &mut hasher, part_len, spec.size, &mut em)?;
        if got < spec.size {
            return Err(DlError::Network("연결이 중간에 끊김".into()));
        }
        em.progress(got, spec.size, true)?;
    } else if verify_only {
        em.progress(spec.size, spec.size, true)?;
    }
    em.line("verify")?;
    let digest = hex(&hasher.finalize());
    if !digest.eq_ignore_ascii_case(&spec.sha256) {
        // unix 는 잠금을 쥔 채 지운다(그 사이 다른 프로세스가 끼어들지 못하게). Windows 는 열린 파일을 못 지운다.
        #[cfg(windows)]
        drop(file);
        let _ = std::fs::remove_file(&part);
        return Err(DlError::Checksum);
    }
    file.sync_all().map_err(io_err)?;
    // Windows 는 닫아야 이름을 바꾼다. unix 는 잠금을 쥔 채 바꾸고 나서 놓는다.
    #[cfg(windows)]
    drop(file);
    std::fs::rename(&part, &final_path).map_err(io_err)?;
    em.line(&format!("done\t{}", final_path.display()))
}

/// `--download-model <id>` 진입점. 종료 코드는 모듈 머리말 참고.
pub fn run_cli(id: &str) -> ExitCode {
    let stdout = io::stdout();
    let mut out = stdout.lock();
    let result = match VoiceModel::parse(id).and_then(catalog_entry) {
        None => Err(DlError::UnknownModel),
        Some(e) => match user_dir() {
            Some(d) => run_spec(&Spec::of(e, d), &mut out),
            None => Err(DlError::Io("사용자 데이터 폴더를 알 수 없음".into())),
        },
    };
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            let line = e.line();
            if !line.is_empty() {
                let _ = writeln!(out, "{line}").and_then(|_| out.flush());
            }
            ExitCode::from(e.exit_code())
        }
    }
}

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
        (0..n).map(|i| (i * 31 % 251) as u8).collect()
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
        Spec { id: "t".into(), url, dir: dir.to_path_buf(), file: "m.gguf".into(), size: body.len() as u64, sha256: sha(body) }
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
    fn unknown_and_dys_ids_are_not_downloadable() {
        for id in ["auto", "nope", "whisper-turbo-ko-dys", "qwen3-asr-0.6b-ko-dys"] {
            assert!(VoiceModel::parse(id).and_then(catalog_entry).is_none(), "{id}");
        }
    }
}
