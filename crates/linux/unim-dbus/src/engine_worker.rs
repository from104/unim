//! 엔진 워커 모듈
//!
//! `InputEngine`은 `Send + Sync`를 구현하지 않으므로,
//! 별도의 전용 스레드에서 실행되어야 합니다.
//! 이 모듈은 엔진 스레드 실행 및 요청 처리를 담당합니다.

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, OnceLock};
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread;
use std::time::{Duration, Instant};
use tokio::sync::mpsc;
use crate::notify_task::NotifyOut;
use crate::replace_verify::ReplaceVerifier;
use crate::service::EngineRequest;
use unim::auto_typefix::KeystrokeBuffer;
use unim::config::{Config, ContentPurpose};
use unim::input_engine::InputEngine;
use unim::snippet::SnippetStore;
use unim::typefix_blacklist::Blacklist;
use unim::typefix_userdict::UserDictionary;
use unim::unim_log;

mod word_gate;
mod atf_undo;
mod rebuild;
mod focus;
mod notify_hub;
mod clock;
mod hanja_pull;
mod snippet_host;
mod key_repeat;
mod requests;
mod popup_requests;
mod key_path;
mod typefix;
#[cfg(test)]
mod tests;

use word_gate::apply_word_gate;
use atf_undo::RecentCorrection;
use unim::auto_typefix::{FixUndo, LearningWord};
use rebuild::{apply_korean_rebuild, korean_context_fingerprint};
use notify_hub::NotifyHub;
use clock::WORKER_CLOCK;
pub use clock::TestClock;
pub(crate) use clock::{mono_ms_with, sleep_until_ms};
use snippet_host::{apply_snippet_host, publish_snippet_index};

/// 엔진의 확정 버퍼를 배출한다 — 비어 있지 않으면 문자열을 돌려주고 버퍼를 비운다.
///
/// 게이트를 `KeyResult::commit_changed` 로만 두면 안 된다 — 버퍼에 남아 있는 확정
/// 텍스트가 통째로 사라지는 경로가 있다. 설정 리로드가 조합 중에 끼어들면
/// `rebuild_korean_context()` 가 조합 글자를 `flush_preedit()` 로 `commit_buffer` 에
/// 밀어 넣는데, 그 **직후의 키**는 조합이 없으니 `not_consumed`(`commit_changed=false`)
/// 로 끝난다. 옛 게이트에서는 그 글자가 응답에 실리지 않아 화면에서 사라졌다
/// (2026-09-03 실측: `multiline-compose` 의 '한' 이 Enter 와 함께 유실).
///
/// 그래서 판정을 버퍼 자체로 바꾼다 — 비어 있지 않으면 무조건 배출하고 비운다.
/// Windows TSF 프런트(`unim-tsf/src/key_handler.rs`)도 이미 같은 방식이다.
///
/// 리로드 시점의 조합 단절 자체는 `pending_korean_rebuild` 지연으로 따로 막지만
/// (근본 수정), 이 배출 규칙은 그와 **독립적인 안전망**이다 — 외부 편집·프로필
/// 갱신 등 다른 경로로 flush 가 일어나도 확정 텍스트는 반드시 흘러나가야 한다.
fn drain_commit(engine: &mut InputEngine) -> Option<String> {
    let s = engine.commit_str().to_string();
    if s.is_empty() {
        None
    } else {
        engine.clear_commit();
        Some(s)
    }
}

/// 이 컨텍스트가 '조합 중' 인가 — 파괴적 재구성을 미뤄야 하는지의 판정.
///
/// `is_composing()` 은 한국어 컨텍스트(조합기) 상태만 본다. 그런데 화면에 떠 있는
/// preedit 은 `preedit_cache` 이고, 모아치기 chord 대기·단어 모드 누적처럼 조합기가
/// '조합 중' 이라 답하지 않는 중간 상태에서도 캐시가 남아 있을 수 있다. 화면에 글자가
/// 떠 있는 동안에는 어느 쪽이든 끊으면 안 되므로 **둘 중 하나라도 참이면 미룬다**.
///
/// ⚠️ 지연의 상한은 음절 하나가 아니라 **현재 조합 런 전체**다. 이 판정이 false 로
/// 떨어지는 시점은 preedit 이 비는 때 — 즉 음절 단위 모드에서도 자모를 계속 이어
/// 치는 동안에는 계속 참이고, 단어 모드에서는 단어 경계(스페이스·마침표 등)까지
/// 참이다(2026-09-03 실측: 조합 중 자판 변경 후 `g` 5연타가 모두 옛 자판, Space 뒤
/// 첫 키부터 새 자판).
fn is_mid_composition(engine: &InputEngine) -> bool {
    engine.is_composing() || !engine.preedit_str().is_empty()
}

