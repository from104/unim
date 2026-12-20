//! 마이크 캡처(unix) — 녹음 중일 때만 녹음 프로그램을 띄워 16 kHz mono 를 받는다.
//!
//! 녹음 프로그램 고르기·넘김(`pw-record` → `parecord` → `arecord`, 소리 없이 끝나면 다음)은
//! `unim_asr::capture` 가 한다. 이 모듈은 UNIM 쪽 약속(시험용 환경 변수, `on_audio(None)` 으로 끝 알림)만 잇는다.
//!
//! `UNIM_VOICE_CAPTURE_CMD` 를 주면 그 셸 명령의 표준출력을 마이크 대신 쓴다 — 시험용
//! (예: 녹음 파일을 실시간 속도로 흘려 주는 명령).

use unim_asr::capture::{Mic, MicEvent, MicOptions};

pub const CAPTURE_CMD_ENV: &str = "UNIM_VOICE_CAPTURE_CMD";

pub struct Capture {
    mic: Mic,
    pub program: String,
}

impl Capture {
    /// 녹음을 시작한다. `on_audio(Some(표본))` 은 약 0.1초마다, 끝나면 `on_audio(None)` 한 번.
    ///
    /// `mic` 은 소스(마이크) 이름, 빈 문자열이면 시스템 기본.
    pub fn start<F>(mic: &str, on_audio: F) -> Result<Capture, String>
    where
        F: Fn(Option<Vec<f32>>) + Send + 'static,
    {
        let cmd = std::env::var(CAPTURE_CMD_ENV).ok();
        let o = MicOptions { id: mic, command: cmd.as_deref() };
        let m = Mic::open_with(&o, move |e| match e {
            MicEvent::Audio(pcm) => on_audio(Some(pcm)),
            MicEvent::Note(n) => eprintln!("unim-voice: {n}"),
            MicEvent::Ended => on_audio(None),
            MicEvent::Lost(why) => {
                eprintln!("unim-voice: 녹음이 끊김 — {why}");
                on_audio(None)
            }
        })?;
        let program = if cmd.is_some() { CAPTURE_CMD_ENV.to_string() } else { m.program().to_string() };
        Ok(Capture { mic: m, program })
    }

    /// 녹음 프로그램을 끝내고 마이크를 닫는다.
    pub fn stop(self) {
        self.mic.stop()
    }
}
