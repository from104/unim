//! 엔진 프로그램 쪽.

use std::io::{self, Write};
use std::path::Path;
use std::process::ExitCode;
use std::sync::mpsc::{Receiver, channel};
use std::sync::{Arc, Mutex};

use unim_voice_api::{
    AsrError, CancelToken, DevicePref, Engine, LoadRequest, RecognizeOptions, Recognized, RunPrefs,
    SegmentError, SpeechEngine, Timestamps, Word,
};

use crate::wire::{self, Frame, PROTOCOL, Reply, Request, Span};

enum In {
    Req(Request),
    Audio(Vec<f32>),
    File(Vec<u8>),
}

/// 지금 돌거나 기다리는 인식의 멈춤 표. 읽기 스레드가 `Cancel` 을 받아 켠다.
type Tokens = Arc<Mutex<Vec<(u64, CancelToken)>>>;

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// 표준 입력에서 요청을 받아 엔진을 돌리고 표준 출력으로 답한다. 표준 출력에는 프레임만 나간다 — 로그는 stderr 로 쓴다.
///
/// 표준 입력이 닫히면(서비스가 끝나거나 죽으면) 계산하던 중이라도 곧바로 프로세스를 끝낸다.
///
/// 어느 스레드에서 패닉이 나도 프로세스를 끝낸다. `abort` 가 아니라 `exit` 이라 코어 덤프에 목소리가 남지 않는다.
/// 패닉 문구에는 받아쓴 글이 섞일 수 있어 자리만 적는다.
pub fn serve(engine: &dyn Engine) -> ExitCode {
    std::panic::set_hook(Box::new(|i| {
        if let Some(at) = i.location() {
            let _ = writeln!(io::stderr(), "엔진 패닉: {at}");
        }
        std::process::exit(101);
    }));
    let tokens = Tokens::default();
    let (tx, rx) = channel();
    let t = tokens.clone();
    std::thread::spawn(move || {
        let mut stdin = io::stdin().lock();
        let code = loop {
            let item = match wire::read(&mut stdin, &[wire::JSON, wire::AUDIO, wire::FILE]) {
                Ok(Some(Frame::Audio(a))) => In::Audio(a),
                Ok(Some(Frame::File(f))) => In::File(f),
                Ok(Some(Frame::Json(j))) => match serde_json::from_slice(&j) {
                    Ok(Request::Cancel { id }) => {
                        for (_, token) in lock(&t).iter().filter(|(i, _)| *i == id) {
                            token.cancel();
                        }
                        continue;
                    }
                    Ok(r) => {
                        if let Request::Recognize { id, .. } = r {
                            lock(&t).push((id, CancelToken::new()));
                        }
                        In::Req(r)
                    }
                    Err(e) => {
                        eprintln!("엔진: 모르는 요청 ({e})");
                        break 2;
                    }
                },
                Ok(None) => break 0,
                Err(e) => {
                    eprintln!("엔진: 요청을 읽지 못함 ({e})");
                    break 2;
                }
            };
            if tx.send(item).is_err() {
                break 0;
            }
        };
        std::process::exit(code);
    });
    match run(engine, &rx, &tokens) {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("엔진: 답을 보내지 못함 ({e})");
            ExitCode::FAILURE
        }
    }
}

fn send(r: &Reply) -> io::Result<()> {
    wire::write(&mut io::stdout().lock(), &wire::json(r)?)
}

fn spans(v: Vec<Word>) -> Vec<Span> {
    v.into_iter()
        .map(|w| Span {
            text: w.text,
            t0: w.t0_ms,
            t1: w.t1_ms,
        })
        .collect()
}

