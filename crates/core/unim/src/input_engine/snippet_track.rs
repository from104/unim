//! 상용구 — 확정된 글 꼬리 추적, 트리거 감지, 확장·되돌리기 페이로드.
//!
//! 엔진은 영문·한글 모드 모두 글자 키를 스스로 확정한다(`commit_buffer`). 그래서 키마다
//! 늘어난 확정 글을 꼬리 버퍼에 붙이면, 단어 모드가 꺼진 환경(XIM·터미널·CUAS 앱 등)에서도
//! 문서에 들어간 글을 알 수 있다. ATF 키스트로크 버퍼는 영문 keycode 만 담고 시간창이 있어
//! 이 용도에 맞지 않는다.
//!
//! 호스트 계약(`take_snippet_replacement` 가 `Some` 을 돌려준 키):
//! - 이 키의 확정(`commit_buffer` 에서 꺼낸 글)은 앱에 보내지 않는다.
//! - 커서 앞 `delete_text`(= `delete_chars` 자)를 지우고 `insert` 를 넣는다.
//! - 확장 직후 되돌리기 키(기본 Shift+Backspace)는 엔진이 소비하고 같은 형식의
//!   페이로드(`kind = Undo`)를 낸다. 호스트 처리는 같다.
//!
//! 페이로드는 호스트가 [`InputEngine::set_snippet_replace_capable`] 로 처리 능력을 알린
//! 때만 만든다(`hanja_word_replace_capable` 선례). 로그에 약어·내용을 남기지 않는다.

use std::sync::Arc;

use super::types::AtfHotkey;
use super::InputEngine;
use crate::input_engine::InputResult;
use crate::keycode::{KeyCode, ModifierState};
use crate::snippet::{self, SnippetIndex};

/// 꼬리 버퍼 상한(글자). 약어 최대 + 트리거 최대 + 경계 1자보다 넉넉하게.
pub const SNIPPET_TAIL_CAP: usize = snippet::MAX_ABBR_CHARS + snippet::MAX_TRIGGER_CHARS + 28;

/// 페이로드 종류.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SnippetReplaceKind {
    /// 약어+트리거 → 내용.
    Expand,
    /// 직전 확장 내용 → 약어+트리거.
    Undo,
}

/// 호스트가 실행할 교체.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SnippetReplacement {
    pub kind: SnippetReplaceKind,
    /// 커서 앞에서 지울 글(문서에 이미 있는 부분만). Wayland 처럼 바이트 수가 필요한
    /// 호스트는 `delete_text.len()` 을 쓴다.
    pub delete_text: String,
    /// `delete_text` 의 글자 수.
    pub delete_chars: u32,
    /// 넣을 글.
    pub insert: String,
}

/// 직전 확장 — 되돌리기용.
#[derive(Clone, Debug)]
struct LastExpansion {
    /// 확장 앞 꼬리(약어 앞까지).
    prefix: String,
    /// 약어 + 트리거.
    original: String,
    /// 넣은 내용.
    text: String,
    /// 확장 당시 꼬리 맨 앞의 경계 여부.
    start_boundary: Option<bool>,
}

/// 상용구에 관해 호스트(프런트)가 할 수 있는 일.
#[derive(Debug, Default)]
struct SnippetHostCaps {
    /// 확정된 글을 지우고 바꿔 넣을 수 있다(`set_snippet_replace_capable`).
    replace: bool,
    /// 등록 창을 띄울 수 있다(`set_snippet_register_capable`). false 면 등록 키를
    /// 소비하지 않는다 — 신호를 받는 이가 없으면 키만 사라진다.
    register: bool,
    /// 앞 글을 모를 때 경계로 볼지(`set_snippet_trust_silent_app`).
    trust_silent_app: bool,
}

/// 자동 오타 교정 직전의 꼬리([`InputEngine::snippet_mark`]).
#[derive(Clone, Debug)]
pub struct SnippetMark {
    tail: String,
    start_boundary: Option<bool>,
}

