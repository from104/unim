//! 말 구간 나누기(VAD) — Windows 음성 입력처럼 말하다 짧게 쉬면 그 구간을 떼어 낸다.
//!
//! 에너지(RMS) 기반이다. 20 ms 틀마다 소리 크기를 재서, 잡음 바닥의 몇 배를 넘으면 말로 본다.
//! 잡음 바닥은 말이 아닌 틀로 천천히 따라간다 — 방마다 다른 배경 소음에 맞추려는 것이다.
//!
//! - 말 시작: 말 틀이 `START_FRAMES` 개 이어지면(딸깍 소리 한 번은 무시).
//! - 말 끝: 조용한 틀이 `pause` 만큼 이어지면 구간을 낸다(앞 0.3초·뒤 0.2초 여유 포함).
//! - 너무 긴 말은 `max_segment` 에서 자른다 — 인식 모델의 한 창은 30초 안팎이다.
//! - 마지막 말 뒤로 `idle` 만큼 조용하면 `IdleTimeout` 을 낸다(저절로 끄기). `None` 이면 내지 않는다.
//!
//! 구간마다 원본에서의 위치(`Span`, 표본 번호)를 붙인다. 원본의 첫 표본 번호는 `Segmenter::new` 의
//! `origin` 이다 — 녹음을 이어서 할 때 앞 녹음의 길이를 넘기면 시각이 원본 전체 기준으로 이어진다.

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

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct VadConfig {
    /// 이만큼 쉬면 구간을 끊는다.
    pub pause_secs: f32,
    /// 마지막 말 뒤로 이만큼 조용하면 저절로 끈다. `None` 이면 끄지 않는다.
    pub idle_secs: Option<f32>,
    /// 한 구간 상한.
    pub max_segment_secs: f32,
}

impl Default for VadConfig {
    fn default() -> Self {
        Self { pause_secs: 2.0, idle_secs: Some(10.0), max_segment_secs: 25.0 }
    }
}

/// 원본에서의 구간 위치. 표본 번호(16 kHz)이며 `end` 는 들지 않는다.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Span {
    pub start: u64,
    pub end: u64,
}

impl Span {
    /// 표본 수.
    #[must_use]
    pub fn len(&self) -> u64 {
        self.end - self.start
    }
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.end == self.start
    }
    /// 시작 시각(ms).
    #[must_use]
    pub fn start_ms(&self) -> u64 {
        self.start * 1000 / u64::from(SAMPLE_RATE)
    }
    /// 끝 시각(ms).
    #[must_use]
    pub fn end_ms(&self) -> u64 {
        self.end * 1000 / u64::from(SAMPLE_RATE)
    }
}

/// 구간이 끊긴 까닭.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Cut {
    /// 말이 쉬어서.
    Pause,
    /// 한 구간 상한에 닿아서. 말은 다음 구간으로 이어진다.
    Forced,
    /// 끝냈을 때(`finish`) 말하던 중이어서.
    End,
}

/// 떼어 낸 말 구간 하나.
#[derive(Debug, Clone, PartialEq)]
pub struct Segment {
    pub span: Span,
    pub cut: Cut,
    /// 구간의 표본. 길이는 `span.len()` 과 같다.
    pub pcm: Vec<f32>,
}

#[derive(Debug, PartialEq)]
pub enum VadEvent {
    Segment(Segment),
    IdleTimeout,
}

pub struct Segmenter {
    pause_frames: usize,
    idle_frames: Option<usize>,
    max_frames: usize,
    noise_floor: f32,
    /// 채우는 중인 틀의 첫 표본 번호(원본 기준).
    pos: u64,
    /// 틀을 채우다 남은 표본.
    partial: Vec<f32>,
    /// 말 시작 전 여유(최근 틀들).
    preroll: std::collections::VecDeque<Vec<f32>>,
    /// 말 시작 후보로 이어진 말 틀 수.
    onset: usize,
    in_speech: bool,
    segment: Vec<f32>,
    /// `segment` 의 첫 표본 번호(원본 기준).
    segment_start: u64,
    segment_frames: usize,
    /// 지금 구간에 든 말 틀 수. 0 이면 쉼으로 끊을 때 구간을 내지 않는다(`prime` 직후 조용한 경우).
    speech_frames: usize,
    silence_run: usize,
    /// 마지막 말(또는 시작) 이후 조용한 틀 수.
    idle_run: usize,
    idle_fired: bool,
}

