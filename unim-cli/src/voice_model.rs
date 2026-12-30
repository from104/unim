//! `voice model` — 음성 인식 모델 목록·받기·지우기·옵션.
//!
//! 받기는 `unim-voice --download-model` 이 한다. 여기서는 동의를 받고 진행을 보인다.

use crate::args::VoiceModelCommand;
use crate::output::{CliError, CliResult, Reply};
use crate::prompt::Prompt;
use crate::store::{self, Change};
use crate::text;
use rust_i18n::t;
use serde_json::json;
use std::fmt::Write as _;
use std::io::{self, IsTerminal};
use unim::config::{Config, Punctuation, VoiceBackend, VoiceLanguage, VoiceModel, VoiceModelOptions};
use unim::voice_models::{self, CATALOG, CatalogEntry, InstallState, catalog_entry};
use unim_gui_common::voice_devices::{self, DeviceProbe, GpuProbe};
use unim_gui_common::voice_model_download::{
    DlErrorCode, DlEvent, DownloadJob, format_size, is_busy, percent, remove_model,
};

pub fn run(command: VoiceModelCommand, prompt: Prompt) -> CliResult {
    match command {
        VoiceModelCommand::List => list(),
        VoiceModelCommand::Download { id, yes } => download(&id, yes, prompt),
        VoiceModelCommand::Remove { id, yes } => remove(&id, yes, prompt),
        VoiceModelCommand::Option { id, punctuation, language, itn, keywords } => {
            option(&id, punctuation.as_deref(), language.as_deref(), itn.as_deref(), keywords.as_deref())
        }
    }
}

/// 받을 수 있는 모델은 공개 목록에 있는 것뿐이다(`auto`·직접 넣은 파일은 안 된다).
fn downloadable(id: &str) -> Result<&'static CatalogEntry, CliError> {
    VoiceModel::parse(id).as_ref().and_then(catalog_entry).ok_or_else(|| {
        CliError::new("unknown_model", t!("voice_model_unknown", id = id))
            .allowed(CATALOG.iter().map(|e| e.id.to_string()).collect())
    })
}

/// 이 컴퓨터에 권할 모델. 장치를 알 수 없으면 `None`.
fn recommended(config: &Config, probe: &DeviceProbe) -> Option<VoiceModel> {
    if probe.gpu == GpuProbe::Unknown {
        return None;
    }
    let gpu = match config.engine.voice.backend {
        VoiceBackend::Auto => probe.auto_uses_gpu(),
        VoiceBackend::Gpu => matches!(probe.gpu, GpuProbe::Found(_)),
        VoiceBackend::Cpu => false,
    };
    Some(voice_models::recommended_available(gpu, config.engine.voice.engine, |e| probe.has_engine(e)))
}

fn list() -> CliResult {
    let config: Config = store::read()?;
    let probe = voice_devices::probe_full();
    let best = recommended(&config, &probe);
    let mut rows = Vec::new();
    let mut models = Vec::new();
    for e in &CATALOG {
        let model = VoiceModel::catalog(e.id);
        let size = voice_models::total_size(e);
        let engine_ready = probe.has_engine(e.engine);
        let (state, label) = match voice_models::install_state_default(&model) {
            _ if !engine_ready => ("engine_missing", t!("voice_model_engine_missing")),
            InstallState::Missing => ("missing", t!("voice_model_state_missing")),
            InstallState::Partial(n) => ("partial", t!("voice_model_state_partial", pct = percent(n, size))),
            InstallState::InUserDir(_) => ("installed", t!("voice_model_state_installed")),
            InstallState::InSystemDir(_) => ("system", t!("voice_model_state_system")),
        };
        let is_best = best.as_ref() == Some(&model);
        let mark = if is_best { format!("  [{}]", t!("voice_model_recommended")) } else { String::new() };
        rows.push(vec![
            e.id.to_string(),
            e.title.to_string(),
            e.engine.as_str().to_string(),
            format_size(size),
            e.license.to_string(),
            format!("{label}{mark}"),
        ]);
        models.push(json!({
            "id": e.id, "title": e.title, "engine": e.engine.as_str(), "size_bytes": size,
            "license": e.license, "state": state, "recommended": is_best,
        }));
    }
    let mut out = text::table(&rows);
    let local = voice_models::local_models(&voice_models::search_dirs());
    let locals: Vec<_> = local.iter().map(|(m, p)| json!({ "id": m.as_str(), "path": p })).collect();
    if !local.is_empty() {
        let rows: Vec<Vec<String>> =
            local.iter().map(|(m, p)| vec![m.as_str().to_string(), p.display().to_string()]).collect();
        let _ = write!(out, "\n\n{}\n{}", t!("voice_model_local_title"), text::table(&rows));
    }
    let dir = voice_models::user_dir();
    if let Some(d) = &dir {
        let _ = write!(out, "\n\n{}", t!("voice_model_folder", dir = d.display()));
    }
    if best.is_none() {
        let _ = write!(out, "\n{}", t!("voice_model_recommend_unknown"));
    }
    Ok(Reply::new(out, json!({ "folder": dir, "models": models, "local": locals })))
}