/// 엔진 안 상용구 상태.
#[derive(Debug)]
pub(crate) struct SnippetState {
    enabled: bool,
    /// 호스트가 할 수 있는 일.
    caps: SnippetHostCaps,
    index: Arc<SnippetIndex>,
    trigger: String,
    undo_keys: Vec<AtfHotkey>,
    /// 등록 단축키. 비면 소비하지 않는다.
    register_keys: Vec<AtfHotkey>,
    /// 등록 단축키가 눌렸다 — `Some(선택 글)`, 선택이 없거나 모르면 `Some("")`.
    pending_register: Option<String>,
    /// 확정된 글 꼬리.
    tail: String,
    /// 꼬리 맨 앞이 경계(줄 시작·공백 뒤)인지. 앞 글을 모르면 `None`(커서 이동·포커스 이동 뒤).
    start_boundary: Option<bool>,
    /// 포커스를 얻은 뒤 앱이 커서 앞뒤 글을 한 번이라도 알려 왔는가. 엔진 재생성(Reset)을 건너
    /// 이월하고(`SurroundingWordCarry`) 포커스가 바뀌면 내린다.
    pub(super) app_reported: bool,
    pending: Option<SnippetReplacement>,
    last: Option<LastExpansion>,
    /// 이번 키 직전 앱이 알려 준 커서 앞 글자로 본 경계 여부(꼬리가 비고 경계를 모를 때만).
    pre_key_boundary: Option<bool>,
    /// `press_key` 처리 중 — 래퍼가 키 전체의 확정 델타를 붙이므로 외부 흡수는 건너뛴다
    /// (토글·`auto_english` 가 키 안에서 `set_input_category` 를 부른다).
    in_key: bool,
}

impl Default for SnippetState {
    fn default() -> Self {
        Self {
            enabled: false,
            caps: SnippetHostCaps::default(),
            index: Arc::new(SnippetIndex::default()),
            trigger: snippet::DEFAULT_TRIGGER.to_string(),
            undo_keys: vec![AtfHotkey {
                code: KeyCode::Backspace,
                mods: ModifierState { shift: true, ..ModifierState::default() },
            }],
            register_keys: Vec::new(),
            pending_register: None,
            tail: String::new(),
            // 엔진이 막 생긴 때는 새 입력 칸일 가능성이 크다.
            start_boundary: Some(true),
            app_reported: false,
            pending: None,
            last: None,
            pre_key_boundary: None,
            in_key: false,
        }
    }
}

impl SnippetState {
    fn clear(&mut self, start_boundary: Option<bool>) {
        self.tail.clear();
        self.start_boundary = start_boundary;
        self.pre_key_boundary = None;
        self.last = None;
    }

    /// 꼬리 맨 앞을 경계로 볼 것인가. 앞 글을 모르면, 글을 알려 주지 않는 앱(터미널 등)에서만 경계로
    /// 본다 — 그런 앱은 앞 글을 끝내 알 수 없어, 거부하면 줄 첫 낱말이 늘 막힌다. 확장이 지우는 것은
    /// 꼬리(엔진이 본 글)뿐이다. 글을 알려 주는 앱은 첫 확정 뒤 보고가 오므로 트리거 때 여기서 걸러진다.
    fn at_boundary(&self) -> bool {
        self.start_boundary
            .unwrap_or(self.caps.trust_silent_app && !self.app_reported)
    }

    /// 확정 글을 붙인다. 꼬리가 비어 경계를 모르면 키 직전 surrounding 으로 정한다.
    fn push(&mut self, delta: &str) {
        if self.tail.is_empty() && self.start_boundary != Some(true) && self.pre_key_boundary.is_some() {
            self.start_boundary = self.pre_key_boundary;
        }
        self.pre_key_boundary = None;
        self.tail.push_str(delta);
        self.trim();
    }

    /// 상한을 넘으면 앞에서 버리고, 버린 마지막 글자로 새 시작의 경계 여부를 정한다.
    fn trim(&mut self) {
        let n = self.tail.chars().count();
        if n <= SNIPPET_TAIL_CAP {
            return;
        }
        let drop = n - SNIPPET_TAIL_CAP;
        let (cut, last_dropped) = self
            .tail
            .char_indices()
            .nth(drop - 1)
            .map(|(i, c)| (i + c.len_utf8(), c))
            .expect("drop < n");
        self.tail.drain(..cut);
        self.start_boundary = Some(snippet::is_boundary_char(last_dropped));
    }
}

impl InputEngine {
    // =========================================
    // 호스트 설정
    // =========================================

    /// 상용구 켜기·끄기. 끄면 꼬리·되돌리기 상태를 비운다.
    pub fn set_snippet_enabled(&mut self, enabled: bool) {
        if !enabled {
            self.snippet.clear(None);
            self.snippet.pending = None;
        }
        self.snippet.enabled = enabled;
    }

    #[must_use]
    pub fn snippet_enabled(&self) -> bool {
        self.snippet.enabled
    }

    /// 호스트가 [`SnippetReplacement`] 를 처리할 수 있는지(Linux 데몬의 교체 지원 프런트·TSF).
    pub fn set_snippet_replace_capable(&mut self, capable: bool) {
        self.snippet.caps.replace = capable;
    }

