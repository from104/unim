//! unim-voice — UNIM 온디바이스 음성 입력.
//!
//! - 파일 모드(`--wav`): wav 파일 → 인식 → (선택) 포커스된 입력칸에 커밋. `--segment` 면 말 구간으로
//!   나눠 하나씩 인식한다(상주 모드와 같은 방식 — 짧은 구간 정확도 측정용).
//! - 상주 모드(`--serve`): 마이크로 듣고 쉼마다 커밋(serve.rs). Linux 는 D-Bus 서비스 `org.atit.unim.Voice`
//!   (`serve_dbus.rs`), Windows 는 허브(`unim-popup-win.exe`)의 명명 파이프 클라이언트(`serve_pipe.rs`) + 전역 단축키(hotkey.rs).
//!
//! 단축키·트레이·설정은 4단계(voice-input-plan.md §3).
//!
//! **커밋은 `--commit` 을 줄 때만 한다.** 채점처럼 여러 파일을 돌릴 때 그때 쓰던 입력칸에
//! 문장이 줄줄이 들어가지 않게 하려는 기본값이다.
//!
//! **Windows**: `--serve`(허브 파이프)·`--wav`·`--list-devices`·`--list-mics`·`--probe-hotkey`·`--log-file` 이 된다.
//! `--commit`(D-Bus 커밋)만 Linux 전용이다. Windows `--wav` 는 결과를 표준 출력으로만 낸다.

// as_chunks 는 Rust 1.88 부터라 이 크레이트의 MSRV(1.82)에선 chunks_exact 를 쓴다.
#![allow(clippy::chunks_exact_to_as_chunks)]

mod beep;
#[cfg(unix)]
mod capture;
#[cfg(any(windows, test))]
mod capture_fake;
#[cfg(windows)]
mod capture_win;
mod download;
// 엔진 등록 목록·게이트·VAD·후처리·파이프라인은 unim-asr 에 있다. 모듈 경로(crate::engine 등)는 그대로 쓴다.
use unim_asr::{audio, engine, pipeline, vad};
#[cfg(windows)]
mod hotkey;
#[cfg(windows)]
mod logfile;
mod model_path;
#[cfg(any(windows, test))]
mod pipe_logic;
mod serve;
#[cfg(unix)]
mod serve_dbus;
#[cfg(windows)]
mod serve_pipe;
mod stages;
#[cfg(any(windows, test))]
mod wire;

use std::path::PathBuf;
use std::process::ExitCode;

use clap::Parser;

use audio::{SpeechGate, SAMPLE_RATE};
use engine::BackendChoice;
use unim::config::{VoiceBackend, VoiceEngine, VoiceModel};
use unim::voice_models::uses_gpu;
use vad::VadConfig;

