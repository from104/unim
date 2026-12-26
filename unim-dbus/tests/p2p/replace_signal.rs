//! `AutoTypefixApply(지울 수, 확정문, preedit)` 교체 통로 시험 — 단어 경계(Space) 오타 교정과
//! 순아래 두벌식 모음 끌어오기(음절 모드). 응답이 아니라 시그널이 화면을 바꾼다.

use crate::support::{P2p, atf_signals};
use unim::config::{Config, InputCategory};
use zbus::MessageStream;

const SPACE: u32 = 57;
const ENTER: u32 = 28;
const BS: u32 = 14;
const T: u32 = 20;
const H: u32 = 35;
const R: u32 = 19;
const O: u32 = 24;
const A: u32 = 30;
const N: u32 = 49;
const L: u32 = 38;
const E: u32 = 18;
const K: u32 = 37;
const G: u32 = 34;
const Y: u32 = 21;

async fn setup(category: InputCategory, layout: Option<&str>) -> (P2p, String, MessageStream) {
    let mut config = Config::default();
    config.engine.default_category = category;
    if let Some(l) = layout {
        config.engine.korean.layout = l.into();
    }
    let p = P2p::new(config, None).await.expect("setup");
    let signals = MessageStream::from(&p.client);
    let path = p.create_context().await.expect("CreateInputContext");
    (p, path, signals)
}

/// thro=소개·antl=무시: 글자 키에서는 영어 단어 앞부분이라 기다리다가 Space 에서 한 번에 교정한다.
/// 공백은 교정 단어 뒤에 붙어 시그널로 나간다(먼저 앱에 닿으면 삭제에 휘말린다).
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn typo_is_corrected_at_space_with_trailing_space() {
    for (keys, want) in [([T, H, R, O], "소개 "), ([A, N, T, L], "무시 ")] {
        let (p, path, mut sig) = setup(InputCategory::English, None).await;
        p.type_keys(&path, &keys).await;
        assert!(atf_signals(&mut sig).await.is_empty(), "글자 키에서는 기다린다");
        let space = p.process_key(&path, SPACE).await.expect("space");
        assert_eq!(space, (true, String::new(), String::new()), "공백은 응답에서 억제");
        assert_eq!(atf_signals(&mut sig).await, vec![(4, want.to_string(), String::new())]);
        // 교정 뒤 한글 모드 — 이어 치면 한글.
        assert_eq!(p.process_key(&path, K).await.expect("K").1, "ㅏ");
    }
}

/// 완전한 영어 단어는 그대로 두고, 앱으로 통과하는 Enter 는 교정 경계가 아니다.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn real_words_and_enter_are_left_alone() {
    let (p, path, mut sig) = setup(InputCategory::English, None).await;
    p.type_keys(&path, &[T, H, E]).await;
    let (consumed, _, commit) = p.process_key(&path, SPACE).await.expect("space");
    assert!(consumed);
    assert_eq!(commit, " ");
    p.type_keys(&path, &[T, H, R, O]).await;
    assert!(!p.process_key(&path, ENTER).await.expect("enter").0, "Enter 는 앱으로 통과");
    assert_eq!(atf_signals(&mut sig).await, [] as [(u32, std::string::String, std::string::String); 0]);
}

/// ㅎㅏㄱㄱㅛㅛ: 확정된 "학" 을 지우고 "하" + preedit "꾜". ⌫ 는 "학" + "교" 로 되돌린다.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn pull_replaces_committed_syllable_and_backspace_undoes() {
    let (p, path, mut sig) = setup(InputCategory::Korean, Some("ko_2bul_noshift")).await;
    assert_eq!(p.type_keys(&path, &[G, K, R, R, Y]).await.1, "교");
    assert_eq!(atf_signals(&mut sig).await, [] as [(u32, std::string::String, std::string::String); 0]);
    let pulled = p.process_key(&path, Y).await.expect("Y");
    assert_eq!(pulled, (true, String::new(), String::new()), "화면은 시그널이 바꾼다");
    assert_eq!(atf_signals(&mut sig).await, vec![(1, "하".to_string(), "꾜".to_string())]);
    p.process_key(&path, BS).await.expect("BS");
    assert_eq!(atf_signals(&mut sig).await, vec![(1, "학".to_string(), "교".to_string())]);
}

/// 끌어온 뒤 바로 hello 를 쳐서 역방향 교정이 나와도 끌어오기 전 글자까지 지우지 않는다.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn pull_then_reverse_atf_does_not_reach_replaced_text() {
    for lead in [&[SPACE][..], &[]] {
        let (p, path, mut sig) = setup(InputCategory::Korean, Some("ko_2bul_noshift")).await;
        p.type_keys(&path, &[G, K, R, R, Y, Y]).await;
        assert_eq!(atf_signals(&mut sig).await.len(), 1);
        p.type_keys(&path, lead).await;
        p.type_keys(&path, &[H, E, L, L, O, SPACE]).await;
        let sigs = atf_signals(&mut sig).await;
        assert!(sigs.iter().all(|s| s.0 <= 5), "끌어오기 앞 글자까지 지우면 안 된다: {sigs:?}");
    }
}