    /// 커서 앞 글을 한 번도 알려 주지 않는 앱에서, 앞 글을 모르는 첫 낱말도 확장할지. 앱이 처리한
    /// 키·클릭을 엔진이 통보받는 호스트(Linux 데몬)만 켠다.
    pub fn set_snippet_trust_silent_app(&mut self, trust: bool) {
        self.snippet.caps.trust_silent_app = trust;
    }

    /// 색인 교체(파일 재로드 뒤 호스트가 부른다).
    pub fn set_snippet_index(&mut self, index: Arc<SnippetIndex>) {
        self.snippet.index = index;
    }

    /// 트리거 설정. 규칙에 맞지 않으면 기본값(`..`)을 쓰고 false.
    pub fn set_snippet_trigger(&mut self, trigger: &str) -> bool {
        if snippet::validate_trigger(trigger).is_ok() {
            self.snippet.trigger = trigger.to_string();
            true
        } else {
            self.snippet.trigger = snippet::DEFAULT_TRIGGER.to_string();
            false
        }
    }

    #[must_use]
    pub fn snippet_trigger(&self) -> &str {
        &self.snippet.trigger
    }

    /// 되돌리기 키 표기 목록(`parse_atf_hotkey` 문법). 잘못된 표기는 건너뛴다.
    /// 빈 목록이면 되돌리기를 끈다.
    pub fn set_snippet_undo_keys(&mut self, specs: &[String]) {
        self.snippet.undo_keys = specs
            .iter()
            .filter_map(|s| Self::parse_atf_hotkey(s))
            .collect();
    }

    /// config 의 `engine.snippet` 을 반영한다: 트리거·되돌리기 키·등록 키.
    ///
    /// 켜기(`set_snippet_enabled`)는 호스트가 정한다 — 앱별 제외·프런트 교체 능력을 함께
    /// 봐야 하기 때문이다. 등록 단축키는 `config.enabled` 만 따른다(제외 앱에서도 등록은 된다).
    pub fn set_snippet_config(&mut self, config: &crate::config::Config) {
        let sc = &config.engine.snippet;
        if !self.set_snippet_trigger(&sc.trigger) {
            crate::unim_log!("ENGINE", "[snippet] 트리거 표기가 규칙에 어긋나 기본값(..)을 씀");
        }
        self.snippet.undo_keys = Self::parse_atf_hotkeys(&sc.undo_keys, "상용구 되돌리기 단축키");
        self.snippet.register_keys = if sc.enabled {
            Self::parse_atf_hotkeys(&sc.register_keys, "상용구 등록 단축키")
        } else {
            Vec::new()
        };
    }

    /// 호스트가 등록 창을 띄울 수 있는지 알린다(Linux 데몬·TSF).
    pub fn set_snippet_register_capable(&mut self, capable: bool) {
        self.snippet.caps.register = capable;
    }

    /// 이 키를 지금 누르면 엔진이 되돌리기로 소비하는가(프런트 소비 판정용).
    /// 직전 키가 확장이었고, 키가 되돌리기 단축키와 정확히 맞을 때만 true.
    #[must_use]
    pub fn is_snippet_undo_armed(&self, keycode: KeyCode, modifier: ModifierState) -> bool {
        self.snippet
            .last
            .as_ref()
            .is_some_and(|l| self.snippet_undo_safe(&l.text))
            && self.snippet_active()
            && hotkey_hit(&self.snippet.undo_keys, keycode, modifier)
    }

    /// 되돌리기로 커서 앞 `text` 를 지워도 되는가. 지울 글자 수를 문서와 대조하지 않으면
    /// 앱이 넣은 글이 내용과 다를 때(한 줄 칸이 줄바꿈을 빼는 경우, 클릭으로 커서를 옮긴 경우)
    /// 약어 앞의 사용자 글이 지워진다.
    ///
    /// - 앱이 알려 준 커서 앞 글이 낡지 않았고 `text` 전체를 담으면: 끝이 `text` 와 같을 때만.
    /// - 대조할 수 없으면: 글자 수가 어긋나기 쉬운 글(줄바꿈·탭, BMP 밖 글자, 결합 문자)이
    ///   없을 때만. 가상 `BackSpace` 로 지우는 프런트는 글자 묶음 하나를 한 번에 지울 수 있다.
    ///
    /// 앱이 알려 준 글이 낡지 않았는데 선택이 있거나 커서 앞 글이 `text` 보다 짧으면 거부한다.
    /// 선택이 있으면 앱이 선택부터 지우고, 짧으면 문서가 확장 때와 다르다. 빈 글은 호스트가
    /// surrounding 을 비우는 관용(TSF)이라 모르는 것으로 본다.
    fn snippet_undo_safe(&self, text: &str) -> bool {
        if self.surrounding_state.seen && !self.surrounding_state.stale && !self.surrounding_text.is_empty() {
            if self.surrounding_cursor != self.surrounding_anchor {
                return false;
            }
            let cur = self.surrounding_cursor as usize;
            let n = text.chars().count();
            let before: Vec<char> = self.surrounding_text.chars().take(cur).collect();
            if before.len() != cur || before.len() < n {
                return false;
            }
            return before[cur - n..].iter().copied().eq(text.chars());
        }
        !text.chars().any(snippet_risky_char)
    }

