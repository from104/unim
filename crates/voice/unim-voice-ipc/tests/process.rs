//! 진짜 프로세스를 띄워 고장을 하나씩 낸다.
use std::path::Path;
use std::time::{Duration, Instant};

use unim_voice_api::{
    AsrError, CancelToken, DevicePref, LoadRequest, RecognizeOptions, SegmentError, SpeechEngine,
};
use unim_voice_ipc::{Limits, ProcessEngine};

const FAST: Limits = Limits {
    start: Duration::from_secs(10),
    load: Duration::from_secs(10),
    recognize: Duration::from_millis(400),
    per_audio: 0,
    cancel: Duration::from_millis(200),
};

fn load(id: &'static str, model: &str) -> Result<Box<dyn SpeechEngine>, String> {
    start(id, model, None, FAST)
}

fn start(
    id: &'static str,
    model: &str,
    sealed: Option<&'static [&'static str]>,
    limits: Limits,
) -> Result<Box<dyn SpeechEngine>, String> {
    let e = ProcessEngine {
        id,
        program: "x",
        extensions: &[],
        sealed,
        limits,
    };
    let r = LoadRequest {
        path: Path::new(model),
        kind: None,
        language: "ko",
        device: DevicePref::Cpu,
        data: &[],
    };
    // 다른 기계(Windows VM)로 옮겨 돌릴 때는 자리를 알려 준다.
    let program = std::env::var_os("UNIM_IPC_FAKE_ENGINE")
        .unwrap_or_else(|| env!("CARGO_BIN_EXE_unim-voice-ipc-fake-engine").into());
    e.load_from(Path::new(&program), &r)
}

#[test]
fn recognizes_and_strips_control_characters() {
    let mut m = load("fake", "ok").unwrap();
    assert_eq!(m.backend_name(), "가짜");
    assert_eq!(m.recognize(&[0.0; 5]).unwrap().text, "5 ");
    // 파이프 버퍼(64 KiB)보다 훨씬 큰 60초 소리
    assert_eq!(m.recognize(&vec![0.1; 960_000]).unwrap().text, "960000 ");
    assert!(matches!(
        m.recognize_with(&vec![0.0; 5_000_000], &RecognizeOptions::default()),
        Err(AsrError::Segment(SegmentError::TooLong))
    ));
}

#[test]
fn load_errors_and_wrong_program() {
    assert_eq!(load("fake", "bad").err().unwrap(), "깨진 모델");
    assert!(load("other", "ok").err().unwrap().contains("맞지 않는"));
}

#[test]
fn crash_loses_one_segment_then_restarts() {
    let mut m = load("fake", "crash").unwrap();
    for _ in 0..2 {
        assert!(matches!(
            m.recognize_with(&[0.0; 20], &RecognizeOptions::default()),
            Err(AsrError::Segment(_))
        ));
        assert_eq!(m.recognize(&[0.0; 5]).unwrap().text, "5 ", "다시 떠야 한다");
    }
    // 잇달아 세 번이면 그만 띄운다
    for _ in 0..3 {
        assert!(matches!(
            m.recognize_with(&[0.0; 20], &RecognizeOptions::default()),
            Err(AsrError::Segment(_))
        ));
    }
    assert!(matches!(
        m.recognize_with(&[0.0; 5], &RecognizeOptions::default()),
        Err(AsrError::Fatal(_))
    ));
}

#[test]
fn panic_on_any_thread_ends_the_engine() {
    let mut m = load("fake", "panic").unwrap();
    let t = Instant::now();
    assert!(matches!(
        m.recognize_with(&[0.0; 5], &RecognizeOptions::default()),
        Err(AsrError::Segment(_))
    ));
    assert!(
        t.elapsed() < Duration::from_millis(350),
        "시간 제한이 아니라 죽음으로 알아야 한다"
    );
}

