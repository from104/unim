//! 마이크 캡처 — 녹음 중일 때만 녹음 프로그램을 띄워 16 kHz mono s16le 를 받는다.
//!
//! 오디오 라이브러리(ALSA·PipeWire 개발 헤더)를 빌드 의존성으로 들이지 않으려고 배포판에 이미 있는
//! 녹음 프로그램을 자식 프로세스로 쓴다: `pw-record` → `parecord` → `arecord` 순서.
//! 프로세스가 살아 있는 동안만 마이크가 열린다(끄면 죽인다).
//!
//! `UNIM_VOICE_CAPTURE_CMD` 를 주면 그 셸 명령의 표준출력을 마이크 대신 쓴다 — 시험용
//! (예: 녹음 파일을 실시간 속도로 흘려 주는 명령).

use std::io::Read;
use std::process::{Child, Command, Stdio};
use std::thread::JoinHandle;

use crate::audio::SAMPLE_RATE;

pub const CAPTURE_CMD_ENV: &str = "UNIM_VOICE_CAPTURE_CMD";

pub struct Capture {
    child: Child,
    reader: Option<JoinHandle<()>>,
    pub program: String,
}

fn in_path(name: &str) -> bool {
    std::env::var_os("PATH")
        .map(|p| std::env::split_paths(&p).any(|d| d.join(name).is_file()))
        .unwrap_or(false)
}

/// 녹음 프로그램 인자. `mic` 이 비어 있지 않으면 장치를 지정한다(`pw-record --target`,
/// `parecord -d`). `arecord` 는 ALSA 장치 이름을 쓰는데 설정의 마이크 이름은 PipeWire·Pulse 소스
/// 이름이라 맞지 않으므로 지정하지 않는다(경고만).
fn build_args(prog: &str, rate: &str, mic: &str) -> Vec<String> {
    let mut a: Vec<String> = match prog {
        "pw-record" => vec![
            "--raw".into(), "--rate".into(), rate.into(), "--channels".into(), "1".into(),
            "--format".into(), "s16".into(),
        ],
        "parecord" => vec![
            "--raw".into(), "--format=s16le".into(), format!("--rate={rate}"), "--channels=1".into(),
        ],
        _ => vec![
            "-q".into(), "-t".into(), "raw".into(), "-f".into(), "S16_LE".into(), "-r".into(),
            rate.into(), "-c".into(), "1".into(),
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

/// 소스 이름이 지금 있는가. `pactl` 이 없거나 2초 안에 답이 없으면 `None`(모름 — 지정을 그대로 믿는다).
fn source_exists(name: &str) -> Option<bool> {
    let mut child = Command::new("pactl")
        .args(["list", "short", "sources"])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .ok()?;
    let mut so = child.stdout.take()?;
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let mut s = String::new();
        let _ = so.read_to_string(&mut s);
        let _ = tx.send(s);
    });
    match rx.recv_timeout(std::time::Duration::from_secs(2)) {
        Ok(out) => {
            let _ = child.wait();
            Some(out.lines().any(|l| l.split('\t').nth(1) == Some(name)))
        }
        Err(_) => {
            let _ = child.kill();
            let _ = child.wait();
            None
        }
    }
}

fn capture_command(mic: &str) -> Result<(String, Command), String> {
    if let Ok(cmd) = std::env::var(CAPTURE_CMD_ENV) {
        let mut c = Command::new("sh");
        // exec: kill 이 셸이 아니라 그 명령에 닿게 한다(명령 하나만 쓸 것, 파이프 금지).
        c.arg("-c").arg(format!("exec {cmd}"));
        return Ok((CAPTURE_CMD_ENV.to_string(), c));
    }
    let rate = SAMPLE_RATE.to_string();
    // 지정한 마이크가 사라졌으면 기본으로 내려간다 — 녹음 프로그램이 실패해 아무 말도 못 받는 것보다 낫다.
    let mut mic = mic.trim();
    if !mic.is_empty() && source_exists(mic) == Some(false) {
        eprintln!("unim-voice: 설정한 마이크 '{mic}' 가 없습니다 — 시스템 기본 마이크로 받습니다");
        mic = "";
    }
    for prog in ["pw-record", "parecord", "arecord"] {
        if in_path(prog) {
            if !mic.is_empty() && prog == "arecord" {
                eprintln!("unim-voice: arecord 는 마이크 지정을 지원하지 않습니다 — 기본 장치로 받습니다");
            }
            let mut c = Command::new(prog);
            c.args(build_args(prog, &rate, mic));
            return Ok((prog.to_string(), c));
        }
    }
    Err("녹음 프로그램(pw-record·parecord·arecord)을 찾지 못함".into())
}

impl Capture {
    /// 녹음을 시작한다. `on_audio(Some(표본))` 은 약 0.1초마다, 끝나면 `on_audio(None)` 한 번.
    ///
    /// `mic` 은 소스(마이크) 이름, 빈 문자열이면 시스템 기본.
    pub fn start<F>(mic: &str, on_audio: F) -> Result<Capture, String>
    where
        F: Fn(Option<Vec<f32>>) + Send + 'static,
    {
        let (program, mut cmd) = capture_command(mic)?;
        let mut child = cmd
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|e| format!("{program} 실행 실패: {e}"))?;
        let mut out = child.stdout.take().ok_or("녹음 출력 파이프 없음")?;
        let reader = std::thread::Builder::new()
            .name("unim-voice-capture".into())
            .spawn(move || {
                let mut buf = vec![0u8; (SAMPLE_RATE as usize / 10) * 2];
                let mut carry: Option<u8> = None;
                loop {
                    let n = match out.read(&mut buf) {
                        Ok(0) | Err(_) => break,
                        Ok(n) => n,
                    };
                    let mut bytes: Vec<u8> = Vec::with_capacity(n + 1);
                    bytes.extend(carry.take());
                    bytes.extend_from_slice(&buf[..n]);
                    if bytes.len() % 2 == 1 {
                        carry = bytes.pop();
                    }
                    let pcm = bytes
                        .chunks_exact(2)
                        .map(|b| i16::from_le_bytes([b[0], b[1]]) as f32 / 32768.0)
                        .collect();
                    on_audio(Some(pcm));
                }
                on_audio(None);
            })
            .map_err(|e| format!("캡처 스레드 생성 실패: {e}"))?;
        Ok(Capture { child, reader: Some(reader), program })
    }

    /// 녹음 프로그램을 끝내고 마이크를 닫는다.
    pub fn stop(mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
        if let Some(r) = self.reader.take() {
            let _ = r.join();
        }
    }
}

impl Drop for Capture {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mic_target_args() {
        let a = build_args("pw-record", "16000", "alsa_input.usb-Mic");
        assert_eq!(&a[a.len() - 3..], ["--target", "alsa_input.usb-Mic", "-"]);
        let a = build_args("pw-record", "16000", "");
        assert_eq!(a.last().unwrap(), "-");
        assert!(!a.iter().any(|x| x == "--target"));
        let a = build_args("parecord", "16000", "src");
        assert_eq!(&a[a.len() - 2..], ["-d", "src"]);
        let a = build_args("arecord", "16000", "src");
        assert!(!a.iter().any(|x| x == "src"));
    }
}
