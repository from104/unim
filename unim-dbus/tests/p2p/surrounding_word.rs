//! 대상③ 커서 주변 단어(`HANJA_WORD_SPEC` v1.6 §2.4b·§4.6)와 판정 보류(Defer) 시험.

use crate::support::{IC_IFACE, P2p, drain, member};
use futures_util::StreamExt;
use std::sync::Arc;
use std::time::Duration;
use unim::config::Config;
use unim_dbus::engine_worker::TestClock;
use zbus::MessageStream;
use zbus::message::{Flags, Message, Type};

/// evdev `KEY_HANJA(123)` — 기본 한자키.
const KEY_HANJA: u32 = 123;
/// Escape (evdev 1).
const KEY_ESC: u32 = 1;

struct Harness {
    p: P2p,
    path: String,
    /// 시그널 수집용 스트림. 읽지 않는 시험은 `None`(zbus 수신 큐가 차면 연결이 멈춘다).
    signals: Option<MessageStream>,
    /// 가상 시계(`setup_virtual`) — 한자키 보류 기한·클릭 안정 창을 실시간 sleep 없이 결정적으로 시험한다.
    clock: Option<Arc<TestClock>>,
}

async fn setup() -> zbus::Result<Harness> {
    setup_with(true, None).await
}

/// 가상 시계 하네스 — 시계는 `Harness::advance` 로만 흐른다(워커·보류 타이머가 같은 시계를 본다).
/// 실시계는 CPU 가 붐비면 기한이 먼저 지나 이모지 폴백으로 떨어지는 간헐 실패를 냈다.
async fn setup_virtual() -> zbus::Result<Harness> {
    setup_with(true, Some(TestClock::new())).await
}

async fn setup_with(collect_signals: bool, clock: Option<Arc<TestClock>>) -> zbus::Result<Harness> {
    let p = P2p::new(Config::default(), clock.clone()).await?;
    let signals = collect_signals.then(|| MessageStream::from(&p.client));
    let path = p.create_context().await?;
    Ok(Harness { p, path, signals, clock })
}

impl Harness {
    /// 응답 없이(NoReplyExpected) 보내는 메서드 — 프런트의 fire-and-forget 과 같다.
    async fn send_no_reply<B>(&self, member: &str, body: &B) -> zbus::Result<()>
    where
        B: serde::Serialize + zbus::zvariant::DynamicType,
    {
        let msg = Message::method_call(self.path.as_str(), member)?
            .interface(IC_IFACE)?
            .with_flags(Flags::NoReplyExpected)?
            .build(body)?;
        self.p.client.send(&msg).await
    }

    async fn caps(&self, caps: u32) -> zbus::Result<()> {
        self.send_no_reply("SetClientCapabilities", &(caps,)).await
    }

    async fn surrounding(&self, text: &str, cursor: u32) -> zbus::Result<()> {
        self.send_no_reply("SetSurroundingText", &(text, cursor, cursor)).await
    }

    async fn hint(&self, kind: u32, keyval: u32, state: u32) -> zbus::Result<()> {
        self.send_no_reply("SurroundingHint", &(kind, keyval, state)).await
    }

    async fn process_key(&self, keycode: u32) -> zbus::Result<(bool, String, String)> {
        self.p.process_key(&self.path, keycode).await
    }

    async fn get_hanja(&self) -> zbus::Result<(String, Vec<(String, String)>)> {
        self.call0("GetHanjaCandidates").await?.body().deserialize()
    }

    async fn call0(&self, member: &str) -> zbus::Result<Message> {
        self.p.ic_call(&self.path, member, &()).await
    }

    async fn select_hanja(&self, index: u32) -> zbus::Result<String> {
        self.p.ic_call(&self.path, "SelectHanja", &(index,)).await?.body().deserialize()
    }

