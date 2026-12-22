//! 마이크 — 녹음 프로그램을 자식 프로세스로 띄워 16 kHz mono s16le 를 받는다.
//!
//! 오디오 라이브러리(ALSA·PipeWire 개발 헤더)를 빌드 의존성으로 들이지 않으려고 배포판에 이미 있는
//! 녹음 프로그램을 쓴다: `pw-record` → `parecord` → `arecord` 순서. 프로세스가 살아 있는 동안만 마이크가 열린다.
//!
//! 넘김: 프로그램이 **소리를 한 번도 내지 않고 끝나면** 다음 프로그램을 띄운다(실행 파일이 없거나 서버에
//! 붙지 못한 경우). 살아 있으면서 조용한 프로그램은 버리지 않는다 — 블루투스 헤드셋이 프로필을 바꾸거나 잠든
//! 소스가 깨는 데 1초 넘게 걸리기도 하는데, 그때 버리면 고른 마이크 대신 `arecord`(ALSA 기본 장치)로 내려가고
//! 버린 프로그램이 받던 말도 잃는다. 넘김은 녹음 스레드가 하므로 [`Mic::open`] 은 첫 프로그램을 띄우자마자
//! 돌아온다(부른 쪽을 막지 않는다).
//!
//! 녹음은 끝날 때 꼭 한 번 [`MicEvent::Ended`](부른 쪽이 멈춤) 또는 [`MicEvent::Lost`](소리를 내던 프로그램이
//! 스스로 끝났거나 모든 프로그램이 실패함)를 낸다. 넘김·기본 마이크로 내려감 같은 일은 [`MicEvent::Note`] 로
//! 알린다. 녹음([`Mic`])은 unix 에서만 빌드된다 — Windows 에는 이 녹음 프로그램들이 없고, 셸의 `exec` 가
//! 프로세스를 바꾸지 않아 멈춤이 자식에 닿지 않는다(Windows 마이크는 unim-voice 의 WASAPI 캡처가 맡는다).
//! 목록 읽기(`pactl`·[`parse_sources`])는 어디서나 빌드된다.

use std::io::Read;
#[cfg(unix)]
use std::process::Child;
use std::process::{Command, Stdio};
#[cfg(unix)]
use std::sync::atomic::{AtomicBool, Ordering};
#[cfg(unix)]
use std::sync::{Arc, Mutex};
#[cfg(unix)]
use std::thread::JoinHandle;
use std::time::Duration;

/// 받는 표본 빈도(Hz). 인식 엔진의 입력 빈도와 같다.
pub const RATE: u32 = 16_000;

/// 시도하는 녹음 프로그램, 순서대로.
pub const PROGRAMS: [&str; 3] = ["pw-record", "parecord", "arecord"];

/// 마이크(소스) 하나.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MicInfo {
    /// 녹음 프로그램에 넘기는 소스 이름(`alsa_input.usb-…`)
    pub id: String,
    /// 사람이 읽는 이름(없으면 `id`)
    pub name: String,
}

/// 녹음에서 오는 것.
#[derive(Debug, Clone, PartialEq)]
pub enum MicEvent {
    /// 약 0.1초씩, [-1, 1] 범위의 16 kHz mono 표본
    Audio(Vec<f32>),
    /// 알릴 일(기본 마이크로 내려감, 다음 녹음 프로그램으로 넘어감 등). 로그용.
    Note(String),
    /// 부른 쪽이 멈췄다(마지막 이벤트)
    Ended,
    /// 녹음이 스스로 끝났다(마지막 이벤트). 까닭이 담긴다.
    Lost(String),
}

/// 녹음 여는 방법.
#[cfg(unix)]
#[derive(Debug, Clone, Default)]
pub struct MicOptions<'a> {
    /// 소스 이름. 빈 문자열이면 시스템 기본. 지금 없는 소스면 기본으로 내려간다.
    pub id: &'a str,
    /// 녹음 프로그램 대신 쓸 셸 명령(표준출력이 16 kHz mono s16le) — 시험용. 넘김 없이 이것만 쓴다.
    pub command: Option<&'a str>,
}

#[cfg(unix)]
struct Cand {
    program: String,
    cmd: Command,
    /// 이 후보를 쓰게 되면 알릴 말
    note: Option<String>,
}

#[cfg(unix)]
struct Inner {
    child: Mutex<Option<Child>>,
    program: Mutex<String>,
    stopped: AtomicBool,
}

