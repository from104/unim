//! `AutoTypeFix` 오케스트레이션 (TSF 로컬 포팅)
//!
//! `engine_worker/typefix.rs` 의 per-context 오케스트레이션을 TSF 단일 인스턴스로 포팅.
//! Linux daemon 과 달리 컨텍스트가 하나이므로 `HashMap` 없이 단일 구조체로 관리.

use std::time::{Duration, Instant};

use unim::auto_typefix::{self, AutoTypeFixResult, BackspaceStep, FixUndo, KeystrokeBuffer, LearningWord, UndoneWord};
use unim::config::{AutoTypeFixConfig, Config, InputCategory};
use unim::input_engine::InputEngine;
use unim::keycode::{KeyCode, ModifierState};
use unim::notify::NotifyEvent;
use unim::typefix_blacklist::{Blacklist, Direction};
use unim::typefix_userdict::UserDictionary;
use unim::unim_log;

use crate::caret_guard::KeyStamp;

// ── 내부 상태 구조체 ──────────────────────────────────────────────────────────

/// 최근 `AutoTypeFix` 교정 기록 (재트리거 blacklist 학습용).
/// `engine_worker.rs` 의 `RecentCorrection` 과 동일 구조.
struct RecentCorrection {
    ascii: String,
    direction: Direction,
    korean_layout: unim::config::KoreanLayout,
    english_layout: unim::config::EnglishLayout,
    corrected_at: Instant,
    erasure_observed: bool,
    mode_switch_observed: bool,
}

// ── AutoTypeFix 적용 결과 (호출자에게 반환) ────────────────────────────────────

/// `KeyDown::handle` 이 `AutoTypeFix` 트리거를 감지했을 때 반환하는 적용 명령.
/// composition.rs 의 `replace_surrounding` 에 전달된다.
#[derive(Debug)]
pub struct AutoFixApply {
    /// 커서 앞에서 삭제할 글자 수
    pub delete_chars: u32,
    /// 삭제 후 삽입할 텍스트
    pub commit_text: String,
    /// 순방향(영→한) replay preedit. 역방향이면 빈 문자열.
    pub replay_preedit: String,
    /// 역방향(한→영): `replace_surrounding` 전에 활성 composition 을 먼저 종료해야 함.
    /// 역방향은 항상 조합 중 발동하므로, 조합 음절을 `end_composition` 으로 제거한 뒤
    /// 확정된 committed 글자만 `delete_chars` 로 지운다. (순방향/undo 는 false.)
    pub end_composition: bool,
    /// 코어 `AutoTypeFixResult::replace_composition` 전파 — `true` 면 라이브 조합(word
    /// 모드)을 조합 `SetText` 로 치환하는 경로(`key_handler`)를 택한다. `false` 면 기존
    /// `replace_surrounding` 삭제 경로(음절/비협조앱) — 바이트 동일 무회귀 경로.
    pub replace_composition: bool,
}

// ── AutoTypeFixState 공개 구조체 ───────────────────────────────────────────────

/// TSF STA 스레드 전용 `AutoTypeFix` 상태.
/// `UnimTextService` 가 Mutex<AutoTypeFixState> 로 보유한다.
pub struct AutoTypeFixState {
    buf: KeystrokeBuffer,
    undo: Option<FixUndo>,
    /// 되돌린 뒤 아직 치고 있는 낱말
    learning: Option<LearningWord>,
    /// 지난 글쇠를 처리하고 남은 조합 글. 다음 글쇠 때 다르면 그사이 앱이나 타이머가 조합을 끝냈다.
    undo_live: String,
    /// 되돌리기를 위해 마지막으로 센 Backspace. 앱에 따라 한 글쇠가 여러 번 온다.
    counted_backspace: Option<KeyStamp>,
    recent_corrections: Vec<RecentCorrection>,
    blacklist: Blacklist,
    user_dict: UserDictionary,
    /// 이번 키 처리에서 생긴 상황 알림 이벤트(`NOTIFY_SPEC` §2.1; ATF 교정·억제·학습과 한/영 전환 차단의
    /// 출력함) — 호출자(`text_service`)가 키마다
    /// [`Self::take_notify_events`] 로 비우고 `TsfNotify` 게이트에 넘긴다. 입력 텍스트가 실릴 수
    /// 있어 로그 금지, 비밀번호 진입 시 [`Self::clear_sensitive`] 가 비운다.
    notify_events: Vec<NotifyEvent>,
    /// 알림 이벤트의 `context_id`(= 포커스 문서 id) — 호출자가 키 처리 전에 갱신한다.
    notify_ctx: u32,
    /// 배운 낱말을 임시로 두는 시간(알림 문구용)
    expiry_hours: u16,
}

impl AutoTypeFixState {
    pub fn new() -> Self {
        Self {
            buf: KeystrokeBuffer::new(),
            undo: None,
            learning: None,
            undo_live: String::new(),
            counted_backspace: None,
            recent_corrections: Vec::new(),
            blacklist: Blacklist::load_from_default_path(),
            user_dict: UserDictionary::load_from_default_path(),
            notify_events: Vec::new(),
            notify_ctx: 0,
            expiry_hours: AutoTypeFixConfig::default().tentative_expiry_hours,
        }
    }

    /// 알림 이벤트에 붙일 컨텍스트(문서) id 설정 — `process_after_key` 호출 전에.
    pub fn set_notify_context(&mut self, context_id: u32) {
        self.notify_ctx = context_id;
    }

    /// 비밀번호 칸이라 한/영 전환이 거부됐음을 알림 이벤트로 남긴다(`last_toggle_blocked`).
    pub fn note_toggle_blocked(&mut self) {
        self.notify_events
            .push(NotifyEvent::mode_toggle_suppressed(self.notify_ctx));
    }

    /// 쌓인 알림 이벤트를 모두 꺼낸다(생성 순서).
    pub fn take_notify_events(&mut self) -> Vec<NotifyEvent> {
        std::mem::take(&mut self.notify_events)
    }

