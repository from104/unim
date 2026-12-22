//! 프런트엔드 등록부

use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use tokio::sync::{mpsc, RwLock};
use zbus::object_server::SignalEmitter;
use zbus::Connection;
use crate::context_registry::{self, ContextRegistry};
use unim::unim_log;
use super::input_method::InputMethodService;
use super::types::EngineRequest;

/// 프런트엔드 이름 → 등록자(호출자 unique name) 집합.
///
/// 불변식: 등록자 집합이 빈 이름은 맵에 남지 않는다(아래 헬퍼가 유지).
pub(crate) type FrontendMap = HashMap<String, HashSet<String>>;

/// 등록을 기록한다. 반환값: **이름 집합이 바뀌었으면**(새 이름) true — 같은 이름에 등록자만
/// 늘어난 경우·같은 호출자 재등록은 false(멱등, `ActiveFrontendsChanged` 미발산).
pub(crate) fn register_frontend_inner(map: &mut FrontendMap, name: &str, sender: &str) -> bool {
    let is_new_name = !map.contains_key(name);
    map.entry(name.to_string())
        .or_default()
        .insert(sender.to_string());
    is_new_name
}

/// **호출자 자신의** 등록만 지운다(타인 등록 해제 불가). 반환값: 이름이 목록에서 빠졌으면 true.
pub(crate) fn unregister_frontend_inner(map: &mut FrontendMap, name: &str, sender: &str) -> bool {
    let Some(owners) = map.get_mut(name) else {
        return false;
    };
    owners.remove(sender);
    if owners.is_empty() {
        map.remove(name);
        true
    } else {
        false
    }
}

/// 연결이 끊긴 등록자(`owner`)를 **모든 이름**에서 제거한다. 반환값: 이름 집합이 바뀌었으면 true.
pub(crate) fn drop_owner(map: &mut FrontendMap, owner: &str) -> bool {
    let before = map.len();
    map.retain(|_, owners| {
        owners.remove(owner);
        !owners.is_empty()
    });
    map.len() != before
}

/// 정렬된 이름 목록 (`GetActiveFrontends`·`ActiveFrontendsChanged` 페이로드).
pub(crate) fn frontend_names(map: &FrontendMap) -> Vec<String> {
    let mut v: Vec<String> = map.keys().cloned().collect();
    v.sort();
    v
}

/// `NameOwnerChanged` 가 "unique name 연결 종료" 인가 — `name` 이 `:` 접두이고 `new_owner` 가 비었다.
pub(crate) fn is_connection_closed(name: &str, new_owner: Option<&str>) -> bool {
    name.starts_with(':') && new_owner.unwrap_or("").is_empty()
}