/// 이 키 이벤트에서 `AutoTypeFix` 관찰(순방향/역방향 교정)이 활성이어야 하는지.
///
/// 비밀번호/PIN 필드에서는 `enabled` 설정과 무관하게 항상 `false` — config 를 건드리지
/// 않는 **런타임 AND-게이트**라 사용자의 수동 토글 상태가 구조적으로 보존된다(별도 저장/
/// 복원 없음). 이 게이트로 비번 키스트로크가 `keystroke_buffer` 에 push 되는 지점 자체가
/// 차단되어 `undo_states/recent_corrections/blacklist` 학습·dev 로그로 새어 나갈 경로가
/// 원천 봉쇄된다. 필드를 벗어나면(SetContentType Normal) 즉시 정상 관찰이 재개된다.
/// 외부 입력원(음성 등) 커밋을 막을 필드인가 — 비밀번호·PIN 칸에 받아쓴 글이 들어가면 안 된다.
fn external_commit_blocked(purpose: ContentPurpose) -> bool {
    purpose.should_block_hangul()
}

/// 데몬용 엔진 생성 — `InputEngine::new` 의 유일한 진입점(테스트 제외).
///
/// 데몬은 한자 단어 교체 페이로드(`take_hanja_replacement`)를 `AutoTypefixApply` 로
/// 내보내는 호스트라 `hanja_word_replace_capable` 을 켠다(`HANJA_WORD_SPEC` §2.2.2 4).
/// 생성 경로 하나라도 이 헬퍼를 거치지 않으면 그 경로 뒤 컨텍스트에서 확정 접두 단어
/// 변환이 조용히 꺼진다(단음절로 퇴화) — 새 생성 지점도 반드시 이 헬퍼를 쓴다.
///
/// 단, `IBus` 호환 컨텍스트(`ibus-` 접두 `window_id`)는 끈다. 그 응답 소비자
/// (`ibus_compat::ibus_context::emit_engine_response`)는 commit·preedit 만 내보내고
/// `auto_typefix` 를 버리므로, 켜 두면 교체 확정 시 preedit 만 지워지고 한자는 삽입되지
/// 않는다(데이터 유실). 끄면 단음절 확정(`commit`)으로 퇴화한다 — `word_gate_verdict`
/// 의 프런트 제외 접두와 같은 기준.
/// 화면 키보드 단축키와 음성 단축키. 음성은 서비스가 있을 때만 켠다(없으면 그 조합을 앱에 넘긴다).
fn apply_service_hotkeys(engine: &mut InputEngine, config: &Config) {
    engine.set_screen_keyboard_hotkeys(config);
    if crate::voice_client::is_available() {
        engine.set_voice_hotkeys(config);
    } else {
        engine.clear_voice_hotkeys();
    }
}

fn new_daemon_engine(config: &Config, window_id: &str) -> InputEngine {
    let mut engine = InputEngine::new(config);
    engine.set_hanja_word_replace_capable(host_emits_hanja_replacement(window_id));
    // 엔진이 재생성되는 모든 경로(FocusOut·Reset·재구성)에서 상용구 색인·능력이 이어진다.
    apply_snippet_host(&mut engine, config, window_id);
    // 모음 끌어오기(순아래 두벌식)의 확정 글자 교체도 같은 통로(AutoTypefixApply)를 쓴다.
    engine.set_vowel_pull_retract_capable(host_emits_hanja_replacement(window_id));
    // 데몬은 음성 입력 토글 단축키를 처리하는 호스트다 — 켜지 않은 엔진은 그 조합을 소비하지 않는다.
    apply_service_hotkeys(&mut engine, config);
    engine.set_client_tag(client_tag_from_window_id(window_id));
    engine
}

/// 이 컨텍스트의 프런트가 한자 단어 교체 페이로드(`AutoTypefixApply`)를 소비하는가.
fn host_emits_hanja_replacement(window_id: &str) -> bool {
    !window_id.starts_with("ibus-")
}

/// 프런트 표시 이름(`detect_frontend_type` 결과)을 판정 로그용 꼬리표로 바꾼다.
/// 알 수 없으면 `unknown`. (코어 로그 전용 — 동작에 쓰지 않는다.)
fn client_tag_from_frontend(frontend: &str) -> &'static str {
    match frontend {
        "GTK3" => "gtk3",
        "GTK4" => "gtk4",
        "Qt5" => "qt5",
        "Qt6" => "qt6",
        "GNOME" => "gnome",
        "XIM" => "xim",
        "Wayland" => "wayland",
        _ => "unknown",
    }
}

/// 컨텍스트 생성 시점에 알 수 있는 꼬리표 — `IBus` 호환 컨텍스트(`ibus-` 접두)만 확정되고
/// 나머지는 `NoteFrontend` 가 도착해 정한다.
fn client_tag_from_window_id(window_id: &str) -> &'static str {
    if window_id.starts_with("ibus-") {
        "ibus"
    } else {
        "unknown"
    }
}

