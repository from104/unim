//! toolkit-free `DBus` 헬퍼 — 설정 저장 전파

use unim::config::Config;
use unim::unim_log;

/// 설정 파일을 저장했다고 데몬에 알린다 (fire-and-forget).
///
/// - 파일 저장은 호출자 책임 (`Config::save_to_default_path`). 데몬은 파일을 다시 읽어 알리기만 한다.
/// - 실패해도 메인 스레드를 차단하지 않는다.
/// - `config` 는 `ReloadConfig` 를 모르는 옛 데몬이 아직 떠 있을 때만 쓴다(꾸러미를 올린 직후).
pub fn notify_config_saved_via_dbus(config: &Config, label: &str) {
    match serde_json::to_string(config) {
        Ok(json) => spawn_notify(json, label.to_string()),
        Err(e) => unim_log!("INDICATOR", "[Settings] JSON 직렬화 실패: {}", e),
    }
}

/// 메인 스레드를 차단하지 않게 별도 OS 스레드의 tokio current-thread 런타임에서 부른다.
fn spawn_notify(json: String, label: String) {
    std::thread::spawn(move || {
        let rt = match tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
        {
            Ok(rt) => rt,
            Err(e) => {
                unim_log!("INDICATOR", "[Settings] tokio 런타임 생성 실패: {}", e);
                return;
            }
        };
        rt.block_on(async move {
            match send(&json).await {
                Ok(()) => unim_log!("INDICATOR", "[Settings] DBus 설정 알림 성공 ({})", label),
                Err(e) => unim_log!("INDICATOR", "[Settings] DBus 설정 알림 실패 ({}): {}", label, e),
            }
        });
    });
}

async fn send(json: &str) -> zbus::Result<()> {
    use unim_dbus::client::InputMethodProxy;
    let conn = zbus::Connection::session().await?;
    let proxy = InputMethodProxy::new(&conn).await?;
    match proxy.reload_config().await {
        Err(zbus::Error::MethodError(name, ..)) if name == "org.freedesktop.DBus.Error.UnknownMethod" => {
            proxy.set_config_json(json).await
        }
        sent => sent,
    }
}
