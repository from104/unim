//! 서비스 쪽: 엔진 프로그램을 띄우고, 멈추면 끊고, 죽으면 다시 띄운다.

use std::io::{self, BufRead, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, channel, sync_channel};
use std::time::{Duration, Instant};

use unim_voice_api::{
    AsrError, DevicePref, Engine, LoadRequest, ModelCaps, RecognizeOptions, Recognized, RunPrefs,
    SAMPLE_RATE, SegmentError, SpeechEngine, Timestamps, Word,
};

use crate::wire::{self, Frame, PROTOCOL, Reply, Request, Span};

/// 기다리는 시간의 상한. 넘으면 엔진을 끊는다.
#[derive(Debug, Clone, Copy)]
pub struct Limits {
    pub start: Duration,
    pub load: Duration,
    /// 인식: 이 시간 + 소리 길이 × [`Limits::per_audio`]
    pub recognize: Duration,
    pub per_audio: u32,
    /// 멈추라고 한 뒤 스스로 멈추기를 기다리는 시간
    pub cancel: Duration,
}

impl Limits {
    pub const DEFAULT: Limits = Limits {
        start: Duration::from_secs(10),
        load: Duration::from_secs(120),
        recognize: Duration::from_secs(30),
        per_audio: 10,
        cancel: Duration::from_secs(1),
    };
}

/// 이만큼 잇달아 죽으면 더 띄우지 않는다. 모델을 다시 올리면(설정·재시작) 처음부터 센다.
const MAX_CRASHES: u32 = 3;
/// 받아쓴 글의 상한(글자).
const MAX_TEXT: usize = 20_000;
/// 엔진 하나가 로그에 남길 수 있는 양(바이트). 넘으면 읽어서 버린다.
const MAX_LOG: usize = 64 << 10;

/// 별도 프로그램으로 도는 엔진. 등록 목록에 붙박이 엔진과 나란히 넣는다.
pub struct ProcessEngine {
    pub id: &'static str,
    /// 실행 파일 이름(확장자 없이). 지금 실행 파일과 같은 폴더에서만 찾는다 — `PATH` 는 보지 않는다.
    pub program: &'static str,
    /// 카탈로그 밖 파일 가운데 맡을 확장자(소문자, 점 포함)
    pub extensions: &'static [&'static str],
    /// `Some` 이면 파일·네트워크 권한 없이 띄운다(엔진은 [`crate::lock_down`] 을 부른다). 엔진이 파일을 열 수
    /// 없으므로 모델 파일과, 여기 적은 같은 폴더의 곁 파일들을 서비스가 읽어 보낸다.
    pub sealed: Option<&'static [&'static str]>,
    pub limits: Limits,
}

impl ProcessEngine {
    /// 엔진 프로그램의 자리. 없으면 이 엔진은 설치되지 않은 것이다.
    #[must_use]
    pub fn program_path(&self) -> Option<PathBuf> {
        let dir = std::env::current_exe().ok()?.parent()?.to_path_buf();
        let p = dir.join(format!("{}{}", self.program, std::env::consts::EXE_SUFFIX));
        p.is_file().then_some(p)
    }

    /// 실행 파일을 직접 정해 모델을 올린다.
    ///
    /// # Errors
    /// 띄우지 못했거나, 규약이 다르거나, 모델을 올리지 못했을 때.
    pub fn load_from(
        &self,
        program: &Path,
        req: &LoadRequest,
    ) -> Result<Box<dyn SpeechEngine>, String> {
        let path = std::path::absolute(req.path).map_err(|e| e.to_string())?;
        let files = self.sealed.map_or_else(Vec::new, |beside| {
            std::iter::once(path.clone())
                .chain(beside.iter().map(|n| path.with_file_name(n)))
                .collect()
        });
        let spec = Spec {
            id: self.id,
            program: program.to_path_buf(),
            limits: self.limits,
            load: Request::Load {
                path: path
                    .to_str()
                    .ok_or("모델 경로에 UTF-8 이 아닌 글자가 있다")?
                    .to_string(),
                kind: req.kind.map(str::to_string),
                language: req.language.to_string(),
                device: match req.device {
                    DevicePref::Auto => "auto",
                    DevicePref::Gpu => "gpu",
                    DevicePref::Cpu => "cpu",
                }
                .to_string(),
                files: files.len(),
            },
            files,
        };
        let (conn, backend, caps) = spec.start()?;
        Ok(Box::new(ProcessSpeech {
            spec,
            conn: Some(conn),
            backend,
            caps,
            prefs: None,
            next_id: 1,
            crashes: 0,
        }))
    }
}