#[derive(Parser, Debug)]
#[command(name = "unim-voice", version, about = "UNIM on-device voice input")]
struct Cli {
    /// 인식할 16 kHz mono wav (여러 개 가능)
    #[arg(long = "wav", num_args = 1.., required_unless_present_any = ["serve", "list_devices", "list_mics", "probe_hotkey", "download_model"], conflicts_with_all = ["serve", "list_devices", "list_mics", "probe_hotkey", "download_model"])]
    wavs: Vec<PathBuf>,
    #[command(flatten)]
    list: ListArgs,
    /// (상주 모드, Windows) 표준 오류 로그를 이 파일로 돌린다. 1 MB 를 넘으면 `<파일>.1` 로 넘긴다
    #[arg(long, value_name = "FILE")]
    log_file: Option<PathBuf>,
    /// 받을 수 있는 모델(카탈로그 id, `unim-cli voice model list` 로 본다)을 내려받는다. 진행은 표준 출력의 탭 구분 줄
    /// (`start`·`progress`·`verify`·`done`·`error`)로 알린다 — 설정 앱·`unim-cli voice model download` 가 읽는다.
    /// 동의는 호출한 쪽이 받는다. 중단된 `.part` 는 이어 받는다.
    #[arg(long = "download-model", value_name = "ID", conflicts_with_all = ["serve", "probe_hotkey"])]
    download_model: Option<String>,
    /// (Windows 전용) 전역 단축키 조합(예: Ctrl+Shift+Insert)을 하나씩 등록해 보고 곧 해제한다 — 다른 앱과 겹치는지 시험.
    /// 조합을 안 주면 기본 후보 전체
    #[arg(long, conflicts_with = "serve", num_args = 0.., value_name = "COMBO")]
    probe_hotkey: Option<Vec<String>>,
    /// 상주 모드: 마이크 입력을 받는다 (Linux 는 D-Bus 서비스 org.atit.unim.Voice, Windows 는 허브 named pipe)
    #[arg(long)]
    serve: bool,
    #[command(flatten)]
    file: FileModeArgs,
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
    /// 인식 모델 id: auto · 카탈로그 id(`unim-cli voice model list`) · local:<파일 이름>
    /// (기본: 설정 `engine.voice.model`, 없으면 auto). `--model` 이 있으면 그쪽이 이긴다.
    #[arg(long = "voice-model", value_parser = parse_voice_model)]
    voice_model: Option<VoiceModel>,
    /// 자동 선택을 좁힐 엔진: auto · transcribe-cpp · tinyasr (기본: 설정 `engine.voice.engine`). 고를 모델이 없는 엔진(sherpa-onnx)은 auto 로 다룬다.
    /// `--voice-model` 과 같이 못 박힌다.
    #[arg(long = "voice-engine", value_parser = parse_voice_engine)]
    voice_engine: Option<VoiceEngine>,
    /// 연산 장치 (기본: 설정 `engine.voice.backend`, 설정이 없거나 깨졌으면 auto)
    #[arg(long, value_enum)]
    backend: Option<BackendChoice>,
    /// (호환용·무시) 예전 평가 스크립트가 넘기던 플래그 — 단어목록 기능은 없어졌다.
    #[arg(long, hide = true)]
    #[allow(dead_code)]
    no_vocab: bool,
    /// (파일 모드) 받아쓰기 언어: ko · en · auto(모델이 판별) — 기본: 설정 `engine.voice.model_options`
    #[arg(long, value_parser = |s: &str| unim::config::VoiceLanguage::parse(s).ok_or_else(|| format!("알 수 없는 언어 {s:?} (ko, en, auto 중 하나)")))]
    language: Option<unim::config::VoiceLanguage>,
    /// (파일 모드) 숫자 변환(ITN) 켜기·끄기: true · false (스위치가 있는 모델만) — 기본: 설정
    #[arg(long)]
    itn: Option<bool>,
    /// (파일 모드) 문장부호: keep · `strip_end` · `strip_all` — 기본: 설정
    #[arg(long, value_parser = |s: &str| unim::config::Punctuation::parse(s).ok_or_else(|| format!("알 수 없는 값 {s:?} (keep, strip_end, strip_all 중 하나)")))]
    punctuation: Option<unim::config::Punctuation>,
    /// (파일 모드) 키워드(쉼표로 여러 개, 빈 글이면 없이) — 기본: 설정 `engine.voice.keywords`
    #[arg(long)]
    keywords: Option<String>,
    /// transcribe.cpp·ggml 진단 로그를 stderr 로 보인다 (기본: 끔)
    #[arg(long)]
    verbose: bool,
}

/// 장치 목록을 내고 끝내는 플래그.
#[derive(clap::Args, Debug)]
struct ListArgs {
    /// 이 컴퓨터의 GPU 를 한 줄씩(`gpu`\t<종류>\t<이름>) 내고, 마지막에 자동일 때 쓸 장치(`auto\tgpu|cpu`)를
    /// 출력하고 끝낸다 (설정 화면용; GPU 가 없으면 `auto\tcpu` 한 줄)
    #[arg(long, conflicts_with = "serve")]
    list_devices: bool,
    /// (Windows 전용) 쓸 수 있는 마이크(활성 녹음 장치)를 한 줄씩(장치`ID`\t이름\t기본(0|1), UTF-8) 내고 끝낸다.
    /// 장치 ID 가 `engine.voice.microphone` 에 저장되는 값이다 (설정 화면·막대 톱니 패널용)
    #[arg(long, conflicts_with = "serve")]
    list_mics: bool,
}

/// 파일 모드에서 결과를 어떻게 내는지.
#[derive(clap::Args, Debug)]
struct FileModeArgs {
    /// (파일 모드) 말 구간으로 나눠 하나씩 인식한다
    #[arg(long)]
    segment: bool,
    /// 채점용 TSV(`파일\tRTF\t결과`)로 출력한다 (results/cer2.py 입력 형식)
    #[arg(long)]
    tsv: bool,
    /// 결과를 데몬을 거쳐 포커스된 입력칸에 커밋한다 (`CommitExternalText`)
    #[arg(long)]
    commit: bool,
}