    /// 정해진 시간 동안 도착하는 시그널을 수집한다(유휴 종료가 아니라 고정 창 — 보류 중 "아직 없음" 확인용).
    async fn collect_for(&mut self, ms: u64) -> Vec<Message> {
        let mut out = vec![];
        let stream = self.signals.as_mut().expect("시그널 수집이 꺼진 하네스");
        let end = tokio::time::Instant::now() + Duration::from_millis(ms);
        while let Ok(Some(Ok(msg))) = tokio::time::timeout_at(end, stream.next()).await {
            if msg.message_type() == Type::Signal {
                out.push(msg);
            }
        }
        out
    }

    /// 앞서 보낸 응답 없는 호출(`surrounding`·`hint`·`caps`)을 워커가 모두 처리했음을 보장한다.
    /// 가상 시계는 호출 순서와 무관하게 즉시 움직이므로, 시계를 보내기 전에 이것으로 순서를 고정한다.
    /// `SetContentType(Normal)` 은 워커를 거치는 응답 있는 호출이고 상태를 바꾸지 않는다(멱등) — 한자키
    /// 보류를 취소하는 키 입력과 달리 보류 중에도 쓸 수 있다.
    async fn barrier(&self) -> zbus::Result<()> {
        self.p.ic_call(&self.path, "SetContentType", &(0u32,)).await?;
        Ok(())
    }

    /// 가상 시계를 `ms` 만큼 보낸다(`setup_virtual` 하네스 전용).
    fn advance(&self, ms: u64) {
        self.clock.as_ref().expect("가상 시계 하네스 아님").advance(ms);
    }

    /// 팝업 시그널이 처음 도착할 때까지(넉넉한 상한 10초) 기다린 뒤, 그 묶음의 나머지를 유휴까지 수집한다.
    /// 가상 시계로 기한을 넘긴 직후 "곧 오는" 팝업을 부하와 무관하게 받는다 — 고정 창 수집은 스케줄이
    /// 밀리면 놓친다.
    async fn wait_popup(&mut self) -> Vec<Message> {
        let mut out = vec![];
        let stream = self.signals.as_mut().expect("시그널 수집이 꺼진 하네스");
        let end = tokio::time::Instant::now() + Duration::from_secs(10);
        while let Ok(Some(Ok(msg))) = tokio::time::timeout_at(end, stream.next()).await {
            if msg.message_type() == Type::Signal {
                let popup = is_popup_signal(&msg);
                out.push(msg);
                if popup {
                    break;
                }
            }
        }
        out.extend(self.drain_signals().await);
        out
    }

    async fn drain_signals(&mut self) -> Vec<Message> {
        drain(self.signals.as_mut().expect("시그널 수집이 꺼진 하네스")).await
    }
}

fn members(msgs: &[Message]) -> Vec<String> {
    msgs.iter().map(member).collect()
}

/// `ShowHanjaPopup(target, candidates, top_row, x, y, w, h)`.
type ShowHanjaBody = (String, Vec<(String, String)>, String, i32, i32, i32, i32);

fn hanja_popup_targets(msgs: &[Message]) -> Vec<String> {
    msgs.iter()
        .filter(|m| member(m) == "ShowHanjaPopup")
        .map(|m| {
            let body: ShowHanjaBody = m.body().deserialize().expect("ShowHanjaPopup 본문");
            body.0
        })
        .collect()
}

fn has_emoji_popup(msgs: &[Message]) -> bool {
    msgs.iter().any(|m| member(m).starts_with("ShowEmoji"))
}