impl Engine for ProcessEngine {
    fn id(&self) -> &'static str {
        self.id
    }
    fn claims(&self, path: &Path, _kind: Option<&str>) -> bool {
        let name = path
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or_default()
            .to_ascii_lowercase();
        self.extensions.iter().any(|x| name.ends_with(x))
    }
    fn available(&self) -> bool {
        self.program_path().is_some()
    }
    fn load(&self, req: &LoadRequest) -> Result<Box<dyn SpeechEngine>, String> {
        let p = self
            .program_path()
            .ok_or_else(|| format!("엔진 프로그램이 설치되어 있지 않다: {}", self.program))?;
        self.load_from(&p, req)
    }
}

/// 다시 띄우는 데 필요한 것.
struct Spec {
    id: &'static str,
    program: PathBuf,
    limits: Limits,
    load: Request,
    /// 엔진 대신 읽어 보낼 파일. 비었으면 엔진이 직접 읽는다.
    files: Vec<PathBuf>,
}

/// 엔진 프로그램에 물려줄 환경 변수. 나머지는 지운다 — 엔진 동작을 바꾸는 변수나 다른 앱의 토큰이 새지 않게.
const KEEP_ENV: [&str; 12] = [
    "SystemRoot",
    "SystemDrive",
    "windir",
    "TEMP",
    "TMP",
    "TMPDIR",
    "HOME",
    "USERPROFILE",
    "LOCALAPPDATA",
    "LANG",
    "LC_ALL",
    "XDG_CACHE_HOME",
];

/// 작업 폴더. 설치 폴더(제거를 막는다)도 사용자가 쓸 수 있는 폴더(DLL 끼워 넣기)도 아닌 곳.
fn neutral_dir() -> PathBuf {
    std::env::var_os("SystemRoot")
        .filter(|_| cfg!(windows))
        .map_or_else(|| PathBuf::from("/"), PathBuf::from)
}

impl Spec {
    fn spawn(&self) -> io::Result<Conn> {
        let env = KEEP_ENV
            .iter()
            .filter_map(|k| Some((*k, std::env::var_os(k)?)));
        #[cfg(windows)]
        if !self.files.is_empty() {
            let env: Vec<_> = env.collect();
            let (p, stdin, stdout, stderr) =
                crate::contain::spawn(&self.program, &env, &neutral_dir())?;
            return Ok(Conn::new(
                self.id,
                Proc::Contained(p),
                stdin,
                stdout,
                stderr,
            ));
        }
        let mut c = Command::new(&self.program);
        c.env_clear()
            .envs(env)
            .current_dir(neutral_dir())
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            c.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
        }
        let mut child = c.spawn()?;
        let (Some(stdin), Some(stdout), Some(stderr)) =
            (child.stdin.take(), child.stdout.take(), child.stderr.take())
        else {
            return Err(io::ErrorKind::BrokenPipe.into());
        };
        Ok(Conn::new(self.id, Proc::Std(child), stdin, stdout, stderr))
    }

    fn start(&self) -> Result<(Conn, String, ModelCaps), String> {
        let mut conn = self
            .spawn()
            .map_err(|e| format!("엔진 프로그램을 띄우지 못함: {e}"))?;
        match conn.wait(self.limits.start).map_err(|e| e.to_string())? {
            Reply::Hello {
                protocol: PROTOCOL,
                engine,
            } if engine == self.id => {}
            Reply::Hello { protocol, engine } => {
                return Err(format!(
                    "맞지 않는 엔진 프로그램: {} 규약 {protocol} (필요: {} 규약 {PROTOCOL})",
                    clean(&engine, 50),
                    self.id
                ));
            }
            _ => return Err("엔진 프로그램이 인사 대신 다른 답을 보냈다".into()),
        }
        for f in &self.files {
            let read = || {
                // 이름 있는 파이프 따위를 열면 멈춘다. 재는 사이에 커져도 상한까지만 읽는다.
                if !std::fs::metadata(f)?.is_file() {
                    return Err(io::ErrorKind::InvalidInput.into());
                }
                let mut b = Vec::new();
                std::fs::File::open(f)?
                    .take(wire::MAX_FILE as u64 + 1)
                    .read_to_end(&mut b)?;
                wire::file(&b)
            };
            conn.send_bytes(read().map_err(|e: io::Error| format!("{}: {e}", f.display()))?);
        }
        conn.send(&self.load)?;
        match conn.wait(self.limits.load).map_err(|e| e.to_string())? {
            Reply::Loaded {
                backend,
                itn,
                lang_detect,
                languages,
                keywords,
            } => Ok((
                conn,
                clean(&backend, 200),
                ModelCaps {
                    itn,
                    lang_detect,
                    languages: languages.iter().take(500).map(|l| clean(l, 50)).collect(),
                    keywords,
                },
            )),
            Reply::LoadFailed { message } => Err(clean(&message, 500)),
            _ => Err("엔진 프로그램의 답이 어긋났다".into()),
        }
    }
}

