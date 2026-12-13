//! 말 구간 나누기(VAD) — Windows 음성 입력처럼 말하다 짧게 쉬면 그 구간을 떼어 낸다.
//!
//! 에너지(RMS) 기반이다. 20 ms 틀마다 소리 크기를 재서, 잡음 바닥의 몇 배를 넘으면 말로 본다.
//! 잡음 바닥은 말이 아닌 틀로 천천히 따라간다 — 방마다 다른 배경 소음에 맞추려는 것이다.
//!
//! - 말 시작: 말 틀이 `START_FRAMES` 개 이어지면(딸깍 소리 한 번은 무시).
//! - 말 끝: 조용한 틀이 `pause` 만큼 이어지면 구간을 낸다(앞 0.3초·뒤 0.2초 여유 포함).
//! - 너무 긴 말은 `max_segment` 에서 자른다 — 인식 모델의 한 창은 30초 안팎이다.
//! - 마지막 말 뒤로 `idle` 만큼 조용하면 `IdleTimeout` 을 낸다(저절로 끄기).

use crate::audio::SAMPLE_RATE;

const FRAME: usize = (SAMPLE_RATE as usize) / 50; // 20 ms
const START_FRAMES: usize = 3;
const PREROLL_FRAMES: usize = 15; // 0.3 s
const TAIL_FRAMES: usize = 10; // 0.2 s
/// 이보다 작으면 잡음 바닥이 아무리 낮아도 말로 보지 않는다(≈ -42 dBFS).
const MIN_SPEECH_RMS: f32 = 0.008;
/// 말 시작으로 보는 잡음 바닥 배수(≈ +9.5 dB). 말하는 중엔 `STAY_RATIO`(≈ +6 dB)만 넘어도 말로 본다 —
/// 낱말 사이 약한 소리에서 구간이 끊기지 않게 하는 이력(hysteresis).
const START_RATIO: f32 = 3.0;
const STAY_RATIO: f32 = 2.0;
/// 잡음 바닥 추적: 내려갈 땐 빨리, 올라갈 땐 아주 천천히(≈ 4초) — 말소리가 바닥을 끌어올리지 못하게.
const FLOOR_DOWN: f32 = 0.3;
const FLOOR_UP: f32 = 0.005;
/// 말하는 중엔 열 배 더 천천히(≈ 40초) — 긴 말이 바닥을 끌어올려 구간을 끊지 않게.
const FLOOR_UP_IN_SPEECH: f32 = 0.0005;

#[derive(Debug, Clone, Copy)]
pub struct VadConfig {
    /// 이만큼 쉬면 구간을 끊는다.
    pub pause_secs: f32,
    /// 마지막 말 뒤로 이만큼 조용하면 저절로 끈다.
    pub idle_secs: f32,
    /// 한 구간 상한.
    pub max_segment_secs: f32,
}

impl Default for VadConfig {
    fn default() -> Self {
        Self { pause_secs: 2.0, idle_secs: 10.0, max_segment_secs: 25.0 }
    }
}

#[derive(Debug, PartialEq)]
pub enum VadEvent {
    Segment(Vec<f32>),
    IdleTimeout,
}

pub struct Segmenter {
    pause_frames: usize,
    idle_frames: usize,
    max_frames: usize,
    noise_floor: f32,
    /// 틀을 채우다 남은 표본.
    partial: Vec<f32>,
    /// 말 시작 전 여유(최근 틀들).
    preroll: std::collections::VecDeque<Vec<f32>>,
    /// 말 시작 후보로 이어진 말 틀 수.
    onset: usize,
    in_speech: bool,
    segment: Vec<f32>,
    segment_frames: usize,
    silence_run: usize,
    /// 마지막 말(또는 시작) 이후 조용한 틀 수.
    idle_run: usize,
    idle_fired: bool,
}

impl Segmenter {
    pub fn new(cfg: VadConfig) -> Self {
        let frames = |secs: f32| ((secs * 50.0).round() as usize).max(1);
        Self {
            pause_frames: frames(cfg.pause_secs),
            idle_frames: frames(cfg.idle_secs),
            max_frames: frames(cfg.max_segment_secs),
            noise_floor: f32::NAN, // 첫 틀로 정한다
            partial: Vec::with_capacity(FRAME),
            preroll: std::collections::VecDeque::with_capacity(PREROLL_FRAMES + 1),
            onset: 0,
            in_speech: false,
            segment: Vec::new(),
            segment_frames: 0,
            silence_run: 0,
            idle_run: 0,
            idle_fired: false,
        }
    }