/// (7) caps 0x3 → 커서 끝 "국어교육" → 한자키 → SelectHanja(0) →
/// `ReplaceSurroundingText(4, 0, "國語敎育", "국어교육")` + `HidePopup`.
/// `CommitText`·`AutoTypefixApply` 는 나오지 않는다.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn target3_confirm_emits_replace_surrounding_text() -> zbus::Result<()> {
    let mut h = setup().await?;
    h.caps(0x3).await?;
    h.surrounding("국어교육 만세", 4).await?;
    h.process_key(KEY_HANJA).await?;
    let opened = h.drain_signals().await;
    assert_eq!(hanja_popup_targets(&opened), vec!["국어교육"], "{:?}", members(&opened));

    let text = h.select_hanja(0).await?;
    assert_eq!(text, "國語敎育");
    let sigs = h.drain_signals().await;
    let names = members(&sigs);
    let replace_at = names.iter().position(|n| n == "ReplaceSurroundingText");
    let hide_at = names.iter().position(|n| n == "HidePopup");
    assert!(replace_at.is_some() && hide_at.is_some(), "{names:?}");
    assert!(replace_at < hide_at, "교체가 HidePopup 보다 먼저: {names:?}");
    assert!(!names.iter().any(|n| n == "CommitText" || n == "AutoTypefixApply"), "{names:?}");
    let (a, b, commit, expect): (u32, u32, String, String) =
        sigs[replace_at.unwrap()].body().deserialize()?;
    assert_eq!((a, b, commit.as_str(), expect.as_str()), (4, 0, "國語敎育", "국어교육"));
    Ok(())
}

/// (7b) 키보드 확정: 팝업이 열린 상태에서 숫자키 1 → 같은 `InputContext` path 로 교체 시그널.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn target3_keyboard_confirm_emits_replace_surrounding_text() -> zbus::Result<()> {
    let mut h = setup().await?;
    h.caps(0x3).await?;
    h.surrounding("국어교육", 4).await?;
    h.process_key(KEY_HANJA).await?;
    let _ = h.drain_signals().await;
    // evdev KEY_1 = 2
    let (consumed, _preedit, _commit) = h.process_key(2).await?;
    assert!(consumed);
    let sigs = h.drain_signals().await;
    let names = members(&sigs);
    assert!(names.iter().any(|n| n == "ReplaceSurroundingText"), "{names:?}");
    assert!(!names.iter().any(|n| n == "CommitText" || n == "AutoTypefixApply"), "{names:?}");
    let rs = sigs.iter().find(|m| member(m) == "ReplaceSurroundingText").unwrap();
    let (a, b, commit, expect): (u32, u32, String, String) = rs.body().deserialize()?;
    assert_eq!((a, b, commit.as_str(), expect.as_str()), (4, 0, "國語敎育", "국어교육"));
    Ok(())
}

/// (9) 능력 미선언 → 대상③ 없이 종전 동작(이모지 팝업).
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn without_caps_hanja_key_opens_emoji() -> zbus::Result<()> {
    let mut h = setup().await?;
    h.surrounding("국어교육", 4).await?;
    h.process_key(KEY_HANJA).await?;
    let sigs = h.drain_signals().await;
    assert!(hanja_popup_targets(&sigs).is_empty(), "{:?}", members(&sigs));
    assert!(has_emoji_popup(&sigs), "{:?}", members(&sigs));
    Ok(())
}

/// (10) caps 0x5(포인터 힌트) → PRIMARY 변경 힌트 뒤에는 이모지, 일반 클릭 힌트 +
/// 새 surrounding 뒤에는 다시 대상③.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn pointer_hints_gate_target3() -> zbus::Result<()> {
    let mut h = setup().await?;
    h.caps(0x5).await?;
    h.surrounding("국어교육", 4).await?;
    h.hint(4, 0, 0).await?; // PRIMARY_CHANGED
    h.process_key(KEY_HANJA).await?;
    let sigs = h.drain_signals().await;
    assert!(hanja_popup_targets(&sigs).is_empty(), "{:?}", members(&sigs));
    assert!(has_emoji_popup(&sigs), "{:?}", members(&sigs));

    h.process_key(KEY_ESC).await?; // 이모지 팝업 닫기
    h.hint(2, 0, 0).await?; // POINTER_PLAIN — 거부 플래그 해제(낡음)
    h.surrounding("국어교육", 4).await?; // 새 보고 = 신선
    h.process_key(KEY_HANJA).await?;
    let sigs = h.drain_signals().await;
    assert_eq!(hanja_popup_targets(&sigs), vec!["국어교육"], "{:?}", members(&sigs));
    Ok(())
}

