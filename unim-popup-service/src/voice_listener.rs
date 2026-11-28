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

use std::sync::mpsc::Sender;

use futures_util::StreamExt;
use unim::unim_log;
use zbus::Connection;

use crate::popup::voice::VoiceEvent;

const VOICE_NAME: &str = "org.atit.unim.Voice";
const VOICE_PATH: &str = "/org/atit/unim/Voice";
const VOICE_IFACE: &str = "org.atit.unim.Voice";

pub async fn run(conn: Connection, tx: Sender<VoiceEvent>) {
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
        let Some(member) = header.member().map(|m| m.to_string()) else { continue };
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
            "NameOwnerChanged" => msg
                .body()
                .deserialize::<(String, String, String)>()
                .ok()
                .filter(|(_, _, new_owner)| new_owner.is_empty())
                .map(|_| VoiceEvent::Vanished),
            _ => None,
        };
        if let Some(ev) = ev {
            if tx.send(ev).is_err() {
                break;
            }
        }
    }
    unim_log!("INDICATOR", "[VoiceBar] unim-voice 시그널 스트림 종료");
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
