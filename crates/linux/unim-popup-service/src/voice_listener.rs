//! unim-voice 상태 시그널 구독 → GTK 스레드의 음성 막대로 넘긴다.
//!
//! 상태의 출처는 unim-voice 하나(`org.atit.unim.Voice`)다. 데몬을 거치지 않는다 —
//! 확장 `voice_bar.js` 와 같은 시그널을 그대로 받는다.
//!
//! **unim-voice 를 깨우지 않는다**: 음성 모델을 올리는 무거운 서비스라, popup-service 가
//! 떴다는 이유로 D-Bus 자동 기동이 일어나면 안 된다. 그래서
//! - 시그널은 match rule 로만 받고(프록시를 만들지 않는다),
//! - 처음 상태는 이름에 주인이 **이미 있을 때만** 그 고유 이름(:1.xx)으로 묻는다
//!   (고유 이름 앞으로 보낸 호출은 자동 기동을 일으키지 않는다).
//!
//! 예외는 막대의 마이크 버튼이다: 사용자가 누르면 `Toggle` 을 **이름으로** 불러 D-Bus 활성화를 허용한다
//! (서비스가 아직 안 떠 있어도 뜨게). 구독·상태 조회와는 별개의 길이다.
//!
//! 설정(`voice_bar_visible` 등)은 데몬 `org.atit.unim.InputMethod` 의 `GetConfig`/`SetConfig` 로만
//! 읽고 쓴다(파일 직접 쓰기 금지). 바뀌면 데몬의 `ConfigChanged`·`ConfigChangedJson` 시그널로 따라간다.

use std::sync::mpsc::Sender;
use std::time::Duration;

use futures_util::StreamExt;
use tokio::sync::mpsc::UnboundedReceiver;
use unim::unim_log;
use zbus::Connection;

use crate::popup::voice::VoiceEvent;

const VOICE_NAME: &str = "org.atit.unim.Voice";
const VOICE_PATH: &str = "/org/atit/unim/Voice";
const VOICE_IFACE: &str = "org.atit.unim.Voice";

/// 막대(GTK 스레드) → D-Bus 스레드 요청.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum VoiceCmd {
    /// 마이크 버튼 — `org.atit.unim.Voice.Toggle` (서비스가 없으면 D-Bus 활성화로 뜬다)
    Toggle,
    /// 데몬 `SetConfig(key, value)`
    SetConfig(String, String),
    /// 데몬 `GetConfig(key)` 를 읽어 `VoiceEvent::Config` 로 돌려준다
    GetConfig(&'static str),
}

/// 막대가 따라가는 설정 키.
pub const WATCHED_KEYS: [&str; 4] = ["voice_bar_visible", "voice_microphone", "voice_beep", "voice_backend"];

/// 전체 config JSON(`ConfigChangedJson`)에서 막대가 보는 값을 뽑는다.
pub fn config_from_json(json: &str) -> Vec<(&'static str, String)> {
    let Ok(v) = serde_json::from_str::<serde_json::Value>(json) else { return Vec::new() };
    let Some(voice) = v.pointer("/engine/voice") else { return Vec::new() };
    let mut out = Vec::new();
    for (key, field) in [
        ("voice_bar_visible", "bar_visible"),
        ("voice_microphone", "microphone"),
        ("voice_beep", "beep"),
        ("voice_backend", "backend"),
    ] {
        let s = match voice.get(field) {
            Some(serde_json::Value::String(s)) => s.clone(),
            Some(serde_json::Value::Bool(b)) => b.to_string(),
            _ => continue,
        };
        out.push((key, s));
    }
    out
}