/// (11) 응답 없이 보낸 힌트가 바로 뒤의 `GetHanjaCandidates` 에 반영된다(직렬 처리).
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn no_reply_hint_applies_before_following_call() -> zbus::Result<()> {
    let h = setup_with(false, None).await?;
    h.caps(0x3).await?;
    for round in 0..20 {
        h.surrounding("국어교육", 4).await?;
        let hinted = round % 2 == 1;
        if hinted {
            h.hint(2, 0, 0).await?; // POINTER_PLAIN — 문서가 바뀔 수 있음(낡음)
        }
        let (target, _cands) = h.get_hanja().await?;
        let want = if hinted { "" } else { "국어교육" };
        assert_eq!(target, want, "round {round}");
        h.call0("CancelHanja").await?;
    }
    Ok(())
}

// 판정 보류(Defer, 통합 계획 P2) — push 컨텍스트(caps 0x5)

fn is_popup_signal(m: &Message) -> bool {
    let n = member(m);
    n == "ShowHanjaPopup" || n.starts_with("ShowEmoji") || n == "ShowSpecialPopup"
}

/// 낡음 거절(R7): 한자키는 consumed(팝업 없음)로 즉시 답하고, 100ms 뒤 도착한 `SetSurroundingText` 가
/// 재판정해 같은 `InputContext` path 로 한자 팝업을 낸다.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn defer_stale_then_report_opens_hanja() -> zbus::Result<()> {
    let mut h = setup_virtual().await?;
    h.caps(0x5).await?;
    h.surrounding("국어교육", 4).await?;
    h.hint(2, 0, 0).await?; // POINTER_PLAIN — 플래그 해제 + 낡음
    let (consumed, preedit, commit) = h.process_key(KEY_HANJA).await?;
    assert!(consumed && preedit.is_empty() && commit.is_empty(), "보류 응답은 consumed·빈 결과");
    // 가상 시계는 흐르지 않으므로 기한(150ms)은 오지 않는다 — 보류 중에는 팝업이 없고, 보고가 재판정한다.
    let early = h.collect_for(50).await;
    assert!(!early.iter().any(is_popup_signal), "보류 중에는 팝업 없음: {:?}", members(&early));
    h.surrounding("국어교육", 4).await?;
    let sigs = h.drain_signals().await;
    assert_eq!(hanja_popup_targets(&sigs), vec!["국어교육"], "{:?}", members(&sigs));
    assert!(!has_emoji_popup(&sigs), "{:?}", members(&sigs));
    assert_eq!(sigs.iter().filter(|m| is_popup_signal(m)).count(), 1, "팝업은 한 번만: {:?}", members(&sigs));
    // 늦게 열린 팝업도 평소 팝업처럼 확정된다.
    assert_eq!(h.select_hanja(0).await?, "國語敎育");
    Ok(())
}

/// 보고가 오지 않으면 기한(150ms)에 이모지 폴백.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn defer_stale_deadline_opens_emoji() -> zbus::Result<()> {
    let mut h = setup_virtual().await?;
    h.caps(0x5).await?;
    h.surrounding("국어교육", 4).await?;
    h.hint(2, 0, 0).await?;
    let (consumed, _p, _c) = h.process_key(KEY_HANJA).await?;
    assert!(consumed);
    // 기한 직전(149ms)까지는 폴백이 없다 — 가상 시계라 부하와 무관하게 결정적.
    h.advance(149);
    let early = h.collect_for(50).await;
    assert!(!early.iter().any(is_popup_signal), "기한 전에는 팝업 없음: {:?}", members(&early));
    h.advance(1);
    let sigs = h.wait_popup().await;
    assert!(hanja_popup_targets(&sigs).is_empty(), "{:?}", members(&sigs));
    assert!(has_emoji_popup(&sigs), "{:?}", members(&sigs));
    Ok(())
}