enum Proc {
    Std(Child),
    #[cfg(windows)]
    Contained(crate::contain::Contained),
}

impl Proc {
    fn exited(&mut self) -> bool {
        match self {
            Proc::Std(c) => matches!(c.try_wait(), Ok(Some(_))),
            #[cfg(windows)]
            Proc::Contained(c) => c.exited(),
        }
    }
    /// 끊고 끝날 때까지 기다린다. `wait` 까지 해야 좀비가 남지 않는다.
    fn kill(&mut self) {
        match self {
            Proc::Std(c) => {
                let _ = c.kill();
                let _ = c.wait();
            }
            #[cfg(windows)]
            Proc::Contained(c) => c.kill(),
        }
    }
}

/// 떠 있는 엔진 프로그램 하나. 버리면 끝낸다.
struct Conn {
    child: Proc,
    /// 쓰기 스레드로 보내는 길. 버리면 엔진의 표준 입력이 닫힌다.
    tx: Option<Sender<Vec<u8>>>,
    rx: Receiver<Reply>,
}

#[derive(Debug, PartialEq, Eq)]
enum WaitError {
    Dead,
    Timeout,
}

impl std::fmt::Display for WaitError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            WaitError::Dead => "엔진 프로그램이 끝났다",
            WaitError::Timeout => "엔진 프로그램이 답하지 않는다",
        })
    }
}

/// 엔진의 표준 오류를 서비스의 로그로 옮긴다. 엔진이 로그 파일을 직접 쥐지 않으므로 디스크를 채우거나
/// 로그 줄을 꾸며 넣지 못한다. 상한을 넘어도 계속 읽는다 — 파이프가 차면 엔진이 멈춘다.
fn relay_log(id: &'static str, stderr: impl Read + Send + 'static) {
    std::thread::spawn(move || {
        let mut r = io::BufReader::new(stderr);
        let mut left = MAX_LOG;
        let mut line = Vec::new();
        while matches!(r.by_ref().take(1000).read_until(b'\n', &mut line), Ok(n) if n > 0) {
            if left > 0 {
                let s = clean(String::from_utf8_lossy(&line).trim_end(), 1000);
                let s = format!("[{id}] {s}\n");
                left = left.saturating_sub(s.len());
                let _ = io::stderr().write_all(s.as_bytes());
            }
            line.clear();
        }
    });
}

impl Conn {
    fn new(
        id: &'static str,
        child: Proc,
        mut stdin: impl Write + Send + 'static,
        mut stdout: impl Read + Send + 'static,
        stderr: impl Read + Send + 'static,
    ) -> Self {
        relay_log(id, stderr);
        // 쓰기를 따로 돌린다: 엔진이 읽지 않으면 파이프가 차서 멈추는데, 그때도 시간 제한이 듣게.
        let (tx, out) = channel::<Vec<u8>>();
        std::thread::spawn(move || {
            while let Ok(b) = out.recv() {
                if wire::write(&mut stdin, &b).is_err() {
                    break;
                }
            }
        });
        // 엔진이 답을 쏟아 내도 서비스 메모리에 쌓이지 않게 몇 개만 받아 둔다.
        let (reply, rx) = sync_channel(4);
        std::thread::spawn(move || {
            while let Ok(Some(Frame::Json(j))) = wire::read(&mut stdout, &[wire::JSON]) {
                let Ok(r) = serde_json::from_slice(&j) else {
                    break;
                };
                if reply.send(r).is_err() {
                    break;
                }
            }
        });
        Self {
            child,
            tx: Some(tx),
            rx,
        }
    }

    fn send_bytes(&self, b: Vec<u8>) {
        if let Some(tx) = &self.tx {
            let _ = tx.send(b); // 끊겼으면 기다리는 쪽이 안다
        }
    }

    fn send(&self, r: &Request) -> Result<(), String> {
        self.send_bytes(wire::json(r).map_err(|e| e.to_string())?);
        Ok(())
    }

