//! 자동 오타 교정의 데몬 배선 시험 — 엔진 워커에 글쇠를 보내고, 프런트가 하는 대로 응답을 화면 글에 반영해 본다.

use std::sync::Once;

use tokio::sync::{mpsc, oneshot};
use unim::config::{AtfMethod, Config, InputCategory};
use unim::keycode::KeyCode;
use unim_dbus::engine_worker::spawn_engine_worker;
use unim_dbus::service::{EngineRequest, EngineResponse};

const BACKSPACE: u32 = 14;
const Z: u32 = 44;
const HANGUL: u32 = 122;
const SHIFT_MASK: u32 = 1;
const CTRL_MASK: u32 = 4;

static ENV: Once = Once::new();

/// 사용자 설정·사전·학습 기록이 섞이지 않게 빈 폴더를 쓴다.
fn init_env() {
    ENV.call_once(|| {
        let root = tempfile::tempdir().expect("tempdir").keep();
        // SAFETY: 워커를 띄우기 전에 프로세스에서 한 번만 부른다.
        unsafe { std::env::set_var("HOME", &root) };
        unsafe { std::env::set_var("XDG_CONFIG_HOME", root.join("config")) };
        unsafe { std::env::set_var("XDG_DATA_HOME", root.join("data")) };
        std::fs::create_dir_all(root.join("config").join("unim")).expect("config dir");
    });
}

/// 앱 하나: 확정된 글과 조합 중인 글.
struct App {
    tx: mpsc::Sender<EngineRequest>,
    text: String,
    preedit: String,
    mode: InputCategory,
    wayland: bool,
}

impl App {
    async fn open(mode: InputCategory, mutate: impl FnOnce(&mut Config)) -> Self {
        Self::open_in("gtk4-test", mode, mutate).await
    }

    async fn open_in(window_id: &str, mode: InputCategory, mutate: impl FnOnce(&mut Config)) -> Self {
        init_env();
        let mut config = Config::default();
        config.engine.default_category = mode;
        mutate(&mut config);
        let (notify_tx, _) = mpsc::channel(16);
        let tx = spawn_engine_worker(config, notify_tx);
        let (r, rx) = oneshot::channel();
        tx.send(EngineRequest::CreateContext {
            id: 1,
            window_id: window_id.into(),
            response: r,
        })
        .await
        .expect("CreateContext");
        rx.await.expect("CreateContext 응답");
        let (r, rx) = oneshot::channel();
        tx.send(EngineRequest::FocusIn {
            context_id: 1,
            window_id: window_id.into(),
            response: r,
        })
        .await
        .expect("FocusIn");
        rx.await.expect("FocusIn 응답");
        Self {
            tx,
            text: String::new(),
            preedit: String::new(),
            mode,
            wayland: window_id == "unim-wayland",
        }
    }

    async fn key(&mut self, keycode: u32, state: u32) -> EngineResponse {
        let (r, rx) = oneshot::channel();
        self.tx
            .send(EngineRequest::ProcessKey {
                context_id: 1,
                keyval: 0,
                keycode,
                state,
                response: r,
            })
            .await
            .expect("ProcessKey");
        let resp = rx.await.expect("ProcessKey 응답");
        if let Some(c) = &resp.commit {
            self.text.push_str(c);
        }
        if let Some(p) = &resp.preedit {
            self.preedit.clone_from(p);
        }
        if let Some((delete, commit, preedit)) = &resp.auto_typefix {
            assert!(
                self.text.chars().count() >= *delete as usize,
                "화면에 없는 글자를 지우려 한다"
            );
            let mut erased = 0;
            for _ in 0..*delete {
                erased += self.text.pop().map_or(0, char::len_utf8);
            }
            if self.wayland {
                assert_eq!(resp.auto_typefix_bytes, u32::try_from(erased).ok(), "지울 바이트 수");
            }
            self.text.push_str(commit);
            self.preedit.clone_from(preedit);
        }
        if !resp.consumed && keycode == BACKSPACE {
            self.text.pop();
        }
        if let Some(korean) = resp.mode_changed {
            self.mode = if korean {
                InputCategory::Korean
            } else {
                InputCategory::English
            };
        }
        resp
    }