/// R10: 보류 중 다른 키가 오면 보류가 취소된다 — 팝업은 나오지 않고 그 키는 정상 처리된다.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn defer_cancelled_by_other_key() -> zbus::Result<()> {
    let mut h = setup_virtual().await?;
    h.caps(0x5).await?;
    h.surrounding("국어교육", 4).await?;
    h.hint(2, 0, 0).await?;
    assert!(h.process_key(KEY_HANJA).await?.0);
    // evdev KEY_A(30) — 기본 모드에 따라 조합(preedit) 또는 직접 입력(commit)
    let (consumed, preedit, commit) = h.process_key(30).await?;
    assert!(
        consumed && !(preedit.is_empty() && commit.is_empty()),
        "취소를 일으킨 키는 정상 처리: consumed={consumed} preedit={}자 commit={}자",
        preedit.chars().count(),
        commit.chars().count()
    );
    // 보류 기한(150ms)과 늦은 보고가 지나가도 팝업은 없다.
    h.advance(200);
    h.surrounding("국어교육", 4).await?;
    let sigs = h.drain_signals().await;
    assert!(!sigs.iter().any(is_popup_signal), "{:?}", members(&sigs));
    Ok(())
}

/// R5·R6·R8: 필드 포커스 뒤 키 없는 커서 이동(클릭) 직후의 한자키는 안정(300ms)까지 보류했다가 한자.
/// 보류 중 같은 커서의 재송신(이동 아님)이 와도 일찍 이모지로 떨어지지 않고 안정 시각까지 기다린다.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn defer_settle_after_click_then_hanja() -> zbus::Result<()> {
    let mut h = setup_virtual().await?;
    h.caps(0x5).await?;
    h.hint(6, 0, 0).await?; // FIELD_FOCUS
    h.surrounding("국어교육", 0).await?; // 기준점
    h.barrier().await?;
    h.advance(330); // 포커스 뒤 SETTLE 이 지나야 이동이 클릭으로 센다
    h.surrounding("국어교육", 4).await?; // 키 없는 커서 이동(클릭)
    assert!(h.process_key(KEY_HANJA).await?.0);
    h.advance(100);
    let early = h.collect_for(50).await;
    assert!(!early.iter().any(is_popup_signal), "안정 대기 중 팝업 없음: {:?}", members(&early));
    h.surrounding("국어교육", 4).await?; // 재송신 — 이동 아님, 계속 대기
    let still = h.collect_for(50).await;
    assert!(!still.iter().any(is_popup_signal), "재송신으로 일찍 열리면 안 됨: {:?}", members(&still));
    h.barrier().await?;
    h.advance(200); // 안정 시각(이동 + 300ms) 도달
    let sigs = h.wait_popup().await;
    assert_eq!(hanja_popup_targets(&sigs), vec!["국어교육"], "{:?}", members(&sigs));
    assert!(!has_emoji_popup(&sigs), "{:?}", members(&sigs));
    Ok(())
}

/// 대기 중 또 이동이 오면 안정 시각이 늦춰진다(한자키 시점부터 450ms 상한 안). 타이머는 옛 기한에
/// 깨어 새 기한까지 다시 잔다.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn defer_settle_second_move_extends_deadline() -> zbus::Result<()> {
    let mut h = setup_virtual().await?;
    h.caps(0x5).await?;
    h.hint(6, 0, 0).await?;
    h.surrounding("국어교육", 0).await?;
    h.barrier().await?;
    h.advance(330);
    h.surrounding("국어교육", 4).await?; // 이동 1 (기한 = +300)
    assert!(h.process_key(KEY_HANJA).await?.0);
    h.advance(100);
    h.surrounding("국어교육", 3).await?; // 이동 2 — 안정 시각이 +300 뒤로 (이동 1 기준 +400)
    h.barrier().await?;
    // 옛 기한(이동 1 + 300ms)을 넘겨도 아직 팝업이 없어야 한다.
    h.advance(230);
    let mid = h.collect_for(150).await;
    assert!(!mid.iter().any(is_popup_signal), "연장된 기한 전에는 팝업 없음: {:?}", members(&mid));
    h.advance(70); // 연장된 기한(이동 1 + 400) 도달
    let sigs = h.wait_popup().await;
    assert_eq!(hanja_popup_targets(&sigs).len(), 1, "{:?}", members(&sigs));
    assert!(!has_emoji_popup(&sigs), "{:?}", members(&sigs));
    Ok(())
}

