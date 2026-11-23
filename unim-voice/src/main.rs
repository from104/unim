//! unim-voice — UNIM 온디바이스 음성 입력.
//!
//! 2단계(최소판): wav 파일 → 인식 → (선택) 포커스된 입력칸에 커밋.
//! 마이크 캡처·`org.atit.unim.Voice` D-Bus 서비스·단축키는 3~4단계(voice-input-plan.md §3).
//!
//! **커밋은 `--commit` 을 줄 때만 한다.** 채점처럼 여러 파일을 돌릴 때 그때 쓰던 입력칸에
//! 문장이 줄줄이 들어가지 않게 하려는 기본값이다.

mod asr;
mod audio;
mod model_path;
mod postprocess;
mod vocab;

use std::path::PathBuf;
use std::process::ExitCode;

use clap::Parser;

use asr::{Asr, BackendChoice};
use audio::{GateVerdict, SpeechGate, SAMPLE_RATE};

#[derive(Parser, Debug)]
#[command(name = "unim-voice", version, about = "UNIM on-device voice input")]
struct Cli {
    /// 인식할 16 kHz mono wav (여러 개 가능)
    #[arg(long = "wav", required = true)]
    wavs: Vec<PathBuf>,
    /// 모델 파일 (기본: ~/.local/share/unim/models/ → /usr/share/unim/models/ 에서 찾음)
    #[arg(long)]
    model: Option<PathBuf>,
    /// 연산 장치
    #[arg(long, value_enum, default_value_t = BackendChoice::Auto)]
    backend: BackendChoice,
    /// 단어목록 프롬프트를 직접 준다 (기본: ~/.config/unim/voice-vocabulary.yaml)
    #[arg(long, conflicts_with = "no_vocab")]
    prompt: Option<String>,
    /// 단어목록을 쓰지 않는다
    #[arg(long)]
    no_vocab: bool,
    /// 채점용 TSV(`파일\tRTF\t결과`)로 출력한다 (results/cer2.py 입력 형식)
    #[arg(long)]
    tsv: bool,
    /// 결과를 데몬을 거쳐 포커스된 입력칸에 커밋한다 (CommitExternalText)
    #[arg(long)]
    commit: bool,
    /// transcribe.cpp·ggml 진단 로그를 stderr 로 보인다 (기본: 끔)
    #[arg(long)]
    verbose: bool,
}

fn main() -> ExitCode {
    let cli = Cli::parse();
    match run(cli) {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("unim-voice: {e}");
            ExitCode::FAILURE
        }
    }
}

fn run(cli: Cli) -> Result<(), String> {
    let model = model_path::resolve(cli.model.as_deref())?;
    let prompt = match (cli.no_vocab, cli.prompt) {
        (true, _) => None,
        (false, Some(p)) => Some(p),
        (false, None) => vocab::default_prompt(),
    };
    eprintln!(
        "unim-voice: 모델 {} 로드 중 (단어목록 {}자)…",
        model.display(),
        prompt.as_deref().map_or(0, |p| p.chars().count())
    );
    if !cli.verbose {
        transcribe_cpp::disable_logging();
    }
    let mut asr = Asr::load(&model, cli.backend, prompt)?;
    eprintln!("unim-voice: 준비됨 (backend={})", asr.backend_name);

    let gate = SpeechGate::default();
    let runtime = if cli.commit {
        Some(
            tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .map_err(|e| format!("tokio 런타임 생성 실패: {e}"))?,
        )
    } else {
        None
    };

    for path in &cli.wavs {
        let pcm = audio::load_wav_16k_mono(path)?;
        let secs = pcm.len() as f32 / SAMPLE_RATE as f32;
        let name = path.file_name().map_or_else(|| path.display().to_string(), |n| n.to_string_lossy().into());

        let (text, rtf) = match gate.check(&pcm) {
            GateVerdict::Pass => {
                let r = asr.recognize(&pcm)?;
                let text = postprocess::clean(&r.text);
                let text = if postprocess::is_hallucination(&text) {
                    eprintln!("unim-voice: {name}: 지어낸 문장으로 보고 버림 ({}자)", text.chars().count());
                    String::new()
                } else {
                    text
                };
                (text, r.compute_ms / 1000.0 / secs.max(f32::EPSILON))
            }
            v => {
                eprintln!("unim-voice: {name}: 소리 게이트에서 버림 ({v:?}, {secs:.2}초)");
                (String::new(), 0.0)
            }
        };

        if cli.tsv {
            println!("{name}\t{rtf:.4}\t{text}");
        } else {
            println!("{text}");
        }

        if let (Some(rt), false) = (&runtime, text.is_empty()) {
            match rt.block_on(commit(&text)) {
                Ok(true) => eprintln!("unim-voice: {name}: 커밋함 ({}자)", text.chars().count()),
                Ok(false) => eprintln!(
                    "unim-voice: {name}: 데몬이 커밋을 거부함 (포커스된 입력칸 없음·비밀번호 칸 등)"
                ),
                Err(e) => return Err(e),
            }
        }
    }
    Ok(())
}

async fn commit(text: &str) -> Result<bool, String> {
    let client = unim_dbus::client::UnimClient::connect()
        .await
        .map_err(|e| format!("데몬에 연결하지 못함: {e}"))?;
    let im = client.input_method().await.map_err(|e| format!("데몬에 연결하지 못함: {e}"))?;
    im.commit_external_text(text, "voice").await.map_err(|e| {
        if e.to_string().contains("UnknownMethod") {
            "실행 중인 UNIM 데몬이 CommitExternalText 를 모른다 — 데몬을 새 버전으로 바꿔야 한다".to_string()
        } else {
            format!("CommitExternalText 실패: {e}")
        }
    })
}