impl Segmenter {
    /// `origin` 은 처음 `push` 하는 표본의 원본 표본 번호다(처음부터면 0).
    #[must_use]
    pub fn new(cfg: VadConfig, origin: u64) -> Self {
        let frames = |secs: f32| unim_num::f32_to_usize((secs * 50.0).round()).max(1);
        Self {
            pause_frames: frames(cfg.pause_secs),
            idle_frames: cfg.idle_secs.filter(|s| s.is_finite()).map(frames),
            max_frames: frames(cfg.max_segment_secs),
            noise_floor: f32::NAN, // 첫 틀로 정한다
            pos: origin,
            partial: Vec::with_capacity(FRAME),
            preroll: std::collections::VecDeque::with_capacity(PREROLL_FRAMES + 1),
            onset: 0,
            in_speech: false,
            segment: Vec::new(),
            segment_start: origin,
            segment_frames: 0,
            speech_frames: 0,
            silence_run: 0,
            idle_run: 0,
            idle_fired: false,
        }
    }

    /// 이어서 하기용: `pcm`(원본에서 `origin` 바로 앞의 소리)으로 잡음 바닥만 배운다. 구간은 내지
    /// 않고 표본 번호도 움직이지 않는다. `in_speech` 이면 말하는 중 상태로 시작한다 — 끊긴 말의
    /// 뒷부분이 말 시작 판정(`START_FRAMES`)을 기다리지 않고 바로 구간에 들어간다.
    ///
    /// 바닥은 `push` 와 같은 규칙(말하는 중이면 더 천천히 오름)으로 배운다. 아직 바닥이 없으면 `pcm` 의
    /// 가장 조용한 틀로 시작한다 — 말소리로 시작하는 조각이 바닥을 말 크기로 올려 두지 않게.
    pub fn prime(&mut self, pcm: &[f32], in_speech: bool) {
        let levels: Vec<f32> = pcm.as_chunks::<FRAME>().0.iter().map(|f| rms(f)).collect();
        if self.noise_floor.is_nan() {
            if let Some(min) = levels.iter().copied().reduce(f32::min) {
                self.noise_floor = min;
            }
        }
        // 구간·위치는 건드리지 않고 말/쉼 판정만 따라간다.
        let (mut speaking, mut onset, mut silence) = (self.in_speech, 0, 0);
        for r in levels {
            let ratio = if speaking { STAY_RATIO } else { START_RATIO };
            let speech = r >= (self.noise_floor * ratio).max(MIN_SPEECH_RMS);
            self.track_floor(r, speaking);
            if speaking {
                silence = if speech { 0 } else { silence + 1 };
                if silence >= self.pause_frames {
                    speaking = false;
                    silence = 0;
                }
            } else if speech {
                onset += 1;
                if onset >= START_FRAMES {
                    speaking = true;
                    onset = 0;
                }
            } else {
                onset = 0;
            }
        }
        if in_speech && !self.in_speech {
            self.in_speech = true;
            self.onset = 0;
            self.silence_run = 0;
            self.idle_run = 0;
            self.idle_fired = false;
            self.preroll.clear();
            self.segment.clear();
            self.segment_start = self.pos;
            self.segment_frames = 0;
            self.speech_frames = 0;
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
                let start = self.pos;
                self.pos += FRAME as u64;
                self.frame(frame, start, &mut out);
            }
        }
        out
    }

    /// 지금 말하는 중으로 보고 있는가(막대 표시용).
    #[must_use]
    pub fn in_speech(&self) -> bool {
        self.in_speech
    }

    /// 지금까지 받은 표본 다음의 원본 표본 번호(`origin` + 받은 표본 수).
    #[must_use]
    pub fn position(&self) -> u64 {
        self.pos + self.partial.len() as u64
    }

    /// 끝낼 때(사용자가 끔) 말하던 중이면 그 구간을 낸다(`Cut::End`).
    pub fn finish(&mut self) -> Option<Segment> {
        if !self.in_speech {
            return None;
        }
        self.pos += self.partial.len() as u64;
        self.segment.append(&mut self.partial);
        self.in_speech = false;
        self.segment_frames = 0;
        let had_speech = std::mem::take(&mut self.speech_frames) > 0;
        let seg = self.take_segment(self.segment.len(), Cut::End);
        had_speech.then_some(seg)
    }

    /// `segment` 의 앞 `keep` 표본을 구간으로 내보낸다. 다음 구간은 그 바로 뒤에서 시작한다.
    fn take_segment(&mut self, keep: usize, cut: Cut) -> Segment {
        self.segment.truncate(keep);
        let pcm = std::mem::take(&mut self.segment);
        let span = Span { start: self.segment_start, end: self.segment_start + pcm.len() as u64 };
        self.segment_start = span.end;
        Segment { span, cut, pcm }
    }

    fn track_floor(&mut self, rms: f32, in_speech: bool) {
        if self.noise_floor.is_nan() {
            self.noise_floor = rms;
        }
        let k = match (rms < self.noise_floor, in_speech) {
            (true, _) => FLOOR_DOWN,
            (false, false) => FLOOR_UP,
            (false, true) => FLOOR_UP_IN_SPEECH,
        };
        self.noise_floor += (rms - self.noise_floor) * k;
    }

    fn frame(&mut self, frame: Vec<f32>, frame_start: u64, out: &mut Vec<VadEvent>) {
        let rms = rms(&frame);
        // 판정은 갱신 전 바닥으로 한다.
        if self.noise_floor.is_nan() {
            self.noise_floor = rms;
        }
        let ratio = if self.in_speech { STAY_RATIO } else { START_RATIO };
        let speech = rms >= (self.noise_floor * ratio).max(MIN_SPEECH_RMS);
        self.track_floor(rms, self.in_speech);

        if self.in_speech {
            self.segment.extend_from_slice(&frame);
            self.segment_frames += 1;
            if speech {
                self.silence_run = 0;
                self.idle_run = 0;
                self.speech_frames += 1;
            } else {
                self.silence_run += 1;
                self.idle_run += 1;
            }
            if self.silence_run >= self.pause_frames {
                // 뒤 여유만 남기고 쉼 부분은 잘라 낸다.
                let cut = (self.silence_run - TAIL_FRAMES.min(self.silence_run)) * FRAME;
                let keep = self.segment.len().saturating_sub(cut);
                let seg = self.take_segment(keep, Cut::Pause);
                // 말 틀이 하나도 없던 구간(이어서 하기 직후 조용함)은 무음이라 내지 않는다.
                if std::mem::take(&mut self.speech_frames) > 0 {
                    out.push(VadEvent::Segment(seg));
                }
                self.segment.clear();
                self.segment_start = frame_start + FRAME as u64;
                self.in_speech = false;
                self.segment_frames = 0;
                self.silence_run = 0;
            } else if self.segment_frames >= self.max_frames {
                let keep = self.segment.len();
                let seg = self.take_segment(keep, Cut::Forced);
                if std::mem::take(&mut self.speech_frames) > 0 {
                    out.push(VadEvent::Segment(seg));
                }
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
                // 여유 틀들은 이 틀까지 이어져 있다.
                self.segment_start = frame_start + FRAME as u64 - (self.preroll.len() * FRAME) as u64;
                for f in self.preroll.drain(..) {
                    self.segment.extend_from_slice(&f);
                }
                self.segment_frames = self.segment.len() / FRAME;
                self.speech_frames = START_FRAMES;
            }
        } else {
            self.onset = 0;
            self.idle_run += 1;
            if self.idle_frames.is_some_and(|n| self.idle_run >= n) && !self.idle_fired {
                self.idle_fired = true;
                out.push(VadEvent::IdleTimeout);
            }
        }
    }
}