    /// 문서에 적용되지 못한 마지막 교정의 흔적(undo·최근 교정)을 버린다 — 남겨 두면 직후
    /// Ctrl+Z 가 적용된 적 없는 교정을 "되돌리며" 실제 글자를 지운다.
    pub fn discard_last_correction(&mut self) {
        self.undo = None;
        self.recent_corrections.pop();
        self.notify_events.clear();
        self.buf.note_fix_dropped();
    }

    /// 이 글쇠로 되돌린다면 문서에서 지울 글. 되돌릴 차례가 아니면 `None`. `live` 는 문서에 떠 있는 조합 글이다.
    pub fn undo_target(&self, key: UndoKey, live: &str) -> Option<String> {
        let undo = self.undo.as_ref().filter(|_| self.undo_live == live)?;
        let ready = match key {
            UndoKey::CtrlZ => undo.is_untouched(live),
            UndoKey::Backspace { stamp } => {
                self.counted_backspace != Some(stamp) && !stamp.repeated && undo.backspace_undoes(live)
            }
        };
        ready.then(|| format!("{}{live}", undo.on_page()))
    }

    /// Backspace 를 센다. 되돌릴 차례면 `true`. 같은 글쇠가 또 오면 세지 않는다.
    pub fn count_backspace(&mut self, stamp: KeyStamp, live: &str) -> bool {
        if self.counted_backspace == Some(stamp) {
            return false;
        }
        self.counted_backspace = Some(stamp);
        let backspace = (KeyCode::Backspace, ModifierState::default());
        if self.learning.as_mut().is_some_and(|w| !w.note_key(backspace.0, backspace.1)) {
            self.finish_learning();
        }
        if self.undo_live != live {
            self.undo = None;
        }
        match self.undo.as_mut().map(|u| u.press_backspace(live, stamp.repeated)) {
            Some(BackspaceStep::Undo) => true,
            Some(BackspaceStep::Erase) | None => false,
            Some(BackspaceStep::Stop) => {
                self.undo = None;
                false
            }
        }
    }

    /// 글쇠 처리를 마칠 때마다 문서에 떠 있는 조합 글을 적어 둔다.
    pub fn remember_live(&mut self, live: &str) {
        if self.undo.is_some() && self.undo_live != live {
            self.undo_live = live.to_string();
        }
    }

    /// 교정이 조합으로 남기려던 글이 바로 확정됐다.
    pub fn note_committed(&mut self, text: &str) {
        if !self.undo.as_mut().is_some_and(|u| u.note_text(text)) {
            self.undo = None;
        }
    }

    /// 되돌리기가 문서에 들어갔다. 엔진을 교정 전 상태로 돌리고, 되돌린 낱말을 「자동 교정 안 되는 단어」로 배운다.
    pub fn finish_undo(&mut self, engine: &mut InputEngine, atf_config: &AutoTypeFixConfig, restored: &str) {
        let Some(undo) = self.undo.take() else { return };
        // 빈칸까지 되살렸으면 다음은 새 낱말이다. 아니면 이어 치는 글을 친 그대로 둔다.
        let ended = restored.ends_with(' ');
        if ended {
            self.buf.forget();
        } else {
            self.buf.leave_as_typed();
            engine.note_text_committed();
        }
        engine.set_input_category(undo.mode_before);
        if atf_config.suppress.rollback {
            let UndoneWord { ascii, direction, .. } = &undo.word;
            self.recent_corrections.retain(|r| r.direction != *direction || r.ascii != *ascii);
            self.start_learning(undo.word, ended);
        }
    }

    /// 낱말을 아직 치고 있으면(`ended` 가 아니면) 끝난 뒤에 배운다.
    fn start_learning(&mut self, word: UndoneWord, ended: bool) {
        self.finish_learning();
        self.learning = Some(LearningWord::new(word));
        if ended {
            self.finish_learning();
        }
    }

    /// 배우던 낱말에 이 글쇠를 보탠다. 낱말이 끝났으면 배운다. Backspace 는 [`Self::count_backspace`] 가 센다.
    pub fn continue_learning(&mut self, keycode: KeyCode, modifier: ModifierState) {
        if !is_plain_backspace(keycode, modifier)
            && self.learning.as_mut().is_some_and(|w| !w.note_key(keycode, modifier))
        {
            self.finish_learning();
        }
    }

    fn finish_learning(&mut self) {
        let Some(word) = self.learning.take().and_then(LearningWord::finish) else { return };
        self.blacklist
            .add_or_hit_tentative(&word.ascii, word.direction, &word.korean_layout, &word.english_layout);
        if let Err(e) = self.blacklist.save_to_default_path() {
            unim_log!("TSF_ATF", "[TSF AutoTypeFix] blacklist 저장 실패: {}", e);
        }
        self.notify_events.push(NotifyEvent::blacklist_learned(
            self.notify_ctx,
            &word.ascii,
            self.expiry_hours,
        ));
    }

    /// 되돌리기 상태만 버린다 — 앱이 직접 처리한 키(캐럿 이동·붙여넣기 등) 뒤에는 커서 앞 글이
    /// 교정문이라고 볼 수 없다.
    pub fn discard_undo(&mut self) {
        self.undo = None;
    }

    /// 앱이 직접 처리한 키(Esc·Backspace·Enter·화살표·단축키 등) 뒤에 부른다. 커서 앞 글이 바뀌었을 수
    /// 있어 되돌리기와 함께 키 버퍼도 비운다 — 남겨 두면 지워진 글의 키까지 세어 다음 교정이 엉뚱한
    /// 글자를 넣고 더 지운다(`wn` Esc `wnth` → `주주소`).
    pub fn forget_after_passthrough(&mut self) {
        self.discard_undo();
        self.buf.forget();
    }

    /// 앱이 직접 처리한 키가 무엇인지 알 때의 [`Self::forget_after_passthrough`]. `OnTestKeyDown` 과 `OnKeyDown` 이
    /// 한 키에 여러 번 올 수 있으므로 키 버퍼는 Backspace 도 글쇠 수를 세지 않는다.
    pub fn note_passthrough(&mut self, keycode: KeyCode, modifier: ModifierState, stamp: KeyStamp) {
        // 앱에 넘긴 글쇠는 낱말의 글자가 아니다.
        if !is_plain_backspace(keycode, modifier) {
            self.finish_learning();
        }
        // 되돌릴 차례인데 앱에 넘긴 Backspace 는 교정된 글을 지운다.
        if !is_plain_backspace(keycode, modifier) || self.count_backspace(stamp, "") {
            self.discard_undo();
        }
        if keycode == KeyCode::Backspace {
            self.buf.note_app_deletion();
        } else {
            self.buf.forget();
        }
    }

