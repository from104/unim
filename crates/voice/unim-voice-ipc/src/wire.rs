//! 프레임: `길이(u32 LE) | 종류(u8) | 본문`. 길이는 본문 바이트 수다.
//!
//! 종류 [`JSON`] 의 본문은 UTF-8 JSON 메시지, [`AUDIO`] 의 본문은 16 kHz mono `f32` LE 표본이고,
//! [`FILE`] 의 본문은 모델 파일 하나다. 소리는 바로 뒤의 [`Request::Recognize`] 가, 파일은 [`Request::Load`] 가 쓴다.

use std::io::{self, Read, Write};

use serde::{Deserialize, Serialize};

/// 규약 버전. 뜻이 바뀌면 올린다. 필드 추가는 `#[serde(default)]` 로 하고 올리지 않는다.
pub const PROTOCOL: u32 = 1;
pub const JSON: u8 = 1;
pub const AUDIO: u8 = 2;
pub const FILE: u8 = 3;
/// JSON 본문 상한(1 MiB).
pub const MAX_JSON: usize = 1 << 20;
/// 소리 본문 상한(16 MiB = 약 262초).
pub const MAX_AUDIO: usize = 16 << 20;
/// 모델 파일 하나의 상한(256 MiB).
pub const MAX_FILE: usize = 256 << 20;

/// 서비스 → 엔진.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Request {
    Load {
        path: String,
        #[serde(default)]
        kind: Option<String>,
        language: String,
        /// `auto`·`gpu`·`cpu`
        device: String,
        /// 바로 앞에 보낸 파일 프레임 수. 0 이면 엔진이 `path` 를 읽는다.
        #[serde(default)]
        files: usize,
    },
    Prefs {
        #[serde(default)]
        language: Option<String>,
        #[serde(default)]
        itn: Option<bool>,
        #[serde(default)]
        keywords: Vec<String>,
    },
    Recognize {
        id: u64,
        /// 바로 앞 소리 프레임의 표본 수. 다르면 어긋난 것이다.
        samples: usize,
        #[serde(default)]
        language: Option<String>,
        /// `none`·`segment`·`word`
        #[serde(default)]
        timestamps: String,
        #[serde(default)]
        no_keywords: bool,
    },
    Cancel {
        id: u64,
    },
}

/// 엔진 → 서비스.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Reply {
    /// 띄우자마자 한 번 보낸다.
    Hello {
        protocol: u32,
        engine: String,
    },
    Loaded {
        backend: String,
        #[serde(default)]
        itn: bool,
        #[serde(default)]
        lang_detect: bool,
        #[serde(default)]
        languages: Vec<String>,
        #[serde(default)]
        keywords: bool,
    },
    LoadFailed {
        message: String,
    },
    Prefs {
        #[serde(default)]
        ignored: Vec<String>,
    },
    Result {
        id: u64,
        text: String,
        #[serde(default)]
        compute_ms: f32,
        #[serde(default)]
        words: Vec<Span>,
        #[serde(default)]
        segments: Vec<Span>,
        #[serde(default)]
        partial: bool,
    },
    Failed {
        id: u64,
        /// `cancelled`·`too_short`·`too_long`·`no_output`·`segment`·`fatal`
        error: String,
        #[serde(default)]
        message: String,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Span {
    pub text: String,
    pub t0: u32,
    pub t1: u32,
}

/// 받은 프레임.
#[derive(Debug, PartialEq)]
pub enum Frame {
    Json(Vec<u8>),
    Audio(Vec<f32>),
    File(Vec<u8>),
}

fn bad(m: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, m)
}

