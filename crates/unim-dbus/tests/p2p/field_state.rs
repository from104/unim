//! 필드 상태 시험 — 포커스 이탈 정리 순서, 주변 글 보고 순서, 범위 밖 선택(보안 회귀).

use crate::support::{IC_IFACE, P2p};
use std::time::Duration;
use unim::config::Config;
use unim_dbus::service::InputContextHandler;
use zbus::message::{Flags, Message};
use zbus::object_server::Interface;

async fn call_str(p: &P2p, path: &str, member: &str) -> String {
    p.ic_call(path, member, &()).await.unwrap().body().deserialize().unwrap()
}

/// `unim-wayland` 은 입력란을 떠날 때 `CancelHanja` → `CancelSpecialChar` → `FocusOut` 순으로 부른다.
/// 특수문자 모드가 아닐 때 `CancelSpecialChar` 가 조합 글자를 지워 글자가 사라지던 결함을 고정한다.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn cancel_requests_keep_composition_for_focus_out() {
    let p = P2p::new(Config::default(), None).await.unwrap();
    let path = p.focused_context().await;
    p.type_keys(&path, &[34, 37, 31]).await; // 두벌식 "한" 조합 중
    assert_eq!(call_str(&p, &path, "CancelHanja").await, "");
    assert_eq!(call_str(&p, &path, "CancelSpecialChar").await, "");
    assert_eq!(call_str(&p, &path, "FocusOut").await, "한", "조합 글자는 FocusOut 이 확정한다");

    // ㄱ + 한자 키 = 특수문자 모드: 취소가 원래 초성을 돌려주고 FocusOut 이 다시 확정하지 않는다.
    let path = p.focused_context().await;
    p.type_keys(&path, &[19, 123]).await;
    assert_eq!(call_str(&p, &path, "CancelSpecialChar").await, "ㄱ");
    assert_eq!(call_str(&p, &path, "FocusOut").await, "");
}

/// 응답 없이 보낸 `SetSurroundingText` 는 뒤따르는 `GetHanjaCandidates` 보다 먼저 적용된다. 메서드별
/// 태스크가 갈라지면(`#[interface(spawn = false)]` 이 빠지면) 낡은 선택으로 한자 변환이 일어난다.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn set_surrounding_is_applied_before_following_call() -> zbus::Result<()> {
    let p = P2p::new(Config::default(), None).await?;
    let path = p.create_context().await?;
    {
        let iface = p.server.object_server().interface::<_, InputContextHandler>(path.as_str()).await?;
        assert!(!iface.get().await.spawn_tasks_for_methods(), "InputContext 는 직렬 디스패치여야 한다");
    }
    for round in 0..20 {
        // (1,2) 와 (0,2) 를 번갈아 8회. 마지막 값은 회차마다 교대
        let last_full = round % 2 == 0;
        for i in 0..8 {
            let full = if i == 7 { last_full } else { i % 2 == 0 };
            let msg = Message::method_call(path.as_str(), "SetSurroundingText")?
                .interface(IC_IFACE)?
                .with_flags(Flags::NoReplyExpected)?
                .build(&("서사", u32::from(!full), 2u32))?;
            p.client.send(&msg).await?;
        }
        let (target, _): (String, Vec<(String, String)>) =
            p.ic_call(&path, "GetHanjaCandidates", &()).await?.body().deserialize()?;
        assert_eq!(target, if last_full { "서사" } else { "사" }, "round {round}: 낡은 선택으로 변환됨");
        p.ic_call(&path, "CancelHanja", &()).await?;
    }
    Ok(())
}

/// 보안 점검(2026-12-15) A1: 범위를 벗어난 커서·앵커 뒤 `RegisterUserDictFromSelection` 이 엔진 워커를
/// panic 시켰다(배포 빌드는 abort 라 데몬이 죽는다). 뒤따르는 호출이 제때 답하는지로 판정한다.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn out_of_range_selection_does_not_kill_engine_worker() -> zbus::Result<()> {
    let p = P2p::new(Config::default(), None).await?;
    let path = p.focused_context().await;
    p.ic_call(&path, "SetSurroundingText", &("abc", 100u32, 101u32)).await?;
    let limit = Duration::from_secs(5);
    let word: String = tokio::time::timeout(limit, p.im_call("RegisterUserDictFromSelection", &()))
        .await
        .expect("RegisterUserDictFromSelection 이 답하지 않음")?
        .body()
        .deserialize()?;
    assert!(word.is_empty(), "범위 밖 선택에서 단어가 나옴: {word:?}");
    tokio::time::timeout(limit, p.ic_call(&path, "Reset", &())).await.expect("엔진 워커가 죽음")?;
    Ok(())
}