    /// 등록 단축키 신호를 꺼낸다(한 번만). `Some(선택 글)` — 빈 문자열이면 선택 없음.
    pub fn take_snippet_register(&mut self) -> Option<String> {
        self.snippet.pending_register.take()
    }

    /// 이 키가 등록 단축키인가(프런트 소비 판정용, 수정자 정확 일치).
    #[must_use]
    pub fn is_snippet_register_key(&self, keycode: KeyCode, modifier: ModifierState) -> bool {
        self.snippet.caps.register
            && !self.content_purpose.should_block_hangul()
            && hotkey_hit(&self.snippet.register_keys, keycode, modifier)
    }

    /// 자동 오타 교정을 막아야 하는가: 커서 앞 낱말(꼬리 + preedit, 마지막 경계 뒤)이
    /// 등록된 약어의 앞부분이면 true. 상용구가 오타 교정보다 우선이다.
    /// 호스트는 오타 교정 판정 직전(이번 키 반영 뒤)에 부른다.
    #[must_use]
    pub fn snippet_blocks_atf(&self) -> bool {
        if !self.snippet_active() || self.snippet.index.is_empty() {
            return false;
        }
        if self.snippet_trigger_partial() {
            return true;
        }
        let mut word: Vec<char> = Vec::new();
        for c in self.snippet.tail.chars().chain(self.preedit_str().chars()) {
            if snippet::is_boundary_char(c) {
                word.clear();
            } else {
                word.push(c);
            }
        }
        if word.is_empty() {
            return false;
        }
        let w: String = word.iter().collect();
        if self.snippet.index.has_prefix(&w) {
            return true;
        }
        // 조합 중인 마지막 음절은 받침이 다음 음절 초성으로 넘어갈 수 있다("줏" → "주소").
        // 받침을 뗀 음절로도 본다.
        if self.preedit_str().is_empty() {
            return false;
        }
        let Some(&last) = word.last() else {
            return false;
        };
        let code = last as u32;
        if (0xAC00..=0xD7A3).contains(&code) && !(code - 0xAC00).is_multiple_of(28) {
            let bare = char::from_u32(code - (code - 0xAC00) % 28).unwrap_or(last);
            let mut head: String = word[..word.len() - 1].iter().collect();
            head.push(bare);
            return self.snippet.index.has_prefix(&head);
        }
        false
    }

    /// 꼬리가 `약어 + 트리거의 앞부분`(전체 제외)으로 끝나는가. 트리거 첫 글자(`.`)가 ATF
    /// 낱말 경계 키라 낱말이 비는 순간에도 교정을 미루게 한다(`dkssud.` → `안녕.` 방지).
    /// 약어 앞 경계 조건은 확장 때와 같다.
    fn snippet_trigger_partial(&self) -> bool {
        let trigger = &self.snippet.trigger;
        let ends: Vec<usize> = trigger.char_indices().map(|(i, _)| i).skip(1).collect();
        ends.into_iter().rev().any(|end| {
            let partial = &trigger[..end];
            let probe = format!("{}{}", self.snippet.tail, &trigger[end..]);
            self.snippet.tail.ends_with(partial)
                && snippet::find_match(&probe, trigger, &self.snippet.index, self.snippet.at_boundary())
                    .is_some()
        })
    }

    /// 이번 키의 교체 페이로드를 꺼낸다(한 번만).
    pub fn take_snippet_replacement(&mut self) -> Option<SnippetReplacement> {
        self.snippet.pending.take()
    }

    /// 외부에서 커서 앞에 글을 넣거나 바꿨다(한자 교체, 팝업 선택 등) — 꼬리를 버리고, 다음 경계가
    /// 확인될 때까지 확장하지 않는다.
    pub fn snippet_reset(&mut self) {
        self.snippet.clear(Some(false));
    }

    /// 엔진 밖에서 `inserted` 가 커서 앞에 들어갔다 — 꼬리를 버리고 그 끝 글자로 경계를 정한다.
    /// 비어 있으면 앞 글을 모르는 상태(포커스 이동·클릭)가 된다.
    pub fn snippet_reset_after(&mut self, inserted: &str) {
        self.snippet
            .clear(inserted.chars().next_back().map(snippet::is_boundary_char));
    }