    /// config reload 시 `blacklist/user_dict` 재로드 (mtime 기반).
    pub fn reload_external_data(&mut self, atf_config: &unim::config::AutoTypeFixConfig) {
        self.expiry_hours = atf_config.tentative_expiry_hours;
        self.blacklist.reload_if_changed();
        self.blacklist
            .expire_tentatives(atf_config.tentative_expiry_hours);
        self.user_dict.reload_if_changed();
    }

    /// 키스트로크 버퍼만 비운다 — 패스쓰루 키(Ctrl+A·화살표 등)로 단어 문맥이 끊겼을 때.
    /// undo·최근 교정은 남긴다(교정 직후 Ctrl+Z 가 이 경로를 타도 되돌릴 수 있게).
    pub fn clear_keystrokes(&mut self) {
        self.buf.interrupt_word();
    }

    /// 포커스 이동 시 상태 초기화 (`engine_worker` `handle_focus_in` 대응).
    pub fn reset_on_focus(&mut self) {
        self.finish_learning();
        self.buf.forget();
        self.undo = None;
        self.recent_corrections.clear();
        self.notify_events.clear();
    }

    /// 비밀번호/PIN 필드 진입 시 민감 잔류 제거.
    ///
    /// 키스트로크 버퍼·undo 원문·최근 교정 이력을 모두 비운다(비번 직전 타이핑까지
    /// 제거). `reset_on_focus` 와 동일한 3필드 클리어지만, 호출 의도(비번 게이트)를
    /// 명시하는 별도 진입점이다 — `OnSetFocus` 의 스퓨리어스-포커스 보존 최적화
    /// (`atf_reset_should_skip`)를 우회해 **무조건** 클리어할 때 쓴다(fail-closed).
    /// `blacklist/user_dict`(디스크 학습본)는 건드리지 않는다 — ATF 관찰 게이트가 비번
    /// 중 학습 자체를 차단하므로 잔류 원천이 없다.
    pub fn clear_sensitive(&mut self) {
        self.learning = None;
        self.buf.forget();
        self.undo = None;
        self.recent_corrections.clear();
        // 보류 알림 이벤트에도 직전 입력 단어가 실려 있을 수 있다.
        self.notify_events.clear();
    }

    /// Excel 셀 첫타 ATF 유실 게이트용 — 현재 키스트로크 버퍼 길이.
    ///
    /// 스퓨리어스 `OnSetFocus` 가 ATF 버퍼를 비우면 forward.rs 의 `len() < 2` 게이트가
    /// 미충족돼 첫 타 순방향 교정이 유실된다(가설). `OnSetFocus` 의 3중 게이트가 "보존할
    /// 버퍼가 있는지(`buf_len() > 0`)"를 판정하는 데 쓴다. 읽기 전용(부작용 없음).
    pub fn buf_len(&self) -> usize {
        self.buf.len()
    }

    /// Phase 4(S1): 보유 영문 Backspace 시 키스트로크 버퍼를 1개 동기 축소한다.
    ///
    /// TSF 보유 영문(`english_hold`)에서 Backspace 가 들어오면 보유 문자열은 1자 줄지만
    /// ATF 버퍼는 그대로라, 이후 순방향 교정의 `delete_chars`(버퍼 길이 기반)가 보유 영문
    /// 길이와 어긋나 mismatch degrade 로 떨어진다. 버퍼도 함께 -1 해(둘 다 키당 1자)
    /// `english_hold.len() == buf.len()` 불변식을 유지해 정상 교정 매칭을 지킨다.
    pub fn pop_keystroke(&mut self) -> bool {
        self.buf.pop_last()
    }
}

// ── rollback 관찰 헬퍼 ────────────────────────────────────────────────────────

fn rollback_threshold_met(r: &RecentCorrection) -> bool {
    match r.direction {
        Direction::Forward => r.erasure_observed && r.mode_switch_observed,
        Direction::Reverse => r.erasure_observed || r.mode_switch_observed,
    }
}

fn find_retrigger_layouts(
    recent: &[RecentCorrection],
    ascii: &str,
    direction: Direction,
) -> Option<(unim::config::KoreanLayout, unim::config::EnglishLayout)> {
    recent
        .iter()
        .find(|r| r.direction == direction && r.ascii == ascii && rollback_threshold_met(r))
        .map(|r| (r.korean_layout.clone(), r.english_layout.clone()))
}

fn observe_rollback_event(recent: &mut [RecentCorrection], erasure: bool, switch: bool) {
    for r in recent.iter_mut() {
        if erasure {
            r.erasure_observed = true;
        }
        if switch {
            r.mode_switch_observed = true;
        }
    }
}

// ── 공개 함수 ─────────────────────────────────────────────────────────────────

/// 되돌리기 키(Ctrl+Z, 다른 수정자 없음)인가.
pub fn is_undo_key(keycode: KeyCode, modifier: ModifierState) -> bool {
    keycode == KeyCode::Z
        && modifier.control
        && !modifier.shift
        && !modifier.alt
        && !modifier.super_key
}

/// 교정을 되돌리는 글쇠.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum UndoKey {
    CtrlZ,
    Backspace { stamp: KeyStamp },
}

impl UndoKey {
    pub fn of(keycode: KeyCode, modifier: ModifierState, stamp: KeyStamp) -> Option<Self> {
        if is_undo_key(keycode, modifier) {
            Some(Self::CtrlZ)
        } else {
            is_plain_backspace(keycode, modifier).then_some(Self::Backspace { stamp })
        }
    }
}

fn is_plain_backspace(keycode: KeyCode, modifier: ModifierState) -> bool {
    keycode == KeyCode::Backspace
        && !modifier.control
        && !modifier.shift
        && !modifier.alt
        && !modifier.super_key
}