fn rms(frame: &[f32]) -> f32 {
    (frame.iter().map(|s| s * s).sum::<f32>() / unim_num::usize_to_f32(frame.len())).sqrt()
}

/// 파일 전체를 구간으로 나눈다(저절로 끄기는 무시). 위치는 `pcm` 처음부터 센다.
#[must_use]
pub fn split_segments(pcm: &[f32], cfg: VadConfig) -> Vec<Segment> {
    let mut seg = Segmenter::new(VadConfig { idle_secs: None, ..cfg }, 0);
    let mut out: Vec<Segment> = seg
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

/// 파일 전체를 구간으로 나눠 표본만 돌려준다.
#[must_use]
pub fn split(pcm: &[f32], cfg: VadConfig) -> Vec<Vec<f32>> {
    split_segments(pcm, cfg).into_iter().map(|s| s.pcm).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tone(secs: f32, amp: f32) -> Vec<f32> {
        let n = unim_num::f32_to_usize(secs * unim_num::u32_to_f32(SAMPLE_RATE));
        (0..n).map(|i| amp * (unim_num::usize_to_f32(i) * 0.07).sin()).collect()
    }
    fn quiet(secs: f32) -> Vec<f32> {
        // 아주 약한 잡음(바닥 추적용)
        let n = unim_num::f32_to_usize(secs * unim_num::u32_to_f32(SAMPLE_RATE));
        (0..n).map(|i| 0.001 * (unim_num::usize_to_f32(i * 7919 % 13) / 13.0 - 0.5)).collect()
    }
    /// 시험은 기본값과 무관하게 쉼 0.8초로 본다.
    fn cfg() -> VadConfig {
        VadConfig { pause_secs: 0.8, ..Default::default() }
    }
    fn secs(s: &[f32]) -> f32 {
        unim_num::usize_to_f32(s.len()) / unim_num::u32_to_f32(SAMPLE_RATE)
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
        let mut seg = Segmenter::new(VadConfig { idle_secs: Some(2.0), ..Default::default() }, 0);
        let mut pcm = quiet(0.5);
        pcm.extend(tone(0.04, 0.5)); // 40 ms 딸깍 = 2틀 < START_FRAMES
        pcm.extend(quiet(2.0));
        let ev = seg.push(&pcm);
        assert_eq!(ev, vec![VadEvent::IdleTimeout]);
        assert_eq!(seg.finish(), None);
    }

    #[test]
    fn finish_flushes_unfinished_speech() {
        let mut seg = Segmenter::new(VadConfig::default(), 0);
        let mut pcm = quiet(0.3);
        pcm.extend(tone(0.7, 0.2));
        assert_eq!(seg.push(&pcm), [] as [crate::vad::VadEvent; 0]);
        let s = seg.finish().expect("말하던 구간");
        assert!(secs(&s.pcm) >= 0.7);
        assert_eq!(s.cut, Cut::End);
        assert_eq!(s.span.len(), s.pcm.len() as u64);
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

    #[test]
    fn spans_point_into_the_original() {
        let mut pcm = quiet(0.5);
        pcm.extend(tone(1.0, 0.2));
        pcm.extend(quiet(1.5));
        pcm.extend(tone(1.5, 0.2));
        pcm.extend(quiet(1.5));
        for s in split_segments(&pcm, cfg()) {
            assert_eq!(s.cut, Cut::Pause);
            assert_eq!(s.span.len(), s.pcm.len() as u64);
            assert_eq!(&pcm[usize::try_from(s.span.start).unwrap_or(usize::MAX)..usize::try_from(s.span.end).unwrap_or(usize::MAX)], &s.pcm[..]);
        }
    }

    #[test]
    fn origin_shifts_spans() {
        let mut pcm = quiet(0.5);
        pcm.extend(tone(1.0, 0.2));
        pcm.extend(quiet(1.5));
        let base = split_segments(&pcm, cfg());
        let mut seg = Segmenter::new(VadConfig { idle_secs: None, ..cfg() }, 160_000);
        let ev = seg.push(&pcm);
        let VadEvent::Segment(s) = &ev[0] else { panic!("{ev:?}") };
        assert_eq!(s.span.start, base[0].span.start + 160_000);
        assert_eq!(s.span.end, base[0].span.end + 160_000);
        assert_eq!(seg.position(), 160_000 + pcm.len() as u64);
    }

    #[test]
    fn forced_cuts_are_contiguous() {
        let cfg = VadConfig { max_segment_secs: 2.0, ..Default::default() };
        let mut pcm = quiet(0.2);
        pcm.extend(tone(5.0, 0.2));
        pcm.extend(quiet(1.0));
        let segs = split_segments(&pcm, cfg);
        assert!(segs.iter().any(|s| s.cut == Cut::Forced));
        for w in segs.windows(2) {
            if w[0].cut == Cut::Forced {
                assert_eq!(w[0].span.end, w[1].span.start);
            }
        }
    }

    #[test]
    fn no_idle_never_times_out() {
        let mut seg = Segmenter::new(VadConfig { idle_secs: None, ..Default::default() }, 0);
        assert_eq!(seg.push(&quiet(30.0)), [] as [crate::vad::VadEvent; 0]);
    }

    #[test]
    fn prime_resumes_mid_speech() {
        // 앞 녹음 끝에 말하던 중이었다면, 이어지는 말은 첫 틀부터 구간에 든다.
        let mut seg = Segmenter::new(VadConfig { idle_secs: None, ..cfg() }, 48_000);
        seg.prime(&quiet(1.0), true);
        assert!(seg.in_speech());
        let mut pcm = tone(0.5, 0.2);
        pcm.extend(quiet(1.5));
        let ev = seg.push(&pcm);
        let VadEvent::Segment(s) = &ev[0] else { panic!("{ev:?}") };
        assert_eq!(s.span.start, 48_000);
        assert!(secs(&s.pcm) >= 0.5);
    }

    #[test]
    fn prime_learns_floor_without_events() {
        // 큰 웅웅거림으로 바닥을 배워 두면 같은 웅웅거림은 말이 아니다.
        let hum = |s: f32| tone(s, 0.05);
        let mut seg = Segmenter::new(VadConfig { idle_secs: None, ..cfg() }, 0);
        seg.prime(&hum(3.0), false);
        assert!(!seg.in_speech());
        assert_eq!(seg.push(&hum(2.0)), [] as [crate::vad::VadEvent; 0]);
        assert!(!seg.in_speech());
        assert_eq!(seg.position(), 32_000);
    }

    #[test]
    fn prime_with_speech_tail_does_not_swallow_next_words() {
        // 앞 녹음이 말하는 중에 끝났고, prime 에 그 말소리를 넣는다. 이어지는 같은 크기의 말이 구간에 다 든다.
        let mut tail = quiet(0.5);
        tail.extend(tone(1.0, 0.2));
        let mut seg = Segmenter::new(VadConfig { idle_secs: None, ..cfg() }, 0);
        seg.prime(&tail, true);
        let mut pcm = tone(1.5, 0.2);
        pcm.extend(quiet(1.5));
        let ev = seg.push(&pcm);
        let VadEvent::Segment(s) = &ev[0] else { panic!("{ev:?}") };
        assert_eq!(s.span.start, 0);
        assert!(secs(&s.pcm) >= 1.5, "{}", secs(&s.pcm));
    }

    #[test]
    fn prime_in_speech_then_silence_emits_nothing() {
        let mut seg = Segmenter::new(VadConfig { idle_secs: None, ..cfg() }, 0);
        seg.prime(&quiet(1.0), true);
        let mut all = quiet(2.0);
        assert_eq!(seg.push(&all), [] as [crate::vad::VadEvent; 0]);
        assert!(!seg.in_speech());
        // 그 뒤 말은 원래 위치로 잡힌다(앞 여유는 앞 무음으로 들어간다).
        let mut pcm = tone(1.0, 0.2);
        pcm.extend(quiet(1.5));
        let ev = seg.push(&pcm);
        all.extend(pcm);
        let VadEvent::Segment(s) = &ev[0] else { panic!("{ev:?}") };
        assert_eq!(&all[usize::try_from(s.span.start).unwrap_or(usize::MAX)..usize::try_from(s.span.end).unwrap_or(usize::MAX)], &s.pcm[..]);
        let mut seg = Segmenter::new(VadConfig::default(), 0);
        seg.prime(&quiet(0.5), true);
        assert_eq!(seg.finish(), None);
    }
}