fn consent(e: &CatalogEntry) -> String {
    let mut lines = vec![
        t!("voice_dl_consent_body").to_string(),
        String::new(),
        format!("  {}", t!("voice_dl_consent_model", title = e.title, file = e.file)),
        format!("  {}", t!("voice_dl_consent_source", source = voice_models::source_label(e))),
        format!("      {}", e.page_url),
        format!("  {}", t!("voice_dl_consent_license", license = e.license)),
        format!("  {}", t!("voice_dl_consent_size", size = format_size(voice_models::total_size(e)))),
    ];
    if let Some(d) = voice_models::user_dir() {
        lines.push(format!("  {}", t!("voice_dl_consent_dest", dir = d.display())));
    }
    if let Some(notice) = e.notice {
        lines.push(String::new());
        lines.extend(notice.lines().map(|l| format!("  {l}")));
    }
    lines.extend([String::new(), t!("voice_dl_consent_note").to_string(), String::new()]);
    lines.join("\n")
}

fn download_error(code: &DlErrorCode, detail: &str) -> CliError {
    let (name, message) = match code {
        DlErrorCode::UnknownModel => ("unknown_model", t!("voice_dl_err_unknown")),
        DlErrorCode::Busy => ("busy", t!("voice_dl_err_busy")),
        DlErrorCode::NoSpace { need, .. } if *need > 0 => {
            ("no_space", t!("voice_dl_err_no_space", need = format_size(*need)))
        }
        DlErrorCode::NoSpace { .. } => ("no_space", t!("voice_dl_err_no_space_unknown")),
        DlErrorCode::Network => ("network", t!("voice_dl_err_network")),
        DlErrorCode::Http(c) => ("network", t!("voice_dl_err_http", code = c)),
        DlErrorCode::Checksum => ("checksum", t!("voice_dl_err_checksum")),
        DlErrorCode::Io => ("io_error", t!("voice_dl_err_io")),
        DlErrorCode::Outdated => ("voice_outdated", t!("voice_dl_err_outdated")),
        DlErrorCode::Other(c) => ("download_failed", c.as_str().into()),
    };
    let message = if detail.is_empty() { message.to_string() } else { format!("{message} ({detail})") };
    CliError::new(name, message)
}