    /// QWERTY 글자대로 글쇠를 친다. `<` 는 Backspace, `^` 는 한/영.
    async fn type_keys(&mut self, keys: &str) -> &mut Self {
        for c in keys.chars() {
            match c {
                '<' => self.key(BACKSPACE, 0).await,
                '^' => self.key(HANGUL, 0).await,
                ' ' => self.key(57, 0).await,
                _ => {
                    let (code, shift) = (1..60u16)
                        .flat_map(|code| [(code, false), (code, true)])
                        .find(|&(code, shift)| {
                            KeyCode::from_evdev_keycode(code).to_char_for_layout("en_qwerty", shift)
                                == Some(c)
                        })
                        .unwrap_or_else(|| panic!("QWERTY 에 없는 글자 {c:?}"));
                    self.key(u32::from(code), if shift { SHIFT_MASK } else { 0 })
                        .await
                }
            };
        }
        self
    }

    /// 앱이 입력 상태를 비운다(앱 안을 클릭했을 때 등). 조합하던 글은 제자리에 확정된다.
    async fn reset(&mut self) {
        let (r, rx) = oneshot::channel();
        self.tx
            .send(EngineRequest::Reset {
                context_id: 1,
                response: r,
            })
            .await
            .expect("Reset");
        if let Some(commit) = rx.await.expect("Reset 응답") {
            self.text.push_str(&commit);
        }
        self.preedit.clear();
    }

    async fn hint(&mut self, keyval: u32) {
        self.tx
            .send(EngineRequest::SurroundingHint {
                context_id: 1,
                kind: 1,
                keyval,
                state: 0,
            })
            .await
            .expect("SurroundingHint");
    }

    fn screen(&self) -> String {
        format!("{}{}", self.text, self.preedit)
    }
}

const KO: InputCategory = InputCategory::Korean;
const EN: InputCategory = InputCategory::English;