/// R10: 보류 중 Reset·Destroy(컨텍스트 파괴)·`POINTER_PLAIN` 힌트가 오면 보류가 취소돼 늦은 팝업이 없다.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn defer_cancelled_by_reset_destroy_and_pointer() -> zbus::Result<()> {
    for how in ["Reset", "Destroy", "Pointer"] {
        let mut h = setup_virtual().await?;
        h.caps(0x5).await?;
        h.surrounding("국어교육", 4).await?;
        h.hint(2, 0, 0).await?;
        assert!(h.process_key(KEY_HANJA).await?.0, "{how}");
        match how {
            "Pointer" => h.hint(2, 0, 0).await?,
            m => {
                h.call0(m).await?;
            }
        }
        if how == "Pointer" {
            h.barrier().await?; // 응답 없는 힌트가 처리된 뒤에 시계를 보낸다(Reset·Destroy 는 응답 있는 호출)
        }
        h.advance(200); // 기한이 지나도 취소된 보류는 되살아나지 않는다
        h.surrounding("국어교육", 4).await?; // 늦은 보고도 팝업을 만들지 못한다
        let sigs = h.drain_signals().await;
        assert!(!sigs.iter().any(is_popup_signal), "{how}: {:?}", members(&sigs));
    }
    Ok(())
}

/// W2: 기한 재판정(타이머)의 팝업 발행과 Esc 의 `HidePopup` 발행이 한 순서로 묶인다.
/// Esc 를 기한(150ms) 전후로 훑으며 보내, 끝났을 때 마지막 팝업 수명 시그널이 `Show*` 면(= 닫힌 엔진 위에
/// 팝업 창만 남은 상태) 실패한다. 경쟁 창이 좁아 이 시험만으론 미발행을 단언하지 못하지만, 순서 보장
/// 자체는 `service.rs` 의 `defer_gate_tests` 가 결정적으로 확인한다.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn deadline_popup_and_esc_hide_stay_ordered() -> zbus::Result<()> {
    let mut opened = 0;
    for delay in (130..=170).step_by(4) {
        let mut h = setup().await?;
        h.caps(0x5).await?;
        h.surrounding("국어교육", 4).await?;
        h.hint(2, 0, 0).await?; // 낡음 → 한자키 보류(기한 150ms)
        assert!(h.process_key(KEY_HANJA).await?.0, "delay={delay}");
        tokio::time::sleep(Duration::from_millis(delay)).await;
        let _ = h.process_key(KEY_ESC).await?;
        let sigs = h.collect_for(300).await;
        let life: Vec<String> = sigs
            .iter()
            .map(member)
            .filter(|n| n == "HidePopup" || n == "ShowHanjaPopup" || n.starts_with("ShowEmoji") || n == "ShowSpecialPopup")
            .collect();
        if let Some(last) = life.last() {
            assert!(last == "HidePopup", "delay={delay}: 마지막이 Show — 팝업만 남음: {life:?}");
        }
        opened += life.iter().filter(|n| *n != "HidePopup").count();
    }
    // 기한 뒤에 Esc 가 온 반복에서는 팝업이 실제로 떴다 닫혀야 한다(시험이 공회전하지 않는다는 확인).
    assert!(opened > 0, "기한 재판정 팝업이 한 번도 안 뜸");
    Ok(())
}