/// 포커스 아웃 / Reset 공통 처리: 팝업을 커밋 텍스트로 변환하고 엔진을 초기화한다.
///
/// `preserve_mode=true` (`FocusOut` / Reset의 PerApp·Context-local 모드 유지) 시
/// 초기화 후에도 이전 입력 카테고리를 복원한다.
///
/// `desired_word` 는 재생성 직후 재적용할 word 모드 게이트(호출부에서
/// [`context_desired_word_mode`] 로 산출). `InputEngine::new` 는 `commit_unit=Word/Smart` 면
/// `accumulate_word` 를 무조건 켜므로(engine.rs), 여기서 재판정하지 않으면 터미널·XIM·모아치기
/// 강등이 다음 `FocusIn` 까지 무력화된다(마우스 클릭 유발 Reset 등).
/// `window_id` 는 재생성 엔진의 교체 능력 판정용([`new_daemon_engine`]).
/// 반환값: 커밋할 텍스트(preedit/팝업 타겟) 또는 None.
fn reset_engine_and_capture_commit(
    engine: &mut InputEngine,
    config: &Config,
    preserve_mode: bool,
    desired_word: bool,
    window_id: &str,
) -> Option<String> {
    let mut commit_text = String::new();

    // R10 — 판정을 미룬 한자키가 있으면 조용히 취소한다(재생성되는 엔진은 보류를 이월하지 않는다).
    engine.cancel_deferred_hanja();

    // chord buffer 선처리: FocusOut/Reset 시 대기 중인 chord 자모를 flush 후 커밋.
    // idle flush 타이머보다 먼저 도착하므로 여기서 처리해야 커밋이 누락되지 않는다.
    if let Some(chord_text) = engine.chord_idle_flush_commit() {
        commit_text.push_str(&chord_text);
    }

    if engine.is_hanja_mode() {
        // 팝업 진입 당시 preedit 전체(단어 모드·다음절 preedit 포함, 대상② 는 "").
        // 종전 `get_hanja_target()` 은 target 만 돌려줘 preedit 2자 이상에서 앞부분이 빠졌다.
        let t = engine.hanja_cancel_text();
        engine.cancel_hanja();
        if !t.is_empty() {
            commit_text.push_str(&t);
        }
    } else if engine.is_special_char_mode() {
        let t = engine.special_char_cancel_text();
        engine.cancel_special_char();
        if !t.is_empty() {
            commit_text.push_str(&t);
        }
    } else {
        let preedit = engine.preedit_str();
        if !preedit.is_empty() {
            commit_text.push_str(preedit);
        }
    }

    let current_mode = engine.input_category();
    // 필드 목적은 조합 상태가 아니라 포커스 컨텍스트다(`InputEngine::reset` 과 같은 계약).
    // 프런트는 리셋 뒤 목적을 다시 보내지 않으므로(캐시 dedupe), 재생성이 Normal 로
    // 되돌리면 비밀번호 칸 클릭 한 번에 ATF·한영 차단이 풀리고 키가 ATF 버퍼에 남는다.
    let purpose = engine.content_purpose();
    let pre_password_mode = engine.saved_category();
    // 대상③ 능력·신선도·선택 거부 상태는 앱·포커스 속성 — 재생성을 건너 이월한다.
    let sw_carry = engine.surrounding_word_carry();
    *engine = new_daemon_engine(config, window_id);
    engine.restore_surrounding_word_carry(sw_carry);
    // 재생성은 `InputEngine::reset` 과 같이 커서 앞 글을 모르게 된다(새 엔진은 "새 입력 칸"
    // 낙관값으로 시작하지만, 포커스 이동·클릭·외부 커밋 뒤에는 앞 글을 알 수 없다). 경계는
    // 앱의 surrounding 으로 다시 정해지고, 글을 알려 주지 않는 앱이면 경계로 본다.
    engine.snippet_reset_after("");
    if !commit_text.is_empty() {
        engine.mark_surrounding_stale(); // 조합·원문 재커밋이 문서에 들어간다
    }
    if preserve_mode {
        // 비밀번호 칸이면 영문 강제 이전 모드로 되돌린 뒤 아래에서 다시 저장·강제한다.
        engine.set_input_category(pre_password_mode.unwrap_or(current_mode));
    }
    engine.set_content_purpose(purpose);
    // 엔진 재생성 직후 word 모드 게이트 재적용 (컨텍스트별 터미널/XIM/Smart·모아치기 강등).
    apply_word_gate(engine, desired_word);

    if commit_text.is_empty() {
        None
    } else {
        Some(commit_text)
    }
}