    /// 지금 꼬리를 떠 둔다. 자동 오타 교정은 엔진을 비우고 키를 재생하므로 그 전에 부른다.
    #[must_use]
    pub fn snippet_mark(&self) -> SnippetMark {
        SnippetMark {
            tail: self.snippet.tail.clone(),
            start_boundary: self.snippet.start_boundary,
        }
    }

    /// 자동 오타 교정이 `mark` 때의 커서 앞 `deleted` 자를 지우고 `inserted` 를 확정했다. 꼬리를 교정 뒤
    /// 글로 맞춰, 교정된 낱말에 바로 트리거를 쳐도 확장되게 한다(글을 알려 주지 않는 터미널·IMM32 앱은
    /// 문서에서 되찾을 수 없다). 교정이 남긴 조합은 확정될 때 붙는다. 꼬리가 지운 글보다 짧으면 앞을
    /// 모르므로 버린다.
    pub fn snippet_follow_typefix(&mut self, mark: &SnippetMark, deleted: usize, inserted: &str) {
        self.snippet_reset();
        let n = mark.tail.chars().count();
        if !self.snippet_active() || deleted == 0 || n < deleted {
            return;
        }
        self.snippet.start_boundary = mark.start_boundary;
        self.snippet.tail = mark.tail.chars().take(n - deleted).collect();
        self.snippet.tail.push_str(inserted);
        self.snippet.trim();
    }

    /// 조합 중이던 글을 호스트가 문서에 그대로 확정했다 — 꼬리에 붙이고 조합을 비운다.
    /// `remove_preedit` 만 부르면 문서에 있는 글이 꼬리에 없어 다음 트리거가 어긋난다. 최근 확정 음절에도
    /// 붙인다 — 빠지면 한자 단어 변환이 그 글자를 앞 음절로 알고 지운다.
    pub fn preedit_committed_by_host(&mut self) {
        let text = self.preedit_str().to_string();
        self.snippet_absorb_external(&text);
        for c in text.chars() {
            self.recent_push_char(c);
        }
        self.remove_preedit();
    }

    /// `press_key` 를 거치지 않고 확정된 글(모아치기 idle flush, 외부 한/영 전환의
    /// preedit flush)을 꼬리에 붙인다. 트리거 판정은 하지 않는다.
    pub(super) fn snippet_absorb_external(&mut self, delta: &str) {
        if delta.is_empty() || self.snippet.in_key {
            return;
        }
        if !self.snippet_active() {
            self.snippet.clear(None);
            return;
        }
        self.snippet.last = None;
        // 조합을 시작할 때 정해 둔 경계(`pre_key_boundary`)는 `push` 가 쓰고 비운다.
        self.snippet.push(delta);
    }

    /// 시험·진단용: 현재 꼬리.
    #[must_use]
    pub fn snippet_tail(&self) -> &str {
        &self.snippet.tail
    }

    fn snippet_active(&self) -> bool {
        self.snippet.enabled
            && self.snippet.caps.replace
            && !self.content_purpose.should_block_hangul()
    }

    // =========================================
    // press_key 훅
    // =========================================

    /// `press_key` 앞단: 직전 확장 되돌리기. 소비했으면 `Some`.
    pub(super) fn snippet_try_undo(
        &mut self,
        keycode: KeyCode,
        modifier: ModifierState,
        was_popup: bool,
    ) -> Option<InputResult> {
        self.snippet.pending = None;
        self.snippet.in_key = true;
        if keycode.is_modifier() {
            return None;
        }
        // 꼬리가 비어 앞 글을 모르면, 앱이 알려 준 커서 앞 글자(낡지 않았고 조합이 없을 때)로
        // 경계를 정해 둔다 — 이번 키의 확정 뒤에는 surrounding 이 낡는다.
        // 조합 중에는 다시 정하지 않고 조합을 시작한 키에서 정한 값을 둔다. 한글 약어의 첫 글자는
        // 조합으로 시작해 다음 키에서야 확정되므로, 여기서 비우면 칸 맨 앞의 약어가 경계를 잃는다.
        let composing = self.korean_context.is_composing() || !self.preedit_str().is_empty();
        self.snippet.pre_key_boundary = if !self.snippet.tail.is_empty() || self.snippet.start_boundary == Some(true) {
            None
        } else if composing {
            self.snippet.pre_key_boundary
        } else if self.surrounding_state.seen
            && !self.surrounding_state.stale
            && self.surrounding_cursor == self.surrounding_anchor
        {
            Some(match self.char_before_cursor() {
                None => true, // 칸 맨 앞
                Some(c) => snippet::is_boundary_char(c),
            })
        } else {
            None
        };
        self.snippet_resync_from_surrounding();
        // 등록 단축키: 비밀번호 칸에서는 앱으로 보낸다.
        if !was_popup && self.is_snippet_register_key(keycode, modifier)
        {
            self.snippet.last = None;
            self.snippet.in_key = false;
            self.snippet.pending_register = Some(self.selected_text_for_register());
            crate::unim_log!("ENGINE", "[snippet] 등록 단축키");
            return Some(InputResult::consumed());
        }
        let last = self.snippet.last.take()?;
        let hit = hotkey_hit(&self.snippet.undo_keys, keycode, modifier);
        if hit && !self.snippet_undo_safe(&last.text) {
            // 문서가 확장 때와 다르거나 대조할 수 없는 위험한 글 — 키는 앱으로 보낸다.
            crate::unim_log!("ENGINE", "[snippet] 되돌리기 거부: 문서 대조 실패");
            return None;
        }
        if !hit
            || !self.snippet_active()
            || was_popup
            || self.korean_context.is_composing()
            || !self.preedit_str().is_empty()
        {
            return None;
        }
        self.snippet.pending = Some(SnippetReplacement {
            kind: SnippetReplaceKind::Undo,
            delete_chars: u32::try_from(last.text.chars().count()).unwrap_or(u32::MAX),
            delete_text: last.text,
            insert: last.original.clone(),
        });
        self.snippet.tail = last.prefix + &last.original;
        self.snippet.start_boundary = last.start_boundary;
        self.snippet.trim();
        self.snippet.in_key = false;
        self.recent_clear();
        self.mark_surrounding_stale();
        crate::unim_log!(
            "ENGINE",
            "[snippet] 되돌리기: 넣음 {}자",
            last.original.chars().count()
        );
        Some(InputResult::consumed())
    }

