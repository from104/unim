//! 실행 중인 데몬·음성 서비스에 보내는 명령(`trigger`, `commit-text`, `daemon`, `voice toggle|start|stop`).

use crate::args::DaemonCommand;
#[cfg(not(windows))]
use crate::output::Reply;
use crate::output::{CliError, CliResult};
#[cfg(not(windows))]
use crate::text;
use rust_i18n::t;
#[cfg(not(windows))]
use serde_json::json;
#[cfg(not(windows))]
use std::time::Duration;

/// 데몬이 아는 동작. 데몬은 모르는 이름도 조용히 받으므로 보내기 전에 여기서 가린다.
#[cfg(not(windows))]
const ACTIONS: &[&str] = &["emoji_popup"];
/// 진단용이라 목록에는 보이지 않지만 받는다.
#[cfg(not(windows))]
const HIDDEN_ACTIONS: &[&str] = &["notify_test"];

/// Windows 는 입력기가 앱마다 그 안에서 돌아 명령을 받을 데몬이 없다.
#[cfg(windows)]
mod platform {
    use super::{CliError, CliResult, DaemonCommand, t};

    fn unsupported(command: &str) -> CliResult {
        Err(CliError::new("unsupported_platform", t!("windows_unsupported", cmd = command)))
    }

    pub fn trigger(_: &str) -> CliResult {
        unsupported("trigger")
    }

    pub fn commit_text(_: &str, _: u64, _: &str) -> CliResult {
        unsupported("commit-text")
    }

    pub fn query(_: &DaemonCommand) -> CliResult {
        unsupported("daemon")
    }

    pub fn voice(action: &str) -> CliResult {
        unsupported(&format!("voice {action}")).map_err(|e| e.hint(t!("windows_unsupported_voice_hint")))
    }
}
#[cfg(windows)]
pub use platform::{commit_text, query, trigger, voice};

#[cfg(not(windows))]
fn block_on<T>(work: impl Future<Output = Result<T, CliError>>) -> Result<T, CliError> {
    let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build().map_err(|e| CliError::io(&e))?;
    runtime.block_on(work)
}

#[cfg(not(windows))]
#[allow(clippy::needless_pass_by_value, reason = "map_err 에 바로 넘긴다")]
fn unreachable_daemon(e: impl ToString) -> CliError {
    CliError::new("daemon_unreachable", t!("daemon_unreachable", error = e.to_string())).hint(t!("daemon_hint"))
}

/// 부른 뒤의 실패. 데몬이 없어서 난 것이면 버스가 준 오류 이름 대신 그렇다고 말한다.
#[cfg(not(windows))]
fn call_failed(e: &zbus::Error, message: impl Into<String>) -> CliError {
    let absent = matches!(e, zbus::Error::MethodError(name, ..) if name.ends_with(".ServiceUnknown"));
    if absent { unreachable_daemon(t!("daemon_not_running")) } else { CliError::new("daemon_error", message) }
}

#[cfg(not(windows))]
pub fn trigger(action: &str) -> CliResult {
    if !ACTIONS.contains(&action) && !HIDDEN_ACTIONS.contains(&action) {
        let e = CliError::new("unknown_action", t!("trigger_unknown", action = action));
        let e = e.allowed(ACTIONS.iter().map(ToString::to_string).collect());
        return Err(match text::closest(action, ACTIONS.iter().copied()) {
            Some(near) => e.hint(t!("did_you_mean", name = near)),
            None => e,
        });
    }
    block_on(async {
        let client = unim_dbus::client::UnimClient::connect().await.map_err(unreachable_daemon)?;
        let daemon = client.input_method().await.map_err(unreachable_daemon)?;
        daemon
            .trigger_action(action)
            .await
            .map_err(|e| call_failed(&e, t!("trigger_failed", action = action, error = e)))
    })?;
    Ok(Reply::new(t!("trigger_sent", action = action), json!({ "action": action })))
}

#[cfg(not(windows))]
pub fn commit_text(text: &str, delay: u64, source: &str) -> CliResult {
    let committed = block_on(async {
        let client = unim_dbus::client::UnimClient::connect().await.map_err(unreachable_daemon)?;
        let daemon = client.input_method().await.map_err(unreachable_daemon)?;
        if delay > 0 {
            eprintln!("{}", t!("commit_text_waiting", secs = delay));
            tokio::time::sleep(Duration::from_secs(delay)).await;
        }
        daemon
            .commit_external_text(text, source)
            .await
            .map_err(|e| call_failed(&e, t!("commit_text_failed", error = e)))
    })?;
    let chars = text.chars().count();
    if !committed {
        return Err(CliError::new("commit_refused", t!("commit_text_refused")).exit(2));
    }
    Ok(Reply::new(t!("commit_text_success", chars = chars), json!({ "chars": chars })))
}

#[cfg(not(windows))]
pub fn query(command: &DaemonCommand) -> CliResult {
    let frontends = async {
        let client = unim_dbus::client::UnimClient::connect().await.map_err(unreachable_daemon)?;
        let daemon = client.input_method().await.map_err(unreachable_daemon)?;
        daemon
            .get_active_frontends()
            .await
            .map_err(|e| call_failed(&e, t!("frontends_failed", error = e)))
    };
    match command {
        DaemonCommand::Frontends => {
            let names = block_on(frontends)?;
            let text = if names.is_empty() { t!("frontends_none").to_string() } else { names.join("\n") };
            Ok(Reply::new(text, json!({ "frontends": names })))
        }
        // 물어보는 것만으로 데몬이 켜지지 않게, 이름을 가진 프로세스가 있는지부터 본다.
        DaemonCommand::Status => block_on(async {
            if !is_running().await {
                return Ok(Reply::new(t!("daemon_not_running"), json!({ "running": false, "frontends": [] })));
            }
            let names = frontends.await?;
            let list = if names.is_empty() { t!("frontends_none").to_string() } else { names.join(", ") };
            Ok(Reply::new(
                t!("daemon_running", frontends = list),
                json!({ "running": true, "frontends": names }),
            ))
        }),
    }
}

#[cfg(not(windows))]
async fn is_running() -> bool {
    let Ok(connection) = zbus::Connection::session().await else { return false };
    let Ok(bus) = zbus::fdo::DBusProxy::new(&connection).await else { return false };
    let Ok(name) = zbus::names::BusName::try_from(unim_dbus::BUS_NAME) else { return false };
    bus.name_has_owner(name).await.unwrap_or(false)
}

#[cfg(not(windows))]
pub fn voice(action: &str) -> CliResult {
    let method = match action {
        "start" => "Start",
        "stop" => "Stop",
        _ => "Toggle",
    };
    block_on(async {
        unim_dbus::voice_client::call(method).await.map_err(|e| {
            CliError::new("voice_unreachable", t!("voice_call_failed", action = action, error = e))
                .hint(t!("voice_call_hint"))
        })
    })?;
    Ok(Reply::new(t!("voice_call_sent", action = action), json!({ "action": action })))
}
