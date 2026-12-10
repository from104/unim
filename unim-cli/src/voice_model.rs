//! `unim-cli voice model list|download|remove` — 음성 인식 모델 받기·지우기.
//!
//! 받기 자체는 `unim-voice --download-model` 이 한다(unim-gui-common::voice_model_download 가 진행 줄을 읽는다).
//! 여기서는 동의 문구와 확인, 진행 표시, 받은 뒤 음성 서비스 재시작(`Quit`)을 맡는다.

use std::io::{self, IsTerminal, Write};
use std::process;

use clap::Subcommand;
use dialoguer::{theme::ColorfulTheme, Confirm};
use rust_i18n::t;
use unim::config::{Config as UnimConfig, VoiceBackend, VoiceModel};
use unim::voice_models::{self, catalog_entry, CatalogEntry, InstallState, CATALOG};
use unim_gui_common::voice_devices::{self, GpuProbe};
use unim_gui_common::voice_model_download::{format_size, is_busy, percent, remove_model, DlErrorCode, DlEvent, DownloadJob};

fn h(key: &str) -> String {
    t!(key).to_string()
}

#[derive(Subcommand, Debug)]
pub enum VoiceModelCommands {
    /// List downloadable voice models and their status
    #[command(about = h("help_voice_model_list_about"))]
    List,
    /// Download a voice model (asks for consent first)
    #[command(about = h("help_voice_model_download_about"))]
    Download {
        /// Model id (see `voice model list`)
        #[arg(help = h("help_voice_model_id"))]
        id: String,
        /// Skip the confirmation prompt (you have read the source, license and size)
        #[arg(long, help = h("help_voice_model_yes"))]
        yes: bool,
    },
    /// Delete a downloaded voice model
    #[command(about = h("help_voice_model_remove_about"))]
    Remove {
        /// Model id (see `voice model list`)
        #[arg(help = h("help_voice_model_id"))]
        id: String,
        /// Skip the confirmation prompt
        #[arg(long, help = h("help_voice_model_yes"))]
        yes: bool,
    },
}

/// 받을 수 있는 모델 id 인가 — 카탈로그(공개 모델)에 있는 것만.
/// `auto`·모르는 이름은 받을 수 없다(이유나 출처는 말하지 않는다).
pub fn downloadable_id(id: &str) -> Option<&'static CatalogEntry> {
    VoiceModel::parse(id).and_then(catalog_entry)
}

/// 이 컴퓨터에서 권장할 모델. 장치를 알 수 없으면 `None`.
fn recommended_here() -> Option<VoiceModel> {
    let backend = UnimConfig::load_from_default_path().engine.voice.backend;
    let probe = voice_devices::probe_full();
    if probe.gpu == GpuProbe::Unknown {
        return None;
    }
    let found = matches!(probe.gpu, GpuProbe::Found(_));
    let gpu = match backend {
        VoiceBackend::Auto => probe.auto_uses_gpu(),
        VoiceBackend::Gpu => found,
        VoiceBackend::Cpu => false,
    };
    Some(voice_models::recommended(gpu))
}

fn state_text(m: VoiceModel, e: &CatalogEntry) -> String {
    match voice_models::install_state_default(m) {
        InstallState::Missing => t!("voice_model_state_missing").to_string(),
        InstallState::Partial(n) => {
            t!("voice_model_state_partial", pct = percent(n, e.size)).to_string()
        }
        InstallState::InUserDir(_) => t!("voice_model_state_installed").to_string(),
        InstallState::InSystemDir(_) => t!("voice_model_state_system").to_string(),
    }
}

pub fn handle(cmd: VoiceModelCommands) {
    match cmd {
        VoiceModelCommands::List => list(),
        VoiceModelCommands::Download { id, yes } => download(&id, yes),
        VoiceModelCommands::Remove { id, yes } => remove(&id, yes),
    }
}