/// 엔진 워커를 시작하고 요청 수신 채널을 반환합니다.
///
/// `notify_tx` 는 상황 알림 채널(`NOTIFY_SPEC` §3.2)의 송신 측이다 — 워커는 `try_send` 만 한다.
///
/// # Returns
///
/// 엔진 워커에게 요청을 보낼 수 있는 `mpsc::Sender`
#[must_use]
pub fn spawn_engine_worker(
    config: Config,
    notify_tx: mpsc::Sender<NotifyOut>,
) -> mpsc::Sender<EngineRequest> {
    spawn_engine_worker_with_clock(config, notify_tx, None)
}

/// [`spawn_engine_worker`] 에 시험용 가상 시계를 다는 판(`None` 이면 실시계 — 실서비스 경로).
#[must_use]
pub fn spawn_engine_worker_with_clock(
    config: Config,
    notify_tx: mpsc::Sender<NotifyOut>,
    clock: Option<Arc<TestClock>>,
) -> mpsc::Sender<EngineRequest> {
    let (tx, rx) = mpsc::channel::<EngineRequest>(256);

    thread::spawn(move || {
        if clock.is_some() {
            WORKER_CLOCK.with(|c| *c.borrow_mut() = clock);
        }
        run_engine_worker(rx, config, notify_tx);
    });

    tx
}

/// 받아쓴 글(음성 등 외부 입력원)을 넣을 칸이 지금 있는가 — 마지막으로 `FocusIn` 한 컨텍스트가
/// 아직 포커스 중이고, 네이티브 컨텍스트(`NoteFrontend` 를 보낸 것)이며, 외부 커밋이 막히지 않은
/// (비밀번호·PIN 아닌) 칸이면 참. `PrepareExternalCommit` 의 대상 고르기·포커스·비밀번호 판정을 따른다
/// (아무 포커스 컨텍스트나 보면 GNOME 확장 컨텍스트가 남아 비밀번호 칸에서도 참이 되고, `IBus` 호환
/// 컨텍스트는 커밋 경로가 없어 실제로는 넣지 못한다). 요청을 하나 처리할 때마다 다시 계산하고, 바뀔 때만 알린다.
/// 서비스의 [`crate::service`] 감시 태스크가 늦춰 내림을 붙여 `InputTargetChanged` 시그널로 낸다.
static INPUT_TARGET: OnceLock<tokio::sync::watch::Sender<bool>> = OnceLock::new();

fn input_target() -> &'static tokio::sync::watch::Sender<bool> {
    INPUT_TARGET.get_or_init(|| tokio::sync::watch::channel(false).0)
}

/// 데몬이 방금 설정 파일을 썼다. 워커가 2초 간격 확인을 기다리지 않고 다음 요청에서 바로 읽는다.
static CONFIG_SAVED: AtomicBool = AtomicBool::new(false);

pub(crate) fn note_config_saved() {
    CONFIG_SAVED.store(true, Ordering::Release);
}

/// [`INPUT_TARGET`] 구독.
#[must_use]
pub fn input_target_watch() -> tokio::sync::watch::Receiver<bool> {
    input_target().subscribe()
}

fn input_target_ready(
    last_focused: Option<u32>,
    focused_now: &HashSet<u32>,
    context_frontends: &HashMap<u32, String>,
    contexts: &HashMap<u32, InputEngine>,
) -> bool {
    last_focused.is_some_and(|id| {
        focused_now.contains(&id)
            && context_frontends.contains_key(&id)
            && contexts
                .get(&id)
                .is_some_and(|e| !external_commit_blocked(e.content_purpose()))
    })
}

/// 엔진 워커 — 요청을 하나씩 받아 처리한다(블로킹 스레드 하나가 소유).
///
/// 컨텍스트별 엔진(`contexts`)과 나머지 상태(`st`)를 나눠 둔다. 키 하나를 처리하는 동안 엔진 하나를
/// 빌린 채 설정·ATF 기록을 함께 고쳐야 하기 때문이다.
struct Worker {
    contexts: HashMap<u32, InputEngine>,
    st: WorkerState,
}

/// 한 번 읽어 둔 음성 입력 설정 — 바뀌면 떠 있는 음성 서비스를 내려 다음 토글 때 새 설정으로 뜨게 한다.
struct VoiceSettings {
    backend: unim::config::VoiceBackend,
    model: unim::config::VoiceModel,
    engine: unim::config::VoiceEngine,
}

