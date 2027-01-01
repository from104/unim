//! 외부 입력원 커밋(`CommitExternalText`) 시험 — 음성 입력이 받아쓴 글을 마지막 활성 입력
//! 컨텍스트로 보내는 경로.

use crate::support::{P2p, drain, member};
use unim::config::Config;
use zbus::{Message, MessageStream};

async fn setup() -> (P2p, MessageStream) {
    let p = P2p::new(Config::default(), None).await.unwrap();
    let signals = MessageStream::from(&p.client);
    (p, signals)
}

/// `CommitExternalText` 를 부르고 (성공 여부, 그 뒤 `CommitText` 의 (경로, 글)) 을 돌려준다.
async fn commit(p: &P2p, sig: &mut MessageStream, text: &str) -> (bool, Vec<(String, String)>) {
    drain(sig).await;
    let ok = p.im_call("CommitExternalText", &(text, "voice")).await.unwrap().body().deserialize().unwrap();
    let msgs = drain(sig).await;
    (ok, msgs.iter().filter(|m| member(m) == "CommitText").map(path_and_text).collect())
}

fn path_and_text(m: &Message) -> (String, String) {
    let text = m.body().deserialize::<(String,)>().unwrap().0;
    (m.header().path().unwrap().to_string(), text)
}

const REFUSED: (bool, Vec<(String, String)>) = (false, Vec::new());

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn commits_only_into_a_focused_normal_field() {
    let (p, mut sig) = setup().await;
    assert_eq!(commit(&p, &mut sig, "안녕하세요").await, REFUSED, "활성 컨텍스트 없음");
    let path = p.focused_context().await;
    let done = |t: &str| (true, vec![(path.clone(), t.to_string())]);
    assert_eq!(commit(&p, &mut sig, "").await, REFUSED, "빈 글");
    assert_eq!(commit(&p, &mut sig, "안녕하세요.").await, done("안녕하세요."));

    p.ic_call(&path, "SetContentType", &(1u32,)).await.unwrap(); // 1 = Password
    assert_eq!(commit(&p, &mut sig, "비밀번호에 들어가면 안 됨").await, REFUSED);
    p.ic_call(&path, "SetContentType", &(0u32,)).await.unwrap();
    assert_eq!(commit(&p, &mut sig, "이제 됨").await, done("이제 됨"));

    // UNIM 을 쓰지 않는 창으로 옮기면 `last_active` 가 남아 있어도 직전 창으로 새지 않는다.
    p.ic_call(&path, "FocusOut", &()).await.unwrap();
    assert_eq!(commit(&p, &mut sig, "새면 안 됨").await, REFUSED);
    p.ic_call(&path, "FocusIn", &("w1",)).await.unwrap();
    assert_eq!(commit(&p, &mut sig, "돌아옴").await, done("돌아옴"));
}

/// 조합 글자와 외부 글자를 **한 번에** 확정한다 — 둘로 나누면 XIM(libX11)이 읽지 않은 확정을 거꾸로
/// 쌓아 " 음성한" 이 된다. 조합창 비우기는 그 뒤.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn composing_syllable_is_flushed_first() {
    let (p, mut sig) = setup().await;
    let path = p.focused_context().await;
    p.type_keys(&path, &[34, 37, 31]).await; // 두벌식 "한" 조합 중
    drain(&mut sig).await;
    p.im_call("CommitExternalText", &(" 음성", "voice")).await.unwrap();
    let msgs = drain(&mut sig).await;
    let commits: Vec<usize> = (0..msgs.len()).filter(|&i| member(&msgs[i]) == "CommitText").collect();
    assert_eq!(commits.len(), 1);
    assert_eq!(path_and_text(&msgs[commits[0]]).1, "한 음성");
    let cleared = msgs.iter().position(|m| {
        member(m) == "UpdatePreeditText" && m.body().deserialize::<(String, u32, bool)>().unwrap().0.is_empty()
    });
    assert!(cleared.is_some_and(|c| commits[0] < c), "조합창 비우기는 확정 뒤");
}

/// 두 컨텍스트 A·B 의 포커스·커서 보고가 엇갈려도 지금 포커스된 쪽으로 커밋한다.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn two_contexts_commit_to_the_focused_one() {
    let rect = (10i32, 20i32, 1i32, 16i32);
    for case in ["B 활성, A FocusOut", "둘 다 포커스, A 커서 보고", "A 포커스, 포커스 없는 B 커서 보고"] {
        let (p, mut sig) = setup().await;
        let a = p.create_context().await.unwrap();
        let b = p.create_context().await.unwrap();
        p.ic_call(&a, "FocusIn", &("wa",)).await.unwrap();
        let want = match case.as_bytes()[0] {
            b'B' => {
                p.ic_call(&b, "FocusIn", &("wb",)).await.unwrap();
                p.ic_call(&a, "FocusOut", &()).await.unwrap();
                &b
            }
            b'A' => {
                // GTK4 실측(L3): 포커스 없는 입력칸도 `ReportCursorRect` 로 `last_active` 를 덮어쓴다.
                p.ic_call(&b, "ReportCursorRect", &rect).await.unwrap();
                &a
            }
            _ => {
                p.ic_call(&b, "FocusIn", &("wb",)).await.unwrap();
                p.ic_call(&a, "ReportCursorRect", &rect).await.unwrap();
                &a
            }
        };
        assert_eq!(commit(&p, &mut sig, "글").await, (true, vec![(want.clone(), "글".into())]), "{case}");
    }
}