    pub fn push(&mut self, samples: &[f32]) -> Vec<VadEvent> {
        let mut out = Vec::new();
        let mut rest = samples;
        while !rest.is_empty() {
            let take = (FRAME - self.partial.len()).min(rest.len());
            self.partial.extend_from_slice(&rest[..take]);
            rest = &rest[take..];
            if self.partial.len() == FRAME {
                let frame = std::mem::replace(&mut self.partial, Vec::with_capacity(FRAME));
                self.frame(frame, &mut out);
            }
        }
        out
    }

    /// 지금 말하는 중으로 보고 있는가(막대 표시용).
    pub fn in_speech(&self) -> bool {
        self.in_speech
    }

    /// 끝낼 때(사용자가 끔) 말하던 중이면 그 구간을 낸다.
    pub fn finish(&mut self) -> Option<Vec<f32>> {
        if !self.in_speech {
            return None;
        }
        self.segment.append(&mut self.partial);
        self.in_speech = false;
        self.segment_frames = 0;
        Some(std::mem::take(&mut self.segment))
    }

    fn frame(&mut self, frame: Vec<f32>, out: &mut Vec<VadEvent>) {
        let rms = (frame.iter().map(|s| s * s).sum::<f32>() / frame.len() as f32).sqrt();
        // 판정은 갱신 전 바닥으로 한다.
        if self.noise_floor.is_nan() {
            self.noise_floor = rms;
        }
        let ratio = if self.in_speech { STAY_RATIO } else { START_RATIO };
        let speech = rms >= (self.noise_floor * ratio).max(MIN_SPEECH_RMS);
        let k = match (rms < self.noise_floor, self.in_speech) {
            (true, _) => FLOOR_DOWN,
            (false, false) => FLOOR_UP,
            (false, true) => FLOOR_UP_IN_SPEECH,
        };
        self.noise_floor += (rms - self.noise_floor) * k;

        if self.in_speech {
            self.segment.extend_from_slice(&frame);
            self.segment_frames += 1;
            if speech {
                self.silence_run = 0;
                self.idle_run = 0;
            } else {
                self.silence_run += 1;
                self.idle_run += 1;
            }
            if self.silence_run >= self.pause_frames {
                // 뒤 여유만 남기고 쉼 부분은 잘라 낸다.
                let cut = (self.silence_run - TAIL_FRAMES.min(self.silence_run)) * FRAME;
                let keep = self.segment.len().saturating_sub(cut);
                self.segment.truncate(keep);
                out.push(VadEvent::Segment(std::mem::take(&mut self.segment)));
                self.in_speech = false;
                self.segment_frames = 0;
                self.silence_run = 0;
            } else if self.segment_frames >= self.max_frames {
                out.push(VadEvent::Segment(std::mem::take(&mut self.segment)));
                self.segment_frames = 0;
            }
            return;
        }

        self.preroll.push_back(frame);
        if self.preroll.len() > PREROLL_FRAMES {
            self.preroll.pop_front();
        }
        if speech {
            self.onset += 1;
            if self.onset >= START_FRAMES {
                self.in_speech = true;
                self.idle_run = 0;
                self.idle_fired = false;
                self.silence_run = 0;
                self.onset = 0;
                for f in self.preroll.drain(..) {
                    self.segment.extend_from_slice(&f);
                }
                self.segment_frames = self.segment.len() / FRAME;
            }
        } else {
            self.onset = 0;
            self.idle_run += 1;
            if self.idle_run >= self.idle_frames && !self.idle_fired {
                self.idle_fired = true;
                out.push(VadEvent::IdleTimeout);
            }
        }
    }
}