/// 열린 녹음. 놓으면(`drop`) 멈춘다.
#[cfg(unix)]
pub struct Mic {
    inner: Arc<Inner>,
    thread: Option<JoinHandle<()>>,
}

#[cfg(unix)]
fn in_path(name: &str) -> bool {
    std::env::var_os("PATH")
        .is_some_and(|p| std::env::split_paths(&p).any(|d| d.join(name).is_file()))
}

/// 녹음 프로그램 인자. `mic` 이 비어 있지 않으면 장치를 지정한다(`pw-record --target`, `parecord -d`).
/// `arecord` 는 ALSA 장치 이름을 쓰는데 마이크 이름은 PipeWire·Pulse 소스 이름이라 맞지 않으므로 지정하지 않는다.
#[must_use]
pub fn build_args(prog: &str, mic: &str) -> Vec<String> {
    let rate = RATE.to_string();
    let mut a: Vec<String> = match prog {
        "pw-record" => vec![
            "--raw".into(), "--rate".into(), rate, "--channels".into(), "1".into(), "--format".into(), "s16".into(),
        ],
        "parecord" => vec!["--raw".into(), "--format=s16le".into(), format!("--rate={rate}"), "--channels=1".into()],
        _ => vec![
            "-q".into(), "-t".into(), "raw".into(), "-f".into(), "S16_LE".into(), "-r".into(), rate, "-c".into(),
            "1".into(),
        ],
    };
    if !mic.is_empty() {
        match prog {
            "pw-record" => a.extend(["--target".into(), mic.into()]),
            "parecord" => a.extend(["-d".into(), mic.into()]),
            _ => {}
        }
    }
    if prog == "pw-record" {
        a.push("-".into()); // 출력 = 표준출력 (마지막 위치 인자)
    }
    a
}

/// 명령을 돌려 표준출력을 받는다. `secs` 안에 끝나지 않으면 죽이고 `None`.
fn run_capture(mut cmd: Command, secs: u64) -> Option<String> {
    let mut child = cmd.stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::null()).spawn().ok()?;
    let mut so = child.stdout.take()?;
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let mut s = String::new();
        let _ = so.read_to_string(&mut s);
        let _ = tx.send(s);
    });
    if let Ok(out) = rx.recv_timeout(Duration::from_secs(secs)) {
        let ok = child.wait().is_ok_and(|s| s.success());
        ok.then_some(out)
    } else {
        let _ = child.kill();
        let _ = child.wait();
        None
    }
}

/// `pactl` 을 돌려 표준출력을 받는다(항목 이름이 번역되지 않게 `LC_ALL=C`, 2초 제한). 실패·시간 초과는 `None`.
#[must_use]
pub fn pactl(args: &[&str]) -> Option<String> {
    let mut c = Command::new("pactl");
    c.env("LC_ALL", "C").args(args);
    run_capture(c, 2)
}

/// `pactl list sources` 출력을 읽는다. 스피커 출력을 되받는 모니터 소스는 뺀다.
#[must_use]
pub fn parse_sources(text: &str) -> Vec<MicInfo> {
    let mut out: Vec<MicInfo> = Vec::new();
    let mut cur: Option<MicInfo> = None;
    let mut monitor = false;
    let flush = |cur: &mut Option<MicInfo>, monitor: bool, out: &mut Vec<MicInfo>| {
        if let Some(m) = cur.take() {
            if !monitor && !m.id.is_empty() && !m.id.ends_with(".monitor") {
                out.push(m);
            }
        }
    };
    for line in text.lines() {
        if line.starts_with("Source #") {
            flush(&mut cur, monitor, &mut out);
            cur = Some(MicInfo { id: String::new(), name: String::new() });
            monitor = false;
            continue;
        }
        let Some(m) = cur.as_mut() else { continue };
        let t = line.trim();
        if let Some(v) = t.strip_prefix("Name:") {
            m.id = v.trim().to_string();
        } else if let Some(v) = t.strip_prefix("Description:") {
            m.name = v.trim().to_string();
        } else if let Some(v) = t.strip_prefix("Monitor of Sink:") {
            monitor = v.trim() != "n/a";
        }
    }
    flush(&mut cur, monitor, &mut out);
    for m in &mut out {
        if m.name.is_empty() {
            m.name = m.id.clone();
        }
    }
    out
}

