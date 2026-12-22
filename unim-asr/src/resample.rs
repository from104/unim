//! 마이크 소리를 엔진 입력(16 kHz mono f32)으로 바꾸기.
//!
//! UNIM 은 녹음 프로그램(Linux)과 WASAPI 자동 변환(Windows)이 16 kHz 를 바로 주므로 쓰지 않는다. 장치의
//! 표본률 그대로 받는 앱이 쓴다. 채널은 평균으로 섞고, 창 씌운 sinc 보간으로 표본률을 바꾼다. 줄일 때는
//! 차단 주파수를 새 나이퀴스트 아래로 내려 겹침(aliasing)을 막는다. 조각으로 나눠 넣어도 한 번에 넣은
//! 것과 같은 결과가 나온다.

use crate::audio::SAMPLE_RATE;

/// 보간 창의 반폭(입력 표본 수, 차단 주파수 1 기준). 클수록 정확하고 느리다.
const HALF_TAPS: f64 = 16.0;
/// 줄일 때 차단 주파수를 새 나이퀴스트의 이만큼으로 둔다(전이 대역 여유).
const ROLLOFF: f64 = 0.95;
/// 커널 표의 입력 표본 한 칸당 점 수. 그 사이는 선형 보간한다(표본마다 sin·cos 를 다시 셈하지 않게).
const OVERSAMPLE: f64 = 512.0;

/// 표본률·채널 바꾸개. `push` 로 넣고 `finish` 로 남은 표본을 꺼낸다.
pub struct Resampler {
    channels: usize,
    /// 입력 표본 간격 / 출력 표본 간격(= 원래 표본률 / 16 kHz)
    ratio: f64,
    /// 정규화한 차단 주파수(입력 표본률 기준, 1 = 나이퀴스트)
    cutoff: f64,
    /// 보간 창 반폭(입력 표본 수)
    half: f64,
    /// 커널 값 `kernel(i / OVERSAMPLE)`, i = 0..
    table: std::sync::Arc<[f32]>,
    /// 섞은 mono 입력 중 아직 필요한 부분
    hist: Vec<f32>,
    /// `hist[0]` 의 입력 표본 번호
    base: u64,
    /// 다음에 낼 출력 표본 번호
    next_out: u64,
    /// 넣은 mono 표본 수
    total_in: u64,
    /// 채널을 다 못 채운 끝 조각(interleaved)
    carry: Vec<f32>,
}

impl Resampler {
    /// `src_rate` Hz, `channels` 채널 interleaved f32 를 받는다. 채널이 0 이면 1 로 본다.
    #[must_use]
    pub fn new(src_rate: u32, channels: u16) -> Self {
        let ratio = f64::from(src_rate.max(1)) / f64::from(SAMPLE_RATE);
        let cutoff = if ratio > 1.0 { ROLLOFF / ratio } else { 1.0 };
        let half = (HALF_TAPS / cutoff).ceil();
        let n = unim_num::f64_to_usize(half * OVERSAMPLE) + 2;
        let table = (0..n).map(|i| unim_num::f64_to_f32(kernel(unim_num::usize_to_f64(i) / OVERSAMPLE, cutoff, half))).collect();
        Self {
            channels: channels.max(1) as usize,
            ratio,
            cutoff,
            half,
            table,
            hist: Vec::new(),
            base: 0,
            next_out: 0,
            total_in: 0,
            carry: Vec::new(),
        }
    }

    /// 바꿀 일이 없다(16 kHz mono).
    fn passthrough(&self) -> bool {
        self.channels == 1 && self.ratio.to_bits() == 1.0_f64.to_bits() // 정확히 같은 표본율일 때만(비율은 정수 나눗셈이라 정확)
    }

    /// interleaved 표본을 넣고 지금 낼 수 있는 16 kHz mono 표본을 받는다.
    pub fn push(&mut self, interleaved: &[f32]) -> Vec<f32> {
        if self.passthrough() {
            self.total_in += interleaved.len() as u64;
            return interleaved.to_vec();
        }
        self.carry.extend_from_slice(interleaved);
        let whole = self.carry.len() / self.channels * self.channels;
        let ch = unim_num::usize_to_f32(self.channels);
        let mono = self.carry[..whole].chunks_exact(self.channels).map(|f| f.iter().sum::<f32>() / ch);
        self.hist.extend(mono);
        self.total_in += (whole / self.channels) as u64;
        self.carry.drain(..whole);
        self.drain(false)
    }