    /// 키 직전, 앱이 알려 준 커서 앞 글(낡지 않음·선택 없음·조합 없음)로 꼬리를 맞춘다.
    /// 프런트가 엔진을 거치지 않고 앱으로 넘긴 키(GTK4 의 조합 없는 BackSpace·Enter·Tab, 클릭)는
    /// 엔진이 보지 못해 꼬리가 문서와 어긋난다. 어긋난 꼬리로 확장하면 문서에 없는 약어 길이만큼
    /// 앞 글을 지우므로, 문서가 알려지면 그것을 따른다. 꼬리가 문서 끝과 같으면 그대로 둔다.
    fn snippet_resync_from_surrounding(&mut self) {
        if !self.snippet_active() || !self.surrounding_state.seen || self.surrounding_state.stale {
            return;
        }
        // 선택이 있으면 다음 키가 선택을 바꾼다 — 꼬리·되돌리기 대상이 문서와 맞지 않는다.
        if self.surrounding_cursor != self.surrounding_anchor && !self.surrounding_text.is_empty() {
            self.snippet.clear(None);
            return;
        }
        if self.surrounding_cursor != self.surrounding_anchor
            || self.korean_context.is_composing()
            || !self.preedit_str().is_empty()
        {
            return;
        }
        // 빈 글·커서 0 은 호스트가 surrounding 을 비우는 관용(TSF 는 키 처리 뒤 이렇게 비운다)이라
        // 문서로 믿지 않는다. 칸 맨 앞에서 어긋난 꼬리는 지울 앞 글도 없다.
        if self.surrounding_text.is_empty() {
            return;
        }
        let cur = self.surrounding_cursor as usize;
        let before: Vec<char> = self.surrounding_text.chars().take(cur).collect();
        if before.len() != cur {
            return;
        }
        let tail: Vec<char> = self.snippet.tail.chars().collect();
        if before.len() >= tail.len() && before[cur - tail.len()..] == tail[..] {
            // 글은 같아도 커서를 옮겼으면 꼬리 앞 글자가 다르다(`ad` 를 친 뒤 `bad` 끝으로 이동).
            // 경계는 문서에서 다시 정한다.
            self.snippet.start_boundary =
                Some(cur == tail.len() || snippet::is_boundary_char(before[cur - tail.len() - 1]));
            return;
        }
        let keep = cur.min(SNIPPET_TAIL_CAP);
        self.snippet.tail = before[cur - keep..].iter().collect();
        // 보고된 글의 맨 앞은 칸(문단) 머리로 본다.
        self.snippet.start_boundary =
            Some(keep == cur || snippet::is_boundary_char(before[cur - keep - 1]));
        self.snippet.last = None;
    }