/// 프레임 하나를 읽는다. 깨끗이 끝났으면 `None`. `kinds` 에 없는 종류는 본문을 읽기 전에 거절한다.
///
/// # Errors
/// 상한을 넘는 길이, 받지 않는 종류, 중간에 끊긴 프레임.
pub fn read(r: &mut impl Read, kinds: &[u8]) -> io::Result<Option<Frame>> {
    let mut head = [0u8; 5];
    let mut got = 0;
    while got < head.len() {
        match r.read(&mut head[got..]) {
            Ok(0) if got == 0 => return Ok(None),
            Ok(0) => return Err(io::ErrorKind::UnexpectedEof.into()),
            Ok(n) => got += n,
            Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
            Err(e) => return Err(e),
        }
    }
    let len = u32::from_le_bytes([head[0], head[1], head[2], head[3]]) as usize;
    if !kinds.contains(&head[4]) {
        return Err(bad("받지 않는 프레임 종류"));
    }
    let max = match head[4] {
        JSON => MAX_JSON,
        AUDIO => MAX_AUDIO,
        FILE => MAX_FILE,
        _ => return Err(bad("모르는 프레임 종류")),
    };
    if len > max {
        return Err(bad("프레임이 너무 크다"));
    }
    // 길이만 큰 가짜 머리글에 메모리를 미리 내주지 않는다 — 실제로 온 만큼만 는다.
    let mut body = Vec::new();
    r.take(len as u64).read_to_end(&mut body)?;
    if body.len() != len {
        return Err(io::ErrorKind::UnexpectedEof.into());
    }
    match head[4] {
        JSON => return Ok(Some(Frame::Json(body))),
        FILE => return Ok(Some(Frame::File(body))),
        _ => {}
    }
    let (samples, rest) = body.as_chunks::<4>();
    if !rest.is_empty() {
        return Err(bad("소리 프레임 길이가 4의 배수가 아니다"));
    }
    Ok(Some(Frame::Audio(
        samples.iter().map(|b| f32::from_le_bytes(*b)).collect(),
    )))
}

/// 머리글을 붙인 바이트. 한 번에 쓰도록 이어 붙인다.
fn frame(kind: u8, max: usize, body: &[u8]) -> io::Result<Vec<u8>> {
    let len = u32::try_from(body.len())
        .ok()
        .filter(|_| body.len() <= max)
        .ok_or_else(|| bad("보낼 프레임이 너무 크다"))?;
    let mut v = Vec::with_capacity(5 + body.len());
    v.extend_from_slice(&len.to_le_bytes());
    v.push(kind);
    v.extend_from_slice(body);
    Ok(v)
}

/// JSON 메시지 프레임.
///
/// # Errors
/// 상한을 넘을 때.
pub fn json(m: &impl Serialize) -> io::Result<Vec<u8>> {
    frame(JSON, MAX_JSON, &serde_json::to_vec(m)?)
}

/// 소리 프레임. 수가 아닌 표본(NaN·무한대)은 0 으로 바꾼다.
///
/// # Errors
/// 상한을 넘을 때.
pub fn audio(pcm: &[f32]) -> io::Result<Vec<u8>> {
    let body: Vec<u8> = pcm
        .iter()
        .flat_map(|s| if s.is_finite() { *s } else { 0.0 }.to_le_bytes())
        .collect();
    frame(AUDIO, MAX_AUDIO, &body)
}

/// 모델 파일 프레임.
///
/// # Errors
/// 상한을 넘을 때.
pub fn file(bytes: &[u8]) -> io::Result<Vec<u8>> {
    frame(FILE, MAX_FILE, bytes)
}

/// 프레임을 쓰고 비운다.
///
/// # Errors
/// 파이프가 닫혔을 때.
pub fn write(w: &mut impl Write, bytes: &[u8]) -> io::Result<()> {
    w.write_all(bytes)?;
    w.flush()
}

#[cfg(test)]
mod tests {
    use super::*;

    const ALL: &[u8] = &[JSON, AUDIO, FILE];

    #[test]
    fn frames_round_trip() {
        let m = Request::Cancel { id: 7 };
        let mut b = json(&m).unwrap();
        b.extend(audio(&[0.5, f32::NAN, -1.0]).unwrap());
        let mut r = &b[..];
        let Some(Frame::Json(j)) = read(&mut r, ALL).unwrap() else {
            panic!()
        };
        assert_eq!(serde_json::from_slice::<Request>(&j).unwrap(), m);
        assert_eq!(
            read(&mut r, ALL).unwrap(),
            Some(Frame::Audio(vec![0.5, 0.0, -1.0]))
        );
        assert_eq!(read(&mut r, ALL).unwrap(), None);
    }

    #[test]
    fn hostile_frames_are_errors() {
        for b in [
            &[0xff, 0xff, 0xff, 0xff, JSON][..], // 4 GiB 라고 우긴다
            &[1, 0, 0, 0, 9, 0],                 // 모르는 종류
            &[9, 0, 0, 0, JSON, b'{'],           // 끊김
            &[3, 0, 0, 0, AUDIO, 0, 0, 0],       // 표본이 쪼개짐
            &[1, 0],                             // 머리글이 끊김
        ] {
            assert!(read(&mut &b[..], ALL).is_err(), "{b:?}");
        }
        let mut r = &file(b"x").unwrap()[..];
        assert!(read(&mut r, &[JSON]).is_err());
        assert_eq!(r, b"x", "본문은 읽지 않는다");
        assert!(audio(&vec![0.0; MAX_AUDIO / 4 + 1]).is_err());
    }
}