fn download(id: &str, yes: bool, prompt: Prompt) -> CliResult {
    let e = downloadable(id)?;
    let model = VoiceModel::catalog(e.id);
    if let InstallState::InUserDir(path) | InstallState::InSystemDir(path) = voice_models::install_state_default(&model) {
        let data = json!({ "id": e.id, "path": path, "downloaded": false });
        return Ok(Reply::new(t!("voice_model_already", title = e.title), data));
    }
    if !voice_devices::probe_full().has_engine(e.engine) {
        let message = t!("voice_model_engine_missing_dl", engine = e.engine.as_str());
        return Err(CliError::new("engine_missing", message));
    }
    // `-y` 여도 무엇을 어떤 조건으로 받는지는 보인다. 진행 상황도 결과와 섞이지 않게 표준 오류로 낸다.
    if !prompt.json {
        eprintln!("{}", consent(e));
    }
    prompt.confirm(yes, &t!("voice_dl_confirm", size = format_size(voice_models::total_size(e))), &[])?;

    let (tx, rx) = std::sync::mpsc::channel::<DlEvent>();
    // 버려도 받기는 이어진다. Ctrl+C 는 같은 그룹의 자식도 받아 `.part` 를 남기고 멈춘다.
    let _job = DownloadJob::spawn(model, move |event| {
        let _ = tx.send(event);
    })
    .map_err(|err| match err.kind() {
        io::ErrorKind::NotFound => CliError::new("voice_missing", t!("voice_dl_err_missing_binary")),
        _ => CliError::io(&err),
    })?;
    let live = !prompt.json && io::stderr().is_terminal();
    for event in rx {
        match event {
            DlEvent::Start { total, from, .. } if from > 0 && !prompt.json => {
                eprintln!("{}", t!("voice_dl_resuming", from = format_size(from), total = format_size(total)));
            }
            DlEvent::Progress { done, total } if live => {
                let (pct, done, total) = (percent(done, total), done / 1_000_000, total / 1_000_000);
                eprint!("\r{}", t!("voice_dl_progress", pct = pct, done = done, total = total));
            }
            DlEvent::Verifying if !prompt.json => {
                eprintln!("{}{}", if live { "\n" } else { "" }, t!("voice_dl_verifying"));
            }
            DlEvent::Done(path) => {
                let data = json!({ "id": e.id, "path": path, "downloaded": true });
                return Ok(Reply::new(t!("voice_dl_done", path = path.display()), data));
            }
            DlEvent::Error { code, detail } => {
                if live {
                    eprintln!();
                }
                return Err(download_error(&code, &detail));
            }
            // 결과 없이 끝났다(Ctrl+C 등). 받던 파일은 남아 있다.
            DlEvent::Exited(_) => break,
            _ => {}
        }
    }
    Err(CliError::new("interrupted", t!("voice_dl_interrupted")))
}

fn remove(id: &str, yes: bool, prompt: Prompt) -> CliResult {
    let e = downloadable(id)?;
    let model = VoiceModel::catalog(e.id);
    match voice_models::install_state_default(&model) {
        InstallState::InUserDir(_) | InstallState::Partial(_) => {}
        InstallState::InSystemDir(path) => {
            let message = t!("voice_model_remove_system", path = path.display());
            return Err(CliError::new("system_model", message));
        }
        InstallState::Missing => {
            return Err(CliError::new("not_found", t!("voice_model_remove_none", title = e.title)));
        }
    }
    let size = format_size(voice_models::total_size(e));
    prompt.confirm(yes, &t!("voice_model_remove_confirm", title = e.title, size = size), &[])?;
    remove_model(&model).map_err(|err| {
        if is_busy(&err) { download_error(&DlErrorCode::Busy, "") } else { CliError::io(&err) }
    })?;
    Ok(Reply::new(t!("removed", item = e.title), json!({ "id": e.id })))
}

