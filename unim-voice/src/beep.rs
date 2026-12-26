//! 음성 켜기·끄기 신호음. Linux 는 `unim_dbus::beep` 그대로, Windows 는 같은 음높이·길이의 두 음을
//! 메모리 WAV 로 만들어 `PlaySoundW(SND_MEMORY)` 로 낸다. 그 밖의 플랫폼은 소리를 내지 않는다.

/// `start` 가 참이면 시작음(낮음→높음), 거짓이면 끝음. `wait_done` 이면 소리가 끝난 뒤 돌아온다.
#[cfg(unix)]
pub fn announce_voice(start: bool, wait_done: bool) {
    unim_dbus::beep::announce_voice(start, wait_done);
}

/// Windows: 시작음은 호출한 스레드에서 끝까지 울린 뒤 돌아온다(마이크를 열기 전에 끝나야 녹음에 안 섞인다).
/// 끝음은 따로 띄운 스레드에서 울려 바로 돌아온다.
#[cfg(windows)]
pub fn announce_voice(start: bool, wait_done: bool) {
    let wav = tones(start);
    if wait_done {
        play_blocking(&wav);
    } else {
        let _ = std::thread::Builder::new()
            .name("unim-voice-beep".into())
            .spawn(move || play_blocking(&wav));
    }
}

#[cfg(windows)]
fn play_blocking(wav: &[u8]) {
    use windows::core::PCWSTR;
    use windows::Win32::Media::Audio::{PlaySoundW, SND_MEMORY, SND_NODEFAULT};
    // SND_MEMORY 이고 SND_ASYNC 가 아니니 재생이 끝나야 돌아온다 — `wav` 는 그동안 살아 있다.
    unsafe {
        let _ = PlaySoundW(
            PCWSTR(wav.as_ptr().cast()),
            None,
            SND_MEMORY | SND_NODEFAULT,
        );
    }
}

#[cfg(not(any(unix, windows)))]
pub fn announce_voice(_start: bool, _wait_done: bool) {}

// 음높이·길이는 `unim_dbus::beep` 와 같다(G5 → D6, 80 ms 두 음 사이 25 ms).
#[cfg(any(windows, test))]
const VOICE_TONE_MS: u32 = 80;
#[cfg(any(windows, test))]
const VOICE_GAP_MS: u32 = 25;
#[cfg(any(windows, test))]
const VOICE_LOW_HZ: f32 = 784.0;
#[cfg(any(windows, test))]
const VOICE_HIGH_HZ: f32 = 1175.0;
#[cfg(any(windows, test))]
const WAV_RATE: u32 = 16_000;

#[cfg(any(windows, test))]
fn tones(start: bool) -> Vec<u8> {
    let f = if start {
        [VOICE_LOW_HZ, VOICE_HIGH_HZ]
    } else {
        [VOICE_HIGH_HZ, VOICE_LOW_HZ]
    };
    synth_seq(&f, VOICE_TONE_MS, VOICE_GAP_MS)
}

#[cfg(any(windows, test))]
fn ms_to_samples(ms: u32) -> u32 {
    WAV_RATE * ms / 1000
}

/// 사인파 여러 음을 사이 공백과 함께 이은 16-bit mono PCM WAV(앞뒤 5 ms 페이드).
#[cfg(any(windows, test))]
fn synth_seq(freqs: &[f32], tone_ms: u32, gap_ms: u32) -> Vec<u8> {
    let count = u32::try_from(freqs.len()).unwrap_or(u32::MAX);
    let tone = ms_to_samples(tone_ms);
    let gap = ms_to_samples(gap_ms);
    let fade = ms_to_samples(5).max(1);
    let total = tone * count + gap * count.saturating_sub(1);
    let data_bytes = total * 2;
    let mut buf = Vec::with_capacity(44 + data_bytes as usize);
    buf.extend_from_slice(b"RIFF");
    buf.extend_from_slice(&(36 + data_bytes).to_le_bytes());
    buf.extend_from_slice(b"WAVEfmt ");
    buf.extend_from_slice(&16u32.to_le_bytes());
    buf.extend_from_slice(&1u16.to_le_bytes()); // PCM
    buf.extend_from_slice(&1u16.to_le_bytes()); // mono
    buf.extend_from_slice(&WAV_RATE.to_le_bytes());
    buf.extend_from_slice(&(WAV_RATE * 2).to_le_bytes());
    buf.extend_from_slice(&2u16.to_le_bytes());
    buf.extend_from_slice(&16u16.to_le_bytes());
    buf.extend_from_slice(b"data");
    buf.extend_from_slice(&data_bytes.to_le_bytes());
    for (k, &hz) in freqs.iter().enumerate() {
        if k > 0 {
            buf.resize(buf.len() + gap as usize * 2, 0);
        }
        for i in 0..tone {
            let env = (unim_num::u32_to_f32(i.min(tone - 1 - i)) / unim_num::u32_to_f32(fade)).min(1.0);
            let s =
                (2.0 * std::f32::consts::PI * hz * unim_num::u32_to_f32(i) / unim_num::u32_to_f32(WAV_RATE)).sin() * 0.35 * env;
            buf.extend_from_slice(&unim_num::f32_to_i16(s * f32::from(i16::MAX)).to_le_bytes());
        }
    }
    buf
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 두 음 + 사이 공백 = 헤더 44 바이트 + 표본 × 2.
    #[test]
    fn wav_has_expected_size_and_header() {
        let wav = tones(true);
        let samples = ms_to_samples(VOICE_TONE_MS) * 2 + ms_to_samples(VOICE_GAP_MS);
        assert_eq!(u32::try_from(wav.len()).unwrap_or(u32::MAX), 44 + samples * 2);
        assert_eq!(&wav[..4], b"RIFF");
        assert_eq!(&wav[8..16], b"WAVEfmt ");
        assert_eq!(
            u32::from_le_bytes(wav[4..8].try_into().unwrap()),
            u32::try_from(wav.len()).unwrap_or(u32::MAX) - 8
        );
        assert_eq!(tones(true).len(), tones(false).len());
        assert_ne!(
            tones(true),
            tones(false),
            "시작음과 끝음은 높낮이 순서가 다르다"
        );
    }
}