pub async fn run(conn: Connection, tx: Sender<VoiceEvent>, cmd_rx: UnboundedReceiver<VoiceCmd>) {
    tokio::spawn(command_loop(conn.clone(), tx.clone(), cmd_rx));
    tokio::spawn(config_watch(conn.clone(), tx.clone()));
    tokio::spawn(target_watch(conn.clone(), tx.clone()));
    tokio::spawn(installed_watch(conn.clone(), tx.clone()));

    let voice_rule = match zbus::MatchRule::builder()
        .msg_type(zbus::message::Type::Signal)
        .interface(VOICE_IFACE)
        .and_then(|b| b.path(VOICE_PATH))
    {
        Ok(b) => b.build(),
        Err(e) => {
            unim_log!("INDICATOR", "[VoiceBar] match rule 실패: {}", e);
            return;
        }
    };
    let owner_rule = match zbus::MatchRule::builder()
        .msg_type(zbus::message::Type::Signal)
        .sender("org.freedesktop.DBus")
        .and_then(|b| b.interface("org.freedesktop.DBus"))
        .and_then(|b| b.member("NameOwnerChanged"))
        .and_then(|b| b.arg(0, VOICE_NAME))
    {
        Ok(b) => b.build(),
        Err(e) => {
            unim_log!("INDICATOR", "[VoiceBar] match rule 실패: {}", e);
            return;
        }
    };

    let voice_stream = zbus::MessageStream::for_match_rule(voice_rule, &conn, Some(256)).await;
    let owner_stream = zbus::MessageStream::for_match_rule(owner_rule, &conn, Some(16)).await;
    let (voice_stream, owner_stream) = match (voice_stream, owner_stream) {
        (Ok(v), Ok(o)) => (v, o),
        (Err(e), _) | (_, Err(e)) => {
            unim_log!("INDICATOR", "[VoiceBar] 시그널 구독 실패: {}", e);
            return;
        }
    };
    unim_log!("INDICATOR", "[VoiceBar] unim-voice 시그널 구독 시작");

    // 구독 뒤에 처음 상태를 묻는다 — 사이에 바뀐 상태를 놓치지 않게.
    if let Some(state) = initial_state(&conn).await {
        let _ = tx.send(VoiceEvent::State(state));
    }

    let mut merged = futures_util::stream::select(voice_stream, owner_stream);
    while let Some(Ok(msg)) = merged.next().await {
        let header = msg.header();
        let Some(member) = header.member().map(std::string::ToString::to_string) else { continue };
        let ev = match member.as_str() {
            "StateChanged" => msg.body().deserialize::<(String,)>().ok().map(|(s,)| VoiceEvent::State(s)),
            "Level" => msg
                .body()
                .deserialize::<(f64, bool)>()
                .ok()
                .map(|(l, s)| VoiceEvent::Level(l, s)),
            "Result" => msg
                .body()
                .deserialize::<(String, bool)>()
                .ok()
                .map(|(text, committed)| VoiceEvent::Result { text, committed }),
            "Unrecognized" => Some(VoiceEvent::Unrecognized),
            "ModelMissing" => Some(VoiceEvent::ModelMissing),
            "NameOwnerChanged" => msg
                .body()
                .deserialize::<(String, String, String)>()
                .ok()
                .filter(|(_, _, new_owner)| new_owner.is_empty())
                .map(|_| VoiceEvent::Vanished),
            _ => None,
        };
        if let Some(ev) = ev
            && tx.send(ev).is_err() {
                break;
            }
    }
    unim_log!("INDICATOR", "[VoiceBar] unim-voice 시그널 스트림 종료");
}

/// unim-voice 가 떠 있거나 D-Bus 로 띄울 수 있으면 참. 묻지 못해도 참(있는데 숨기는 쪽이 더 나쁘다). 깨우지 않는다.
async fn voice_installed(conn: &Connection) -> bool {
    let probe = async {
        let dbus = zbus::fdo::DBusProxy::new(conn).await.ok()?;
        let name = zbus::names::BusName::try_from(VOICE_NAME).ok()?;
        if dbus.name_has_owner(name).await.ok()? {
            return Some(true);
        }
        let names = dbus.list_activatable_names().await.ok()?;
        Some(names.iter().any(|n| n.as_str() == VOICE_NAME))
    };
    probe.await.unwrap_or(true)
}

/// unim-voice 설치 여부를 [`VoiceEvent::Installed`] 로 넘긴다. 꾸러미를 깔거나 지울 때
/// (`ActivatableServicesChanged`)와 서비스가 뜨고 질 때 다시 묻는다. 구독하지 못하면 한 번만 묻는다.
async fn installed_watch(conn: Connection, tx: Sender<VoiceEvent>) {
    let wake = async {
        let dbus = zbus::fdo::DBusProxy::new(&conn).await?;
        let changed = dbus.inner().receive_signal("ActivatableServicesChanged").await?;
        let owner = dbus.receive_name_owner_changed_with_args(&[(0, VOICE_NAME)]).await?;
        zbus::Result::Ok(futures_util::stream::select(changed.map(|_| ()), owner.map(|_| ())))
    };
    let mut wake = match wake.await {
        Ok(stream) => Some(stream),
        Err(e) => {
            unim_log!("INDICATOR", "[VoiceBar] 설치 여부 시그널 구독 실패: {}", e);
            None
        }
    };
    loop {
        if tx.send(VoiceEvent::Installed(voice_installed(&conn).await)).is_err() {
            return;
        }
        let Some(stream) = wake.as_mut() else { return };
        if stream.next().await.is_none() {
            return;
        }
    }
}

