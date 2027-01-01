//! 연결 종료 시 입력 컨텍스트 회수 시험 (`context_registry`).
//!
//! p2p 연결에는 버스가 없어 `NameOwnerChanged` 도 메시지 sender 도 없다. 그래서 소유자를 수동
//! 등록한 뒤 감시 태스크가 부르는 `reclaim_owner` 를 직접 불러 회수·멱등·`Destroy` 경합을 본다.

use crate::support::P2p;
use unim::config::Config;
use unim_dbus::context_registry::{ContextKind, reclaim_owner};
use unim_dbus::ibus_compat::ibus_context::IBusInputContextHandler;
use unim_dbus::ibus_compat::ibus_service::IBusServiceHandler;
use unim_dbus::service::InputContextHandler;
use zbus::zvariant::OwnedObjectPath;

const IBUS_PATH: &str = "/org/freedesktop/IBus";
const OWNER: &str = ":1.4242";

async fn setup() -> P2p {
    let p = P2p::new(Config::default(), None).await.unwrap();
    let ibus = IBusServiceHandler::new(p.engine_tx.clone(), p.server.clone(), p.registry.clone());
    p.server.object_server().at(IBUS_PATH, ibus).await.unwrap();
    p
}

fn id_of(path: &str) -> u32 {
    path.rsplit('_').next().unwrap().parse().unwrap()
}

async fn create_ibus(p: &P2p) -> String {
    let iface = Some("org.freedesktop.IBus");
    let reply = p.client.call_method(None::<&str>, IBUS_PATH, iface, "CreateInputContext", &("test",)).await;
    reply.unwrap().body().deserialize::<OwnedObjectPath>().unwrap().to_string()
}

async fn unim_alive(p: &P2p, path: &str) -> bool {
    p.server.object_server().interface::<_, InputContextHandler>(path).await.is_ok()
}

async fn ibus_alive(p: &P2p, path: &str) -> bool {
    p.server.object_server().interface::<_, IBusInputContextHandler>(path).await.is_ok()
}

async fn reclaim(p: &P2p, owner: &str) -> usize {
    reclaim_owner(&p.server, &p.engine_tx, &p.registry, Some(&p.last_active), owner).await
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn reclaim_removes_owner_contexts_and_is_idempotent() {
    let p = setup().await;
    let (p1, p2) = (p.create_context().await.unwrap(), p.create_context().await.unwrap());
    let (ip, other) = (create_ibus(&p).await, p.create_context().await.unwrap());
    assert!(p.registry.is_empty(), "sender 없는 p2p 컨텍스트는 추적 대상이 아니다");
    assert!(unim_alive(&p, &p1).await && ibus_alive(&p, &ip).await);
    p.registry.register(OWNER, id_of(&p1), ContextKind::Unim);
    p.registry.register(OWNER, id_of(&p2), ContextKind::Unim);
    p.registry.register(OWNER, id_of(&ip), ContextKind::IBus);
    p.registry.register(":1.7", id_of(&other), ContextKind::Unim);
    *p.last_active.lock().unwrap() = Some(p2.clone());

    assert_eq!(reclaim(&p, OWNER).await, 3);
    assert!(!unim_alive(&p, &p1).await && !unim_alive(&p, &p2).await && !ibus_alive(&p, &ip).await);
    assert!(unim_alive(&p, &other).await, "다른 owner 의 컨텍스트는 그대로");
    assert!(p.registry.contains(id_of(&other)) && p.registry.len() == 1);
    assert_eq!(*p.last_active.lock().unwrap(), None, "last_active 가 죽은 path 를 가리키지 않는다");
    assert_eq!(reclaim(&p, OWNER).await, 0, "두 번째 회수는 no-op");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn explicit_destroy_then_reclaim_does_not_double_destroy() {
    let p = setup().await;
    let (p1, p2) = (p.create_context().await.unwrap(), p.create_context().await.unwrap());
    let ip = create_ibus(&p).await;
    p.registry.register(OWNER, id_of(&p1), ContextKind::Unim);
    p.registry.register(OWNER, id_of(&p2), ContextKind::Unim);
    p.registry.register(OWNER, id_of(&ip), ContextKind::IBus);

    // 앱이 Destroy 를 부른 컨텍스트는 레지스트리에서 빠지고, 남은 것만 회수된다.
    p.ic_call(&p1, "Destroy", &()).await.unwrap();
    let iface = Some("org.freedesktop.IBus.InputContext");
    p.client.call_method(None::<&str>, ip.as_str(), iface, "Destroy", &()).await.unwrap();
    assert!(!p.registry.contains(id_of(&p1)) && !p.registry.contains(id_of(&ip)));
    assert!(!unim_alive(&p, &p1).await && !ibus_alive(&p, &ip).await);
    assert_eq!(reclaim(&p, OWNER).await, 1);
    // 회수된 컨텍스트에 늦게 도착한 Destroy 는 오류 응답일 뿐 패닉하지 않는다.
    assert!(!unim_alive(&p, &p2).await && p.ic_call(&p2, "Destroy", &()).await.is_err());
}