/// 파일 전체를 구간으로 나눈다(저절로 끄기는 무시).
pub fn split(pcm: &[f32], cfg: VadConfig) -> Vec<Vec<f32>> {
    let mut seg = Segmenter::new(VadConfig { idle_secs: f32::INFINITY, ..cfg });
    let mut out: Vec<Vec<f32>> = seg
        .push(pcm)
        .into_iter()
        .filter_map(|e| match e {
            VadEvent::Segment(s) => Some(s),
            VadEvent::IdleTimeout => None,
        })
        .collect();
    out.extend(seg.finish());
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tone(secs: f32, amp: f32) -> Vec<f32> {
        let n = (secs * SAMPLE_RATE as f32) as usize;
        (0..n).map(|i| amp * (i as f32 * 0.07).sin()).collect()
    }
    fn quiet(secs: f32) -> Vec<f32> {
        // 아주 약한 잡음(바닥 추적용)
        let n = (secs * SAMPLE_RATE as f32) as usize;
        (0..n).map(|i| 0.001 * ((i * 7919 % 13) as f32 / 13.0 - 0.5)).collect()
    }
    /// 시험은 기본값과 무관하게 쉼 0.8초로 본다.
    fn cfg() -> VadConfig {
        VadConfig { pause_secs: 0.8, ..Default::default() }
    }
    fn secs(s: &[f32]) -> f32 {
        s.len() as f32 / SAMPLE_RATE as f32
    }

    #[test]
    fn two_phrases_split_on_pause() {
        let mut pcm = quiet(0.5);
        pcm.extend(tone(1.0, 0.2));
        pcm.extend(quiet(1.5));
        pcm.extend(tone(1.5, 0.2));
        pcm.extend(quiet(1.5));
        let segs = split(&pcm, cfg());
        assert_eq!(segs.len(), 2, "{:?}", segs.iter().map(|s| secs(s)).collect::<Vec<_>>());
        // 말 1.0초 + 앞 여유 ≤0.3 + 뒤 여유 0.2
        assert!((1.0..=1.6).contains(&secs(&segs[0])), "{}", secs(&segs[0]));
        assert!((1.5..=2.1).contains(&secs(&segs[1])), "{}", secs(&segs[1]));
    }

    #[test]
    fn steady_hum_above_min_level_is_not_speech() {
        // 실측 녹음처럼 배경 잡음이 0.012 로 MIN_SPEECH_RMS 보다 큰 경우.
        let hum = |s: f32| tone(s, 0.012 * std::f32::consts::SQRT_2);
        let mut pcm = hum(1.5);
        pcm.extend(tone(1.0, 0.2));
        pcm.extend(hum(1.5));
        pcm.extend(tone(1.0, 0.2));
        pcm.extend(hum(1.5));
        assert_eq!(split(&pcm, cfg()).len(), 2);
    }

    #[test]
    fn short_pause_keeps_one_segment() {
        let mut pcm = quiet(0.3);
        pcm.extend(tone(1.0, 0.2));
        pcm.extend(quiet(0.6)); // 쉼 0.6 < 0.8
        pcm.extend(tone(1.0, 0.2));
        pcm.extend(quiet(1.0));
        assert_eq!(split(&pcm, cfg()).len(), 1);
    }

    #[test]
    fn click_is_not_speech_and_silence_times_out() {
        let mut seg = Segmenter::new(VadConfig { idle_secs: 2.0, ..Default::default() });
        let mut pcm = quiet(0.5);
        pcm.extend(tone(0.04, 0.5)); // 40 ms 딸깍 = 2틀 < START_FRAMES
        pcm.extend(quiet(2.0));
        let ev = seg.push(&pcm);
        assert_eq!(ev, vec![VadEvent::IdleTimeout]);
        assert_eq!(seg.finish(), None);
    }

    #[test]
    fn finish_flushes_unfinished_speech() {
        let mut seg = Segmenter::new(VadConfig::default());
        let mut pcm = quiet(0.3);
        pcm.extend(tone(0.7, 0.2));
        assert!(seg.push(&pcm).is_empty());
        let s = seg.finish().expect("말하던 구간");
        assert!(secs(&s) >= 0.7);
    }

    #[test]
    fn long_speech_is_cut_at_max() {
        let cfg = VadConfig { max_segment_secs: 2.0, ..Default::default() };
        let mut pcm = quiet(0.2);
        pcm.extend(tone(5.0, 0.2));
        pcm.extend(quiet(1.0));
        let segs = split(&pcm, cfg);
        assert!(segs.len() >= 3, "{}", segs.len());
        assert!(segs.iter().all(|s| secs(s) <= 2.3));
    }
}