/// 마이크 목록(PipeWire·PulseAudio 의 입력 소스). `pactl` 이 없거나 답하지 않으면 `Err`.
///
/// # Errors
///
/// 실패하면 까닭을 적은 문자열을 돌려준다.
pub fn list_mics() -> Result<Vec<MicInfo>, String> {
    let text = pactl(&["list", "sources"]).ok_or("마이크 목록을 읽지 못함(pactl 없음 또는 응답 없음)")?;
    Ok(parse_sources(&text))
}

/// 소스 이름이 지금 있는가. `pactl` 이 없거나 2초 안에 답이 없으면 `None`(모름 — 지정을 그대로 믿는다).
#[cfg(unix)]
fn source_exists(name: &str) -> Option<bool> {
    let out = pactl(&["list", "short", "sources"])?;
    Some(out.lines().any(|l| l.split('\t').nth(1) == Some(name)))
}

/// 시도할 후보와, 열 때 알릴 말.
#[cfg(unix)]
fn candidates(o: &MicOptions) -> (Vec<Cand>, Vec<String>) {
    let mut notes = Vec::new();
    if let Some(cmd) = o.command {
        let mut c = Command::new("sh");
        // exec: kill 이 셸이 아니라 그 명령에 닿게 한다(명령 하나만 쓸 것, 파이프 금지).
        c.arg("-c").arg(format!("exec {cmd}"));
        return (vec![Cand { program: "command".into(), cmd: c, note: None }], notes);
    }
    // 지정한 마이크가 사라졌으면 기본으로 내려간다 — 아무 말도 못 받는 것보다 낫다.
    let mut mic = o.id.trim();
    if !mic.is_empty() && source_exists(mic) == Some(false) {
        notes.push(format!("설정한 마이크 '{mic}' 가 없어 시스템 기본 마이크로 받는다"));
        mic = "";
    }
    let mut v = Vec::new();
    for prog in PROGRAMS {
        if in_path(prog) {
            let mut cmd = Command::new(prog);
            cmd.args(build_args(prog, mic));
            let note = (prog == "arecord" && !mic.is_empty())
                .then(|| "arecord 는 마이크 지정을 지원하지 않아 기본 장치로 받는다".to_string());
            v.push(Cand { program: prog.to_string(), cmd, note });
        }
    }
    (v, notes)
}

#[cfg(unix)]
fn s16le(carry: &mut Option<u8>, buf: &[u8]) -> Vec<f32> {
    let mut bytes: Vec<u8> = Vec::with_capacity(buf.len() + 1);
    bytes.extend(carry.take());
    bytes.extend_from_slice(buf);
    if bytes.len() % 2 == 1 {
        *carry = bytes.pop();
    }
    bytes.as_chunks::<2>().0.iter().map(|b| f32::from(i16::from_le_bytes(*b)) / 32768.0).collect()
}

#[cfg(unix)]
fn spawn(c: &mut Cand) -> std::io::Result<Child> {
    c.cmd.stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::null()).spawn()
}

/// 다음으로 띄울 수 있는 후보를 띄워 `inner.child` 에 넣는다. 멈춘 뒤면 띄우지 않고 `None`.
/// 돌려주는 값: (프로그램 이름, 표준출력, 알릴 말).
#[cfg(unix)]
fn start_next(
    inner: &Inner,
    cands: &mut std::vec::IntoIter<Cand>,
    failed: &mut Vec<String>,
) -> Option<(String, std::process::ChildStdout, Option<String>)> {
    for mut c in cands.by_ref() {
        // 멈춤과 겨루지 않게 잠금 안에서 멈춤을 보고 띄운다 — stop 은 같은 잠금 안에서 죽인다.
        let mut slot = inner.child.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        if inner.stopped.load(Ordering::SeqCst) {
            return None;
        }
        match spawn(&mut c) {
            Ok(mut child) => {
                let Some(out) = child.stdout.take() else {
                    let _ = child.kill();
                    let _ = child.wait();
                    failed.push(format!("{}: 출력 파이프 없음", c.program));
                    continue;
                };
                *slot = Some(child);
                (*inner.program.lock().unwrap_or_else(std::sync::PoisonError::into_inner)).clone_from(&c.program);
                return Some((c.program, out, c.note));
            }
            Err(e) => failed.push(format!("{}: 실행 실패({e})", c.program)),
        }
    }
    None
}