/// (시작 상태, 글쇠, 화면, 끝난 뒤 상태)
async fn expect(
    cases: &[(InputCategory, &str, &str, InputCategory)],
    mutate: impl Fn(&mut Config),
) {
    for &(mode, keys, screen, after) in cases {
        let mut app = App::open(mode, &mutate).await;
        app.type_keys(keys).await;
        assert_eq!(
            (app.screen().as_str(), app.mode),
            (screen, after),
            "글쇠 {keys:?}"
        );
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn model_fixes_the_forgotten_toggle_and_nothing_else() {
    expect(
        &[
            // 전환을 잊었다
            (
                EN,
                "dkssudgktpdy qksrkqtmqslek ",
                "안녕하세요 반갑습니다 ",
                KO,
            ),
            (KO, "this is the first time ", "this is the first time ", EN),
            // 낱말 끝에서야 드러나는 것: 부호로 끝난 영어, 약어 + 조사
            (KO, "dkssud meeting. ", "안녕 meeting. ", EN),
            (KO, "GUIsms dldjTek ", "GUI는 이었다 ", KO),
            // 옛 규칙이 망가뜨리던 영어
            (EN, "I didn't work. ", "I didn't work. ", EN),
            (EN, "git status --short ", "git status --short ", EN),
            // 앞 낱말과 다른 말로 바꾸며 전환을 잊었다
            (EN, "this is tjfqlxnwk ", "this is 설비투자 ", KO),
            // 일부러 섞어 썼다
            (EN, "Rust^fmf ", "Rust를 ", KO),
        ],
        |_| {},
    )
    .await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn model_keeps_counting_after_backspace() {
    expect(
        &[
            // 영문 상태: 지운 만큼 줄어든 낱말로 고친다. 앞 글은 그대로다.
            (EN, "hello dkssx<udgktpdy ", "hello 안녕하세요 ", KO),
            // 한글 조합 중에 지운 것도 이어진다
            (KO, "dkssud thz<is ", "안녕 this ", EN),
            // 앞 낱말까지 거슬러 지웠으면 뒷부분만 보고 고치지 않는다
            (EN, "hello <dkssud", "hellodkssud", EN),
        ],
        |_| {},
    )
    .await;
}

/// 클릭한 뒤의 교정이 옮긴 자리의 글을 지우면 안 된다.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn click_ends_the_word() {
    use std::time::Duration;
    use tokio::time::sleep;
    // 낱말 중간에 클릭. 조합하던 글이 확정됐으면 빠른 클릭도 낱말을 끊는다.
    for (mode, keys, wait) in [(KO, "hel", 0), (KO, "hel", 450), (EN, "dl", 450)] {
        let mut app = App::open(mode, |_| {}).await;
        app.type_keys(keys).await;
        sleep(Duration::from_millis(wait)).await;
        app.reset().await;
        app.text = "옮긴 자리 ".into();
        app.type_keys("lo ").await;
        assert!(app.text.starts_with("옮긴 자리 "), "{keys} {}", app.text);
    }

    // 앞부분을 고친 뒤 곧바로 온 Reset 은 앱이 교체를 마친 것이고, 나중 것은 클릭이다
    for (wait, screen) in [(0, "docker는 "), (450, "dockersms ")] {
        let mut app = App::open(KO, |_| {}).await;
        app.type_keys("docker").await;
        assert_eq!(app.screen(), "docker");
        sleep(Duration::from_millis(wait)).await;
        app.reset().await;
        app.type_keys("sms ").await;
        assert_eq!(app.screen(), screen, "{wait}ms");
    }
}

/// GTK4 는 조합 중이 아닐 때의 Backspace·화살표를 데몬에 보내지 않고 힌트로만 알린다.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn keys_the_app_took_are_counted() {
    const BACKSPACE_SYM: u32 = 0xff08;
    const LEFT_SYM: u32 = 0xff51;
    for method in [AtfMethod::Model, AtfMethod::Rules] {
        let mut app = App::open(EN, |c| c.engine.auto_typefix.method = method).await;
        app.type_keys("ok dl").await.hint(BACKSPACE_SYM).await;
        app.text.pop();
        app.type_keys("kssud ").await;
        let expected = if method == AtfMethod::Model { "ok 안녕 " } else { "ok dkssud " };
        assert_eq!(app.screen(), expected);

        let mut app = App::open(EN, |c| c.engine.auto_typefix.method = method).await;
        app.type_keys("dk").await.hint(LEFT_SYM).await;
        app.text = "앞 ".into();
        app.type_keys("ssud ").await;
        assert!(app.text.starts_with("앞 "), "{}", app.text);
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn undo_restores_what_was_on_screen() {
    use AtfMethod::{Model, Rules};
    for (method, mode, keys, fixed, before) in [
        (Model, KO, "dkssud it ", "안녕 it ", "안녕 ㅑㅅ "),
        (Model, EN, "hello GUIsms ", "hello GUI는 ", "hello GUIsms "),
        // 확정된 음절과 조합 중인 음절로 나뉜 교정
        (Rules, EN, "hello dkssu", "hello 안녀", "hello dkssu"),
        // 조합이 두 글자(`ㄷㄴ`)로 보이던 때에 고쳐도 그 앞의 빈칸을 지우지 않는다
        (Rules, KO, "rm process", "그 process", "그 ㅔ갳ㄷㄴㄴ"),
    ] {
        let mut app = App::open(mode, |c| {
            c.engine.auto_typefix.method = method;
            // 되돌린 낱말은 모든 시험이 함께 쓰는 파일에 남는다
            c.engine.auto_typefix.suppress.rollback = false;
            c.engine.auto_typefix.eng_word_min_length = 5;
        })
        .await;
        app.type_keys(keys).await;
        assert_eq!(app.screen(), fixed);
        app.key(Z, CTRL_MASK).await;
        assert_eq!(app.screen(), before, "글쇠 {keys:?}");
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn rules_method_stays_as_it_was() {
    expect(
        &[
            (EN, "dkssud", "안녕", KO),
            (KO, "hello", "hello", EN),
            // 옛 규칙은 뒤에 붙은 조사를 되돌리지 않는다
            (KO, "GUIsms ", "GUIsms ", EN),
        ],
        |c| c.engine.auto_typefix.method = AtfMethod::Rules,
    )
    .await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn keyless_follows_each_word() {
    expect(
        &[
            (
                EN,
                "dhsmfdms Windows djqepdlxmfmf goTek ",
                "오늘은 Windows 업데이트를 했다 ",
                KO,
            ),
            (KO, "I am wlsWk ", "I am 진짜 ", KO),
        ],
        |c| c.engine.auto_typefix.keyless = true,
    )
    .await;
}

/// 앞서 치던 글쇠가 시간이 지나 버려진 뒤에도 앞의 글은 그대로다.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn rules_fix_after_a_pause_deletes_only_the_word() {
    let mut app = App::open(KO, |c| c.engine.auto_typefix.method = AtfMethod::Rules).await;
    app.type_keys("ab").await;
    tokio::time::sleep(std::time::Duration::from_millis(5100)).await;
    app.type_keys("process").await;
    assert_eq!(app.screen(), "뮤process");
}

/// 쉬었다 친 첫 글쇠가 앞 글자의 받침이 되면 낱말만 떼어 지울 수 없어 고치지 않는다.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn rules_leave_a_word_that_joined_the_text_before_a_pause() {
    let mut app = App::open(KO, |c| {
        c.engine.auto_typefix.method = AtfMethod::Rules;
        c.engine.auto_typefix.reverse_time_window_ms = 500;
    })
    .await;
    app.type_keys("rk").await;
    tokio::time::sleep(std::time::Duration::from_millis(600)).await;
    app.type_keys("str").await;
    assert_eq!(app.screen(), "간ㅅㄱ");
}

/// 짧은 영어 낱말과 글쇠가 겹치는 한글은 그대로 두고, 한글로 읽히지 않는 짧은 영어는 고친다.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn short_words() {
    let least = |c: &mut Config| {
        c.engine.auto_typefix.kor_syllable_threshold = 1;
        c.engine.auto_typefix.eng_word_min_length = 2;
    };
    for (lowest, mode, keys, screen) in [
        (false, KO, "dudghk antl ahems god ", "영화 무시 모든 행 "),
        (false, KO, "this is ", "this is "),
        (false, EN, "qksausdp ", "반면에 "),
        (true, KO, "dudghk go so to dks ", "영화 해 내 새 안 "),
        (true, KO, "of ", "of "),
        (true, EN, "qksausdp ", "반면에 "),
        (true, EN, "go to do so ", "go to do so "),
        // 앞부분을 고치거나 지운 뒤 이어 친 `us` 는 영어 낱말이 아니다
        (true, EN, "wkdus ", "자연 "),
        (true, KO, "dj<us ", "연 "),
    ] {
        let mut app = App::open(mode, |c| {
            c.engine.auto_typefix.method = AtfMethod::Rules;
            if lowest {
                least(c);
            }
        })
        .await;
        app.type_keys(keys).await;
        assert_eq!(app.screen(), screen, "글쇠 {keys:?} (최소 {lowest})");
    }
}

/// 교정이 일어난 자리까지 지워 온 뒤 한 번 더 지우면 친 글로 돌아간다. `<` 는 Backspace.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn backspace_goes_back_through_the_fix() {
    use AtfMethod::{Model, Rules};
    const L390: &str = "ko_3bul390";
    const L2: &str = "ko_2bulstd";
    for (layout, method, mode, keys, screens) in [
        // 세벌식: 안녀 뒤에 ㅇ 까지 친 다음
        (L390, Rules, EN, "ok jfshea", &["ok 안녕", "ok 안녀", "ok jfshe"][..]),
        // 확정된 음절은 통째로 지워진다
        (L2, Rules, EN, "wjsghkrlfmf", &["전화기를", "전화기르", "전화기ㄹ", "전화기", "전화", "wjsgh"]),
        (L2, Rules, KO, "rm someone", &["그 someone", "그 someon", "그 someo", "그 some", "그 내ㅡㄷ"]),
        // 낱말 끝에서 고쳤으면 빈칸부터 지운다
        (L2, Model, EN, "hello GUIsms ", &["hello GUI는 ", "hello GUI는", "hello GUIsms"]),
    ] {
        let mut app = App::open(mode, |c| {
            c.engine.auto_typefix.method = method;
            c.engine.auto_typefix.suppress.rollback = false;
            c.engine.korean.layout = layout.into();
        })
        .await;
        app.type_keys(keys).await;
        assert_eq!(app.screen(), screens[0], "글쇠 {keys:?}");
        for expected in &screens[1..] {
            tokio::time::sleep(std::time::Duration::from_millis(90)).await;
            app.key(BACKSPACE, 0).await;
            assert_eq!(app.screen(), *expected, "글쇠 {keys:?}");
        }
        assert_eq!(app.mode, mode, "입력 상태도 돌아간다");
        // 이어 치는 글은 고치지 않는다
        let last = screens[screens.len() - 1];
        app.type_keys(if mode == EN { "dkssud" } else { "sms" }).await;
        assert_eq!(app.screen(), format!("{last}{}", if mode == EN { "dkssud" } else { "는" }));
    }
}

/// 되돌린 낱말은 다시 쳐도 고치지 않는다. 앞부분이 같은 다른 낱말은 평소대로 고친다.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_undone_word_is_left_alone() {
    for (method, undone, similar, fixed) in [
        (AtfMethod::Rules, "tkfka", "tkfkd", "사랑"),
        (AtfMethod::Model, "cnlal", "cnlwlrgks", "취직한"),
    ] {
        let mut app = App::open(EN, |c| c.engine.auto_typefix.method = method).await;
        app.type_keys(undone).await;
        assert_ne!(app.screen(), undone, "고쳐져야 한다");
        for _ in 0..8 {
            tokio::time::sleep(std::time::Duration::from_millis(90)).await;
            app.key(BACKSPACE, 0).await;
            if app.screen().is_ascii() {
                break;
            }
        }
        let back = app.screen();
        assert!(undone.starts_with(&back) && !back.is_empty(), "{back}");
        app.type_keys(&format!("{} {undone} {similar} ", &undone[back.len()..])).await;
        assert_eq!(app.screen(), format!("{undone} {undone} {fixed} "));
    }
}

/// 누르고 있는 Backspace 와 클릭한 뒤의 Backspace 는 지우기만 한다.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn backspace_only_erases_when_held_or_after_a_click() {
    for click in [false, true] {
        let mut app = App::open(KO, |c| c.engine.auto_typefix.method = AtfMethod::Rules).await;
        app.type_keys("someone").await;
        if click {
            tokio::time::sleep(std::time::Duration::from_millis(450)).await;
            app.reset().await;
        }
        app.type_keys("<<<<<").await;
        assert_eq!(app.screen(), "so");
    }
}