    fn wait(&mut self, t: Duration) -> Result<Reply, WaitError> {
        self.rx.recv_timeout(t).map_err(|e| match e {
            RecvTimeoutError::Timeout => WaitError::Timeout,
            RecvTimeoutError::Disconnected => WaitError::Dead,
        })
    }
}

impl Drop for Conn {
    fn drop(&mut self) {
        // 입력을 닫으면 엔진이 스스로 끝난다. 끝나지 않으면 끊는다.
        self.tx = None;
        let end = Instant::now() + Duration::from_millis(500);
        while Instant::now() < end {
            if self.child.exited() {
                return;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        self.child.kill();
    }
}

struct ProcessSpeech {
    spec: Spec,
    conn: Option<Conn>,
    backend: String,
    caps: ModelCaps,
    prefs: Option<RunPrefs>,
    next_id: u64,
    crashes: u32,
}

/// 사용자의 글 칸에 들어갈 글이다. 엔진이 망가져도 제어 문자(Enter·Esc·방향 뒤집기 등)는 넘기지 않는다.
fn clean(s: &str, max: usize) -> String {
    s.chars()
        .map(|c| if matches!(c, '\n' | '\r' | '\t') { ' ' } else { c })
        .filter(|c| {
            !c.is_control()
                && !matches!(c, '\u{61c}' | '\u{200b}'..='\u{200f}' | '\u{2028}'..='\u{202e}' | '\u{2066}'..='\u{2069}' | '\u{feff}')
        })
        .take(max)
        .collect()
}

fn words(v: Vec<Span>) -> Vec<Word> {
    v.into_iter()
        .map(|s| Word {
            text: clean(&s.text, MAX_TEXT),
            t0_ms: s.t0,
            t1_ms: s.t1,
        })
        .collect()
}

impl ProcessSpeech {
    fn send_prefs(conn: &mut Conn, limits: &Limits, p: &RunPrefs) -> Option<Vec<String>> {
        conn.send(&Request::Prefs {
            language: p.language.clone(),
            itn: p.itn,
            keywords: p.keywords.clone(),
        })
        .ok()?;
        match conn.wait(limits.start) {
            Ok(Reply::Prefs { ignored }) => Some(ignored.iter().map(|s| clean(s, 200)).collect()),
            _ => None,
        }
    }

    /// 떠 있는 엔진. 죽었으면 다시 띄우고 모델과 옵션을 되살린다.
    fn conn(&mut self) -> Result<&mut Conn, AsrError> {
        if self.conn.is_none() {
            if self.crashes >= MAX_CRASHES {
                return Err(AsrError::Fatal(format!(
                    "{} 엔진이 잇달아 {MAX_CRASHES}번 죽었다",
                    self.spec.id
                )));
            }
            match self.spec.start() {
                Ok((mut c, backend, caps)) => {
                    if let Some(p) = &self.prefs
                        && Self::send_prefs(&mut c, &self.spec.limits, p).is_none()
                    {
                        c.child.kill();
                        return Err(self.lost("다시 띄운 엔진이 옵션을 받지 않는다"));
                    }
                    (self.conn, self.backend, self.caps) = (Some(c), backend, caps);
                }
                Err(e) => {
                    self.crashes += 1;
                    return Err(AsrError::Fatal(e));
                }
            }
        }
        self.conn
            .as_mut()
            .ok_or_else(|| AsrError::Fatal("엔진이 없다".into()))
    }

    /// 말을 듣지 않는 엔진을 기다리지 않고 바로 끊는다.
    fn cut(&mut self) {
        if let Some(mut c) = self.conn.take() {
            c.child.kill();
        }
    }

    /// 엔진을 버린다. 이 구간만 잃고 다음 구간 때 다시 띄운다.
    fn lost(&mut self, why: &str) -> AsrError {
        self.cut();
        self.crashes += 1;
        AsrError::Segment(SegmentError::Lost(why.to_string()))
    }
}

impl SpeechEngine for ProcessSpeech {
    fn recognize(&mut self, pcm: &[f32]) -> Result<Recognized, String> {
        self.recognize_with(pcm, &RecognizeOptions::default())
            .map_err(|e| e.to_string())
    }

    fn backend_name(&self) -> String {
        self.backend.clone()
    }

    fn capabilities(&self) -> ModelCaps {
        self.caps.clone()
    }

    fn set_prefs(&mut self, prefs: &RunPrefs) -> Vec<String> {
        self.prefs = Some(prefs.clone());
        let limits = self.spec.limits;
        let Some(c) = self.conn.as_mut() else {
            return Vec::new();
        }; // 다시 띄울 때 보낸다
        if let Some(v) = Self::send_prefs(c, &limits, prefs) {
            return v;
        }
        self.lost("옵션");
        Vec::new()
    }

    fn recognize_with(
        &mut self,
        pcm: &[f32],
        o: &RecognizeOptions,
    ) -> Result<Recognized, AsrError> {
        let cancelled = || {
            o.cancel
                .is_some_and(unim_voice_api::CancelToken::is_cancelled)
        };
        if cancelled() {
            return Err(AsrError::Cancelled);
        }
        let audio = wire::audio(pcm).map_err(|_| AsrError::Segment(SegmentError::TooLong))?;
        let limits = self.spec.limits;
        let id = self.next_id;
        self.next_id += 1;
        let req = Request::Recognize {
            id,
            samples: pcm.len(),
            language: o.language.map(str::to_string),
            timestamps: match o.timestamps {
                Timestamps::None => "none",
                Timestamps::Segment => "segment",
                Timestamps::Word => "word",
            }
            .to_string(),
            no_keywords: o.no_keywords,
        };
        let conn = self.conn()?;
        conn.send_bytes(audio);
        conn.send(&req).map_err(AsrError::Fatal)?;

        let secs = u32::try_from(pcm.len() / SAMPLE_RATE as usize)
            .unwrap_or(u32::MAX)
            .saturating_add(1);
        let mut deadline = Instant::now()
            + limits.recognize
            + Duration::from_secs(1) * secs.saturating_mul(limits.per_audio);
        let mut cancel_sent = false;
        loop {
            if !cancel_sent && cancelled() {
                cancel_sent = true;
                conn.send(&Request::Cancel { id })
                    .map_err(AsrError::Fatal)?;
                deadline = deadline.min(Instant::now() + limits.cancel);
            }
            let left = deadline.saturating_duration_since(Instant::now());
            let reply = match conn.wait(left.min(Duration::from_millis(20))) {
                Ok(r) => r,
                Err(WaitError::Timeout) if !left.is_zero() => continue,
                Err(WaitError::Timeout) if cancel_sent => {
                    self.cut(); // 스스로 멈추지 않는 엔진은 끊는다. 고장으로 세지 않는다.
                    return Err(AsrError::Cancelled);
                }
                Err(e) => return Err(self.lost(&e.to_string())),
            };
            // 번호가 맞는 답이 왔으면 살아 있는 것이다. 띄엄띄엄 난 고장을 잇달아 난 것으로 세지 않는다.
            match &reply {
                Reply::Failed { error, .. } if error == "fatal" => {}
                Reply::Result { id: i, .. } | Reply::Failed { id: i, .. } if *i == id => {
                    self.crashes = 0;
                }
                _ => {}
            }
            return match reply {
                Reply::Result { id: i, .. } | Reply::Failed { id: i, .. } if i != id => {
                    Err(self.lost("엔진의 답이 어긋났다"))
                }
                Reply::Result { .. } | Reply::Failed { .. } if cancel_sent => {
                    Err(AsrError::Cancelled)
                }
                Reply::Result {
                    text,
                    compute_ms,
                    words: w,
                    segments,
                    partial,
                    ..
                } => Ok(Recognized {
                    text: clean(&text, MAX_TEXT),
                    compute_ms: if compute_ms.is_finite() {
                        compute_ms.max(0.0)
                    } else {
                        0.0
                    },
                    words: words(w),
                    segments: words(segments),
                    partial,
                }),
                Reply::Failed { error, message, .. } => Err(match error.as_str() {
                    "cancelled" => AsrError::Cancelled,
                    "too_short" => AsrError::Segment(SegmentError::TooShort),
                    "too_long" => AsrError::Segment(SegmentError::TooLong),
                    "no_output" => AsrError::Segment(SegmentError::NoOutput),
                    "fatal" => {
                        self.lost("");
                        AsrError::Fatal(clean(&message, 500))
                    }
                    _ => AsrError::Segment(SegmentError::Other(clean(&message, 500))),
                }),
                _ => Err(self.lost("엔진의 답이 어긋났다")),
            };
        }
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn text_is_safe_to_type() {
        assert_eq!(
            super::clean("가\n나\u{1b}[A\u{202e}\u{feff}다\u{7f}\u{2028}", 100),
            "가 나[A다"
        );
        assert_eq!(super::clean("가나다", 2), "가나");
    }
}
