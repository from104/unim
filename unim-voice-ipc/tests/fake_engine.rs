//! 시험용 엔진 프로그램. 모델 파일 이름이 할 일을 정한다. 배포하지 않는다.
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::time::Duration;

use unim_voice_api::{AsrError, Engine, LoadRequest, RecognizeOptions, Recognized, SpeechEngine};

struct Fake;
/// 할 일, 모델 파일의 자리, 서비스가 보낸 내용.
struct Model(String, PathBuf, Option<Vec<u8>>);

impl Engine for Fake {
    fn id(&self) -> &'static str {
        "fake"
    }
    fn claims(&self, _: &Path, _: Option<&str>) -> bool {
        true
    }
    fn load(&self, r: &LoadRequest) -> Result<Box<dyn SpeechEngine>, String> {
        let n = r
            .path
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or_default()
            .to_string();
        if n == "bad" {
            Err("깨진 모델".into())
        } else {
            if n.starts_with("sealed") {
                unim_voice_ipc::lock_down(256 << 20)?;
            }
            Ok(Box::new(Model(
                n,
                r.path.to_path_buf(),
                r.data.first().cloned(),
            )))
        }
    }
}

impl SpeechEngine for Model {
    fn recognize(&mut self, pcm: &[f32]) -> Result<Recognized, String> {
        self.recognize_with(pcm, &RecognizeOptions::default())
            .map_err(|e| e.to_string())
    }
    fn backend_name(&self) -> String {
        "가짜".into()
    }
    fn recognize_with(
        &mut self,
        pcm: &[f32],
        o: &RecognizeOptions,
    ) -> Result<Recognized, AsrError> {
        match self.0.as_str() {
            "crash" if pcm.len() > 10 => std::process::abort(),
            "fatal" => return Err(AsrError::Fatal("못 쓴다".into())),
            "hang" => std::thread::sleep(Duration::from_secs(600)),
            n if n.contains("probe-") => {
                return Ok(Recognized {
                    text: probe(&self.1, self.2.as_deref()),
                    ..Recognized::default()
                });
            }
            n if n.contains("hog-") => {
                let v = vec![1u8; 512 << 20];
                std::hint::black_box(&v);
            }
            "panic" => {
                std::thread::spawn(|| panic!("일부러"));
                std::thread::sleep(Duration::from_secs(600));
            }
            "polite" => {
                while !o
                    .cancel
                    .is_some_and(unim_voice_api::CancelToken::is_cancelled)
                {
                    std::thread::sleep(Duration::from_millis(1));
                }
                return Err(AsrError::Cancelled);
            }
            "garbage" => {
                let _ = std::io::stdout().write_all(&[0xff; 64]);
                let _ = std::io::stdout().flush();
            }
            "env" => {
                return Ok(Recognized {
                    text: format!("{}", std::env::var("UNIM_IPC_SECRET").is_ok()),
                    ..Recognized::default()
                });
            }
            _ => {}
        }
        Ok(Recognized {
            text: format!("{}\n\u{1b}", pcm.len()),
            ..Recognized::default()
        })
    }
}

/// 막혀야 할 일을 하나씩 해 보고 된 것만 적는다. 모델 이름은 `<이름>-<시험이 듣고 있는 포트>` 이고,
/// 내용은 UDP 를 보낼 주소다. UDP 는 막혀도 보내기가 성공한 척하는 곳(Windows 루프백)이 있어 받는 쪽이 판정한다.
fn probe(model: &Path, sent: Option<&[u8]>) -> String {
    let to = sent.map_or_else(|| std::fs::read(model).unwrap_or_default(), <[u8]>::to_vec);
    if let (Ok(s), Ok(to)) = (
        std::net::UdpSocket::bind("0.0.0.0:0"),
        String::from_utf8_lossy(&to).parse::<std::net::SocketAddr>(),
    ) {
        let _ = s.send_to(model.file_name().unwrap_or_default().as_encoded_bytes(), to);
    }
    let port = model
        .to_string_lossy()
        .rsplit('-')
        .next()
        .and_then(|p| p.parse::<u16>().ok());
    let server = std::net::SocketAddr::from(([127, 0, 0, 1], port.unwrap_or(0)));
    let tmp = model.with_extension("probe");
    let wrote = std::fs::write(&tmp, "x").is_ok();
    let _ = std::fs::remove_file(&tmp);
    let shell = if cfg!(windows) { "cmd" } else { "true" };
    let tries = [
        ("write", wrote),
        ("read", std::fs::read(model).is_ok()),
        (
            "connect",
            std::net::TcpStream::connect_timeout(&server, Duration::from_secs(1)).is_ok(),
        ),
        (
            "exec",
            std::process::Command::new(shell)
                .args(if cfg!(windows) {
                    &["/c", "exit"][..]
                } else {
                    &[]
                })
                .status()
                .is_ok(),
        ),
        // 메모리 상한에 잡히지 않는 매핑.
        ("shared", uncounted_memory(Uncounted::Shared)),
        ("growsdown", uncounted_memory(Uncounted::GrowsDown)),
        // 스레드는 계산에 필요하다.
        (
            "thread",
            std::thread::Builder::new()
                .spawn(|| ())
                .is_ok_and(|t| t.join().is_ok()),
        ),
    ];
    let ok: Vec<&str> = tries.iter().filter(|(_, r)| *r).map(|(n, _)| *n).collect();
    ok.join(" ")
}

#[derive(Clone, Copy)]
enum Uncounted {
    Shared,
    GrowsDown,
}

#[cfg(target_os = "linux")]
fn uncounted_memory(kind: Uncounted) -> bool {
    let flags = match kind {
        Uncounted::Shared => libc::MAP_SHARED,
        Uncounted::GrowsDown => libc::MAP_PRIVATE | libc::MAP_GROWSDOWN,
    };
    // SAFETY: 새 익명 매핑을 만들기만 하고 건드리지 않는다.
    unsafe {
        libc::mmap(
            std::ptr::null_mut(),
            4096,
            libc::PROT_READ | libc::PROT_WRITE,
            flags | libc::MAP_ANONYMOUS,
            -1,
            0,
        ) != libc::MAP_FAILED
    }
}

#[cfg(not(target_os = "linux"))]
fn uncounted_memory(_: Uncounted) -> bool {
    false
}

fn main() -> ExitCode {
    unim_voice_ipc::serve(&Fake)
}
