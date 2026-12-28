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
    /// Show or change a model's options (number ITN, punctuation, language)
    #[command(about = h("help_voice_model_option_about"))]
    Option {
        /// Model id or local:<file name> (see `voice model list`)
        #[arg(help = h("help_voice_model_option_id"))]
        id: String,
        /// keep · `strip_end` · `strip_all`
        #[arg(long, help = h("help_voice_model_option_punctuation"))]
        punctuation: Option<String>,
        /// ko · en · auto
        #[arg(long, help = h("help_voice_model_option_language"))]
        language: Option<String>,
        /// on · off · default
        #[arg(long, help = h("help_voice_model_option_itn"))]
        itn: Option<String>,
    },
}

/// 받을 수 있는 모델 id 인가 — 카탈로그(공개 모델)에 있는 것만.
/// `auto`·모르는 이름은 받을 수 없다(이유나 출처는 말하지 않는다).
pub fn downloadable_id(id: &str) -> Option<&'static CatalogEntry> {
    VoiceModel::parse(id).as_ref().and_then(catalog_entry)
}

/// 이 컴퓨터에서 권장할 모델. 장치를 알 수 없으면 `None`.
fn recommended_here(probe: &voice_devices::DeviceProbe) -> Option<VoiceModel> {
    let voice = UnimConfig::load_from_default_path().engine.voice;
    let backend = voice.backend;
    if probe.gpu == GpuProbe::Unknown {
        return None;
    }
    let found = matches!(probe.gpu, GpuProbe::Found(_));
    let gpu = match backend {
        VoiceBackend::Auto => probe.auto_uses_gpu(),
        VoiceBackend::Gpu => found,
        VoiceBackend::Cpu => false,
    };
    Some(voice_models::recommended_available(gpu, voice.engine, |e| probe.has_engine(e)))
}

