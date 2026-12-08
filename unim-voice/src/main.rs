//! unim-voice — UNIM 온디바이스 음성 입력.
//!
//! - 파일 모드(`--wav`): wav 파일 → 인식 → (선택) 포커스된 입력칸에 커밋. `--segment` 면 말 구간으로
//!   나눠 하나씩 인식한다(상주 모드와 같은 방식 — 짧은 구간 정확도 측정용).
//! - 상주 모드(`--serve`): D-Bus 서비스 `org.atit.unim.Voice` — 마이크로 듣고 쉼마다 커밋(serve.rs).
//!
//! 단축키·트레이·설정은 4단계(voice-input-plan.md §3).
//!
//! **커밋은 `--commit` 을 줄 때만 한다.** 채점처럼 여러 파일을 돌릴 때 그때 쓰던 입력칸에
//! 문장이 줄줄이 들어가지 않게 하려는 기본값이다.
//!
//! **Windows(S0 탐침)**: `--wav`·`--list-devices`·`--probe-hotkey` 만 된다. 상주 모드·마이크·D-Bus 커밋은
//! `cfg(unix)` (docs/dev/architecture/voice-windows-port-plan.md §3.2). Windows `--wav` 는 결과를 표준 출력으로만 낸다.

// Windows 탐침 빌드에서는 상주 모드·마이크 캡처가 빠져, 그쪽에서만 쓰는 항목이 안 쓰인 채 남는다.
// Linux 빌드에는 적용되지 않아 그대로 엄격하다.
#![cfg_attr(windows, allow(dead_code))]
// as_chunks 는 Rust 1.88 부터라 MSRV(1.78) 에선 chunks_exact 를 쓴다.
#![allow(clippy::chunks_exact_to_as_chunks)]

mod asr;
mod audio;
#[cfg(unix)]
mod capture;
mod download;
#[cfg(windows)]
mod hotkey;
mod model_path;
mod pipeline;
mod postprocess;
#[cfg(unix)]
mod serve;
mod vad;
mod vocab;

use std::path::PathBuf;
use std::process::ExitCode;

use clap::Parser;

use asr::{Asr, BackendChoice};
use audio::{SpeechGate, SAMPLE_RATE};
use unim::config::{VoiceBackend, VoiceModel};
use unim::voice_models::uses_gpu;
use vad::VadConfig;

#[derive(Parser, Debug)]
#[command(name = "unim-voice", version, about = "UNIM on-device voice input")]
struct Cli {
    /// 인식할 16 kHz mono wav (여러 개 가능)
    #[arg(long = "wav", num_args = 1.., required_unless_present_any = ["serve", "list_devices", "probe_hotkey", "download_model"], conflicts_with_all = ["serve", "list_devices", "probe_hotkey", "download_model"])]
    wavs: Vec<PathBuf>,
    /// 이 컴퓨터의 GPU 를 한 줄씩(`gpu\t<종류>\t<이름>`) 내고, 마지막에 자동일 때 쓸 장치(`auto\tgpu|cpu`)를
    /// 출력하고 끝낸다 (설정 화면용; GPU 가 없으면 `auto\tcpu` 한 줄)
    #[arg(long, conflicts_with = "serve")]
    list_devices: bool,
    /// 받을 수 있는 모델(whisper-turbo · qwen3-asr-0.6b)을 내려받는다. 진행은 표준 출력의 탭 구분 줄
    /// (`start`·`progress`·`verify`·`done`·`error`)로 알린다 — 설정 앱·`unim-cli voice model download` 가 읽는다.
    /// 동의는 호출한 쪽이 받는다. 중단된 `.part` 는 이어 받는다.
    #[arg(long = "download-model", value_name = "ID", conflicts_with_all = ["serve", "probe_hotkey"])]
    download_model: Option<String>,
    /// (Windows 전용) 전역 단축키 Ctrl+Alt+Space 를 등록해 보고 곧 해제한다 — 다른 앱과 겹치는지 시험
    #[arg(long, conflicts_with = "serve")]
    probe_hotkey: bool,
    /// 상주 모드: D-Bus 서비스 org.atit.unim.Voice 로 마이크 입력을 받는다
    #[arg(long)]
    serve: bool,
    /// (파일 모드) 말 구간으로 나눠 하나씩 인식한다
    #[arg(long)]
    segment: bool,
    /// 이만큼(ms) 쉬면 구간을 끊는다. 짧으면 문장 중간에서 끊겨 정확도가 크게 떨어진다
    /// (녹음 실측: 0.8초 약 19% / 1.2초 5.8%. 실발화에선 1.2초도 말 중간에 끊겨 2초로 — §5.4)
    #[arg(long, default_value_t = 2000)]
    pause_ms: u32,
    /// (상주 모드) 마지막 말 뒤로 이만큼(초) 조용하면 저절로 끈다
    #[arg(long, default_value_t = 10.0)]
    idle_secs: f32,
    /// 모델 파일 (기본: ~/.local/share/unim/models/ → /usr/share/unim/models/ 에서 찾음)
    #[arg(long)]
    model: Option<PathBuf>,
    /// 인식 모델 id: auto · whisper-turbo · whisper-turbo-ko-dys · qwen3-asr-0.6b-ko-dys · qwen3-asr-0.6b
    /// (기본: 설정 `engine.voice.model`, 없으면 auto). `--model` 이 있으면 그쪽이 이긴다.
    #[arg(long = "voice-model", value_parser = parse_voice_model)]
    voice_model: Option<VoiceModel>,
    /// 연산 장치 (기본: 설정 `engine.voice.backend`, 설정이 없거나 깨졌으면 auto)
    #[arg(long, value_enum)]
    backend: Option<BackendChoice>,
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
    if let Some(id) = &cli.download_model {
        // 모델·장치 판정보다 먼저 — 받기만 하고 끝낸다. 표준 출력 규약·종료 코드는 download.rs.
        return download::run_cli(id);
    }
    match run(cli) {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("unim-voice: {e}");
            ExitCode::FAILURE
        }
    }
}

