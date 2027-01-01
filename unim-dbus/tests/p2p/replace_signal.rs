//! `AutoTypefixApply(지울 수, 확정문, preedit)` 교체 통로 시험 — 단어 경계(Space) 오타 교정과
//! 순아래 두벌식 모음 끌어오기(음절 모드). 응답이 아니라 시그널이 화면을 바꾼다.

use crate::support::{P2p, atf_signals, drain, member};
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
const D: u32 = 32;
const S: u32 = 31;
const Z: u32 = 44;
const LEFT_CTRL: u32 = 29;
const CTRL_MASK: u32 = 1 << 2;

async fn setup(category: InputCategory, layout: Option<&str>) -> (P2p, String, MessageStream) {
    let mut config = Config::default();
    config.engine.default_category = category;
    // 되돌린 낱말은 모든 시험이 함께 쓰는 파일에 남는다
    config.engine.auto_typefix.suppress.rollback = false;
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

async fn ctrl_z(p: &P2p, path: &str) -> (bool, String, String) {
    // XIM·순수 Wayland 프런트는 Ctrl 을 누르는 것도 키로 보낸다.
    p.process_key(path, LEFT_CTRL).await.expect("Ctrl");
    let reply = p.ic_call(path, "ProcessKeyEvent", &(0u32, Z, CTRL_MASK)).await.expect("Ctrl+Z");
    reply.body().deserialize().expect("응답")
}

/// 교정 직후 Ctrl+Z 는 친 글을 되살린다. 조합으로 떠 있는 끝 음절은 문서에 없으므로 지울 수에서 뺀다.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn ctrl_z_right_after_a_correction_restores_the_typed_text() {
    type Case = (InputCategory, &'static [u32], (&'static str, &'static str), (u32, &'static str));
    let cases: [Case; 3] = [
        (InputCategory::English, &[D, K, S], ("", "안"), (0, "dks")),
        (InputCategory::Korean, &[H, E, L, L, O], ("hello", ""), (5, "ㅗ디ㅣㅐ")),
        (InputCategory::English, &[T, H, R, O, SPACE], ("소개 ", ""), (3, "thro ")),
    ];
    for (mode, keys, (commit, preedit), (delete, original)) in cases {
        let (p, path, mut sig) = setup(mode, None).await;
        p.type_keys(&path, keys).await;
        let fixed = atf_signals(&mut sig).await;
        assert_eq!(fixed.len(), 1, "{fixed:?}");
        assert_eq!((fixed[0].1.as_str(), fixed[0].2.as_str()), (commit, preedit));
        assert_eq!(ctrl_z(&p, &path).await, (true, String::new(), String::new()));
        assert_eq!(atf_signals(&mut sig).await, vec![(delete, original.to_string(), String::new())]);
        // 한 번만 되돌린다. 버린 조합이 되살아나지도 않는다.
        assert_eq!(ctrl_z(&p, &path).await, (false, String::new(), String::new()));
        assert_eq!(atf_signals(&mut sig).await.len(), 0);
    }
}

/// 화면이 교정 직후와 다르면 문서를 건드리지 않고 Ctrl+Z 를 앱에 넘긴다.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn ctrl_z_goes_to_the_app_when_the_corrected_word_is_not_at_the_cursor() {
    #[derive(Debug, Clone, Copy)]
    enum Since {
        TextMatches,
        CursorMoved,
        Selection,
        Clicked,
        Backspace,
    }
    for (since, undone) in [
        (Since::TextMatches, true),
        (Since::CursorMoved, false),
        (Since::Selection, false),
        (Since::Clicked, false),
        (Since::Backspace, false),
    ] {
        let (p, path, mut sig) = setup(InputCategory::Korean, None).await;
        p.type_keys(&path, &[H, E, L, L, O]).await;
        assert_eq!(atf_signals(&mut sig).await.len(), 1);
        let report = |cursor: u32, anchor: u32| ("앞 hello", cursor, anchor);
        match since {
            Since::TextMatches => p.ic_call(&path, "SetSurroundingText", &report(7, 7)).await.map(drop),
            Since::CursorMoved => p.ic_call(&path, "SetSurroundingText", &report(1, 1)).await.map(drop),
            Since::Selection => p.ic_call(&path, "SetSurroundingText", &report(7, 2)).await.map(drop),
            Since::Clicked => p
                .ic_call(&path, "SurroundingHint", &(unim::input_engine::SURROUNDING_HINT_POINTER_APP, 0u32, 0u32))
                .await
                .map(drop),
            Since::Backspace => p.process_key(&path, BS).await.map(drop),
        }
        .expect("교정 뒤 사건");
        assert_eq!(ctrl_z(&p, &path).await.0, undone, "{since:?}");
        // 교정 바로 뒤의 Backspace 는 그 자체가 되돌리기다.
        let signals = usize::from(undone || matches!(since, Since::Backspace));
        assert_eq!(atf_signals(&mut sig).await.len(), signals, "{since:?}");
    }
}

