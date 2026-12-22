//! 가짜 마이크 — `UNIM_VOICE_CAPTURE_WAV=<wav>` 일 때 실제 마이크 대신 wav 를 **실시간 속도**로 흘린다(VM·CI 시험용).
//!
//! 0.1초(1600 표본)마다 한 조각씩 내보내고, wav 가 끝난 뒤에는 멈출 때까지 무음을 이어 보낸다 —
//! 그래야 끝 구간이 쉼으로 끊겨 인식되고 "오래 조용해서 저절로 끔"도 실제와 똑같이 일어난다.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use crate::serve::{AudioSink, Recording};

/// 한 조각 = 0.1초(16 kHz).
const CHUNK: usize = 1600;
const CHUNK_PERIOD: Duration = Duration::from_millis(100);

pub struct FakeMic {
    stop: Arc<AtomicBool>,
    thread: Option<std::thread::JoinHandle<()>>,
    label: String,
}

impl FakeMic {
    pub fn start(label: String, pcm: Vec<f32>, sink: AudioSink) -> FakeMic {
        let stop = Arc::new(AtomicBool::new(false));
        let flag = stop.clone();
        let thread = std::thread::Builder::new()
            .name("unim-voice-fake-mic".into())
            .spawn(move || {
                let t0 = Instant::now();
                let mut i = 0usize;
                while !flag.load(Ordering::SeqCst) {
                    let end = (i + CHUNK).min(pcm.len());
                    let mut piece = pcm.get(i..end).unwrap_or_default().to_vec();
                    piece.resize(CHUNK, 0.0); // 끝난 뒤·모자란 꼬리는 무음
                    sink(Some(piece));
                    i += CHUNK;
                    // 누적 시각에 맞춰 잔다 — 처리 시간이 쌓여 느려지지 않게.
                    let due = t0 + CHUNK_PERIOD * u32::try_from(i / CHUNK).unwrap_or(u32::MAX);
                    let now = Instant::now();
                    if due > now {
                        std::thread::sleep(due - now);
                    }
                }
            })
            .ok();
        FakeMic {
            stop,
            thread,
            label,
        }
    }
}

impl Recording for FakeMic {
    fn label(&self) -> String {
        self.label.clone()
    }
    fn stop(mut self: Box<Self>) {
        self.stop.store(true, Ordering::SeqCst);
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;

    /// 조각은 1600 표본씩, wav 가 끝난 뒤는 무음, 멈추면 더는 안 온다.
    #[test]
    fn paces_chunks_then_silence_until_stopped() {
        let got: Arc<Mutex<Vec<Vec<f32>>>> = Arc::default();
        let g = got.clone();
        let pcm = vec![0.5f32; CHUNK + 100]; // 한 조각 반
        let mic = FakeMic::start(
            "fake".into(),
            pcm,
            Box::new(move |c| g.lock().unwrap().push(c.unwrap())),
        );
        std::thread::sleep(Duration::from_millis(350));
        Box::new(mic).stop();
        let n = got.lock().unwrap().len();
        std::thread::sleep(Duration::from_millis(250));
        assert_eq!(
            got.lock().unwrap().len(),
            n,
            "멈춘 뒤에는 조각이 오지 않는다"
        );
        let v = got.lock().unwrap();
        assert!(
            (3..=5).contains(&n),
            "0.1초 간격 — 350ms 에 3~5조각, 실제 {n}"
        );
        assert!(v.iter().all(|c| c.len() == CHUNK));
        assert!(v[0].iter().all(|&s| s.to_bits() == 0.5_f32.to_bits()));
        assert_eq!(v[1][99], 0.5);
        assert_eq!(v[1][100], 0.0, "wav 끝 뒤는 무음");
        assert!(v[2].iter().all(|&s| s == 0.0));
    }
}