    /// 남은 표본을 모두 낸다(뒤는 무음으로 채워 보간한다). 그 뒤에 다시 넣으면 새 소리로 본다.
    pub fn finish(&mut self) -> Vec<f32> {
        if self.passthrough() {
            self.total_in = 0;
            return Vec::new();
        }
        let out = self.drain(true);
        *self = Self::new_like(self);
        out
    }

    fn new_like(o: &Self) -> Self {
        Self {
            channels: o.channels,
            ratio: o.ratio,
            cutoff: o.cutoff,
            half: o.half,
            table: o.table.clone(),
            hist: Vec::new(),
            base: 0,
            next_out: 0,
            total_in: 0,
            carry: Vec::new(),
        }
    }

    /// 낼 수 있는 출력 표본을 계산한다. `flush` 면 입력 끝 뒤를 무음으로 보고 끝까지 낸다.
    fn drain(&mut self, flush: bool) -> Vec<f32> {
        let end = self.base + self.hist.len() as u64;
        // 입력 길이에 맞는 출력 수(반올림)
        let last_out = unim_num::f64_to_u64((unim_num::u64_to_f64(self.total_in) / self.ratio).round());
        let mut out = Vec::new();
        loop {
            if flush && self.next_out >= last_out {
                break;
            }
            let t = unim_num::u64_to_f64(self.next_out) * self.ratio;
            if !flush && t + self.half >= unim_num::u64_to_f64(end) {
                break;
            }
            out.push(self.at(t));
            self.next_out += 1;
        }
        // 다음 출력에 필요 없는 앞부분을 버린다.
        let need_from = unim_num::f64_to_u64((unim_num::u64_to_f64(self.next_out) * self.ratio - self.half).floor().max(0.0));
        if need_from > self.base {
            let drop = (usize::try_from(need_from - self.base).unwrap_or(usize::MAX)).min(self.hist.len());
            self.hist.drain(..drop);
            self.base += drop as u64;
        }
        out
    }

    /// 입력 위치 `t`(입력 표본 번호, 소수)의 보간값.
    fn at(&self, t: f64) -> f32 {
        let lo = unim_num::f64_to_u64((t - self.half).ceil().max(0.0));
        let hi = unim_num::f64_to_u64((t + self.half).floor());
        let mut acc = 0.0f64;
        let mut i = lo.max(self.base);
        let end = self.base + self.hist.len() as u64;
        while i <= hi && i < end {
            let x = unim_num::u64_to_f64(i) - t;
            acc += f64::from(self.hist[usize::try_from(i - self.base).unwrap_or(usize::MAX)]) * self.kernel(x);
            i += 1;
        }
        unim_num::f64_to_f32(acc)
    }

    /// 표에서 커널 값을 읽는다(선형 보간).
    fn kernel(&self, x: f64) -> f64 {
        let p = x.abs() * OVERSAMPLE;
        let i = unim_num::f64_to_usize(p);
        if i + 1 >= self.table.len() {
            return 0.0;
        }
        let f = unim_num::f64_to_f32(p - unim_num::usize_to_f64(i));
        f64::from(self.table[i] * (1.0 - f) + self.table[i + 1] * f)
    }
}