#[test]
fn hang_and_garbage_are_cut_off() {
    for model in ["hang", "garbage"] {
        let mut m = load("fake", model).unwrap();
        let t = Instant::now();
        assert!(
            matches!(
                m.recognize_with(&[0.0; 5], &RecognizeOptions::default()),
                Err(AsrError::Segment(_))
            ),
            "{model}"
        );
        assert!(t.elapsed() < Duration::from_secs(5), "{model}");
    }
}

#[test]
fn cancel_works_even_if_the_engine_ignores_it() {
    for model in ["polite", "hang"] {
        let mut m = load("fake", model).unwrap();
        let c = CancelToken::new();
        let c2 = c.clone();
        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(100));
            c2.cancel();
        });
        let t = Instant::now();
        let o = RecognizeOptions {
            cancel: Some(&c),
            ..RecognizeOptions::default()
        };
        assert_eq!(
            m.recognize_with(&[0.0; 5], &o),
            Err(AsrError::Cancelled),
            "{model}"
        );
        assert!(t.elapsed() < Duration::from_secs(2), "{model}");
    }
}

#[test]
fn repeated_fatal_answers_stop_the_restarts() {
    let mut m = load("fake", "fatal").unwrap();
    for _ in 0..3 {
        assert!(m.recognize(&[0.0]).unwrap_err().contains("못 쓴다"));
    }
    assert!(m.recognize(&[0.0]).unwrap_err().contains("잇달아"));
}

#[test]
fn environment_is_not_inherited() {
    // SAFETY: 이 시험 파일에서 환경을 바꾸는 곳은 여기뿐이고 값을 읽는 곳은 자식 프로세스다.
    unsafe { std::env::set_var("UNIM_IPC_SECRET", "1") };
    assert_eq!(
        load("fake", "env").unwrap().recognize(&[0.0]).unwrap().text,
        "false"
    );
}

#[test]
fn sealed_engine_can_only_compute() {
    let server = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = server.local_addr().unwrap().port();
    let udp = std::net::UdpSocket::bind("127.0.0.1:0").unwrap();
    udp.set_read_timeout(Some(Duration::from_millis(500)))
        .unwrap();
    // 다른 기계로 나가는지 볼 때는 그 기계의 `주소:포트` 를 준다. 그때는 그쪽에서 받은 것을 본다.
    let elsewhere = std::env::var("UNIM_IPC_UDP").ok();
    let to = elsewhere
        .clone()
        .unwrap_or_else(|| udp.local_addr().unwrap().to_string());
    let arrived = || udp.recv(&mut [0; 64]).is_ok();
    // AppContainer 안에서는 막힌 연결이 바로 거부되지 않고 제한 시간까지 기다릴 수 있다.
    let slow = Limits {
        recognize: Duration::from_secs(20),
        ..FAST
    };
    let run = |name: &str, sealed| {
        // 사용자의 파일 노릇도 한다.
        let model = std::env::temp_dir().join(format!("{name}-{port}"));
        std::fs::write(&model, &to).unwrap();
        let r = start("fake", model.to_str().unwrap(), sealed, slow)
            .and_then(|mut m| m.recognize(&[0.0]))
            .map(|r| r.text);
        std::fs::remove_file(model).unwrap();
        r
    };
    assert_eq!(
        run("probe", None).unwrap(),
        if cfg!(target_os = "linux") {
            "write read connect exec shared growsdown thread"
        } else {
            "write read connect exec thread"
        },
        "막지 않으면 다 된다"
    );
    assert_eq!(arrived(), elsewhere.is_none());
    assert_eq!(run("sealed-probe", Some(&[])).unwrap(), "thread");
    assert!(!arrived(), "UDP 가 새어 나왔다");
    assert!(
        run("sealed-hog", Some(&[])).is_err(),
        "메모리 상한을 넘으면 엔진만 죽는다"
    );
    if cfg!(windows) {
        assert!(
            run("sealed-probe", None).is_err(),
            "AppContainer 밖에서는 올리지 않는다"
        );
    }
}