/// 되돌려 넣을 글. 문서에 넣은 뒤 [`AutoTypeFixState::finish_undo`] 를 부른다.
pub fn restored_text(state: &AutoTypeFixState, key: UndoKey) -> Option<String> {
    state.undo.as_ref().map(|u| u.restored(key != UndoKey::CtrlZ))
}

/// Backspace 관찰: `recent_corrections` 에 erasure 플래그 세팅.
pub fn observe_backspace(state: &mut AutoTypeFixState, atf_config: &unim::config::AutoTypeFixConfig) {
    if atf_config.suppress.rollback {
        observe_rollback_event(&mut state.recent_corrections, true, false);
    }
}

/// 모드 전환 관찰: `recent_corrections` 에 switch 플래그 세팅.
/// `AutoTypeFix` 자체 모드 전환에는 호출하지 말 것 (사용자 수동 전환만).
pub fn observe_mode_switch(
    state: &mut AutoTypeFixState,
    atf_config: &unim::config::AutoTypeFixConfig,
) {
    if atf_config.suppress.rollback {
        observe_rollback_event(&mut state.recent_corrections, false, true);
    }
    // 모드 전환 시 키스트로크 버퍼 초기화 (engine_worker:613)
    state.buf.note_mode_switch();
}

/// `press_key` 이후 `AutoTypeFix` 오케스트레이션 (engine_worker:668-940 포팅).
///
/// - `keycode`/`modifier`: 방금 누른 키
/// - `prev_mode`: `press_key` 호출 전 모드
/// - `was_composing`: `press_key` 호출 전 조합 상태 (조합 중 발동 금지 게이트)
/// - `commit_str`: `press_key` 결과의 commit (None = 변경 없음)
/// - `preedit_str`: `press_key` 결과의 preedit (None = 변경 없음)
///
/// Some(apply) 이면 호출자가 `composition_mgr.replace_surrounding` 을 호출해야 함.
#[allow(clippy::too_many_arguments)]
pub fn process_after_key(
    state: &mut AutoTypeFixState,
    engine: &mut InputEngine,
    config: &Config,
    keycode: KeyCode,
    modifier: ModifierState,
    prev_mode: InputCategory,
    _was_composing: bool,
    commit_str: Option<&str>,
    preedit_str: Option<&str>,
    // 상용구가 오타 교정보다 우선이다 — 커서 앞 낱말이 등록된 약어의 앞부분이면 true.
    // 버퍼 기록은 그대로 하고(문서와 어긋나면 이후 교정의 삭제 글자 수가 틀어진다) 교정
    // 판정만 건너뛴다.
    suppress_fix: bool,
) -> Option<AutoFixApply> {
    let atf_config = &config.engine.auto_typefix;

    // [주의] 과거엔 여기서 `if was_composing { buf.clear(); return None; }` 로 조합 중
    // 발동을 막았으나, 이는 역방향(한→영)을 원천 봉쇄하는 버그였다: 한글은 둘째 키부터
    // 항상 조합 중(was_composing=true)이라 버퍼가 1글자도 못 쌓여 check_reverse 에 도달
    // 못 했다. 실제로 차단해야 하는 것은 popup 활성(key_handler 에서 !popup_active 로 가드)과
    // 모드 변경(아래 prev_mode != current_mode)이며, Linux engine_worker 에도 was_composing
    // 게이트는 없다. 순방향(영문 모드=비조합)은 이 게이트와 무관했다.

    // 만료된 undo 상태 정리
    if state.undo.as_ref().is_some_and(FixUndo::is_idle) {
        state.undo = None;
    }

    // 만료된 recent_corrections 정리
    let obs_window = Duration::from_secs(u64::from(atf_config.observation_timeout_secs));
    state
        .recent_corrections
        .retain(|r| r.corrected_at.elapsed() <= obs_window);

    // atf_config.enabled 게이트
    if !atf_config.enabled {
        state.buf.clear();
        return None;
    }

    let current_mode = engine.input_category();
    // 모드가 이미 바뀌었으면(press_key 내부 전환) 버퍼 초기화 후 종료
    if prev_mode != current_mode {
        state.buf.clear();
        state.note_committed(commit_str.unwrap_or_default());
        return None;
    }

    // 교정 뒤로 문서에 들어간 글을 센다. 센 글이 문서와 어긋날 수 있는 키면 되돌리기를 버린다. 새 교정이 나면
    // 아래에서 새 기록으로 바뀐다.
    let commit = commit_str.unwrap_or_default();
    if keycode == KeyCode::Backspace {
        state.note_committed(commit);
    } else if !keycode.is_character_key()
        || modifier.control
        || modifier.alt
        || modifier.super_key
        || !state.undo.as_mut().is_some_and(|u| u.note_key(commit))
    {
        state.undo = None;
    }

    // buf.push: 비알파벳 키면 false
    let pushed = auto_typefix::takes_key(config, modifier) && state.buf.push(keycode, modifier);
    // 단어 경계(Space) — 버퍼에 들어가지 않아 글자 키 판정이 못 본 마지막 기회라 영어 단어 앞부분
    // 대기 없이 한 번 더 판정한다(thro=소개·antl=무시·rheo=고대). 교정이 없으면 버퍼를 비운다.
    let at_boundary = !pushed
        && auto_typefix::is_boundary_key(config, keycode, modifier, current_mode, commit_str);
    if pushed || at_boundary {
        // commit/preedit 추적 (역방향용) — 경계 키(공백)는 추적 대상이 아니다.
        if pushed {
            if let Some(c) = commit_str {
                state.buf.update_on_commit(c);
            }
            if let Some(p) = preedit_str {
                state.buf.update_on_preedit(p);
            }
        }

        // 라이브 조합(word 모드) 반영 — 코어 check_forward/check_reverse 가 이 값으로
        // replace_composition(조합 SetText 치환) 여부를 판정한다. 여기(check 직전)는 아직
        // 아래 교정 후 engine.reset()/set_word_mode 이전이라 현재 포커스의 word 모드가 그대로다.
        state.buf.word_mode = engine.is_word_mode();

        // 상용구 우선: 교정 판정을 건너뛴다. 교정이 없는 키와 같은 정리(경계 키는 버퍼 비움).
        if suppress_fix {
            if at_boundary {
                state.buf.end_word();
            }
            return None;
        }

        // 방향별 check — 3분 판정(교정/억제/미해당). 억제 사유는 상황 알림 대상이다.
        let direction = match current_mode {
            InputCategory::English => Direction::Forward,
            InputCategory::Korean => Direction::Reverse,
        };
        let outcome = auto_typefix::check(
            &mut state.buf,
            config,
            current_mode,
            at_boundary,
            &state.blacklist,
            &state.user_dict,
        );
        // 학습 규칙(블랙리스트)이 막은 경우 → atf_suppressed. 단어는 show_text=true 일 때만 문구에
        // 쓰이고(코어 render), 비밀번호 칸은 ATF 자체가 꺼져 여기 도달하지 않는다(게이트가 이중 방어).
        if outcome.suppressed().is_some() {
            state.notify_events.push(NotifyEvent::atf_suppressed(
                state.notify_ctx,
                &state.buf.to_ascii_string(&config.engine.english.layout),
            ));
        }
        let fix_opt = outcome.into_fix();

        if matches!(direction, Direction::Reverse) {
            log_reverse_check(&state.buf, config, fix_opt.is_some());
        }

        // 재트리거 감지 + blacklist tentative 등록 (engine_worker:727-777)
        let fix_opt = if let Some(fix) = fix_opt {
            suppress_retrigger(state, atf_config, fix, direction)
        } else {
            // 경계 키는 단어를 끝낸 것이므로 버퍼도 비운다(비알파벳 키와 동일).
            if at_boundary {
                state.buf.clear();
            }
            None
        };

        if let Some((fix, suppression_key)) = fix_opt {
            Some(apply_fix(state, engine, config, fix, suppression_key, direction, commit_str))
        } else {
            None
        }
    } else {
        // 비알파벳 키 → 버퍼를 문서에 맞춘다 (engine_worker 와 같은 함수)
        auto_typefix::note_other_key(
            &mut state.buf,
            config,
            keycode,
            modifier,
            current_mode,
            engine.preedit_str(),
        );
        None
    }
}