/// 순수 Wayland 는 지울 글을 바이트로 센다. 한글과 공백이 섞여도 정확해야 한다.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn ctrl_z_on_wayland_sends_the_exact_byte_count() {
    async fn byte_signals(sig: &mut MessageStream) -> Vec<(u32, String, String)> {
        let msgs = drain(sig).await;
        assert!(msgs.iter().all(|m| member(m) != "AutoTypefixApply"), "글자 수로 보내면 추정해 지운다");
        msgs.iter()
            .filter(|m| member(m) == "AutoTypefixApplyBytes")
            .map(|m| m.body().deserialize().expect("본문"))
            .collect()
    }
    let (p, path, mut sig) = setup(InputCategory::English, None).await;
    p.ic_call(&path, "FocusIn", &("unim-wayland",)).await.expect("FocusIn");
    p.type_keys(&path, &[T, H, R, O, SPACE]).await;
    assert_eq!(byte_signals(&mut sig).await, vec![(4, "소개 ".to_string(), String::new())]);
    assert!(ctrl_z(&p, &path).await.0);
    assert_eq!(byte_signals(&mut sig).await, vec![(7, "thro ".to_string(), String::new())]);
}

/// 키패드 자판의 `-`: 조합 중이면 마지막 누름을 되돌리고, 조합이 없으면 `(1, "", "")` 로 앱에
/// Backspace 글쇠를 부탁한다. 앞서 친 영문 글쇠로 자동 교정이 끼어들지 않는다.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn keypad_minus_asks_for_a_backspace_key() {
    const NUM_MASK: u32 = 1 << 4;
    let [kp4, kp7, kp8, kp_add, kp_minus] = [75, 71, 72, 78, 74];
    let mut config = Config::default();
    config.engine.default_category = InputCategory::Korean;
    config.engine.korean.keypad_layout = "ko_pad_cheonjiin".into();
    let p = P2p::new(config, None).await.expect("setup");
    let mut sig = MessageStream::from(&p.client);
    let path = p.create_context().await.expect("CreateInputContext");
    let mut last = (false, String::new(), String::new());
    for k in [kp4, kp7, kp8] {
        last = p.process_key_with(&path, k, NUM_MASK).await.expect("pad");
    }
    assert_eq!(last, (true, "가".to_string(), String::new()));
    let r = p.process_key_with(&path, kp_minus, NUM_MASK).await.expect("-");
    assert_eq!(r, (true, "기".to_string(), String::new()));
    assert_eq!(p.process_key_with(&path, kp_add, NUM_MASK).await.expect("+").2, "기");
    assert_eq!(atf_signals(&mut sig).await, [] as [(u32, std::string::String, std::string::String); 0]);
    let r = p.process_key_with(&path, kp_minus, NUM_MASK).await.expect("-");
    assert_eq!(r, (true, String::new(), String::new()));
    assert_eq!(atf_signals(&mut sig).await, vec![(1, String::new(), String::new())]);
    // NumLock 이 꺼져 있으면 앱의 몫이다.
    assert!(!p.process_key_with(&path, kp4, 0).await.expect("off").0);
}