/// 녹음 스레드: 읽고, 소리 없이 끝난 프로그램은 다음으로 넘기고, 끝 이벤트를 한 번 낸다.
#[cfg(unix)]
fn run(
    inner: &Inner,
    first: (String, std::process::ChildStdout, Option<String>),
    mut cands: std::vec::IntoIter<Cand>,
    mut failed: Vec<String>,
    notes: Vec<String>,
    mut sink: Box<dyn FnMut(MicEvent) + Send>,
) {
    for n in notes {
        sink(MicEvent::Note(n));
    }
    let mut cur = Some(first);
    let mut buf = vec![0u8; (RATE as usize / 10) * 2];
    while let Some((program, mut out, note)) = cur.take() {
        if let Some(n) = note {
            sink(MicEvent::Note(n));
        }
        if !failed.is_empty() {
            sink(MicEvent::Note(format!("{program} 로 받는다({})", failed.join(", "))));
        }
        let mut carry: Option<u8> = None;
        let mut got = false;
        loop {
            let n = match out.read(&mut buf) {
                Ok(0) | Err(_) => break,
                Ok(n) => n,
            };
            got = true;
            let pcm = s16le(&mut carry, &buf[..n]);
            if !pcm.is_empty() {
                sink(MicEvent::Audio(pcm));
            }
        }
        drop(out);
        let status = inner.child.lock().unwrap_or_else(std::sync::PoisonError::into_inner).take().map(|mut c| c.wait());
        if inner.stopped.load(Ordering::SeqCst) {
            sink(MicEvent::Ended);
            return;
        }
        let how = match status {
            Some(Ok(s)) => s.to_string(),
            Some(Err(e)) => e.to_string(),
            None => "알 수 없음".into(),
        };
        if got {
            sink(MicEvent::Lost(format!("녹음 프로그램 {program} 이 끝남({how})")));
            return;
        }
        failed.push(format!("{program}: 소리 없이 끝남({how})"));
        cur = start_next(inner, &mut cands, &mut failed);
    }
    if inner.stopped.load(Ordering::SeqCst) {
        sink(MicEvent::Ended);
    } else {
        sink(MicEvent::Lost(format!("녹음을 시작하지 못함 — {}", failed.join(", "))));
    }
}

#[cfg(unix)]
impl Mic {
    /// 기본 방법으로 연다(`id` 가 빈 문자열이면 시스템 기본 마이크).
    ///
    /// # Errors
    ///
    /// 실패하면 까닭을 적은 문자열을 돌려준다.
    pub fn open(id: &str, sink: impl FnMut(MicEvent) + Send + 'static) -> Result<Mic, String> {
        Mic::open_with(&MicOptions { id, ..Default::default() }, sink)
    }

    /// 녹음을 연다. 띄울 수 있는 녹음 프로그램이 하나도 없으면 `Err`. 띄운 뒤의 실패(소리 없이 끝남 → 다음
    /// 프로그램, 모두 실패)는 이벤트로 온다.
    ///
    /// # Errors
    ///
    /// 실패하면 까닭을 적은 문자열을 돌려준다.
    pub fn open_with(o: &MicOptions, sink: impl FnMut(MicEvent) + Send + 'static) -> Result<Mic, String> {
        let (cands, notes) = candidates(o);
        if cands.is_empty() {
            return Err(format!("녹음 프로그램({})을 찾지 못함", PROGRAMS.join("·")));
        }
        Mic::open_candidates(cands, notes, Box::new(sink))
    }

    fn open_candidates(cands: Vec<Cand>, notes: Vec<String>, sink: Box<dyn FnMut(MicEvent) + Send>) -> Result<Mic, String> {
        let inner = Arc::new(Inner {
            child: Mutex::new(None),
            program: Mutex::new(String::new()),
            stopped: AtomicBool::new(false),
        });
        let mut cands = cands.into_iter();
        let mut failed = Vec::new();
        let first = start_next(&inner, &mut cands, &mut failed)
            .ok_or_else(|| format!("녹음을 시작하지 못함 — {}", failed.join(", ")))?;
        let i2 = inner.clone();
        let thread = std::thread::Builder::new()
            .name("unim-asr-mic".into())
            .spawn(move || run(&i2, first, cands, failed, notes, sink))
            .map_err(|e| {
                if let Some(mut c) = inner.child.lock().unwrap_or_else(std::sync::PoisonError::into_inner).take() {
                    let _ = c.kill();
                    let _ = c.wait();
                }
                format!("녹음 스레드 생성 실패: {e}")
            })?;
        Ok(Mic { inner, thread: Some(thread) })
    }

