//! 엔진 프로그램을 손으로 시험한다:
//! `cargo run -p unim-voice-ipc --example recognize -- <엔진 id> <실행 파일> <모델> <언어> <반복> <16 kHz mono s16 wav>…`
use std::path::Path;
use std::time::Instant;

use unim_voice_api::{DevicePref, LoadRequest, RecognizeOptions};
use unim_voice_ipc::{Limits, ProcessEngine};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let [id, program, model, language, repeat, wavs @ ..] = args.as_slice() else {
        return Err("인자가 모자라다".into());
    };
    let engine = ProcessEngine {
        id: id.clone().leak(),
        program: "",
        extensions: &[],
        sealed: (id == "tinyasr").then_some(&["silero_vad.onnx.gz"]),
        limits: Limits::DEFAULT,
    };
    let request = LoadRequest {
        path: Path::new(model),
        kind: None,
        language,
        device: DevicePref::Cpu,
        data: &[],
    };
    let t = Instant::now();
    let mut m = engine.load_from(Path::new(program), &request)?;
    eprintln!(
        "load {:.2}s {} {:?}",
        t.elapsed().as_secs_f32(),
        m.backend_name(),
        m.capabilities()
    );
    for _ in 0..repeat.parse()? {
        for wav in wavs {
            let bytes = std::fs::read(wav)?;
            let at = bytes
                .windows(4)
                .position(|x| x == b"data")
                .ok_or("wav 가 아니다")?
                + 8;
            let pcm: Vec<f32> = bytes[at..]
                .as_chunks::<2>()
                .0
                .iter()
                .map(|s| f32::from(i16::from_le_bytes(*s)) / 32768.0)
                .collect();
            let t = Instant::now();
            let r = m.recognize_with(&pcm, &RecognizeOptions::default());
            let text = r
                .as_ref()
                .map_or_else(|e| format!("[{e}]"), |r| r.text.clone());
            let ms = r.map_or(0.0, |r| r.compute_ms);
            let name = Path::new(wav)
                .file_name()
                .unwrap_or_default()
                .to_string_lossy();
            println!(
                "{name}\t{ms:.1}\t{:.1}\t{text}",
                t.elapsed().as_secs_f32() * 1000.0
            );
        }
    }
    Ok(())
}