fn list() {
    let rec = recommended_here();
    // 칸 너비는 목록에서 가장 긴 값에 맞춘다(id·이름은 모두 ASCII).
    let id_w = CATALOG.iter().map(|e| e.id.as_str().len()).max().unwrap_or(0);
    let title_w = CATALOG.iter().map(|e| e.title.len()).max().unwrap_or(0);
    for e in &CATALOG {
        println!(
            "{:<id_w$} {:<title_w$} {:>8}  {:<11} {}{}",
            e.id.as_str(),
            e.title,
            format_size(e.size),
            e.license,
            state_text(e.id, e),
            if rec == Some(e.id) { format!("  [{}]", t!("voice_model_recommended")) } else { String::new() }
        );
    }
    println!();
    if let Some(d) = voice_models::user_dir() {
        println!("{}", t!("voice_model_folder", dir = d.display().to_string()));
    }
    if rec.is_none() {
        println!("{}", t!("voice_model_recommend_unknown"));
    }
}

/// 받아도 되는지 묻는 동의 문구.
fn print_consent(e: &CatalogEntry) {
    println!("{}", t!("voice_dl_consent_body"));
    println!();
    println!("  {}", t!("voice_dl_consent_model", title = e.title, file = e.file));
    println!("  {}", t!("voice_dl_consent_source", repo = e.repo));
    println!("      {}", e.page_url);
    println!("  {}", t!("voice_dl_consent_license", license = e.license));
    println!("  {}", t!("voice_dl_consent_size", size = format_size(e.size)));
    if let Some(d) = voice_models::user_dir() {
        println!("  {}", t!("voice_dl_consent_dest", dir = d.display().to_string()));
    }
    println!();
    println!("{}", t!("voice_dl_consent_note"));
    println!();
}

/// 예/아니오. `--yes` 면 묻지 않는다. 터미널이 아닌데 `--yes` 도 없으면 오류로 끝낸다.
fn confirm(prompt: String, yes: bool) -> bool {
    if yes {
        return true;
    }
    if !io::stdin().is_terminal() {
        eprintln!("{}", t!("voice_model_need_yes"));
        process::exit(1);
    }
    Confirm::with_theme(&ColorfulTheme::default()).with_prompt(prompt).default(false).interact().unwrap_or(false)
}

fn error_text(code: &DlErrorCode, detail: &str) -> String {
    let base = match code {
        DlErrorCode::UnknownModel => t!("voice_model_not_downloadable").to_string(),
        DlErrorCode::Busy => t!("voice_dl_err_busy").to_string(),
        DlErrorCode::NoSpace { need, .. } if *need > 0 => {
            t!("voice_dl_err_no_space", need = format_size(*need)).to_string()
        }
        DlErrorCode::NoSpace { .. } => t!("voice_dl_err_no_space_unknown").to_string(),
        DlErrorCode::Network => t!("voice_dl_err_network").to_string(),
        DlErrorCode::Http(c) => t!("voice_dl_err_http", code = c).to_string(),
        DlErrorCode::Checksum => t!("voice_dl_err_checksum").to_string(),
        DlErrorCode::Io => t!("voice_dl_err_io").to_string(),
        DlErrorCode::Outdated => t!("voice_dl_err_outdated").to_string(),
        DlErrorCode::Other(c) => c.clone(),
    };
    if detail.is_empty() {
        base
    } else {
        format!("{base} ({detail})")
    }
}