/// 모델 옵션을 보이거나 바꾼다. 모델이 못 하는 값은 거절한다(설정 앱과 같은 규칙).
fn option(
    id: &str,
    punctuation: Option<&str>,
    language: Option<&str>,
    itn: Option<&str>,
    keywords: Option<&str>,
) -> CliResult {
    let unknown = || CliError::new("unknown_model", t!("voice_option_bad_model", id = id));
    let model = VoiceModel::parse(id).filter(|m| *m != VoiceModel::Auto).ok_or_else(unknown)?;
    let caps = voice_models::option_caps(&model).ok_or_else(unknown)?;
    if let Some(file) = model.local_file() {
        let local = voice_models::local_models(&voice_models::search_dirs());
        if !local.iter().any(|(m, _)| m.local_file() == Some(file)) {
            return Err(CliError::new("not_found", t!("voice_option_no_local", file = file)));
        }
    }
    let languages: Vec<&str> = VoiceLanguage::ALL
        .iter()
        .filter(|l| match l {
            VoiceLanguage::Ko => true,
            VoiceLanguage::En => caps.english,
            VoiceLanguage::Auto => caps.auto_language,
        })
        .map(VoiceLanguage::as_str)
        .collect();
    let punctuations: Vec<&str> = Punctuation::ALL.iter().map(Punctuation::as_str).collect();
    let itns: &[&str] = if caps.itn { &["default", "on", "off"] } else { &["default"] };
    let switches: &[&str] = if caps.keywords { &["on", "off"] } else { &["off"] };
    let bad = |name: &str, value: &str, allowed: &[&str]| {
        CliError::new("invalid_value", format!("--{name}: {}", t!("invalid_value", value = value)))
            .allowed(allowed.iter().map(ToString::to_string).collect())
    };

    let edit = |o: &mut VoiceModelOptions| -> Result<(), CliError> {
        if let Some(v) = punctuation {
            o.punctuation = Punctuation::parse(v).ok_or_else(|| bad("punctuation", v, &punctuations))?;
        }
        if let Some(v) = language {
            o.language = VoiceLanguage::parse(v)
                .filter(|l| languages.contains(&l.as_str()))
                .ok_or_else(|| bad("language", v, &languages))?;
        }
        if let Some(v) = itn {
            o.itn = match v.trim().to_ascii_lowercase().as_str() {
                "default" => None,
                "on" | "true" if caps.itn => Some(true),
                "off" | "false" if caps.itn => Some(false),
                _ => return Err(bad("itn", v, itns)),
            };
        }
        if let Some(v) = keywords {
            // 켬이 기본이라 `on` 은 항목을 비운다.
            o.keywords = match v.trim().to_ascii_lowercase().as_str() {
                "on" | "true" if caps.keywords => None,
                // 못 받는 모델은 이미 꺼진 것과 같다
                "off" | "false" => caps.keywords.then_some(false),
                _ => return Err(bad("keywords", v, switches)),
            };
        }
        Ok(())
    };
    let name = model.as_str().to_string();
    let current = if punctuation.is_none() && language.is_none() && itn.is_none() && keywords.is_none() {
        store::read::<Config>()?.engine.voice.options_for(&name)
    } else {
        store::update::<Config, _>(|config| {
            let before = config.engine.voice.options_for(&name);
            let mut o = before.clone();
            edit(&mut o)?;
            if o == before {
                return Ok(Change::Keep(o));
            }
            config.engine.voice.set_options_for(&name, o.clone());
            Ok(Change::Save(o))
        })?
    };
    let itn_now = current.itn.map_or("default", |on| if on { "on" } else { "off" });
    let row = |name: &str, value: &str, allowed: &[&str]| {
        vec![format!("  {name}"), value.to_string(), format!("({})", allowed.join(" · "))]
    };
    let mut rows = vec![
        row("punctuation", current.punctuation.as_str(), &punctuations),
        row("language", current.language.as_str(), &languages),
    ];
    if caps.itn {
        rows.push(row("itn", itn_now, itns));
    }
    let keywords_now = if caps.keywords && current.keywords_on() { "on" } else { "off" };
    if caps.keywords {
        rows.push(row("keywords", keywords_now, switches));
    }
    Ok(Reply::new(
        format!("{name}\n{}", text::table(&rows)),
        json!({
            "id": name,
            "options": { "punctuation": current.punctuation.as_str(), "language": current.language.as_str(), "itn": itn_now, "keywords": keywords_now },
            "allowed": { "punctuation": punctuations, "language": languages, "itn": itns, "keywords": switches },
        }),
    ))
}