/// unim-voice 가 이미 떠 있으면 지금 상태를 돌려준다. 없으면 None (깨우지 않는다).
async fn initial_state(conn: &Connection) -> Option<String> {
    let dbus = zbus::fdo::DBusProxy::new(conn).await.ok()?;
    let name = zbus::names::BusName::try_from(VOICE_NAME).ok()?;
    // 주인이 없으면 NameHasNoOwner 오류 — 자동 기동은 일어나지 않는다.
    let owner = dbus.get_name_owner(name).await.ok()?;
    let reply = conn
        .call_method(
            Some(owner.as_str()),
            VOICE_PATH,
            Some("org.freedesktop.DBus.Properties"),
            "Get",
            &(VOICE_IFACE, "State"),
        )
        .await
        .ok()?;
    let (value,): (zbus::zvariant::OwnedValue,) = reply.body().deserialize().ok()?;
    String::try_from(value).ok()
}

/// 막대가 보낸 요청을 처리한다. 하나가 오래 걸려도(D-Bus 활성화 대기) 다른 요청을 막지 않게 각자 태스크로 돌린다.
async fn command_loop(conn: Connection, tx: Sender<VoiceEvent>, mut cmd_rx: UnboundedReceiver<VoiceCmd>) {
    while let Some(cmd) = cmd_rx.recv().await {
        let conn = conn.clone();
        let tx = tx.clone();
        tokio::spawn(async move {
            match cmd {
                VoiceCmd::Toggle => {
                    // 이름으로 부른다 — 서비스가 없으면 D-Bus 활성화로 뜬다.
                    let r = conn
                        .call_method(Some(VOICE_NAME), VOICE_PATH, Some(VOICE_IFACE), "Toggle", &())
                        .await;
                    match r {
                        Ok(_) => unim_log!("INDICATOR", "[VoiceBar] Toggle 호출함"),
                        Err(e) => unim_log!("INDICATOR", "[VoiceBar] Toggle 실패: {}", e),
                    }
                }
                VoiceCmd::SetConfig(key, value) => {
                    let r = match unim_dbus::client::InputMethodProxy::new(&conn).await {
                        Ok(p) => p.set_config(&key, &value).await,
                        Err(e) => Err(e),
                    };
                    match r {
                        Ok(()) => unim_log!("INDICATOR", "[VoiceBar] SetConfig {} 완료", key),
                        Err(e) => unim_log!("INDICATOR", "[VoiceBar] SetConfig {} 실패: {}", key, e),
                    }
                }
                VoiceCmd::GetConfig(key) => {
                    if let Some(value) = get_config(&conn, key).await {
                        let _ = tx.send(VoiceEvent::Config { key: key.to_string(), value });
                    }
                }
            }
        });
    }
}

async fn get_config(conn: &Connection, key: &str) -> Option<String> {
    let p = unim_dbus::client::InputMethodProxy::new(conn).await.ok()?;
    p.get_config(key).await.ok()
}

const IM_NAME: &str = "org.atit.unim.InputMethod";

/// 데몬에서 넣을 칸 유무를 한 번 읽는다. 데몬이 없거나 옛 데몬(메서드 없음)이면 참 — 막지 않는다.
/// 시간 제한을 둔다: 응답을 기다리는 동안 구독 대기열이 막히지 않게.
async fn read_target(conn: &Connection) -> bool {
    let read = async {
        let p = unim_dbus::client::InputMethodProxy::new(conn).await.ok()?;
        p.input_target_ready().await.ok()
    };
    tokio::time::timeout(Duration::from_millis(1000), read).await.ok().flatten().unwrap_or(true)
}

/// 데몬의 `InputTargetChanged` 를 따라가 [`VoiceEvent::Target`] 으로 넘긴다. 데몬이 (다시) 뜨면
/// 현재 값을 읽고, 사라지면 참으로 돌린다.
async fn target_watch(conn: Connection, tx: Sender<VoiceEvent>) {
    let sig_rule = zbus::MatchRule::builder()
        .msg_type(zbus::message::Type::Signal)
        .interface("org.atit.unim.InputMethod")
        .and_then(|b| b.member("InputTargetChanged"))
        .map(zbus::match_rule::Builder::build);
    let owner_rule = zbus::MatchRule::builder()
        .msg_type(zbus::message::Type::Signal)
        .sender("org.freedesktop.DBus")
        .and_then(|b| b.interface("org.freedesktop.DBus"))
        .and_then(|b| b.member("NameOwnerChanged"))
        .and_then(|b| b.arg(0, IM_NAME))
        .map(zbus::match_rule::Builder::build);
    let (Ok(sig_rule), Ok(owner_rule)) = (sig_rule, owner_rule) else {
        unim_log!("INDICATOR", "[VoiceBar] 넣을 칸 match rule 실패");
        return;
    };
    let s1 = zbus::MessageStream::for_match_rule(sig_rule, &conn, Some(16)).await;
    let s2 = zbus::MessageStream::for_match_rule(owner_rule, &conn, Some(16)).await;
    let (Ok(s1), Ok(s2)) = (s1, s2) else {
        unim_log!("INDICATOR", "[VoiceBar] 넣을 칸 시그널 구독 실패");
        return;
    };
    // 구독 뒤에 처음 값을 읽는다(그 사이 바뀐 값을 놓치지 않게).
    let _ = tx.send(VoiceEvent::Target(read_target(&conn).await));
    let mut merged = futures_util::stream::select(s1.map(|m| (true, m)), s2.map(|m| (false, m)));
    while let Some((is_sig, msg)) = merged.next().await {
        let Ok(msg) = msg else { continue };
        let ev = if is_sig {
            msg.body().deserialize::<(bool,)>().ok().map(|(r,)| r)
        } else {
            // NameOwnerChanged(name, old, new): 새 소유자가 있으면 다시 읽고, 없으면 막지 않는다.
            match msg.body().deserialize::<(String, String, String)>() {
                Ok((_, _, new)) if !new.is_empty() => Some(read_target(&conn).await),
                Ok(_) => Some(true),
                Err(_) => None,
            }
        };
        if let Some(r) = ev
            && tx.send(VoiceEvent::Target(r)).is_err() {
                break;
            }
    }
}