fn main() -> ExitCode {
    let cli = Cli::parse();
    if let Some(id) = &cli.download_model {
        // 모델·장치 판정보다 먼저 — 받기만 하고 끝낸다. 표준 출력 규약·종료 코드는 download.rs.
        return download::run_cli(id);
    }
    if let Some(path) = &cli.log_file {
        #[cfg(windows)]
        if let Err(e) = logfile::init(path) {
            eprintln!("unim-voice: {e}");
        }
        #[cfg(not(windows))]
        eprintln!(
            "unim-voice: --log-file 은 Windows 전용이라 무시한다 ({})",
            path.display()
        );
    }
    match run(&cli) {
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

/// 설정·명령행이 고른 연산 장치로 (실제로 모델을 올릴 장치, GPU 사용 여부)를 정한다([`engine::decide_device`]).
fn decide_backend(configured: BackendChoice) -> (BackendChoice, bool) {
    let d = engine::decide_device(configured);
    if d.integrated_only {
        eprintln!("unim-voice: 내장 그래픽만 있어 CPU 로 받아씁니다 (GPU 를 쓰려면 연산 장치를 gpu 로)");
    }
    (d.backend, d.gpu)
}

fn parse_voice_model(s: &str) -> Result<VoiceModel, String> {
    VoiceModel::parse(s).ok_or_else(|| {
        let ids: Vec<&str> = unim::voice_models::CATALOG.iter().map(|e| e.id).collect();
        format!("알 수 없는 모델 {s:?} (auto, {}, local:<파일 이름> 중 하나)", ids.join(", "))
    })
}

fn parse_voice_engine(s: &str) -> Result<VoiceEngine, String> {
    VoiceEngine::parse_selectable(s).ok_or_else(|| {
        let ids: Vec<&str> = unim::voice_models::selectable_engines().iter().map(unim_asr::VoiceEngine::as_str).collect();
        format!("알 수 없는 엔진 {s:?} ({} 중 하나)", ids.join(", "))
    })
}

/// 설정 파일의 (`engine.voice.engine`, `engine.voice.model`) 을 읽는다. `configured_backend` 와 같이
/// 읽기 전용 — 파일이 없거나 읽지 못하면 둘 다 `Auto`.
fn configured_model() -> (VoiceEngine, VoiceModel) {
    use unim::config::Config;
    Config::default_config_path()
        .and_then(|p| Config::load_from_path(&p).ok())
        .map(|c| (c.engine.voice.engine, c.engine.voice.model))
        .unwrap_or_default()
}

/// 모델 파일의 옵션(설정 `engine.voice.model_options`, 키는 `voice_models::options_key`). 읽기 전용 —
/// 파일이 없거나 읽지 못하면 기본값.
pub(crate) fn configured_options(model: &std::path::Path) -> unim::config::VoiceModelOptions {
    use unim::config::Config;
    let key = unim::voice_models::options_key(model);
    Config::default_config_path()
        .and_then(|p| Config::load_from_path(&p).ok())
        .map(|c| c.engine.voice.options_for(&key))
        .unwrap_or_default()
}

/// 설정의 키워드 목록(`engine.voice.keywords`). 읽기 전용 — 파일이 없거나 읽지 못하면 비어 있다.
pub(crate) fn configured_keywords() -> Vec<String> {
    use unim::config::Config;
    Config::default_config_path()
        .and_then(|p| Config::load_from_path(&p).ok())
        .map(|c| c.engine.voice.keywords)
        .unwrap_or_default()
}

/// 연산 장치·인식 엔진 목록을 탭 구분 줄로 낸다(`--list-devices`).
fn print_devices(verbose: bool) {
    // transcribe 로깅은 stderr 로 가거나 끈다 — stdout 은 장치 줄만.
    if !verbose {
        engine::quiet_logs();
    }
    let devices = engine::gpu_devices();
    for d in &devices {
        // 탭·줄바꿈이 섞이면 파싱이 깨지므로 공백으로 바꾼다.
        let clean = |s: &str| s.replace(['\t', '\n', '\r'], " ");
        println!("gpu\t{}\t{}", clean(&d.kind), clean(&d.description));
    }
    // 연산 장치가 자동일 때 실제로 쓸 장치 — 설정 화면이 권장 모델을 고르는 데 쓴다.
    let auto_gpu = uses_gpu(
        VoiceBackend::Auto,
        !devices.is_empty(),
        devices.iter().any(|d| !d.integrated),
    );
    println!("auto\t{}", if auto_gpu { "gpu" } else { "cpu" });
    // 이 바이너리에 든 인식 엔진 — 설정 앱·CLI 가 없는 엔진의 모델을 숨긴다.
    let engines = engine::compiled();
    for e in &engines {
        println!("engine\t{}", e.as_str());
    }
    // 엔진 없는 빌드: 엔진 줄을 내기 전 버전(0.5.0, transcribe-cpp 뿐)과 구분되게 표시한다.
    if engines.is_empty() {
        println!("engine\tnone");
    }
}

/// 마이크 목록을 탭 구분 줄로 낸다(`--list-mics`).
fn print_mics() -> Result<(), String> {
    #[cfg(windows)]
    {
        for m in capture_win::list_mics()? {
            println!(
                "{}\t{}\t{}",
                capture_win::one_line(&m.id),
                capture_win::one_line(&m.name),
                u8::from(m.is_default)
            );
        }
        Ok(())
    }
    #[cfg(not(windows))]
    return Err("--list-mics 는 Windows 전용이다".to_string());
}

/// 설정·명령행으로 고른 모델과 장치.
struct Picked {
    /// 상주 모드에서는 모델이 아직 없을 수 있다.
    model: Option<PathBuf>,
    choice: VoiceModel,
    engine: VoiceEngine,
    /// 설정·명령행이 고른 장치
    configured: BackendChoice,
    /// 실제로 모델을 올릴 장치
    backend: BackendChoice,
    gpu: bool,
}

/// 설정과 명령행을 합쳐 쓸 모델·장치를 정하고 무엇을 골랐는지 로그로 남긴다.
fn pick_model(cli: &Cli) -> Result<Picked, String> {
    let configured = cli.backend.unwrap_or_else(configured_backend);
    if !cli.verbose {
        engine::quiet_logs();
    }
    let (backend, gpu) = decide_backend(configured);
    let (conf_engine, conf_model) = configured_model();
    let choice = cli.voice_model.clone().unwrap_or(conf_model);
    let engine = cli.voice_engine.unwrap_or(conf_engine);
    let resolved = model_path::resolve_for(cli.model.as_deref(), &choice, engine, gpu);
    // 상주 모드는 모델이 없어도 이름을 잡고 뜬다 — 눌렀을 때 막대가 "모델 없음"을 알리고, 나중에 받으면 다시 찾는다.
    let serving = cli.serve;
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
            if cli.model.is_some() {
                "(--model)"
            } else {
                picked.as_str()
            },
            choice.as_str(),
            if gpu { "gpu" } else { "cpu" },
            model.display()
        );
    }
    if let Some(model) = &model {
        eprintln!("unim-voice: 모델 {} 로드 중…", model.display());
    }
    Ok(Picked { model, choice, engine, configured, backend, gpu })
}