/// 정해진 교정을 되돌리기 기록에 남기고 엔진과 버퍼를 맞춘 뒤, 문서에 할 일을 돌려준다.
fn apply_fix(
    state: &mut AutoTypeFixState,
    engine: &mut InputEngine,
    config: &Config,
    fix: AutoTypeFixResult,
    suppression_key: String,
    direction: Direction,
    commit_str: Option<&str>,
) -> AutoFixApply {
    let fix_has_replay = !fix.replay_keys.is_empty();

    // Phase 4(순방향 word 모드): 전체 단어를 word 라이브 조합으로 재구성하려면 전체
    // 키스트로크가 필요하다(fix.replay_keys 는 마지막 음절만 담음). 아래 buf.clear()
    // 전에 전체 시퀀스를 포착한다. 비-word/역방향에서는 사용하지 않으므로 무해.
    let all_keys: Vec<(KeyCode, ModifierState)> = state
        .buf
        .entries_vec()
        .iter()
        .map(|e| (e.keycode, e.modifier))
        .collect();

    // 경계 교정은 이 키의 확정문(공백, 한글 상태면 조합하던 글자까지)이 이미 문서에 들어간 뒤라,
    // 지우는 글자 수에 함께 센다. 되돌리기 문자열에는 공백만 붙인다.
    let boundary_commit = if fix.at_boundary {
        commit_str.unwrap_or("")
    } else {
        ""
    };

    let mode_before = engine.input_category();
    let word = UndoneWord {
        ascii: suppression_key.clone(),
        direction,
        korean_layout: config.engine.korean.layout.clone(),
        english_layout: config.engine.english.layout.clone(),
    };
    let ended = fix.at_boundary;
    let typed = record_fix(state, engine, config, &fix, suppression_key, direction);

    // 버퍼 초기화
    state.buf.clear();

    let was_word = engine.is_word_mode();
    reset_engine_after_fix(engine);
    let apply = if fix.at_boundary {
        boundary_apply(&fix, boundary_commit)
    } else if fix_has_replay {
        replay_forward_fix(engine, config, &fix, was_word, &all_keys)
    } else {
        finish_reverse_fix(engine, fix)
    };
    // 화면에 실제로 만든 글을 적는다. 재생이 시뮬레이터와 다르게 조합할 수 있다(순아래 모음 끌어오기 등).
    state.undo =
        Some(FixUndo::new(typed, &apply.commit_text, &apply.replay_preedit, ended, word, mode_before));
    state.undo_live.clone_from(&apply.replay_preedit);
    apply
}

/// 역방향 판정 결과를 진단 로그로 남긴다.
fn log_reverse_check(buf: &KeystrokeBuffer, config: &Config, fixed: bool) {
    // [진단] 역방향 체크 상태 — 항상 켜진 dbg_log 로 출력(unim_log 는 UNIM_DEVELOP 전용이라
    // 배포 DLL 에서 NO-OP). 역방향 미발동/조건 탈락 원인을 실측하기 위함.
    crate::register::dbg_log_ev!(
        &format!(
            "ATF rev-check: buf_len={} has_preedit={} committed={} fix={}",
            buf.committed_chars,
            buf.has_preedit,
            buf.committed_chars,
            fixed
        ),
        "ATF rev-check: buf='{}' has_preedit={} committed={} fix={}",
        buf.to_ascii_string(&config.engine.english.layout),
        buf.has_preedit,
        buf.committed_chars,
        fixed
    );
}

