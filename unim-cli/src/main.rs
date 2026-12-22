

use clap::Parser;
use rust_i18n::t;
use std::io;
use std::process;

mod args;
mod convert;
mod config_show;
mod key_checks;
mod config_set;
mod config_interactive;
mod dict_cmd;
mod layout_cmd;
// ─────────────────────────────────────────────────────────────────────────────
// 단축키 성격 필드 검증 헬퍼 단위 테스트.
//
// 판정은 전부 엔진 파서(단일 진실 공급원)에 위임하므로, 여기서 고정하는 것은
// **CLI 정책**이다: 차단하지 않고 경고만 내되 미지 표기가 있으면 성공 에코를
// 억제한다(`any_unknown`), 중복 판정은 "다른 역할"만 본다.
// ─────────────────────────────────────────────────────────────────────────────
#[cfg(test)]
mod tests;

use args::{Cli, Commands, ConfigCommands, DaemonCommands, DictCommands, HanjaDictCommand, LayoutAction, UserDictCommand, VoiceCommands};
use convert::{ConvertConfig, run_convert};
use config_show::config_show;
use config_set::{config_path, config_reset, config_set};
use config_interactive::config_interactive;
use dict_cmd::{MultiRemoveGate, confirm_multi_removal, handle_blacklist, user_dict_add_many, user_dict_clear, user_dict_list, user_dict_path, user_dict_remove_many};
use layout_cmd::{layout_describe, layout_list, layout_validate};

rust_i18n::i18n!("locales", fallback = "en");

mod hanja_dict;

mod snippet_cmd;

mod voice_model;

// ─────────────────────────────────────────────────────────────────────────────
// Help text helpers (i18n via rust-i18n)
//
// clap derive의 about/long_about/help/long_help 속성은 expr를 받으므로 함수
// 호출로 런타임 i18n 키를 해석할 수 있다. main()에서 LANG/LC_ALL 기반 로케일을
// `Cli::parse()` 보다 먼저 설정하므로, 여기서 호출되는 t!() 매크로는 사용자
// 환경 언어로 해석된다.
// ─────────────────────────────────────────────────────────────────────────────
fn h(key: &str) -> String {
    t!(key).to_string()
}

/// `voice-engine` 도움말 — 엔진 이름은 코어 엔진 표에서 채운다(엔진을 더해도 번역문을 고치지 않게).
fn voice_engine_help() -> String {
    let engines: Vec<&str> = unim::voice_models::selectable_engines()
        .iter()
        .filter(|e| **e != unim::config::VoiceEngine::Auto)
        .map(unim::config::VoiceEngine::as_str)
        .collect();
    t!("help_ck_voice_engine", engines = engines.join(" / ")).to_string()
}

fn handle_config(command: Option<ConfigCommands>) {
    match command {
        Some(ConfigCommands::Show) => config_show(),
        Some(ConfigCommands::Set { key, value }) => {
            if let Err(e) = config_set(key, &value) {
                eprintln!("{}", t!("execution_error", error = e));
                process::exit(1);
            }
        }
        Some(ConfigCommands::Path) => config_path(),
        Some(ConfigCommands::Reset) => {
            if let Err(e) = config_reset() {
                eprintln!("{}", t!("execution_error", error = e));
                process::exit(1);
            }
        }
        Some(ConfigCommands::Interactive) => config_interactive(),
        Some(ConfigCommands::Layout { action }) => match action {
            LayoutAction::List => layout_list(),
            LayoutAction::Describe { name } => layout_describe(&name),
            LayoutAction::Validate { file } => {
                let code = layout_validate(&file);
                process::exit(code);
            }
        },
        // 이동됨(하위 호환 숨김 별칭) — `unim-cli dict` 로 옮긴 서브커맨드.
        // 동작은 그대로 유지하되 stderr 에 새 경로 안내를 낸다.
        Some(ConfigCommands::UserDict { action }) => {
            eprintln!(
                "{}",
                t!("moved_subcommand_warning", new = "dict user-dict")
            );
            dispatch_user_dict(action);
        }
        Some(ConfigCommands::Blacklist { action }) => {
            eprintln!("{}", t!("moved_subcommand_warning", new = "dict blacklist"));
            handle_blacklist(action);
        }
        None => {
            config_show();
            println!("\n{}", t!("help_hint"));
        }
    }
}

fn handle_dict(command: Option<DictCommands>) {
    match command {
        Some(DictCommands::UserDict { action }) => dispatch_user_dict(action),
        Some(DictCommands::Blacklist { action }) => handle_blacklist(action),
        Some(DictCommands::Hanja { action }) => dispatch_hanja_dict(action),
        None => {
            println!("{}", t!("dict_no_subcommand_hint"));
        }
    }
}

