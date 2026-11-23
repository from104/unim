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

fn capture_command() -> Result<(String, Command), String> {
    if let Ok(cmd) = std::env::var(CAPTURE_CMD_ENV) {
        let mut c = Command::new("sh");
        // exec: kill 이 셸이 아니라 그 명령에 닿게 한다(명령 하나만 쓸 것, 파이프 금지).
        c.arg("-c").arg(format!("exec {cmd}"));
        return Ok((CAPTURE_CMD_ENV.to_string(), c));
    }
    let rate = SAMPLE_RATE.to_string();
    let candidates: [(&str, Vec<String>); 3] = [
        (
            "pw-record",
            vec!["--raw".into(), "--rate".into(), rate.clone(), "--channels".into(), "1".into(),
                 "--format".into(), "s16".into(), "-".into()],
        ),
        (
            "parecord",
            vec!["--raw".into(), "--format=s16le".into(), format!("--rate={rate}"), "--channels=1".into()],
        ),
        (
            "arecord",
            vec!["-q".into(), "-t".into(), "raw".into(), "-f".into(), "S16_LE".into(), "-r".into(), rate,
                 "-c".into(), "1".into()],
        ),
    ];
    for (prog, args) in candidates {
        if in_path(prog) {
            let mut c = Command::new(prog);
            c.args(args);
            return Ok((prog.to_string(), c));
        }
    }
    Err("녹음 프로그램(pw-record·parecord·arecord)을 찾지 못함".into())
}

impl Capture {
    /// 녹음을 시작한다. `on_audio(Some(표본))` 은 약 0.1초마다, 끝나면 `on_audio(None)` 한 번.
    pub fn start<F>(on_audio: F) -> Result<Capture, String>
    where
        F: Fn(Option<Vec<f32>>) + Send + 'static,
    {
        let (program, mut cmd) = capture_command()?;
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
