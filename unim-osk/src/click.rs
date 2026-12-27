//! 누름 소리: 짧은 딸깍 소리를 메모리에서 만든다.

/// 8 kHz 8비트 모노, 20 ms.
pub fn wav() -> Vec<u8> {
    const RATE: u32 = 8000;
    const SAMPLES: u32 = RATE / 50;
    let mut out = Vec::with_capacity(44 + SAMPLES as usize);
    out.extend_from_slice(b"RIFF");
    out.extend_from_slice(&(36 + SAMPLES).to_le_bytes());
    out.extend_from_slice(b"WAVEfmt ");
    out.extend_from_slice(&16_u32.to_le_bytes());
    out.extend_from_slice(&1_u16.to_le_bytes()); // PCM
    out.extend_from_slice(&1_u16.to_le_bytes()); // 모노
    out.extend_from_slice(&RATE.to_le_bytes());
    out.extend_from_slice(&RATE.to_le_bytes()); // 초당 바이트
    out.extend_from_slice(&1_u16.to_le_bytes());
    out.extend_from_slice(&8_u16.to_le_bytes());
    out.extend_from_slice(b"data");
    out.extend_from_slice(&SAMPLES.to_le_bytes());
    for i in 0..SAMPLES {
        let t = unim_num::u32_to_f32(i) / unim_num::u32_to_f32(RATE);
        let fade = (-t * 250.0).exp();
        let v = (t * 1100.0 * std::f32::consts::TAU).sin() * fade;
        out.push(unim_num::f32_to_u8(128.0 + v * 90.0));
    }
    out
}