/// 데몬 설정을 처음 읽고(데몬이 아직 없으면 재시도), 이후 변경 시그널을 따라간다.
async fn config_watch(conn: Connection, tx: Sender<VoiceEvent>) {
    let rule = |member: &'static str| {
        zbus::MatchRule::builder()
            .msg_type(zbus::message::Type::Signal)
            .interface("org.atit.unim.InputMethod")
            .and_then(|b| b.member(member))
            .map(zbus::match_rule::Builder::build)
    };
    let (Ok(r1), Ok(r2)) = (rule("ConfigChanged"), rule("ConfigChangedJson")) else {
        unim_log!("INDICATOR", "[VoiceBar] 설정 match rule 실패");
        return;
    };
    let s1 = zbus::MessageStream::for_match_rule(r1, &conn, Some(64)).await;
    let s2 = zbus::MessageStream::for_match_rule(r2, &conn, Some(16)).await;
    let (Ok(s1), Ok(s2)) = (s1, s2) else {
        unim_log!("INDICATOR", "[VoiceBar] 설정 시그널 구독 실패");
        return;
    };

    // 구독 뒤에 처음 값을 읽는다. 데몬이 아직 안 떴으면 기본값(true)으로 두고 조금씩 늘려 가며 다시 시도한다.
    let reader_conn = conn.clone();
    let reader_tx = tx.clone();
    tokio::spawn(async move {
        let mut wait = Duration::from_secs(3);
        loop {
            let mut got_all = true;
            for key in WATCHED_KEYS {
                match get_config(&reader_conn, key).await {
                    Some(value) => {
                        let _ = reader_tx.send(VoiceEvent::Config { key: key.to_string(), value });
                    }
                    None => got_all = false,
                }
            }
            if got_all {
                break;
            }
            tokio::time::sleep(wait).await;
            wait = (wait * 2).min(Duration::from_secs(30));
        }
    });

    let mut merged = futures_util::stream::select(s1, s2);
    while let Some(Ok(msg)) = merged.next().await {
        let header = msg.header();
        let Some(member) = header.member().map(std::string::ToString::to_string) else { continue };
        match member.as_str() {
            "ConfigChanged" => {
                if let Ok((key, value)) = msg.body().deserialize::<(String, String)>()
                    && WATCHED_KEYS.contains(&key.as_str()) {
                        let _ = tx.send(VoiceEvent::Config { key, value });
                    }
            }
            "ConfigChangedJson" => {
                if let Ok((json,)) = msg.body().deserialize::<(String,)>() {
                    for (key, value) in config_from_json(&json) {
                        let _ = tx.send(VoiceEvent::Config { key: key.to_string(), value });
                    }
                }
            }
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn json_payload_yields_watched_values() {
        let j = r#"{"engine":{"voice":{"bar_visible":false,"beep":true,"microphone":"usb","backend":"cpu","toggle_keys":["A"]}}}"#;
        let v = config_from_json(j);
        assert!(v.contains(&("voice_bar_visible", "false".to_string())));
        assert!(v.contains(&("voice_beep", "true".to_string())));
        assert!(v.contains(&("voice_microphone", "usb".to_string())));
        assert!(v.contains(&("voice_backend", "cpu".to_string())));
        assert_eq!(v.len(), 4);
        assert_eq!(config_from_json("깨짐"), [] as [(&str, std::string::String); 0]);
        assert_eq!(config_from_json(r#"{"engine":{}}"#), [] as [(&str, std::string::String); 0]);
    }
}