/// 엔진 말고 워커가 들고 있는 상태.
struct WorkerState {
    config: Config,
    // 앱별 모드 저장: app_id -> InputCategory (PerApp 모드용)
    app_modes: HashMap<String, unim::config::InputCategory>,
    // 컨텍스트 -> 창 ID 매핑
    context_windows: HashMap<u32, String>,
    // 마지막 포커스된 컨텍스트 ID (글로벌 TypeFix용)
    last_focused_context_id: Option<u32>,
    // 지금 포커스를 가진 컨텍스트들 — FocusOut·Destroy 에서 뺀다(`last_focused_context_id` 와 달리).
    // 외부 입력원(음성) 커밋이 포커스가 빠진 직전 창으로 새지 않게 하는 게이트.
    // 집합인 이유: GNOME 에서는 확장의 컨텍스트와 앱 IM 모듈의 컨텍스트가 함께 포커스를 가질 수
    // 있고, 서비스의 `last_active` 는 `ReportCursorRect` 로도 바뀌어 단일 값과 어긋난다.
    focused_now: HashSet<u32>,
    // AutoTypeFix: 컨텍스트별 키스트로크 버퍼
    keystroke_buffers: HashMap<u32, KeystrokeBuffer>,
    // AutoTypeFix: Ctrl+Z 되돌리기 전용 상태
    undo_states: HashMap<u32, FixUndo>,
    /// 되돌린 뒤 아직 치고 있는 낱말과 그 컨텍스트
    learning: Option<(u32, LearningWord)>,
    // AutoTypeFix: 재트리거 감지용 최근 교정 기록 (컨텍스트별)
    recent_corrections: HashMap<u32, Vec<RecentCorrection>>,
    // ignore_key_repeat 폴백: unaware 프런트(GTK3/4·XIM·ibus_compat)용 per-context (keycode, 시각).
    // 설정 off 시 미갱신(오버헤드 0). AWARE 비트가 있으면 판정에 미사용.
    last_key_presses: HashMap<u32, (u32, Instant)>,
    // 음성 입력 단축키 반복 추정용 per-context (keycode, 시각) — 음성 핫키 눌림일 때만 갱신한다.
    last_voice_presses: HashMap<u32, (u32, Instant)>,
    // AutoTypeFix: 학습형 억제 단어 목록 (파일 기반, mtime 감지 reload)
    blacklist: Blacklist,
    // AutoTypeFix: 역방향 사용자 사전 (파일 기반, mtime 감지 reload)
    user_dict: UserDictionary,
    // 상용구: `snippets.toml` (mtime 감지 reload). 색인은 공유 슬롯에 올려 엔진이 가져간다.
    snippet_store: SnippetStore,
    // 설정 리로드 시 한국어 컨텍스트를 정말 다시 지어야 하는지 판정하는 지문.
    // (필드 목록·제외 근거는 `korean_context_fingerprint` 문서 주석)
    korean_fp: String,
    // 사용자 자판 폴더(`~/.config/unim/layouts/`) 변화는 config.json 과 **따로** 본다 —
    // 키맵 스튜디오에서 자판을 저장해도 config.json 은 그대로라 설정 리로드 게이트에
    // 걸리지 않기 때문이다. 폴더 지문은 read_dir+stat 이라 1초에 한 번만 확인한다.
    layouts_fp: Option<String>,
    layouts_checked: Instant,
    voice: VoiceSettings,
    // 조합 중이라 재구성을 미뤄둔 컨텍스트. 조합이 끝나는 즉시(다음 요청 진입 시)
    // 적용한다 — 자세한 근거는 리로드 블록 주석 참조.
    pending_korean_rebuild: HashSet<u32>,
    // 상황 알림: 게이트 + 알림 채널 (NOTIFY_SPEC §3.2). `notify.*` 설정은 `config` 를 그대로 따른다.
    notify: NotifyHub,
    // 대상③ 교체 검증(관측 전용, `replace_verify.rs`): 컨텍스트별 발행 직전 surrounding(메모리만)과
    // 프런트 이름. 평문은 로그에 남기지 않는다(HANJA_WORD_SPEC §2.8).
    replace_verify: ReplaceVerifier,
    context_frontends: HashMap<u32, String>,
}

/// 엔진 워커 메인 루프 (블로킹)
fn run_engine_worker(
    mut rx: mpsc::Receiver<EngineRequest>,
    config: Config,
    notify_tx: mpsc::Sender<NotifyOut>,
) {
    let mut worker = Worker::new(config, notify_tx);
    unim_log!("ENGINE_WORKER", "[Engine Worker] 시작됨");

    // 블로킹으로 요청 수신 (tokio 런타임 밖에서 실행)
    while let Some(request) = rx.blocking_recv() {
        worker.sweep_replace_verify();
        worker.reload_config_if_changed();
        worker.apply_pending_rebuilds();
        worker.reload_dictionaries();
        worker.handle(request);
        worker.publish_input_target();
    }

    unim_log!("ENGINE_WORKER", "[Engine Worker] 종료됨");
}