/// 프런트엔드 등록자 감시: `NameOwnerChanged` 로 연결이 끊긴 등록자를 모든 이름에서 지운다.
///
/// 확장이 `UnregisterFrontend` 없이 죽어도(셸 재시작 등) `gnome-shell-notify` 가 남아 fdo
/// 폴백이 막히는 일이 없게 한다(`NOTIFY_SPEC` §3.2). 이름 집합이 바뀌면 `ActiveFrontendsChanged` 를
/// 발행한다. 한계: 셸은 살아 있고 확장만 고장 난 경우는 정리되지 않는다(문서화된 한계).
pub(super) fn spawn_frontend_watcher(
    connection: Connection,
    frontends: Arc<RwLock<FrontendMap>>,
    contexts: ContextRegistry,
    engine_tx: mpsc::Sender<EngineRequest>,
    last_active: Arc<std::sync::Mutex<Option<String>>>,
) {
    use futures_util::StreamExt;

    tokio::spawn(async move {
        let proxy = match zbus::fdo::DBusProxy::new(&connection).await {
            Ok(p) => p,
            Err(e) => {
                unim_log!("DBUS", "[DBus] 프런트엔드 감시 시작 실패(DBusProxy): {}", e);
                return;
            }
        };
        let mut stream = match proxy.receive_name_owner_changed().await {
            Ok(s) => s,
            Err(e) => {
                unim_log!("DBUS", "[DBus] 프런트엔드 감시 시작 실패(NameOwnerChanged 구독): {}", e);
                return;
            }
        };
        while let Some(sig) = stream.next().await {
            let Ok(args) = sig.args() else { continue };
            let new_owner = args.new_owner().as_ref().map(zbus::names::UniqueName::as_str);
            if !is_connection_closed(args.name().as_str(), new_owner) {
                continue;
            }
            let gone = args.name().to_string();
            // 이 연결이 만든 입력 컨텍스트 회수 — 프런트엔드 등록과 무관하게 항상 수행한다.
            context_registry::reclaim_owner(
                &connection,
                &engine_tx,
                &contexts,
                Some(&last_active),
                &gone,
            )
            .await;
            let names = {
                let mut map = frontends.write().await;
                if !drop_owner(&mut map, &gone) {
                    continue;
                }
                frontend_names(&map)
            };
            unim_log!(
                "DBUS",
                "[DBus] 프런트엔드 등록자 {} 연결 종료 — 정리 후 활성 목록={:?}",
                gone,
                names
            );
            match SignalEmitter::new(&connection, crate::INPUT_METHOD_PATH) {
                Ok(ctx) => {
                    if let Err(e) = InputMethodService::active_frontends_changed(&ctx, names).await {
                        unim_log!("DBUS", "[DBus] ActiveFrontendsChanged 발행 실패: {}", e);
                    }
                }
                Err(e) => unim_log!("DBUS", "[DBus] SignalEmitter 생성 실패: {}", e),
            }
        }
    });
}

// ─────────────────────────────────────────────────────────────────────────────
// active_frontends 단위 테스트 (daemon 없이 순수 메모리 상태 검증)
//
// zbus 메서드는 `#[zbus(header)]` 인자 때문에 직접 부르기 어렵다 — 등록·해제·정리 로직을
// `(name, sender)` 순수 헬퍼로 분리해 두었으므로 헬퍼를 직접 호출한다.
// ─────────────────────────────────────────────────────────────────────────────
#[cfg(test)]
mod tests {
    use super::{
        drop_owner, frontend_names, is_connection_closed, register_frontend_inner,
        unregister_frontend_inner, FrontendMap,
    };

    const SHELL: &str = ":1.42";
    const OTHER: &str = ":1.77";

    /// 멱등성: 같은 호출자가 같은 이름을 두 번 등록해도 이름 1개, 두 번째는 변화 없음
    #[test]
    fn test_register_frontend_idempotent() {
        let mut m = FrontendMap::new();
        assert!(register_frontend_inner(&mut m, "gnome-shell", SHELL), "첫 등록은 true");
        assert!(!register_frontend_inner(&mut m, "gnome-shell", SHELL), "재등록은 false (no-op)");
        assert_eq!(m.len(), 1);
        assert_eq!(m["gnome-shell"].len(), 1);
    }

    /// 같은 이름에 다른 등록자가 추가돼도 이름 집합은 불변(signal 불필요)
    #[test]
    fn test_register_second_owner_keeps_name_set() {
        let mut m = FrontendMap::new();
        assert!(register_frontend_inner(&mut m, "gnome-shell-notify", SHELL));
        assert!(!register_frontend_inner(&mut m, "gnome-shell-notify", OTHER));
        assert_eq!(m["gnome-shell-notify"].len(), 2);
    }

    /// 등록 후 조회: 정렬된 Vec 반환
    #[test]
    fn test_get_active_frontends_sorted() {
        let mut m = FrontendMap::new();
        register_frontend_inner(&mut m, "unim-xim", OTHER);
        register_frontend_inner(&mut m, "gnome-shell", SHELL);
        register_frontend_inner(&mut m, "unim-wayland", OTHER);
        assert_eq!(frontend_names(&m), vec!["gnome-shell", "unim-wayland", "unim-xim"]);
    }

    /// unregister: 제거 후 비어 있음, 없는 이름 제거는 false
    #[test]
    fn test_unregister_frontend_idempotent() {
        let mut m = FrontendMap::new();
        register_frontend_inner(&mut m, "gnome-shell", SHELL);
        assert!(unregister_frontend_inner(&mut m, "gnome-shell", SHELL), "존재하는 이름 제거 true");
        assert!(
            !unregister_frontend_inner(&mut m, "gnome-shell", SHELL),
            "이미 없는 이름 제거 false (no-op)"
        );
        assert!(m.is_empty());
    }