fn state_text(m: &VoiceModel, e: &CatalogEntry) -> String {
    match voice_models::install_state_default(m) {
        InstallState::Missing => t!("voice_model_state_missing").to_string(),
        InstallState::Partial(n) => {
            t!("voice_model_state_partial", pct = percent(n, voice_models::total_size(e))).to_string()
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
        VoiceModelCommands::Option { id, punctuation, language, itn } => {
            if let Err(e) = option(&id, punctuation.as_deref(), language.as_deref(), itn.as_deref()) {
                eprintln!("{e}");
                process::exit(1);
            }
        }
    }
}

/// 모델 옵션을 보이거나 바꾼다. 값을 하나도 주지 않으면 지금 값과 고를 수 있는 값만 보인다.
/// 모델이 못 하는 옵션(카탈로그 `OptionCaps`)은 거절한다 — 설정 앱과 같은 규칙.
fn option(id: &str, punct: Option<&str>, lang: Option<&str>, itn: Option<&str>) -> Result<(), String> {
    use unim::config::{Punctuation, VoiceLanguage};
    let model = VoiceModel::parse(id)
        .filter(|m| *m != VoiceModel::Auto)
        .ok_or_else(|| t!("voice_option_bad_model", id = id).to_string())?;
    let caps = voice_models::option_caps(&model).ok_or_else(|| t!("voice_option_bad_model", id = id).to_string())?;
    // 직접 넣은 파일은 모델 폴더에 있어야 한다(카탈로그 파일 이름이면 카탈로그 id 로 잡히므로 그쪽을 쓴다).
    if let Some(file) = model.local_file() {
        let found = voice_models::local_models(&voice_models::search_dirs())
            .into_iter()
            .any(|(m, _)| m.local_file() == Some(file));
        if !found {
            return Err(t!("voice_option_no_local", file = file).to_string());
        }
    }
    let key = model.as_str().to_string();
    let mut config = UnimConfig::load_from_default_path();
    let mut o = config.engine.voice.options_for(&key);
    let bad = |k: &str, v: &str| t!("voice_option_bad_value", key = k, value = v).to_string();
    if let Some(v) = punct {
        o.punctuation = Punctuation::parse(v).ok_or_else(|| bad("punctuation", v))?;
    }
    if let Some(v) = lang {
        let l = VoiceLanguage::parse(v).ok_or_else(|| bad("language", v))?;
        let ok = match l {
            VoiceLanguage::Ko => true,
            VoiceLanguage::En => caps.english,
            VoiceLanguage::Auto => caps.auto_language,
        };
        if !ok {
            return Err(t!("voice_option_unsupported", key = "language", value = v).to_string());
        }
        o.language = l;
    }
    if let Some(v) = itn {
        o.itn = match v.trim().to_ascii_lowercase().as_str() {
            "default" => None,
            "on" | "true" => Some(true),
            "off" | "false" => Some(false),
            _ => return Err(bad("itn", v)),
        };
        if o.itn.is_some() && !caps.itn {
            return Err(t!("voice_option_unsupported", key = "itn", value = v).to_string());
        }
    }
    if punct.is_some() || lang.is_some() || itn.is_some() {
        config.engine.voice.set_options_for(&key, o.clone());
        config.save_to_default_path().map_err(|e| e.to_string())?;
    }
    let langs: Vec<&str> = VoiceLanguage::ALL
        .iter()
        .filter(|l| match l {
            VoiceLanguage::Ko => true,
            VoiceLanguage::En => caps.english,
            VoiceLanguage::Auto => caps.auto_language,
        })
        .map(unim::config::VoiceLanguage::as_str)
        .collect();
    let puncts: Vec<&str> = Punctuation::ALL.iter().map(unim::config::Punctuation::as_str).collect();
    println!("{key}");
    println!("  punctuation: {}  ({})", o.punctuation.as_str(), puncts.join(" · "));
    println!("  language:    {}  ({})", o.language.as_str(), langs.join(" · "));
    if caps.itn {
        let cur = match o.itn {
            None => "default",
            Some(true) => "on",
            Some(false) => "off",
        };
        println!("  itn:         {cur}  (default · on · off)");
    }
    Ok(())
}

/// 터미널 칸 너비 — 한글·전각은 두 칸.
fn cols(s: &str) -> usize {
    s.chars().map(|c| if ('\u{1100}'..='\u{ffdc}').contains(&c) { 2 } else { 1 }).sum()
}

/// 칸 너비에 맞춰 오른쪽을 띄운다.
fn pad(s: &str, w: usize) -> String {
    format!("{s}{}", " ".repeat(w.saturating_sub(cols(s))))
}

fn list() {
    let probe = voice_devices::probe_full();
    let rec = recommended_here(&probe);
    // 칸 너비는 목록에서 가장 긴 값에 맞춘다.
    let id_w = CATALOG.iter().map(|e| e.id.len()).max().unwrap_or(0);
    let title_w = CATALOG.iter().map(|e| cols(e.title)).max().unwrap_or(0);
    let eng_w = CATALOG.iter().map(|e| e.engine.as_str().len()).max().unwrap_or(0);
    let lic_w = CATALOG.iter().map(|e| e.license.len()).max().unwrap_or(0);
    for e in &CATALOG {
        let m = VoiceModel::catalog(e.id);
        println!(
            "{} {} {} {:>8}  {:<lic_w$} {}{}",
            pad(e.id, id_w),
            pad(e.title, title_w),
            pad(e.engine.as_str(), eng_w),
            format_size(voice_models::total_size(e)),
            e.license,
            if probe.has_engine(e.engine) { state_text(&m, e) } else { t!("voice_model_engine_missing").to_string() },
            if rec.as_ref() == Some(&m) { format!("  [{}]", t!("voice_model_recommended")) } else { String::new() }
        );
    }
    // 사용자가 모델 폴더에 직접 넣은 파일 — `local:<파일 이름>` 으로 고른다.
    let local = voice_models::local_models(&voice_models::search_dirs());
    if !local.is_empty() {
        println!();
        println!("{}", t!("voice_model_local_title"));
        for (m, p) in &local {
            let eng = voice_models::model_engine(m).map_or("?", |e| e.as_str());
            println!("{}  {}  {}", m.as_str(), eng, p.display());
        }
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
    println!("  {}", t!("voice_dl_consent_source", source = voice_models::source_label(e)));
    println!("      {}", e.page_url);
    println!("  {}", t!("voice_dl_consent_license", license = e.license));
    println!("  {}", t!("voice_dl_consent_size", size = format_size(voice_models::total_size(e))));
    if let Some(d) = voice_models::user_dir() {
        println!("  {}", t!("voice_dl_consent_dest", dir = d.display().to_string()));
    }
    println!();
    if let Some(n) = e.notice {
        println!();
        for l in n.lines() {
            println!("  {l}");
        }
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
        voice_models::install_state_default(&VoiceModel::catalog(e.id)),
        InstallState::InUserDir(_) | InstallState::InSystemDir(_)
    ) {
        println!("{}", t!("voice_model_already", title = e.title));
        return;
    }
    if !voice_devices::probe_full().has_engine(e.engine) {
        eprintln!("{}", t!("voice_model_engine_missing_dl", engine = e.engine.as_str()));
        process::exit(1);
    }
    print_consent(e);
    if !confirm(t!("voice_dl_confirm", size = format_size(voice_models::total_size(e))).to_string(), yes) {
        println!("{}", t!("voice_dl_cancelled"));
        return;
    }

    let (tx, rx) = std::sync::mpsc::channel::<DlEvent>();
    let job = match DownloadJob::spawn(VoiceModel::catalog(e.id), move |ev| {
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
            DlEvent::Start { .. } => {}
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
    match voice_models::install_state_default(&VoiceModel::catalog(e.id)) {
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
    if !confirm(t!("voice_model_remove_confirm", title = e.title, size = format_size(voice_models::total_size(e))).to_string(), yes) {
        println!("{}", t!("voice_dl_cancelled"));
        return;
    }
    match remove_model(&VoiceModel::catalog(e.id)) {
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
        assert!(downloadable_id("qwen3-asr-0.6b").is_some());
        for bad in ["auto", "", "whisper-turbo", "zipformer-korean-2024-06-24", "dolphin-small-2025-04-02", "nope"] {
            assert!(downloadable_id(bad).is_none(), "{bad}");
        }
    }
}