impl Worker {
    pub(super) fn new(config: Config, notify_tx: mpsc::Sender<NotifyOut>) -> Self {
        let mut contexts: HashMap<u32, InputEngine> = HashMap::new();
        // 음성 입력 서비스 유무 — 없으면 음성 단축키를 켜지 않는다(설정 리로드 때 다시 본다).
        crate::voice_client::refresh_available();
        let snippet_store = SnippetStore::load_from_default_path();
        publish_snippet_index(&snippet_store, &mut contexts);
        Self {
            contexts,
            st: WorkerState {
                app_modes: HashMap::new(),
                context_windows: HashMap::new(),
                last_focused_context_id: None,
                focused_now: HashSet::new(),
                keystroke_buffers: HashMap::new(),
                undo_states: HashMap::new(),
                learning: None,
                recent_corrections: HashMap::new(),
                last_key_presses: HashMap::new(),
                last_voice_presses: HashMap::new(),
                blacklist: Blacklist::load_from_default_path(),
                user_dict: UserDictionary::load_from_default_path(),
                snippet_store,
                korean_fp: korean_context_fingerprint(&config),
                layouts_fp: unim::keystroke::profile::user_dir_fingerprint(),
                layouts_checked: Instant::now(),
                voice: VoiceSettings {
                    backend: config.engine.voice.backend,
                    model: config.engine.voice.model.clone(),
                    engine: config.engine.voice.engine,
                },
                pending_korean_rebuild: HashSet::new(),
                notify: NotifyHub::new(notify_tx),
                replace_verify: ReplaceVerifier::new(),
                context_frontends: HashMap::new(),
                config,
            },
        }
    }

    /// 교체 검증: 3초 안에 다음 `SetSurroundingText` 가 오지 않은 대기를 timeout 으로 확정한다.
    /// (워커에는 타이머가 없어 다음 요청 진입 시 청산한다.)
    fn sweep_replace_verify(&mut self) {
        for line in self.st.replace_verify.sweep(Instant::now()) {
            unim_log!("ENGINE_WORKER", "{}", line);
        }
    }

    /// 외부 입력원이 글을 넣을 수 있는 칸이 있는지를 공유 슬롯에 알린다.
    fn publish_input_target(&self) {
        let ready = input_target_ready(
            self.st.last_focused_context_id,
            &self.st.focused_now,
            &self.st.context_frontends,
            &self.contexts,
        );
        input_target().send_if_modified(|v| std::mem::replace(v, ready) != ready);
    }