fn dispatch_hanja_dict(action: HanjaDictCommand) {
    match action {
        HanjaDictCommand::List { hangul } => hanja_dict::run_list(hangul.as_deref()),
        HanjaDictCommand::Add {
            hangul,
            hanja,
            meaning,
        } => hanja_dict::run_add(&hangul, &hanja, meaning.as_deref()),
        HanjaDictCommand::Edit {
            hangul,
            hanja,
            new_hangul,
            new_hanja,
            meaning,
        } => hanja_dict::run_edit(&hangul, &hanja, new_hangul, new_hanja, meaning),
        HanjaDictCommand::Remove { hangul, hanja, yes } => {
            hanja_dict::run_remove(&hangul, hanja.as_deref(), yes);
        }
        HanjaDictCommand::Clear { yes } => hanja_dict::run_clear(yes),
        HanjaDictCommand::Path => hanja_dict::run_path(),
    }
}

fn dispatch_user_dict(action: UserDictCommand) {
    match action {
        UserDictCommand::List => user_dict_list(),
        UserDictCommand::Add { words, note } => {
            if !user_dict_add_many(&words, note.as_deref()) {
                process::exit(1);
            }
        }
        UserDictCommand::Remove { words, yes } => match confirm_multi_removal(&words, yes) {
            MultiRemoveGate::Proceed => {
                if !user_dict_remove_many(&words) {
                    process::exit(1);
                }
            }
            MultiRemoveGate::Cancelled => process::exit(1),
            MultiRemoveGate::NeedsYes => {
                eprintln!("{}: {}", t!("error_label"), t!("dict_multi_remove_needs_yes"));
                process::exit(1);
            }
        },
        UserDictCommand::Clear => {
            if let Err(e) = user_dict_clear() {
                eprintln!("{}: {}", t!("error_label"), e);
                process::exit(1);
            }
        }
        UserDictCommand::Path => user_dict_path(),
    }
}

// ─────────────────────────────────────────────────────────────────────────────
// Daemon query path
// ─────────────────────────────────────────────────────────────────────────────

/// 데몬의 `GetActiveFrontends` RPC를 호출하여 현재 등록된 프런트엔드 목록 출력.
async fn run_daemon_frontends() -> Result<(), String> {
    let client = unim_dbus::client::UnimClient::connect()
        .await
        .map_err(|e| format!("daemon unreachable: {e}"))?;
    let im = client
        .input_method()
        .await
        .map_err(|e| format!("input_method proxy failed: {e}"))?;
    let frontends = im
        .get_active_frontends()
        .await
        .map_err(|e| format!("GetActiveFrontends failed: {e}"))?;
    if frontends.is_empty() {
        println!("(none)");
    } else {
        for name in &frontends {
            println!("{name}");
        }
    }
    Ok(())
}

// Trigger path — universal entry point for OS shortcut tools (KDE, Hyprland, AHK ...)
// ─────────────────────────────────────────────────────────────────────────────

/// 데몬의 `org.atit.unim.InputMethod.TriggerAction` RPC를 호출.
///
/// GNOME extension처럼 자체 `InputContext`를 가지는 클라이언트와 달리, CLI는
/// 어느 `InputContext`인지 알 수 없으므로 InputMethod-level RPC를 사용한다.
/// 데몬은 마지막으로 보고된 cursor 좌표로 `ShowEmojiPopup` 시그널을 발행한다.
async fn run_trigger(action: &str) -> Result<(), String> {
    let client = unim_dbus::client::UnimClient::connect()
        .await
        .map_err(|e| t!("trigger_error_daemon_unreachable", err = e.to_string()).to_string())?;
    let im = client
        .input_method()
        .await
        .map_err(|e| t!("trigger_error_daemon_unreachable", err = e.to_string()).to_string())?;
    im.trigger_action(action).await.map_err(|e| {
        t!(
            "trigger_error_action_failed",
            action = action,
            err = e.to_string()
        )
        .to_string()
    })?;
    println!("{}", t!("trigger_success", action = action));
    Ok(())
}

/// 데몬의 `org.atit.unim.InputMethod.CommitExternalText` RPC 호출 — 음성 입력과 같은 경로의
/// 수동 확인용. 반환: 실제 커밋 여부.
async fn run_commit_text(text: &str, delay: u64, source: &str) -> Result<bool, String> {
    let client = unim_dbus::client::UnimClient::connect()
        .await
        .map_err(|e| t!("trigger_error_daemon_unreachable", err = e.to_string()).to_string())?;
    let im = client
        .input_method()
        .await
        .map_err(|e| t!("trigger_error_daemon_unreachable", err = e.to_string()).to_string())?;
    if delay > 0 {
        println!("{}", t!("commit_text_waiting", secs = delay));
        tokio::time::sleep(std::time::Duration::from_secs(delay)).await;
    }
    im.commit_external_text(text, source)
        .await
        .map_err(|e| t!("commit_text_error_failed", err = e.to_string()).to_string())
}