/// 방금 롤백한 교정이 되풀이되면 억제하고 블랙리스트에 임시 등록한다(`None`).
/// 아니면 교정과 그 억제 키를 그대로 돌려준다.
fn suppress_retrigger(
    state: &mut AutoTypeFixState,
    atf_config: &AutoTypeFixConfig,
    fix: AutoTypeFixResult,
    direction: Direction,
) -> Option<(AutoTypeFixResult, String)> {
    let suppression_key = fix.typed_keys().to_string();
    let at_boundary = fix.at_boundary;
    let retrigger_layouts = if atf_config.suppress.rollback {
        find_retrigger_layouts(&state.recent_corrections, &suppression_key, direction)
    } else {
        None
    };
    if let Some((korean_layout, english_layout)) = retrigger_layouts {
        // 해당 항목 제거
        state.recent_corrections.retain(|r| {
            !(r.direction == direction
                && r.ascii == suppression_key
                && rollback_threshold_met(r))
        });
        // 롤백 패턴을 학습해 단어를 임시 제외 등록하고 알린다(교정 알림과 상호 배타).
        let word =
            UndoneWord { ascii: suppression_key.clone(), direction, korean_layout, english_layout };
        state.start_learning(word, at_boundary);
        unim_log!(
            "TSF_ATF",
            "[TSF AutoTypeFix] 재트리거 감지({:?}) → 억제 + blacklist tentative: {}자",
            direction,
            suppression_key.chars().count()
        );
        if at_boundary {
            state.buf.note_fix_dropped();
        } else {
            state.buf.leave_as_typed();
        }
        None
    } else {
        Some((fix, suppression_key))
    }
}

/// 교정을 재트리거 기록과 상황 알림에 남기고 입력 모드를 뒤집는다. 키 버퍼를 비우기 전에 부른다. 반환: 교정 전 글.
fn record_fix(
    state: &mut AutoTypeFixState,
    engine: &mut InputEngine,
    config: &Config,
    fix: &AutoTypeFixResult,
    suppression_key: String,
    direction: Direction,
) -> String {
    let current_mode = engine.input_category();
    // 교정 전 화면 글자. 역방향은 `fix.original` 이 비어 있어 버퍼 ASCII 의 한글 환산으로 만든다 —
    // 빈 채로 두면 되돌리기가 교정문을 지우기만 하고 아무것도 되살리지 않는다. 버퍼를 비우기 전에 뜬다.
    let before_fix = match direction {
        Direction::Forward => fix.original.clone(),
        Direction::Reverse => unim::typefix::KoreanSimulator::cached(config)
            .convert(&state.buf.to_ascii_string(&config.engine.english.layout)),
    };
    // recent_corrections 기록 (engine_worker:800-810)
    state.recent_corrections.push(RecentCorrection {
        ascii: suppression_key,
        direction,
        korean_layout: config.engine.korean.layout.clone(),
        english_layout: config.engine.english.layout.clone(),
        corrected_at: Instant::now(),
        erasure_observed: false,
        mode_switch_observed: false,
    });

    unim_log!(
        "TSF_ATF",
        "[TSF AutoTypeFix] 트리거: delete={}, corrected={}자, clear_preedit={}",
        fix.delete_chars,
        fix.corrected.chars().count(),
        fix.clear_preedit
    );

    // 교정 후 모드 전환 (engine_worker:820-833)
    let new_mode = fix.mode_after;
    engine.set_input_category(new_mode);

    unim_log!(
        "TSF_ATF",
        "[TSF AutoTypeFix] 모드 전환: {:?} → {:?}",
        current_mode,
        new_mode
    );

    // 상황 알림: 자동 교정 발동.
    state.notify_events.push(NotifyEvent::atf_corrected(
        direction,
        state.notify_ctx,
        &before_fix,
        &fix.corrected,
    ));
    before_fix
}

/// 교정 뒤 엔진을 비우고 (교정 후) 한/영 모드를 되살린다. 단어 모드는 `reset` 이 그대로 두므로 건드리지
/// 않는다 — 키마다 앱에 맞춰 정하는 값(`reapply_word_gate`)이다. 설정값으로 켜면 음절로만 쓰는
/// 앱(터미널)에서 다음 키가 다시 끄면서, 교정이 남긴 조합을 상용구 꼬리에 알리지 않고 확정해 버린다.
fn reset_engine_after_fix(engine: &mut InputEngine) {
    let current_cat = engine.input_category();
    // I3(perf): new(config) 재생성 대신 reset() — 6.76MB 한자사전 재파싱 +
    // 북마크 디스크IO 를 매 교정마다 반복하지 않도록. reset() 이 조합·팝업·
    // 버퍼 상태를 모두 비우고 config 파생 캐시(키맵/사전/레이아웃)는 동일
    // config 이므로 그대로 유효하다.
    engine.reset();
    engine.set_input_category(current_cat);
}

/// 단어 경계(Space)에서 한 교정의 적용 명령. `committed` 는 이 키가 문서에 확정한 글이다.
fn boundary_apply(fix: &AutoTypeFixResult, committed: &str) -> AutoFixApply {
    // 단어 경계(Space) 교정: 문서에는 친 글 + 방금 확정된 공백(한글 상태면 마지막 글자도)이 있고 조합은
    // 없다. 모두 지우고 교정 단어 + 공백을 확정한다. 엔진은 조합이 없으므로 reset 뒤
    // 카테고리·word 게이트만 재동기한다. 확정 문서 텍스트를
    // 지우는 경로라 라이브 조합 치환(replace_composition)은 쓰지 않는다 — 삭제가
    // 막힌 앱(Word 보유 영문 등)은 편집 실패 처리로 교정이 철회되고 친 글이 남는다.
    AutoFixApply {
        delete_chars: fix.delete_chars
            + u32::try_from(committed.chars().count()).unwrap_or(u32::MAX),
        commit_text: format!("{} ", fix.commit_text),
        replay_preedit: String::new(),
        end_composition: false,
        replace_composition: false,
    }
}