/// 설정 파일의 `engine.voice.backend` 를 읽는다. 읽기 전용(손상 복구를 일으키지 않음) —
/// 파일이 없거나 읽지 못하면 `Auto`.
fn configured_backend() -> BackendChoice {
    use unim::config::{Config, VoiceBackend};
    let backend = Config::default_config_path()
        .and_then(|p| Config::load_from_path(&p).ok())
        .map(|c| c.engine.voice.backend)
        .unwrap_or_default();
    match backend {
        VoiceBackend::Auto => BackendChoice::Auto,
        VoiceBackend::Gpu => BackendChoice::Vulkan,
        VoiceBackend::Cpu => BackendChoice::Cpu,
    }
}

fn parse_voice_model(s: &str) -> Result<VoiceModel, String> {
    VoiceModel::parse(s).ok_or_else(|| {
        format!("알 수 없는 모델 {s:?} (auto, whisper-turbo, whisper-turbo-ko-dys, qwen3-asr-0.6b-ko-dys, qwen3-asr-0.6b 중 하나)")
    })
}

/// 설정 파일의 `engine.voice.model` 을 읽는다. `configured_backend` 와 같이 읽기 전용 —
/// 파일이 없거나 읽지 못하면 `Auto`.
fn configured_model() -> VoiceModel {
    use unim::config::Config;
    Config::default_config_path()
        .and_then(|p| Config::load_from_path(&p).ok())
        .map(|c| c.engine.voice.model)
        .unwrap_or_default()
}