    /// 지금 쓰는 녹음 프로그램(`pw-record` 등, 시험 명령이면 `command`). 넘어가면 바뀐다.
    #[must_use]
    pub fn program(&self) -> String {
        self.inner.program.lock().unwrap_or_else(std::sync::PoisonError::into_inner).clone()
    }

    /// 녹음을 끝내고 마이크를 닫는다. 끝나면 `Ended` 가 한 번 온다(이미 `Lost` 였으면 오지 않는다).
    pub fn stop(self) {
        drop(self);
    }
}

#[cfg(unix)]
impl Drop for Mic {
    fn drop(&mut self) {
        {
            let mut slot = self.inner.child.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
            self.inner.stopped.store(true, Ordering::SeqCst);
            if let Some(c) = slot.as_mut() {
                let _ = c.kill();
            }
        }
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[cfg(unix)]
    use std::sync::mpsc;

    /// `UNIM_ASR_REAL_MIC=1` 이면 실제 기본 마이크를 1초 열어 본다(표본 수·프로그램만 본다, 소리는 버린다).
    #[cfg(unix)]
    #[test]
    fn real_mic_one_second() {
        if std::env::var_os("UNIM_ASR_REAL_MIC").is_none() {
            return;
        }
        eprintln!("마이크 {:?}", list_mics().map(|v| v.into_iter().map(|m| m.name).collect::<Vec<_>>()));
        let (rx, sink) = collect();
        let t = std::time::Instant::now();
        let m = Mic::open("", sink).expect("open");
        eprintln!("{} 로 열림({} ms)", m.program(), t.elapsed().as_millis());
        std::thread::sleep(Duration::from_secs(1));
        m.stop();
        let n: usize = rx.iter().map(|e| if let MicEvent::Audio(p) = e { p.len() } else { 0 }).sum();
        eprintln!("표본 {n}");
        assert!(n > RATE as usize / 2);
    }

    #[test]
    fn mic_target_args() {
        let a = build_args("pw-record", "alsa_input.usb-Mic");
        assert_eq!(&a[a.len() - 3..], ["--target", "alsa_input.usb-Mic", "-"]);
        let a = build_args("pw-record", "");
        assert_eq!(a.last().unwrap(), "-");
        assert!(!a.iter().any(|x| x == "--target"));
        let a = build_args("parecord", "src");
        assert_eq!(&a[a.len() - 2..], ["-d", "src"]);
        let a = build_args("arecord", "src");
        assert!(!a.iter().any(|x| x == "src"));
    }

    #[test]
    fn parses_sources_without_monitors() {
        let t = "Source #50\n\tState: SUSPENDED\n\tName: alsa_output.pci.analog-stereo.monitor\n\tDescription: Monitor of Built-in\n\tMonitor of Sink: alsa_output.pci.analog-stereo\n\
                 Source #51\n\tName: alsa_input.usb-Mic\n\tDescription: USB Microphone\n\tMonitor of Sink: n/a\n\
                 Source #52\n\tName: bare_source\n\tMonitor of Sink: n/a\n";
        let v = parse_sources(t);
        assert_eq!(
            v,
            [
                MicInfo { id: "alsa_input.usb-Mic".into(), name: "USB Microphone".into() },
                MicInfo { id: "bare_source".into(), name: "bare_source".into() },
            ]
        );
        assert_eq!(parse_sources(""), [] as [crate::capture::MicInfo; 0]);
    }

    #[cfg(unix)]
    fn collect() -> (mpsc::Receiver<MicEvent>, impl FnMut(MicEvent) + Send + 'static) {
        let (tx, rx) = mpsc::channel();
        (rx, move |e| {
            let _ = tx.send(e);
        })
    }

    #[cfg(unix)]
    fn sh(name: &str, cmd: &str) -> Cand {
        let mut c = Command::new("sh");
        c.arg("-c").arg(format!("exec {cmd}"));
        Cand { program: name.into(), cmd: c, note: None }
    }

    #[cfg(unix)]
    fn open(cands: Vec<Cand>, sink: impl FnMut(MicEvent) + Send + 'static) -> Mic {
        Mic::open_candidates(cands, Vec::new(), Box::new(sink)).expect("open")
    }

    /// 끝 이벤트(Audio·Note 를 뺀 것) 전부 — 녹음 스레드가 끝날 때까지 받는다.
    #[cfg(unix)]
    fn ends(rx: &mpsc::Receiver<MicEvent>) -> Vec<MicEvent> {
        rx.iter().filter(|e| matches!(e, MicEvent::Ended | MicEvent::Lost(_))).collect()
    }

    #[cfg(unix)]
    #[test]
    fn command_stream_then_stop_is_ended() {
        let (rx, sink) = collect();
        let o = MicOptions { command: Some("cat /dev/zero"), ..Default::default() };
        let m = Mic::open_with(&o, sink).expect("open");
        assert_eq!(m.program(), "command");
        assert!(matches!(rx.recv_timeout(Duration::from_secs(5)).unwrap(), MicEvent::Audio(_)));
        m.stop();
        assert_eq!(ends(&rx), [MicEvent::Ended]);
    }

    #[cfg(unix)]
    #[test]
    fn program_exit_after_audio_is_lost_and_keeps_audio() {
        let (rx, sink) = collect();
        // 소리를 조금 내고 곧바로 끝나는 녹음 — 남은 소리를 버리지 않고, 넘어가지도 않는다.
        let m = open(vec![sh("short", "head -c 6400 /dev/zero"), sh("next", "cat /dev/zero")], sink);
        let mut got = 0;
        let end = loop {
            match rx.recv_timeout(Duration::from_secs(5)).expect("event") {
                MicEvent::Audio(p) => got += p.len(),
                MicEvent::Note(_) => {}
                e => break e,
            }
        };
        assert_eq!(got, 3200);
        assert!(matches!(&end, MicEvent::Lost(w) if w.contains("short")), "{end:?}");
        drop(m);
        assert!(rx.try_recv().is_err(), "마지막 이벤트는 한 번");
    }

    #[cfg(unix)]
    #[test]
    fn falls_through_programs_that_die_silent() {
        let (rx, sink) = collect();
        let m = open(vec![sh("dead1", "false"), sh("dead2", "true"), sh("ok", "cat /dev/zero")], sink);
        let note = loop {
            match rx.recv_timeout(Duration::from_secs(5)).expect("event") {
                MicEvent::Note(n) if n.starts_with("ok ") => break n,
                MicEvent::Note(_) => {}
                MicEvent::Audio(_) => panic!("넘어가기 전에 소리가 오면 안 된다"),
                e => panic!("{e:?}"),
            }
        };
        assert!(note.starts_with("ok 로 받는다") && note.contains("dead1: 소리 없이 끝남") && note.contains("dead2"), "{note}");
        assert!(matches!(rx.recv_timeout(Duration::from_secs(5)).unwrap(), MicEvent::Audio(_)));
        assert_eq!(m.program(), "ok");
        m.stop();
        assert_eq!(ends(&rx), [MicEvent::Ended]);
    }

    #[cfg(unix)]
    #[test]
    fn all_die_is_lost_with_reasons() {
        let (rx, sink) = collect();
        let _m = open(vec![sh("a", "false"), sh("b", "false")], sink);
        let e = ends(&rx);
        assert!(matches!(&e[..], [MicEvent::Lost(w)] if w.contains("a: 소리 없이 끝남") && w.contains("b: ")), "{e:?}");
    }

    #[cfg(unix)]
    #[test]
    fn silent_program_is_kept_and_open_does_not_block() {
        let (rx, sink) = collect();
        let t = std::time::Instant::now();
        let m = open(vec![sh("silent", "sleep 30"), sh("next", "cat /dev/zero")], sink);
        assert!(t.elapsed() < Duration::from_millis(500), "열기는 첫 소리를 기다리지 않는다");
        std::thread::sleep(Duration::from_millis(300));
        assert_eq!(m.program(), "silent", "살아 있는 조용한 프로그램은 버리지 않는다");
        m.stop();
        assert_eq!(ends(&rx), [MicEvent::Ended]);
    }

    #[cfg(unix)]
    #[test]
    fn spawn_failures_skip_to_next_and_none_is_err() {
        let (rx, sink) = collect();
        let mut missing = sh("missing", "");
        missing.cmd = Command::new("/nonexistent/unim-asr-recorder");
        let m = open(vec![missing, sh("ok", "cat /dev/zero")], sink);
        assert_eq!(m.program(), "ok");
        m.stop();
        assert!(rx.iter().any(|e| matches!(&e, MicEvent::Note(n) if n.contains("missing: 실행 실패"))));
        let mut only = sh("missing", "");
        only.cmd = Command::new("/nonexistent/unim-asr-recorder");
        let (_rx, sink) = collect();
        assert!(Mic::open_candidates(vec![only], Vec::new(), Box::new(sink)).is_err());
    }
}