    /// 타인 등록 해제 불가: 호출자가 등록하지 않은 이름은 지워지지 않는다
    #[test]
    fn test_unregister_cannot_remove_others_registration() {
        let mut m = FrontendMap::new();
        register_frontend_inner(&mut m, "gnome-shell-notify", SHELL);
        assert!(!unregister_frontend_inner(&mut m, "gnome-shell-notify", OTHER));
        assert!(m.contains_key("gnome-shell-notify"));
        assert!(m["gnome-shell-notify"].contains(SHELL));
    }

    /// 다른 등록자가 남으면 이름은 유지, 마지막 등록자가 빠지면 이름이 사라진다
    #[test]
    fn test_unregister_keeps_name_while_other_owner_remains() {
        let mut m = FrontendMap::new();
        register_frontend_inner(&mut m, "n", SHELL);
        register_frontend_inner(&mut m, "n", OTHER);
        assert!(!unregister_frontend_inner(&mut m, "n", SHELL), "이름 유지 → false");
        assert!(m.contains_key("n"));
        assert!(unregister_frontend_inner(&mut m, "n", OTHER), "마지막 등록자 → 이름 제거");
        assert!(m.is_empty());
    }

    /// 등록자 소멸 시 이름 제거(해제 없이 죽은 확장) — 모든 이름에서 지운다
    #[test]
    fn test_drop_owner_removes_names_of_dead_owner() {
        let mut m = FrontendMap::new();
        register_frontend_inner(&mut m, "gnome-shell", SHELL);
        register_frontend_inner(&mut m, "gnome-shell-notify", SHELL);
        register_frontend_inner(&mut m, "unim-popup-service", OTHER);
        assert!(drop_owner(&mut m, SHELL), "이름 집합이 바뀜 → signal 필요");
        assert_eq!(frontend_names(&m), vec!["unim-popup-service"]);
    }

    /// 다른 등록자가 남으면 이름 유지(집합 불변 → signal 불필요)
    #[test]
    fn test_drop_owner_keeps_name_when_other_owner_remains() {
        let mut m = FrontendMap::new();
        register_frontend_inner(&mut m, "gnome-shell-notify", SHELL);
        register_frontend_inner(&mut m, "gnome-shell-notify", OTHER);
        assert!(!drop_owner(&mut m, SHELL));
        assert!(m["gnome-shell-notify"].contains(OTHER));
        assert!(!m["gnome-shell-notify"].contains(SHELL));
    }

    /// 등록 이력 없는 호출자가 사라져도 아무 일 없음
    #[test]
    fn test_drop_unknown_owner_is_noop() {
        let mut m = FrontendMap::new();
        register_frontend_inner(&mut m, "gnome-shell", SHELL);
        assert!(!drop_owner(&mut m, ":1.999"));
        assert_eq!(m.len(), 1);
    }

    /// signal 발산 조건: 새 이름일 때만 true
    #[test]
    fn test_signal_emit_condition() {
        let mut m = FrontendMap::new();
        assert!(register_frontend_inner(&mut m, "unim-gui-gtk", OTHER), "signal emit 해야 함");
        assert!(!register_frontend_inner(&mut m, "unim-gui-gtk", OTHER), "signal emit 불필요");
    }

    /// `NameOwnerChanged` 판정: unique name 이고 `new_owner` 가 비었을 때만 연결 종료
    #[test]
    fn test_is_connection_closed() {
        assert!(is_connection_closed(":1.42", None));
        assert!(is_connection_closed(":1.42", Some("")));
        // well-known 이름 소유자 변경은 등록자 정리 대상이 아니다
        assert!(!is_connection_closed("org.atit.unim.InputMethod", None));
        // unique name 에 새 소유자가 있으면(발생하지 않지만) 연결 종료가 아님
        assert!(!is_connection_closed(":1.42", Some(":1.43")));
    }
}