fn download(id: &str, yes: bool) {
    let Some(e) = downloadable_id(id) else {
        eprintln!("{}", t!("voice_model_not_downloadable"));
        process::exit(1);
    };
    if matches!(
        voice_models::install_state_default(e.id),
        InstallState::InUserDir(_) | InstallState::InSystemDir(_)
    ) {
        println!("{}", t!("voice_model_already", title = e.title));
        return;
    }
    print_consent(e);
    if !confirm(t!("voice_dl_confirm", size = format_size(e.size)).to_string(), yes) {
        println!("{}", t!("voice_dl_cancelled"));
        return;
    }

    let (tx, rx) = std::sync::mpsc::channel::<DlEvent>();
    let job = match DownloadJob::spawn(e.id, move |ev| {
        let _ = tx.send(ev);
    }) {
        Ok(j) => j,
        Err(err) => {
            let msg = if err.kind() == io::ErrorKind::NotFound {
                t!("voice_dl_err_missing_binary").to_string()
            } else {
                err.to_string()
            };
            eprintln!("{msg}");
            process::exit(1);
        }
    };
    let _ = &job; // Ctrl+C 는 같은 프로세스 그룹의 자식도 받아 `.part` 를 남기고 끝난다.

    let mut failed = false;
    let mut done = false;
    let mut line_open = false;
    let stdout = io::stdout();
    for ev in rx {
        match ev {
            DlEvent::Start { total, from, .. } if from > 0 => {
                println!("{}", t!("voice_dl_resuming", from = format_size(from), total = format_size(total)));
            }
            DlEvent::Progress { done: d, total } => {
                let mut out = stdout.lock();
                let _ = write!(
                    out,
                    "\r{}",
                    t!("voice_dl_progress", pct = percent(d, total), done = d / 1_000_000, total = total / 1_000_000)
                );
                let _ = out.flush();
                line_open = true;
            }
            DlEvent::Verifying => {
                if line_open {
                    println!();
                    line_open = false;
                }
                println!("{}", t!("voice_dl_verifying"));
            }
            DlEvent::Done(path) => {
                done = true;
                println!("{}", t!("voice_dl_done", path = path.display().to_string()));
            }
            DlEvent::Error { code, detail } => {
                if line_open {
                    println!();
                    line_open = false;
                }
                failed = true;
                eprintln!("{}", error_text(&code, &detail));
            }
            DlEvent::Exited(code) => {
                if !done && !failed {
                    // 중간에 끊겼다(Ctrl+C 등) — 받던 파일은 남아 있다.
                    if line_open {
                        println!();
                    }
                    eprintln!("{}", t!("voice_dl_interrupted"));
                    process::exit(if code == 0 { 1 } else { code.clamp(1, 255) });
                }
                break;
            }
            _ => {}
        }
    }
    if failed {
        process::exit(1);
    }
}

fn remove(id: &str, yes: bool) {
    let Some(e) = downloadable_id(id) else {
        eprintln!("{}", t!("voice_model_not_downloadable"));
        process::exit(1);
    };
    match voice_models::install_state_default(e.id) {
        InstallState::InUserDir(_) | InstallState::Partial(_) => {}
        InstallState::InSystemDir(p) => {
            eprintln!("{}", t!("voice_model_remove_system", path = p.display().to_string()));
            process::exit(1);
        }
        InstallState::Missing => {
            println!("{}", t!("voice_model_remove_none", title = e.title));
            return;
        }
    }
    if !confirm(t!("voice_model_remove_confirm", title = e.title, size = format_size(e.size)).to_string(), yes) {
        println!("{}", t!("voice_dl_cancelled"));
        return;
    }
    match remove_model(e.id) {
        Ok(_) => println!("{}", t!("voice_model_removed", title = e.title)),
        Err(err) if is_busy(&err) => {
            eprintln!("{}", t!("voice_model_remove_failed", err = t!("voice_dl_err_busy").to_string()));
            process::exit(1);
        }
        Err(err) => {
            eprintln!("{}", t!("voice_model_remove_failed", err = err.to_string()));
            process::exit(1);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_catalog_ids_are_downloadable() {
        assert!(downloadable_id("cohere-transcribe-2.0").is_some());
        assert!(downloadable_id("cohere-transcribe-2.0-nano").is_some());
        assert!(downloadable_id("Cohere-Transcribe-2.0").is_some());
        for bad in ["auto", "", "whisper-turbo", "qwen3-asr-0.6b", "nope"] {
            assert!(downloadable_id(bad).is_none(), "{bad}");
        }
    }
}
