//! 오디오 입력 — wav 읽기와 인식 전 소리 게이트.

use std::path::Path;

/// 인식기가 받는 표본율(고정).
/// 엔진과의 약속(`unim-voice-api`)과 같은 값을 쓴다.
pub use unim_voice_api::SAMPLE_RATE;

/// 16 kHz mono wav 를 [-1, 1] f32 로 읽는다. 다른 형식은 오류(리샘플은 마이크 캡처 단계에서).
///
/// # Errors
///
/// 실패하면 까닭을 적은 문자열을 돌려준다.
pub fn load_wav_16k_mono(path: &Path) -> Result<Vec<f32>, String> {
    let mut reader =
        hound::WavReader::open(path).map_err(|e| format!("{}: wav 열기 실패: {e}", path.display()))?;
    let spec = reader.spec();
    if spec.sample_rate != SAMPLE_RATE || spec.channels != 1 {
        return Err(format!(
            "{}: 16 kHz mono 만 받는다 (이 파일은 {} Hz, {}채널)",
            path.display(),
            spec.sample_rate,
            spec.channels
        ));
    }
    let pcm: Result<Vec<f32>, _> = match (spec.sample_format, spec.bits_per_sample) {
        (hound::SampleFormat::Float, 32) => reader.samples::<f32>().collect(),
        (hound::SampleFormat::Int, bits @ 8..=32) => {
            let scale = unim_num::i64_to_f32(1i64 << (bits - 1));
            reader.samples::<i32>().map(|s| s.map(|v| unim_num::i32_to_f32(v) / scale)).collect()
        }
        (fmt, bits) => {
            return Err(format!("{}: 지원하지 않는 표본 형식 {fmt:?}/{bits}bit", path.display()))
        }
    };
    pcm.map_err(|e| format!("{}: wav 읽기 실패: {e}", path.display()))
}

/// 인식 전 소리 게이트 기준.
///
/// 인식 모델은 무음·아주 짧은 소리를 받으면 없는 말("시청해 주셔서 감사합니다" 등)을 지어낸다.
/// 그런 구간은 인식기에 넣기 전에 버린다.
#[derive(Debug, Clone, Copy)]
pub struct SpeechGate {
    /// 최소 길이(초).
    pub min_secs: f32,
    /// 최소 RMS(전체 구간 기준, [-1,1] 스케일). 대략 -46 dBFS.
    pub min_rms: f32,
}

impl Default for SpeechGate {
    fn default() -> Self {
        Self { min_secs: 0.3, min_rms: 0.005 }
    }
}

/// 게이트 판정 결과.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum GateVerdict {
    Pass,
    TooShort,
    TooQuiet,
}

impl SpeechGate {
    #[must_use]
    pub fn check(&self, pcm: &[f32]) -> GateVerdict {
        let secs = unim_num::usize_to_f32(pcm.len()) / unim_num::u32_to_f32(SAMPLE_RATE);
        if secs < self.min_secs {
            return GateVerdict::TooShort;
        }
        if rms(pcm) < self.min_rms {
            return GateVerdict::TooQuiet;
        }
        GateVerdict::Pass
    }
}

fn rms(pcm: &[f32]) -> f32 {
    if pcm.is_empty() {
        return 0.0;
    }
    let sum: f64 = pcm.iter().map(|&s| f64::from(s) * f64::from(s)).sum();
    unim_num::f64_to_f32((sum / unim_num::usize_to_f64(pcm.len())).sqrt())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tone(secs: f32, amp: f32) -> Vec<f32> {
        let n = unim_num::f32_to_usize(secs * unim_num::u32_to_f32(SAMPLE_RATE));
        (0..n)
            .map(|i| amp * (unim_num::usize_to_f32(i) * 440.0 * std::f32::consts::TAU / unim_num::u32_to_f32(SAMPLE_RATE)).sin())
            .collect()
    }

    #[test]
    fn gate_rejects_short_and_quiet() {
        let g = SpeechGate::default();
        assert_eq!(g.check(&tone(0.1, 0.3)), GateVerdict::TooShort);
        assert_eq!(g.check(&vec![0.0; SAMPLE_RATE as usize]), GateVerdict::TooQuiet);
        assert_eq!(g.check(&tone(1.0, 0.001)), GateVerdict::TooQuiet);
        assert_eq!(g.check(&tone(1.0, 0.1)), GateVerdict::Pass);
    }

    #[test]
    fn wav_round_trip_and_format_check() {
        let dir = std::env::temp_dir().join(format!("unim-voice-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let write = |name: &str, rate: u32, ch: u16| {
            let p = dir.join(name);
            let spec = hound::WavSpec {
                channels: ch,
                sample_rate: rate,
                bits_per_sample: 16,
                sample_format: hound::SampleFormat::Int,
            };
            let mut w = hound::WavWriter::create(&p, spec).unwrap();
            for s in [0i16, 16384, -16384, 32767] {
                for _ in 0..ch {
                    w.write_sample(s).unwrap();
                }
            }
            w.finalize().unwrap();
            p
        };
        let ok = load_wav_16k_mono(&write("ok.wav", 16_000, 1)).unwrap();
        assert_eq!(ok.len(), 4);
        assert!((ok[1] - 0.5).abs() < 1e-4 && (ok[2] + 0.5).abs() < 1e-4);
        assert!(load_wav_16k_mono(&write("rate.wav", 44_100, 1)).is_err());
        assert!(load_wav_16k_mono(&write("stereo.wav", 16_000, 2)).is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