fn run(cli: Cli) -> Result<(), String> {
    if cli.list_devices {
        // transcribe 로깅은 stderr 로 가거나 끈다 — stdout 은 장치 줄만.
        if !cli.verbose {
            transcribe_cpp::disable_logging();
        }
        let devices = asr::gpu_devices();
        for d in &devices {
            // 탭·줄바꿈이 섞이면 파싱이 깨지므로 공백으로 바꾼다.
            let clean = |s: &str| s.replace(['\t', '\n', '\r'], " ");
            println!("gpu\t{}\t{}", clean(&d.kind), clean(&d.description));
        }
        // 연산 장치가 자동일 때 실제로 쓸 장치 — 설정 화면이 권장 모델을 고르는 데 쓴다.
        let auto_gpu = uses_gpu(VoiceBackend::Auto, !devices.is_empty(), devices.iter().any(|d| !d.integrated));
        println!("auto\t{}", if auto_gpu { "gpu" } else { "cpu" });
        return Ok(());
    }
    if cli.probe_hotkey {
        #[cfg(windows)]
        return hotkey::probe();
        #[cfg(not(windows))]
        return Err("--probe-hotkey 는 Windows 전용이다".to_string());
    }
    #[cfg(windows)]
    if cli.serve || cli.commit {
        return Err("--serve·--commit 은 아직 Windows 에서 지원하지 않는다 (--wav·--list-devices·--probe-hotkey 만)".to_string());
    }
    let configured = cli.backend.unwrap_or_else(configured_backend);
    // 모델을 고르기 전에 실제로 쓸 장치를 정한다 — Asr::load 가 GPU 없음을 CPU 로 내리는 것과 같은 판정.
    if !cli.verbose {
        transcribe_cpp::disable_logging();
    }
    let devices = asr::gpu_devices();
    // 자동이면 별도 그래픽카드가 있을 때만 GPU 를 쓴다. 내장 그래픽은 CPU 보다 느렸다(회사 PC UHD 630,
    // whisper RTF CPU 0.89~1.30 대 Vulkan 1.84~2.87, 2026-12-02). GPU 로 못 박았으면 내장 그래픽도 쓴다.
    let policy = match configured {
        BackendChoice::Auto => VoiceBackend::Auto,
        BackendChoice::Vulkan => VoiceBackend::Gpu,
        BackendChoice::Cpu => VoiceBackend::Cpu,
    };
    let gpu = uses_gpu(policy, !devices.is_empty(), devices.iter().any(|d| !d.integrated));
    let backend = match configured {
        BackendChoice::Auto if !gpu => {
            if !devices.is_empty() {
                eprintln!("unim-voice: 내장 그래픽만 있어 CPU 로 받아씁니다 (GPU 를 쓰려면 연산 장치를 gpu 로)");
            }
            BackendChoice::Cpu
        }
        other => other,
    };
    let choice = cli.voice_model.unwrap_or_else(configured_model);
    let resolved = model_path::resolve_for(cli.model.as_deref(), choice, gpu);
    // 상주 모드는 모델이 없어도 이름을 잡고 뜬다 — 눌렀을 때 막대가 "모델 없음"을 알리고, 나중에 받으면 다시 찾는다.
    #[cfg(unix)]
    let serving = cli.serve;
    #[cfg(not(unix))]
    let serving = false;
    let (model, picked) = match resolved {
        Ok((m, p)) => (Some(m), Some(p)),
        Err(e) if serving => {
            eprintln!("unim-voice: {e}");
            (None, None)
        }
        Err(e) => return Err(e),
    };
    if let (Some(model), Some(picked)) = (&model, picked) {
        eprintln!(
            "unim-voice: 모델 선택 {} (설정 {}, 장치 {}) — {}",
            if cli.model.is_some() { "(--model)" } else { picked.as_str() },
            choice.as_str(),
            if gpu { "gpu" } else { "cpu" },
            model.display()
        );
    }
    let prompt = match (cli.no_vocab, cli.prompt) {
        (true, _) => None,
        (false, Some(p)) => Some(vocab::Prompt::from_text(p)),
        (false, None) => vocab::default_prompt(),
    };
    if let Some(model) = &model {
        eprintln!(
            "unim-voice: 모델 {} 로드 중 (단어목록 {}자)…",
            model.display(),
            prompt.as_ref().map_or(0, |p| p.text.chars().count())
        );
    }
    let vad_cfg = VadConfig {
        pause_secs: cli.pause_ms as f32 / 1000.0,
        idle_secs: cli.idle_secs,
        ..VadConfig::default()
    };
    #[cfg(unix)]
    if cli.serve {
        return serve::run(serve::ServeOptions {
            model,
            choice,
            choice_pinned: cli.voice_model.is_some(),
            gpu,
            explicit: cli.model.clone(),
            backend,
            prompt,
            vad: vad_cfg,
            verbose: cli.verbose,
        });
    }
    let Some(model) = model else { return Err("음성 모델이 없다".to_string()) };
    let mut asr = Asr::load(&model, backend, prompt)?;
    eprintln!("unim-voice: 준비됨 (backend={})", asr.backend_name);

    let gate = SpeechGate::default();
    #[cfg(unix)]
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

        let pieces = if cli.segment { vad::split(&pcm, vad_cfg) } else { vec![pcm] };
        let mut texts = Vec::new();
        let mut compute = 0.0f32;
        for piece in &pieces {
            let t = pipeline::transcribe(&mut asr, &gate, piece)?;
            if let Some(why) = t.retried.iter().chain(&t.dropped).next() {
                eprintln!("unim-voice: {name}: {why}");
            }
            compute += t.rtf * piece.len() as f32 / SAMPLE_RATE as f32;
            if !t.text.is_empty() {
                texts.push(t.text);
            }
        }
        if cli.segment {
            eprintln!("unim-voice: {name}: 구간 {}개", pieces.len());
        }
        let text = texts.join(" ");
        let rtf = compute / secs.max(f32::EPSILON);

        if cli.tsv {
            println!("{name}\t{rtf:.4}\t{text}");
        } else {
            println!("{text}");
        }

        #[cfg(unix)]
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

#[cfg(unix)]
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