    /// 설정 파일·사용자 자판 폴더의 변경을 감지해 살아 있는 엔진에 반영한다(2초 throttling).
    fn reload_config_if_changed(&mut self) {
        // ===== 설정 파일 변경 감지·리로드 (2초 throttling) =====
        //
        // ⚠️ 이 블록은 **조합 중인 글자를 죽일 수 있는 자리**다. 리로드 자체는
        // 무해하지만 `rebuild_korean_context()` 가 `flush_preedit()` 로 조합을
        // 강제 확정하고 컨텍스트를 새로 만들기 때문이다. 실사용에서는
        // "설정 GUI/CLI 로 저장하는 순간 조합 중이던 글자가 끊긴다" 로 나타난다
        // (2026-09-03 실측: 하네스의 시나리오별 SetConfig 때문에
        //  `backspace-decompose` 의 preedit 이 '한' 대신 'ㅏㄴ' 으로 관측).
        //
        // 설계 판정 — 세 후보 중 (b)+(c) 를 택했다:
        //   (a) SetConfig 가 쓴 mtime 을 기록해 '자기 메아리' 리로드를 건너뛴다
        //       → **이 워커에는 쓸 수 없다.** `run_engine_worker` 는 자기 소유의
        //         `Config` 를 들고 있고(spawn 시 move), DBus service 의
        //         `Arc<RwLock<Config>>` 와 별개다. 워커가 SetConfig 결과를 아는
        //         유일한 통로가 이 파일 mtime 폴링이므로, 메아리를 막으면 설정이
        //         영영 반영되지 않는다. (service 쪽 자기 메아리 방지는
        //         `service.rs` 의 저장 직후 `last_modified` 동기화로 따로 처리.)
        //   (b) 한국어 컨텍스트에 실제로 영향을 주는 필드가 바뀐 경우에만 재구성
        //       → 지문(`korean_context_fingerprint`) 비교. ATF 토글·블랙리스트
        //         갱신·GUI 캐시 필드처럼 무관한 저장은 조합을 건드리지 않는다.
        //   (c) 그래도 바뀌었으면, **조합 중인 컨텍스트만** 재구성을 미룬다
        //       → `pending_korean_rebuild` 에 넣고 조합이 끝난 뒤 첫 요청에서 적용.
        //         미루는 동안 그 컨텍스트는 옛 자판으로 조합을 마저 끝내는데, 이는
        //         다른 IME 들과 같은 동작이자 사용자가 기대하는 결과다.
        //         ⚠️ 지연 범위는 음절 하나가 아니라 **현재 조합 런**(preedit 이 빌
        //         때까지 = 단어 모드면 단어 경계까지)이다. 자판 변경이 "다음 한 글자"
        //         가 아니라 "다음 조합"부터 보이는 것이 정상이다.
        //
        // 사용자가 config.json 을 직접 편집하는 외부 경로도 그대로 살아 있다 —
        // (b) 는 '값이 진짜 바뀌었나' 만 보고 '누가 썼나' 는 보지 않기 때문이다.
        let mut layouts_changed = false;
        if self.st.layouts_checked.elapsed() >= Duration::from_secs(1) {
            self.st.layouts_checked = Instant::now();
            let fp = unim::keystroke::profile::user_dir_fingerprint();
            if fp != self.st.layouts_fp {
                self.st.layouts_fp = fp;
                layouts_changed = true;
            }
        }
        let config_changed = if CONFIG_SAVED.swap(false, Ordering::AcqRel) {
            self.st.config.reload_forced()
        } else {
            self.st.config.reload_if_changed()
        };
        if !config_changed && !layouts_changed {
            return;
        }
        let new_fp = korean_context_fingerprint(&self.st.config);
        let korean_changed = new_fp != self.st.korean_fp;
        self.st.korean_fp = new_fp;
        crate::voice_client::refresh_available();
        self.st.quit_voice_if_settings_changed();
        unim_log!(
            "ENGINE_WORKER",
            "[Engine Worker] {} 변경 감지 - 리로드 완료 (한국어 컨텍스트 재구성 {})",
            if config_changed { "설정 파일" } else { "사용자 자판 폴더" },
            if korean_changed { "필요" } else { "불필요" }
        );
        for (id, engine) in &mut self.contexts {
            // --- 비파괴 재적용: 조합 중이어도 항상 즉시 반영 ---
            // ATF 토글 핫키 재적용: GUI/CLI 로 키를 편집한 뒤 재로그인 없이 살아있는
            // 컨텍스트에 즉시 반영한다.
            // (로그 중복 억제는 엔진 파서 쪽 `log_state_changed` 게이트가 담당 — word_gate 와 같은 결.)
            engine.set_atf_hotkeys(&self.st.config);
            // 음성 입력 토글 단축키도 같은 방식으로 즉시 재적용한다(서비스가 있을 때만).
            apply_service_hotkeys(engine, &self.st.config);
            // 한/영 전환키·한자키 재적용: 종전엔 toggle_keys/hanja_keys 가 이 리로드
            // 루프에서 재파싱되지 않아, GUI/CLI 로 전환·한자 키를 편집해도 재로그인
            // 전까지 옛 키가 살아있는 live-reload 갭이 있었다(F4). set_switch_keys 로
            // ATF 핫키와 동일하게 즉시 재적용해 갭을 해소한다.
            engine.set_switch_keys(&self.st.config);
            // 한자 출력 형식 재적용(비파괴 — 캐시 필드만 바꾼다, 조합 유지).
            engine.set_hanja_output_format(&self.st.config);
            // 상용구 트리거·되돌리기/등록 키·켜기·제외 앱 재적용(비파괴).
            let wid = self.st.context_windows.get(id).map_or("", String::as_str);
            apply_snippet_host(engine, &self.st.config, wid);

            if !korean_changed {
                continue;
            }

            // --- 파괴적 재구성: 조합 중이면 미룬다 ---
            //
            // `rebuild_korean_context` 는 layout 동일·active_rule_sets 만 변경된
            // 경우에도 v1 builder 경로로 한국어 컨텍스트를 다시 만든다(옛 코드가
            // `set_korean_layout` 만 불러 layout 동일이면 no-op 이던 회귀의 수정).
            if is_mid_composition(engine) {
                self.st.pending_korean_rebuild.insert(*id);
                unim_log!(
                    "ENGINE_WORKER",
                    "[Engine Worker] ctx={} 조합 중 — 한국어 컨텍스트 재구성을 조합 종료까지 지연",
                    id
                );
                continue;
            }
            apply_korean_rebuild(engine, &self.st.config, *id, &self.st.context_windows, "reload");
        }
    }

    /// 조합이 끝난 컨텍스트에 미뤄둔 재구성을 적용한다.
    ///
    /// 이 자리는 **요청을 처리하기 전**이다. 그래서 조합을 끝낸 다음 키는
    /// 이미 새 자판으로 처리된다(한 키 지연이 생기지 않는다). 반대로 아직
    /// 조합 중이면 그 키는 옛 자판으로 처리돼 **조합 런이 온전히 끝난다**
    /// (음절 하나가 아니라 preedit 이 빌 때까지 — `is_mid_composition` 주석 참조).
    fn apply_pending_rebuilds(&mut self) {
        if self.st.pending_korean_rebuild.is_empty() {
            return;
        }
        let contexts = &mut self.contexts;
        let cfg = &self.st.config;
        let wins = &self.st.context_windows;
        self.st.pending_korean_rebuild.retain(|id| match contexts.get_mut(id) {
            // 컨텍스트가 사라졌으면 폐기 (DestroyContext)
            None => false,
            Some(engine) => {
                if is_mid_composition(engine) {
                    true // 아직 조합 중 — 계속 보류
                } else {
                    apply_korean_rebuild(engine, cfg, *id, wins, "reload-deferred");
                    false
                }
            }
        });
    }