    /// 앱이 알려 준 선택 영역 글(낡지 않았을 때). 없으면 "". 조합 중이면 "".
    fn selected_text_for_register(&self) -> String {
        if !self.surrounding_state.seen
            || self.surrounding_state.stale
            || self.surrounding_cursor == self.surrounding_anchor
            || !self.preedit_str().is_empty()
        {
            return String::new();
        }
        let (a, b) = if self.surrounding_cursor < self.surrounding_anchor {
            (self.surrounding_cursor, self.surrounding_anchor)
        } else {
            (self.surrounding_anchor, self.surrounding_cursor)
        };
        self.surrounding_text
            .chars()
            .skip(a as usize)
            .take((b - a) as usize)
            .collect()
    }

    /// `press_key` 뒷단: 확정 글을 꼬리에 반영하고 트리거를 본다.
    pub(super) fn snippet_track_after_key(
        &mut self,
        keycode: KeyCode,
        modifier: ModifierState,
        r: InputResult,
        before_len: usize,
        was_popup: bool,
    ) {
        self.snippet.in_key = false;
        // 꺼져 있거나 비밀번호 칸: 아무것도 모으지 않는다.
        if !self.snippet_active() {
            self.snippet.clear(None);
            return;
        }
        // 내부 리셋(확정 버퍼가 줄었다)·팝업 중 키 — 문서와의 대응이 끊긴다.
        if self.commit_buffer.len() < before_len || was_popup {
            self.snippet.clear(Some(false));
            return;
        }
        if keycode.is_modifier() {
            return;
        }
        let delta: String = self.commit_buffer.get(before_len..).unwrap_or("").to_string();
        if modifier.control || modifier.alt || modifier.super_key {
            self.snippet.clear(None);
            return;
        }
        if !r.consumed {
            if self.korean_context.is_composing() {
                self.snippet.clear(Some(false));
            } else {
                // 조합을 확정하고 앱으로 넘긴 키: 확정 글이 먼저 들어가고 키가 그 뒤에 적용된다.
                if !delta.is_empty() {
                    self.snippet.last = None;
                    self.snippet.push(&delta);
                }
                self.snippet_passthrough_key(keycode);
            }
            return;
        }
        if delta.is_empty() {
            return;
        }
        // 확장 뒤 다른 글을 쳤다 — 되돌리기 끝.
        self.snippet.last = None;
        self.snippet.push(&delta);
        self.snippet_try_expand(&delta);
    }

    /// 엔진이 소비하지 않고 앱이 처리한 키(조합 없음)를 꼬리에 반영한다.
    fn snippet_passthrough_key(&mut self, keycode: KeyCode) {
        match keycode {
            KeyCode::Backspace => {
                if self.surrounding_state.seen
                    && !self.surrounding_state.stale
                    && self.surrounding_cursor != self.surrounding_anchor
                {
                    self.snippet.clear(None);
                } else if self.snippet.tail.pop().is_none() {
                    // 꼬리 앞의 글을 지웠다 — 이제 무엇이 앞에 있는지 모른다.
                    self.snippet.start_boundary = None;
                }
                self.snippet.last = None;
            }
            // 줄바꿈·탭: 다음 글은 경계 뒤에서 시작한다.
            KeyCode::Enter | KeyCode::Tab => self.snippet.clear(Some(true)),
            // 앱이 직접 넣은 글자 — 낱말 안일 수 있다.
            k if k.is_character_key() => self.snippet.clear(Some(k == KeyCode::Space)),
            _ => self.snippet.clear(None),
        }
    }

    /// 프런트가 엔진에 보내지 않고 앱으로 넘긴 키(`SurroundingHint` KEY). 조합이 없을 때만
    /// 오므로(프런트 바이패스 조건) 앱이 처리한 키로 본다. 수정자 조합은 문서를 어떻게 바꿨는지
    /// 모르므로 꼬리를 버린다. GTK4 는 조합이 없을 때 BackSpace·Enter·Tab 을 이렇게 넘긴다.
    /// 호스트가 엔진을 거치지 않고 처리한 Backspace(TSF 영문 보유분 지우기)를 꼬리에 반영한다.
    pub fn snippet_note_host_backspace(&mut self) {
        if self.snippet_active() {
            self.snippet_passthrough_key(KeyCode::Backspace);
        }
    }

    /// 모음 끌어오기가 앱에 확정된 앞 `n` 자를 지운다. 이번 키의 확정 글을 붙이기 전에 부른다. 남겨 두면
    /// 화면은 `하꾜` 인데 꼬리는 `학하` 가 되어 엉뚱한 약어에 걸린다. 꼬리가 짧으면 앞을 모르므로
    /// 버리고, 이어 친 글이 낱말 첫머리로 보이지 않게 한다.
    pub(super) fn snippet_note_retract(&mut self, n: usize) {
        for _ in 0..n {
            if self.snippet.tail.pop().is_none() {
                self.snippet.clear(Some(false));
                return;
            }
        }
    }