/// Windows 에서 데몬(D-Bus)이 있어야 하는 명령을 막는다 — 연결 오류 대신 이유를 알리고 끝낸다.
/// Windows 는 입력기가 앱마다 그 앱 안에서 돌아 명령을 받을 데몬이 없다. 반환형을 `!` 로 두지 않는
/// 것은 호출 뒤 코드가 Windows 빌드에서 unreachable 경고를 내지 않게 하려는 것이다(실제로는 돌아오지 않는다).
#[cfg(windows)]
fn windows_unsupported(cmd: &str, hint: Option<&str>) {
    eprintln!("{}", t!("windows_unsupported_cmd", cmd = cmd));
    if let Some(key) = hint {
        eprintln!("{}", t!(key));
    }
    process::exit(1);
}

/// 출력 언어. `LC_ALL`·`LANG`(빈 값 제외) 순으로 따르고, 없으면 Windows 는 OS 표시 언어(한국어면 ko),
/// 그 밖은 en.
fn detect_locale() -> String {
    let env = |k: &str| std::env::var(k).ok().filter(|v| !v.trim().is_empty());
    if let Some(v) = env("LC_ALL").or_else(|| env("LANG")) {
        return v;
    }
    #[cfg(windows)]
    if unim_windows_common::help::ui_language_is_korean() {
        return "ko".to_string();
    }
    "en".to_string()
}

fn main() -> io::Result<()> {
    let locale = detect_locale();
    let locale = locale.split('.').next().unwrap_or("en");
    let locale = locale.split(['_', '-']).next().unwrap_or("en");
    rust_i18n::set_locale(locale);

    let cli = Cli::parse();

    match cli.command {
        Some(Commands::Config { command }) => {
            handle_config(command);
            Ok(())
        }
        Some(Commands::Trigger { action }) => {
            #[cfg(windows)]
            windows_unsupported("trigger", None);
            // tokio 런타임은 trigger 호출 시에만 빌드 (변환·config 경로는 sync 유지)
            let runtime = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .map_err(|e| io::Error::other(format!("tokio runtime build failed: {e}")))?;
            if let Err(e) = runtime.block_on(run_trigger(&action)) {
                eprintln!("{}", t!("execution_error", error = e));
                process::exit(1);
            }
            Ok(())
        }
        Some(Commands::CommitText {
            text,
            delay,
            source,
        }) => {
            handle_commit_text(&text, delay, &source)
        }
        Some(Commands::Voice { command }) => {
            handle_voice(command)
        }
        Some(Commands::Daemon { command }) => {
            #[cfg(windows)]
            windows_unsupported("daemon", None);
            let runtime = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .map_err(|e| io::Error::other(format!("tokio runtime build failed: {e}")))?;
            match command {
                DaemonCommands::Frontends => {
                    if let Err(e) = runtime.block_on(run_daemon_frontends()) {
                        eprintln!("{}", t!("execution_error", error = e));
                        process::exit(1);
                    }
                }
            }
            Ok(())
        }
        Some(Commands::Dict { command }) => {
            handle_dict(command);
            Ok(())
        }
        Some(Commands::Snippet { command }) => {
            snippet_cmd::handle(command);
            Ok(())
        }
        None => {
            let config = ConvertConfig::from_cli(&cli);

            for warning in &config.warnings {
                eprintln!("{}", t!("warning_label", warning = warning));
            }

            if let Err(e) = run_convert(&config) {
                eprintln!("{}", t!("execution_error", error = e.to_string()));
                process::exit(1);
            }

            Ok(())
        }
    }
}

/// `commit-text` 명령: 글을 데몬에 넘겨 확정 입력한다.
fn handle_commit_text(text: &str, delay: u64, source: &str) -> io::Result<()> {
    #[cfg(windows)]
    windows_unsupported("commit-text", None);
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(|e| io::Error::other(format!("tokio runtime build failed: {e}")))?;
    match runtime.block_on(run_commit_text(text, delay, source)) {
        Ok(true) => {
            println!("{}", t!("commit_text_success", chars = text.chars().count()));
            Ok(())
        }
        Ok(false) => {
            eprintln!("{}", t!("commit_text_refused"));
            process::exit(2);
        }
        Err(e) => {
            eprintln!("{}", t!("execution_error", error = e));
            process::exit(1);
        }
    }
}

/// `voice` 명령: 받아쓰기를 켜고 끄거나 모델을 관리한다.
fn handle_voice(command: VoiceCommands) -> io::Result<()> {
    let method = match command {
        VoiceCommands::Toggle => "Toggle",
        VoiceCommands::Start => "Start",
        VoiceCommands::Stop => "Stop",
        VoiceCommands::Model { command } => {
            voice_model::handle(command);
            return Ok(());
        }
    };
    #[cfg(windows)]
    windows_unsupported(
        &format!("voice {}", method.to_lowercase()),
        Some("windows_unsupported_voice_hint"),
    );
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(|e| io::Error::other(format!("tokio runtime build failed: {e}")))?;
    match runtime.block_on(unim_dbus::voice_client::call(method)) {
        Ok(()) => println!("{}", t!("voice_call_success", method = method)),
        Err(e) => {
            eprintln!("{}", t!("voice_call_failed", method = method, err = e));
            process::exit(1);
        }
    }
    Ok(())
}