/// 파일 모드: wav 를 하나씩 인식해 내고, `--commit` 이면 입력칸에 커밋한다.
fn transcribe_files(cli: &Cli, model: &std::path::Path, backend: BackendChoice, vad_cfg: VadConfig) -> Result<(), String> {
    let mut asr = engine::load(model, backend)?;
    // 모델 옵션: 설정 값 위에 명령행 값을 얹는다.
    let mut opts = configured_options(model);
    if let Some(l) = cli.language {
        opts.language = l;
    }
    if let Some(i) = cli.itn {
        opts.itn = Some(i);
    }
    if let Some(p) = cli.punctuation {
        opts.punctuation = p;
    }
    let keywords = match &cli.keywords {
        Some(s) => {
            opts.keywords = None;
            let mut list = Vec::new();
            unim_asr::keywords::add_keywords(&mut list, s);
            list
        }
        None => configured_keywords(),
    };
    let keywords = engine::active_keywords(asr.as_ref(), &opts, &keywords);
    if cli.keywords.as_ref().is_some_and(|s| !s.is_empty()) && keywords.is_empty() {
        eprintln!("unim-voice: 옵션 무시 — 키워드를 받지 않는 모델이거나 쓸 수 있는 키워드가 없다");
    }
    for why in engine::apply_options(asr.as_mut(), &opts, &keywords) {
        eprintln!("unim-voice: 옵션 무시 — {why}");
    }
    // 한 번에 넣을 수 있는 길이가 정해진 모델(PL-HFT 29.5초)은 그보다 긴 wav 를 말 구간으로 잘라 넣는다.
    let max_secs = unim::voice_models::entry_for_path(model).and_then(|e| e.max_secs);
    eprintln!("unim-voice: 준비됨 (backend={})", asr.backend_name());

    let gate = SpeechGate::default();
    #[cfg(unix)]
    let runtime = if cli.file.commit {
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
        let secs = unim_num::usize_to_f32(pcm.len()) / unim_num::u32_to_f32(SAMPLE_RATE);
        let name = path.file_name().map_or_else(
            || path.display().to_string(),
            |n| n.to_string_lossy().into(),
        );

        let too_long = max_secs.is_some_and(|m| secs > m);
        if too_long && !cli.file.segment {
            eprintln!("unim-voice: {name}: 이 모델은 한 번에 {:.1}초까지라 말 구간으로 잘라 넣는다", max_secs.unwrap_or(0.0));
        }
        let pieces = if cli.file.segment || too_long {
            vad::split(&pcm, vad_cfg)
        } else {
            vec![pcm]
        };
        let (texts, compute) = transcribe_pieces(asr.as_mut(), gate, &pieces, opts.punctuation, &keywords, &name)?;
        if cli.file.segment {
            eprintln!("unim-voice: {name}: 구간 {}개", pieces.len());
        }
        let text = texts.join(" ");
        let rtf = compute / secs.max(f32::EPSILON);

        if cli.file.tsv {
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

/// 말 구간들을 차례로 인식한다: (글이 나온 구간의 글, 인식에 든 시간(초)).
fn transcribe_pieces(
    asr: &mut dyn engine::SpeechEngine,
    gate: SpeechGate,
    pieces: &[Vec<f32>],
    punctuation: unim::config::Punctuation,
    keywords: &[String],
    name: &str,
) -> Result<(Vec<String>, f32), String> {
    let mut texts = Vec::new();
    let mut compute = 0.0f32;
    for piece in pieces {
        let t = pipeline::transcribe_keywords(asr, &gate, piece, punctuation, keywords)?;
        if let Some(why) = &t.dropped {
            eprintln!("unim-voice: {name}: {why}");
        }
        compute += t.rtf * unim_num::usize_to_f32(piece.len()) / unim_num::u32_to_f32(SAMPLE_RATE);
        if !t.text.is_empty() {
            texts.push(t.text);
        }
    }
    Ok((texts, compute))
}

fn run(cli: &Cli) -> Result<(), String> {
    if cli.list.list_devices {
        print_devices(cli.verbose);
        return Ok(());
    }
    if cli.list.list_mics {
        return print_mics();
    }
    #[cfg(windows)]
    if let Some(combos) = &cli.probe_hotkey {
        hotkey::probe(combos);
        return Ok(());
    }
    #[cfg(not(windows))]
    if cli.probe_hotkey.is_some() {
        return Err("--probe-hotkey 는 Windows 전용이다".to_string());
    }
    #[cfg(windows)]
    if cli.file.commit {
        return Err(
            "--commit 은 Windows 에서 지원하지 않는다 (--serve 가 허브를 거쳐 커밋한다)"
                .to_string(),
        );
    }
    // 같은 세션에 하나만 — Linux 는 D-Bus 이름이 이 일을 한다. 끝날 때까지 쥐고 있는다.
    #[cfg(windows)]
    let _singleton = if cli.serve {
        Some(serve_pipe::single_instance()?)
    } else {
        None
    };
    let picked = pick_model(cli)?;
    let vad_cfg = VadConfig {
        pause_secs: unim_num::u32_to_f32(cli.pause_ms) / 1000.0,
        idle_secs: Some(cli.idle_secs),
        ..VadConfig::default()
    };
    if cli.serve {
        let opts = serve::ServeOptions {
            model: picked.model,
            choice: picked.choice,
            engine: picked.engine,
            pinned: serve::Pinned {
                choice: cli.voice_model.is_some() || cli.voice_engine.is_some(),
                backend: cli.backend.is_some(),
            },
            gpu: picked.gpu,
            explicit: cli.model.clone(),
            backend: picked.backend,
            configured_backend: picked.configured,
            vad: vad_cfg,
            verbose: cli.verbose,
        };
        #[cfg(unix)]
        return serve_dbus::run(opts);
        #[cfg(windows)]
        return serve_pipe::run(opts);
    }
    let Some(model) = picked.model else {
        return Err("음성 모델이 없다".to_string());
    };
    transcribe_files(cli, &model, picked.backend, vad_cfg)
}

#[cfg(unix)]
async fn commit(text: &str) -> Result<bool, String> {
    let client = unim_dbus::client::UnimClient::connect()
        .await
        .map_err(|e| format!("데몬에 연결하지 못함: {e}"))?;
    let im = client
        .input_method()
        .await
        .map_err(|e| format!("데몬에 연결하지 못함: {e}"))?;
    im.commit_external_text(text, "voice").await.map_err(|e| {
        if e.to_string().contains("UnknownMethod") {
            "실행 중인 UNIM 데몬이 CommitExternalText 를 모른다 — 데몬을 새 버전으로 바꿔야 한다"
                .to_string()
        } else {
            format!("CommitExternalText 실패: {e}")
        }
    })
}