/// 프런트가 반복이라고 알려 준 Backspace 는 첫 반복이 늦게 와도 되돌리지 않는다.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_repeated_backspace_never_undoes() {
    const REPEATED: u32 = (1 << 31) | (1 << 29);
    let mut app = App::open(KO, |c| c.engine.auto_typefix.method = AtfMethod::Rules).await;
    app.type_keys("someone").await;
    let before = app.screen().chars().count();
    tokio::time::sleep(std::time::Duration::from_millis(120)).await;
    app.key(BACKSPACE, REPEATED).await;
    assert_eq!(app.screen().chars().count(), before - 1);
    assert!(app.screen().is_ascii(), "{}", app.screen());
}

/// `IBus` 경로는 교체를 앱에 전할 수 없어 고치지 않는다.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn ibus_clients_are_left_as_typed() {
    let mut app = App::open_in("ibus-test-1", EN, |_| {}).await;
    for c in "dkssudgktpdy ".chars() {
        let code = (1..60u16).find(|&k| KeyCode::from_evdev_keycode(k).to_char_for_layout("en_qwerty", false) == Some(c));
        let resp = app.key(code.map_or(57, u32::from), 0).await;
        assert!(resp.auto_typefix.is_none());
    }
    assert_eq!(app.screen(), "dkssudgktpdy ");
}

/// 순수 Wayland 프런트는 바이트 수로 지운다. 데몬이 지울 글의 바이트 수를 맞게 알려 준다.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn wayland_is_told_the_exact_bytes() {
    for method in [AtfMethod::Model, AtfMethod::Rules] {
        for (mode, keys, screen) in [
            (EN, "dkssudgktpdy ", "안녕하세요 "),
            (KO, "gksrmf something ", "한글 something "),
            (EN, "hello GUIsmsx< ", "hello GUI는 "),
            (KO, "GUIsms ", "GUI는 "),
        ] {
            if method == AtfMethod::Rules && screen.contains("GUI") {
                continue;
            }
            let mut app = App::open_in("unim-wayland", mode, |c| c.engine.auto_typefix.method = method).await;
            app.type_keys(keys).await;
            assert_eq!(app.screen(), screen, "{method:?}");
        }
    }
}