/// 순방향(영→한) 교정: 키를 재생해 엔진 조합을 되살리고 적용 명령을 만든다.
fn replay_forward_fix(
    engine: &mut InputEngine,
    config: &Config,
    fix: &AutoTypeFixResult,
    was_word: bool,
    all_keys: &[(KeyCode, ModifierState)],
) -> AutoFixApply {
    // 순방향 (영→한): 엔진 리셋 후 replay 재생 (engine_worker:849-880).
    //
    // Phase 4(word 모드 분기): 코어 word 모드(winword 게이트)였으면, 리셋한 엔진을
    // 다시 word 모드로 두고 **전체 키스트로크**(all_keys)를 재생한다. 그러면
    // preedit_str()(=word_buffer+현재 음절)이 전체 한글 단어가 되어, 호출부가 보유
    // 영문 라이브 조합을 그 단어로 SetText 치환하고 committed=0 word 라이브 조합으로
    // 계속 보유할 수 있다(엔진 word_buffer 와 정합, 이어치기). commit_text 는 "" 로
    // 둔다(전체가 단일 라이브 조합). 비-word 는 종전대로 마지막 음절만 replay.
    let (commit_text, replay_preedit) = if was_word {
        engine.set_word_mode(true);
        for (k, m) in all_keys {
            engine.press_key(*k, *m, config);
        }
        let full_word = engine.preedit_str().to_string();
        engine.clear_commit();
        (String::new(), full_word)
    } else {
        // reset 이 지운 "낱말 안 앞 글자 있음" 표시를 되살린다(engine_worker.rs 미러).
        if !fix.commit_text.is_empty() {
            engine.note_text_committed();
        }
        for (k, m) in &fix.replay_keys {
            engine.press_key(*k, *m, config);
        }
        let rp = engine.preedit_str().to_string();
        engine.clear_commit();
        // 한자 단어 버퍼 시드(HANJA_WORD_SPEC §4.1, engine_worker.rs 미러): reset 으로
        // 비워진 최근 확정 음절 버퍼를 교정된 접두("대한민")로 채워, 곧바로 한자키를
        // 누르면 target 이 "대한민"+preedit"국" 이 되게 한다. 반드시 replay·
        // clear_commit **뒤** — replay 중 commit 델타가 키 래퍼로 시드 위에 추가
        // push 되면 과다 삭제가 된다.
        engine.recent_clear();
        for c in fix.commit_text.chars() {
            engine.recent_push_char(c);
        }
        (fix.commit_text.clone(), rp)
    };

    unim_log!(
        "TSF_ATF",
        "[TSF AutoTypeFix] 순방향 replay(word={}): preedit={}자, commit={}자",
        was_word,
        replay_preedit.chars().count(),
        commit_text.chars().count()
    );

    // 순방향(영→한) delete_chars = 입력한 영문 전체 길이.
    //
    // 과거엔 engine_worker(Linux DBus)를 따라 -1 했으나, 그건 Linux 가 트리거
    // 키의 commit 을 억제해 앱에 N-1 자만 있기 때문이다. TSF 경로는 영문 모드에서
    // 각 키가 조합 없이 즉시 commit 되어 앱(메모장 등)에 N 자가 모두 있으므로,
    // -1 하면 커서 앞 N-1 자만 지워져 첫 글자가 잔류한다("ntkd"→"n서기" 버그).
    // (역방향(한→영)은 마지막 음절이 조합 중=미commit 이라 별도 -1 보정이 정당.)
    // word 모드(Phase 4)는 호출부가 delete_chars 를 SetText 치환 길이검증에만 쓴다.
    let delete_chars = fix.delete_chars;

    AutoFixApply {
        delete_chars,
        commit_text,
        replay_preedit,
        end_composition: false,
        // 코어: 순방향 word 모드 = 보유 영문 라이브 조합 → SetText 치환.
        replace_composition: fix.replace_composition,
    }
}