    /// 마우스를 눌렀다 — 커서가 옮겨졌을 수 있어 꼬리를 버린다. 남겨 두면 클릭 전후에 친 글이 한 약어로
    /// 이어져, 새 자리의 사용자 글을 지울 수 있다.
    pub(super) fn snippet_note_pointer(&mut self) {
        self.snippet.clear(None);
    }

    pub(super) fn snippet_note_bypassed_key(&mut self, keyval: u32, state: u32) {
        if !self.snippet_active() {
            return;
        }
        let m = ModifierState::from_x11_mask(state);
        if m.control || m.alt || m.super_key {
            self.snippet.clear(None);
            return;
        }
        match super::surrounding_word::keysym_to_keycode(keyval) {
            Some(k) => self.snippet_passthrough_key(k),
            None => self.snippet.clear(None),
        }
    }

    fn snippet_try_expand(&mut self, delta: &str) {
        // 조합이 남아 있으면 트리거가 확정 글 끝이 아니다. 다만 숫자패드 영문의 `0` 은 트리거를 확정하면서
        // 빈칸을 조합으로 남기므로, 그 빈칸은 펼친 글 뒤에 붙인다.
        let pad_space = self.korean_context.latin_is_space();
        if !pad_space && (self.korean_context.is_composing() || !self.preedit_str().is_empty()) {
            return;
        }
        let Some(mut m) = snippet::find_match(
            &self.snippet.tail,
            &self.snippet.trigger,
            &self.snippet.index,
            self.snippet.at_boundary(),
        ) else {
            return;
        };
        if pad_space {
            self.korean_context.latin_drop();
            self.update_preedit_cache();
            m.text.push(' ');
            // 호스트가 교체를 거부하면 이 키의 확정 글을 그대로 넣으므로 빈칸이 사라지지 않게 담아 둔다.
            self.commit_buffer.push(' ');
        }
        let chars: Vec<char> = self.snippet.tail.chars().collect();
        let len = chars.len();
        let frame = delta.chars().count().min(len);
        // 문서에 이미 들어간 부분 = 꼬리[..len-frame]. 이번 키 확정은 호스트가 버린다.
        let in_doc_end = len - frame;
        let (delete_text, insert) = if m.start_char <= in_doc_end {
            (
                chars[m.start_char..in_doc_end].iter().collect::<String>(),
                m.text.clone(),
            )
        } else {
            // 이번 확정이 약어 앞 글까지 담았다(드묾) — 그 앞부분은 다시 넣는다.
            let lead: String = chars[in_doc_end..m.start_char].iter().collect();
            (String::new(), lead + &m.text)
        };
        let prefix: String = chars[..m.start_char].iter().collect();
        let mut original: String = chars[m.start_char..].iter().collect();
        if pad_space {
            original.push(' ');
        }
        self.snippet.pending = Some(SnippetReplacement {
            kind: SnippetReplaceKind::Expand,
            delete_chars: u32::try_from(delete_text.chars().count()).unwrap_or(u32::MAX),
            delete_text,
            insert,
        });
        let start_boundary = self.snippet.start_boundary;
        self.snippet.tail = prefix.clone() + &m.text;
        self.snippet.trim();
        self.snippet.last = Some(LastExpansion {
            prefix,
            original,
            text: m.text,
            start_boundary,
        });
        self.recent_clear();
        self.mark_surrounding_stale();
        crate::unim_log!(
            "ENGINE",
            "[snippet] 확장: 약어 {}자 → 내용 {}자",
            m.matched_chars,
            self.snippet.last.as_ref().map_or(0, |l| l.text.chars().count())
        );
    }
}

/// 글자 수 대조 없이 지우면 어긋나기 쉬운 글자: 줄바꿈·탭(한 줄 칸이 빼거나 바꾼다),
/// BMP 밖 글자(이모지·국기·수정자), 결합 문자·옛한글 중성/종성 자모·ZWJ·이체 선택자.
fn snippet_risky_char(c: char) -> bool {
    let u = c as u32;
    matches!(c, '\n' | '\r' | '\t')
        || u > 0xFFFF
        || (0x0300..=0x036F).contains(&u)
        || (0x1160..=0x11FF).contains(&u)
        || (0x1AB0..=0x1AFF).contains(&u)
        || (0x1DC0..=0x1DFF).contains(&u)
        || u == 0x200D
        || (0x20D0..=0x20FF).contains(&u)
        || (0xD7B0..=0xD7FF).contains(&u)
        || (0xFE00..=0xFE0F).contains(&u)
        || (0xFE20..=0xFE2F).contains(&u)
}

fn hotkey_hit(list: &[AtfHotkey], keycode: KeyCode, modifier: ModifierState) -> bool {
    list.iter().any(|h| h.matches(keycode, modifier))
}