    /// 다른 프로세스가 고친 사전 파일(억제 단어·사용자 사전·상용구)을 다시 읽는다.
    fn reload_dictionaries(&mut self) {
        // 학습형 억제 단어 목록: GUI가 파일을 직접 수정할 수 있으므로
        // 매 요청마다 mtime 기반 reload(2초 throttling) + 만료 tentative 전환.
        if self.st.blacklist.reload_if_changed() {
            unim_log!(
                "ENGINE_WORKER",
                "[Engine Worker] typefix-blacklist 파일 변경 감지 - 리로드 완료"
            );
        }
        self.st.blacklist.expire_tentatives(self.st.config.engine.auto_typefix.tentative_expiry_hours);

        // 역방향 사용자 사전: CLI/GUI가 파일 수정 시 반영.
        if self.st.user_dict.reload_if_changed() {
            unim_log!(
                "ENGINE_WORKER",
                "[Engine Worker] typefix-userdict 파일 변경 감지 - 리로드 완료"
            );
        }

        // 상용구: 등록 창·CLI 가 파일을 고치면 살아 있는 모든 엔진에 새 색인을 밀어 넣는다.
        // 약어·내용은 로그에 남기지 않고 개수만 남긴다.
        if self.st.snippet_store.reload_if_changed() {
            publish_snippet_index(&self.st.snippet_store, &mut self.contexts);
            unim_log!(
                "ENGINE_WORKER",
                "[Engine Worker] snippets 파일 변경 감지 - 리로드 완료 ({}개)",
                self.st.snippet_store.len()
            );
        }
    }

    /// 요청 하나를 갈래에 맞는 메서드로 넘긴다.
    fn handle(&mut self, request: EngineRequest) {
        match request {
            EngineRequest::ProcessKey { context_id, keyval: _, keycode, state, response } => {
                self.process_key(context_id, keycode, state, response);
            }
            EngineRequest::FocusIn { context_id, window_id, response } => {
                self.focus_in(context_id, &window_id, response);
            }
            EngineRequest::PrepareExternalCommit { context_id, response } => {
                self.prepare_external_commit(context_id, response);
            }
            EngineRequest::SetGlobalMode { is_korean } => self.set_global_mode(is_korean),
            EngineRequest::CreateContext { .. }
            | EngineRequest::DestroyContext { .. } => self.on_context_life(request),
            EngineRequest::FocusOut { .. }
            | EngineRequest::Reset { .. } => self.on_reset(request),
            EngineRequest::GetHanjaCandidates { .. }
            | EngineRequest::SelectHanja { .. } => self.on_hanja_select(request),
            EngineRequest::CancelHanja { .. }
            | EngineRequest::GetHanjaBookmarkStates { .. }
            | EngineRequest::ToggleHanjaBookmark { .. } => self.on_hanja_popup(request),
            EngineRequest::PopupChangePage { .. }
            | EngineRequest::TogglePopupExpand { .. }
            | EngineRequest::CancelEmojiPopup { .. }
            | EngineRequest::SetEmojiCategory { .. } => self.on_popup(request),
            EngineRequest::GetSpecialCharCandidates { .. }
            | EngineRequest::SelectSpecialChar { .. }
            | EngineRequest::CancelSpecialChar { .. } => self.on_special_char(request),
            EngineRequest::ReportCursorRect { .. }
            | EngineRequest::SetContentType { .. }
            | EngineRequest::SetContentTypeWithReply { .. }
            | EngineRequest::NoteFrontend { .. }
            | EngineRequest::SetIbusSurroundingCap { .. }
            | EngineRequest::SetClientCapabilities { .. } => self.on_client_info(request),
            EngineRequest::SurroundingHint { .. }
            | EngineRequest::SetSurroundingText { .. }
            | EngineRequest::SetSurroundingTextDeferred { .. }
            | EngineRequest::DeferDue { .. } => self.on_surrounding(request),
            EngineRequest::GlobalTypeFix { .. }
            | EngineRequest::SmartBackspace { .. }
            | EngineRequest::ChordIdleFlush { .. } => self.on_text_edit(request),
            EngineRequest::UserDictAdd { .. }
            | EngineRequest::UserDictRemove { .. }
            | EngineRequest::UserDictList { .. }
            | EngineRequest::UserDictUpdate { .. }
            | EngineRequest::RegisterUserDictFromSelection { .. } => self.on_user_dict(request),
        }
    }
}