/// 역방향(한→영) 교정의 적용 명령.
fn finish_reverse_fix(engine: &mut InputEngine, fix: AutoTypeFixResult) -> AutoFixApply {
    // 역방향 (한→영): 활성 composition(조합 중 음절)을 먼저 종료해 제거하고,
    // 확정된(committed) 한글만 delete 후 영어를 삽입한다.
    //
    // 과거엔 kor_sim.chars().count()-1 로 삭제 수를 재계산했는데, 이 -1 은
    // 옛 composition 모델("트리거 키 응답이 마지막 음절 preedit 를 자동 제거")
    // 가정이었다. 새 모델(commit_and_restart)에선 그 가정이 깨져 확정 한글이
    // 잔류했다("hello"→"녀o"). 코어 check_reverse 가 계산한 fix.delete_chars
    // (= committed + 조합중 1)에서 조합중 1(clear_preedit)을 빼면 committed 수다.
    // 조합 음절은 end_composition(end_composition=true)으로 제거하므로 여기선
    // committed 만 delete 한다.
    // reset 이 지운 "낱말 안 앞 글자 있음" 표시를 되살린다(engine_worker.rs 미러).
    if !fix.commit_text.is_empty() {
        engine.note_text_committed();
    }

    let committed = fix
        .delete_chars
        .saturating_sub(u32::from(fix.clear_preedit));
    // fix.commit_text 이동 전에 Copy 필드 포착.
    let replace_composition = fix.replace_composition;

    crate::register::dbg_log_ev!(
        &format!(
            "ATF rev-apply: committed={} end_comp={} insert_len={}",
            committed, fix.clear_preedit, fix.commit_text.chars().count()
        ),
        "ATF rev-apply: committed={} end_comp={} insert='{}'",
        committed, fix.clear_preedit, fix.commit_text
    );

    AutoFixApply {
        delete_chars: committed,
        commit_text: fix.commit_text,
        replay_preedit: String::new(),
        end_composition: fix.clear_preedit,
        // 코어: 역방향 word 모드(committed=0) = 라이브 조합 → 영문 SetText 치환.
        replace_composition,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ctrl() -> ModifierState {
        ModifierState { control: true, ..ModifierState::default() }
    }

    /// 되돌린 낱말을 사용자 파일에 남기지 않는다.
    fn unlearned() -> AutoTypeFixConfig {
        let mut config = Config::default().engine.auto_typefix;
        config.suppress.rollback = false;
        config
    }

    /// `keys` 를 `mode` 에서 차례로 쳐서 교정이 난 순간의 상태를 돌려준다.
    fn type_until_fix(mode: InputCategory, keys: &[KeyCode]) -> AutoTypeFixState {
        type_until_fix_with(&Config::default(), mode, keys).0
    }

    fn type_until_fix_with(
        config: &Config,
        mode: InputCategory,
        keys: &[KeyCode],
    ) -> (AutoTypeFixState, InputEngine) {
        let mut engine = InputEngine::new(config);
        engine.set_word_mode(false);
        engine.set_input_category(mode);
        let mut state = AutoTypeFixState::new();
        for &key in keys {
            let prev = engine.input_category();
            let was = engine.is_composing();
            let r = engine.press_key(key, ModifierState::default(), config);
            let commit = r.commit_changed.then(|| engine.commit_str().to_string());
            engine.clear_commit();
            let preedit = r.preedit_changed.then(|| engine.preedit_str().to_string());
            let fixed = process_after_key(
                &mut state, &mut engine, config, key, ModifierState::default(), prev, was,
                commit.as_deref(), preedit.as_deref(), false,
            );
            if fixed.is_some() {
                return (state, engine);
            }
        }
        panic!("교정이 나지 않았다");
    }

    #[test]
    fn undo_key_is_exactly_ctrl_z() {
        assert!(is_undo_key(KeyCode::Z, ctrl()));
        assert!(!is_undo_key(KeyCode::Z, ModifierState::default()));
        assert!(!is_undo_key(KeyCode::Y, ctrl()));
        assert!(!is_undo_key(KeyCode::Z, ModifierState { shift: true, ..ctrl() }));
        assert!(!is_undo_key(KeyCode::Z, ModifierState { super_key: true, ..ctrl() }));
    }

    #[test]
    fn forward_undo_restores_english_once() {
        use KeyCode::{D, K, S, U};
        let (mut state, mut engine) =
            type_until_fix_with(&Config::default(), InputCategory::English, &[D, K, S, S, U, D]);
        let live = engine.preedit_str().to_string();
        assert!(state.undo_target(UndoKey::CtrlZ, &live).is_some_and(|t| t.ends_with(&live)));
        let restored = restored_text(&state, UndoKey::CtrlZ).expect("되돌리기");
        assert!("dkssud".starts_with(&restored) && !restored.is_empty());
        state.finish_undo(&mut engine, &unlearned(), &restored);
        assert_eq!(engine.input_category(), InputCategory::English);
        // 두 번째 Ctrl+Z 는 앱 몫이다.
        assert!(state.undo_target(UndoKey::CtrlZ, "").is_none());
    }

    #[test]
    fn reverse_undo_restores_hangul_not_empty() {
        use KeyCode::{E, H, L, O};
        let state = type_until_fix(InputCategory::Korean, &[H, E, L, L, O]);
        assert_eq!(state.undo_target(UndoKey::CtrlZ, "").as_deref(), Some("hello"));
        // 빈 문자열이면 교정문만 지워져 글이 사라진다.
        assert_eq!(restored_text(&state, UndoKey::CtrlZ).as_deref(), Some("ㅗ디ㅣㅐ"));
    }

    /// 앱에 넘긴 Backspace 는 한 글쇠가 여러 번 와도 한 번만 세고, 조합이 밖에서 끝나면 되돌리지 않는다.
    #[test]
    fn app_backspace_counts_once_per_key() {
        use KeyCode::{E, H, L, O};
        let at = |time| KeyStamp { time, ..KeyStamp::default() };
        let mut state = type_until_fix(InputCategory::Korean, &[H, E, L, L, O]);
        state.note_committed("a!");
        for _ in 0..3 {
            state.note_passthrough(KeyCode::Backspace, ModifierState::default(), at(1));
        }
        assert!(state.undo_target(UndoKey::Backspace { stamp: at(2) }, "").is_none());
        std::thread::sleep(Duration::from_millis(100));
        state.note_passthrough(KeyCode::Backspace, ModifierState::default(), at(2));
        assert!(state.undo_target(UndoKey::Backspace { stamp: at(2) }, "").is_none());
        std::thread::sleep(Duration::from_millis(100));
        assert_eq!(state.undo_target(UndoKey::Backspace { stamp: at(3) }, "").as_deref(), Some("hello"));
        // 시각이 같아도 사이에 뗐으면 다른 글쇠다. 누르고 있는 글쇠는 되돌리지 않는다.
        let again = KeyStamp { releases: 1, ..at(2) };
        assert!(state.undo_target(UndoKey::Backspace { stamp: again }, "").is_some());
        assert!(state.undo_target(UndoKey::Backspace { stamp: KeyStamp { repeated: true, ..at(3) } }, "").is_none());
        assert!(state.undo_target(UndoKey::Backspace { stamp: at(3) }, "ㅗ").is_none());
    }

    /// 확정 단위가 「단어」여도 음절로만 쓰는 앱(터미널)에서는 교정 뒤에도 음절이다. 켜 두면 다음 키의
    /// 단어 게이트가 조합을 확정해 버린다.
    #[test]
    fn fix_keeps_the_word_gate_of_the_app() {
        use KeyCode::{H, N, T, W};
        let mut config = Config::default();
        config.engine.korean.commit_unit = unim::config::CommitUnit::Word;
        let (_, engine) = type_until_fix_with(&config, InputCategory::English, &[W, N, T, H]);
        assert!(!engine.is_word_mode());
        assert_eq!(engine.preedit_str(), "소");
    }

    #[test]
    fn passthrough_key_drops_undo() {
        use KeyCode::{D, K, S, U};
        let mut state = type_until_fix(InputCategory::English, &[D, K, S, S, U, D]);
        state.forget_after_passthrough();
        assert!(state.undo_target(UndoKey::CtrlZ, "안").is_none());
        assert!(state.undo.is_none());
    }

    /// 앱이 Esc 등으로 지운 글의 키는 다음 낱말 교정에 섞이지 않는다.
    #[test]
    fn passthrough_key_forgets_typed_keys() {
        use KeyCode::{H, N, T, W};
        let config = Config::default();
        let mut engine = InputEngine::new(&config);
        engine.set_input_category(InputCategory::English);
        let mut state = AutoTypeFixState::new();
        let mut fix = None;
        for (i, key) in [W, N, W, N, T, H].into_iter().enumerate() {
            if i == 2 {
                state.forget_after_passthrough();
            }
            let _ = engine.press_key(key, ModifierState::default(), &config);
            let commit = engine.commit_str().to_string();
            engine.clear_commit();
            fix = process_after_key(
                &mut state, &mut engine, &config, key, ModifierState::default(),
                InputCategory::English, false, Some(&commit), None, false,
            );
        }
        let fix = fix.expect("교정");
        assert_eq!(fix.delete_chars, 4);
        assert_eq!(format!("{}{}", fix.commit_text, fix.replay_preedit), "주소");
    }
}