/// 창 씌운 sinc. 차단 주파수만큼 넓히고 크기를 맞춘다.
fn kernel(x: f64, cutoff: f64, half: f64) -> f64 {
    if x.abs() >= half {
        return 0.0;
    }
    let w = f64::midpoint(1.0, (std::f64::consts::PI * x / half).cos());
    let y = cutoff * x;
    let sinc = if y == 0.0 { 1.0 } else { (std::f64::consts::PI * y).sin() / (std::f64::consts::PI * y) };
    cutoff * sinc * w
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sine(rate: u32, hz: f32, secs: f32) -> Vec<f32> {
        let n = unim_num::f32_to_usize(unim_num::u32_to_f32(rate) * secs);
        (0..n).map(|i| (2.0 * std::f32::consts::PI * hz * unim_num::usize_to_f32(i) / unim_num::u32_to_f32(rate)).sin() * 0.5).collect()
    }

    fn zero_crossings(s: &[f32]) -> usize {
        s.windows(2).filter(|w| (w[0] < 0.0) != (w[1] < 0.0)).count()
    }

    fn rms(s: &[f32]) -> f32 {
        (s.iter().map(|x| x * x).sum::<f32>() / unim_num::usize_to_f32(s.len())).sqrt()
    }

    fn run(r: &mut Resampler, input: &[f32], chunk: usize) -> Vec<f32> {
        let mut out = Vec::new();
        for c in input.chunks(chunk) {
            out.extend(r.push(c));
        }
        out.extend(r.finish());
        out
    }

    #[test]
    fn passthrough_at_16k_mono() {
        let s = sine(16_000, 440.0, 0.1);
        let mut r = Resampler::new(16_000, 1);
        assert_eq!(run(&mut r, &s, 333), s);
    }

    #[test]
    fn downsamples_48k_keeping_pitch_and_level() {
        let s = sine(48_000, 1000.0, 1.0);
        let mut r = Resampler::new(48_000, 1);
        let out = run(&mut r, &s, 4800);
        assert_eq!(out.len(), 16_000);
        // 1 kHz 1초 → 영점 교차 약 2000 번
        let zc = unim_num::usize_to_f32(zero_crossings(&out[200..15_800])) / (15_600.0 / 16_000.0);
        assert!((zc - 2000.0).abs() < 10.0, "{zc}");
        let level = rms(&out[200..15_800]);
        assert!((level - 0.5 / std::f32::consts::SQRT_2).abs() < 0.01, "{level}");
    }

    #[test]
    fn removes_tones_above_new_nyquist() {
        // 48 kHz 의 12 kHz 소리는 16 kHz 로 줄이면 남으면 안 된다(남으면 4 kHz 로 접혀 들린다).
        let s = sine(48_000, 12_000.0, 0.5);
        let mut r = Resampler::new(48_000, 1);
        let out = run(&mut r, &s, 1000);
        assert!(rms(&out[200..out.len() - 200]) < 0.01, "{}", rms(&out[200..out.len() - 200]));
    }

    #[test]
    fn upsamples_8k() {
        let s = sine(8_000, 500.0, 1.0);
        let mut r = Resampler::new(8_000, 1);
        let out = run(&mut r, &s, 77);
        assert_eq!(out.len(), 16_000);
        let zc = unim_num::usize_to_f32(zero_crossings(&out[200..15_800])) / (15_600.0 / 16_000.0);
        assert!((zc - 1000.0).abs() < 10.0, "{zc}");
    }

    #[test]
    fn stereo_is_averaged() {
        let l = sine(44_100, 300.0, 0.2);
        let inter: Vec<f32> = l.iter().flat_map(|&x| [x, -x]).collect();
        let mut r = Resampler::new(44_100, 2);
        let out = run(&mut r, &inter, 1001); // 홀수 조각 — 채널이 조각 사이로 갈린다
        assert!(out.iter().all(|x| x.abs() < 1e-6));
    }

    #[test]
    fn chunking_does_not_change_output() {
        let s = sine(44_100, 700.0, 0.5);
        let a = run(&mut Resampler::new(44_100, 1), &s, s.len());
        let b = run(&mut Resampler::new(44_100, 1), &s, 123);
        assert_eq!(a.len(), b.len());
        assert!(a.iter().zip(&b).all(|(x, y)| (x - y).abs() < 1e-6));
        assert_eq!(a.len(), unim_num::f64_to_usize((unim_num::usize_to_f64(s.len()) / (44_100.0 / 16_000.0)).round()));
    }

    #[test]
    fn finish_resets_for_reuse() {
        let s = sine(48_000, 1000.0, 0.1);
        let mut r = Resampler::new(48_000, 1);
        let a = run(&mut r, &s, 480);
        let b = run(&mut r, &s, 480);
        assert_eq!(a, b);
    }
}