fn answer(id: u64, r: Result<Recognized, AsrError>) -> Reply {
    let (error, message) = match r {
        Ok(r) => {
            return Reply::Result {
                id,
                text: r.text,
                compute_ms: r.compute_ms,
                words: spans(r.words),
                segments: spans(r.segments),
                partial: r.partial,
            };
        }
        Err(AsrError::Cancelled) => ("cancelled", String::new()),
        Err(AsrError::Fatal(m)) => ("fatal", m),
        Err(AsrError::Segment(SegmentError::TooShort)) => ("too_short", String::new()),
        Err(AsrError::Segment(SegmentError::TooLong)) => ("too_long", String::new()),
        Err(AsrError::Segment(SegmentError::NoOutput)) => ("no_output", String::new()),
        Err(AsrError::Segment(SegmentError::Lost(m) | SegmentError::Other(m))) => ("segment", m),
    };
    Reply::Failed {
        id,
        error: error.into(),
        message,
    }
}

#[allow(clippy::too_many_lines)] // 요청 종류마다 한 갈래
fn run(engine: &dyn Engine, rx: &Receiver<In>, tokens: &Tokens) -> io::Result<()> {
    send(&Reply::Hello {
        protocol: PROTOCOL,
        engine: engine.id().to_string(),
    })?;
    let mut model: Option<Box<dyn SpeechEngine>> = None;
    let mut pcm = Vec::new();
    let mut data = Vec::new();
    while let Ok(item) = rx.recv() {
        let req = match item {
            In::Audio(a) => {
                pcm = a;
                continue;
            }
            In::File(f) => {
                data.push(f);
                continue;
            }
            In::Req(r) => r,
        };
        match req {
            Request::Load {
                path,
                kind,
                language,
                device,
                files,
            } => {
                model = None; // 옛 모델을 먼저 내려 메모리가 두 배가 되지 않게 한다
                let r = LoadRequest {
                    path: Path::new(&path),
                    kind: kind.as_deref(),
                    language: &language,
                    device: match device.as_str() {
                        "gpu" => DevicePref::Gpu,
                        "cpu" => DevicePref::Cpu,
                        _ => DevicePref::Auto,
                    },
                    data: &data,
                };
                let loaded = if data.len() == files {
                    engine.load(&r)
                } else {
                    Err("모델 파일과 요청이 어긋났다".into())
                };
                data = Vec::new(); // 원본은 더 필요 없다
                send(&match loaded {
                    Ok(m) => {
                        let c = m.capabilities();
                        let backend = m.backend_name();
                        model = Some(m);
                        Reply::Loaded {
                            backend,
                            itn: c.itn,
                            lang_detect: c.lang_detect,
                            languages: c.languages,
                            keywords: c.keywords,
                        }
                    }
                    Err(message) => Reply::LoadFailed { message },
                })?;
            }
            Request::Prefs {
                language,
                itn,
                keywords,
            } => {
                let prefs = RunPrefs {
                    language,
                    itn,
                    keywords,
                };
                let ignored = model
                    .as_mut()
                    .map_or_else(Vec::new, |m| m.set_prefs(&prefs));
                send(&Reply::Prefs { ignored })?;
            }
            Request::Recognize {
                id,
                samples,
                language,
                timestamps,
                no_keywords,
            } => {
                let audio = std::mem::take(&mut pcm);
                let cancel = lock(tokens)
                    .iter()
                    .find(|(i, _)| *i == id)
                    .map(|(_, c)| c.clone());
                let options = RecognizeOptions {
                    language: language.as_deref(),
                    cancel: cancel.as_ref(),
                    timestamps: match timestamps.as_str() {
                        "word" => Timestamps::Word,
                        "segment" => Timestamps::Segment,
                        _ => Timestamps::None,
                    },
                    no_keywords,
                };
                let r = match model.as_mut() {
                    _ if audio.len() != samples => {
                        Err(AsrError::Fatal("소리와 요청이 어긋났다".into()))
                    }
                    Some(m) => m.recognize_with(&audio, &options),
                    None => Err(AsrError::Fatal("모델이 올라가 있지 않다".into())),
                };
                lock(tokens).retain(|(i, _)| *i != id);
                send(&answer(id, r))?;
            }
            Request::Cancel { .. } => {} // 읽기 스레드가 처리한다
        }
    }
    Ok(())
}
