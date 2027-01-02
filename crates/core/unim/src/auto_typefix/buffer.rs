//! 키스트로크 버퍼
//!
//! `AutoTypeFix` 컨텍스트별로 키스트로크를 보관하고 ASCII로 변환한다.

use std::collections::VecDeque;
use std::fmt;
use std::time::{Duration, Instant};

use super::AtfOutcome;
use crate::keycode::{KeyCode, ModifierState};
use crate::lang_judge::{Context, Kind};

/// 키를 받은 뒤 이 안에 온 초기화는 앱이 스스로 보낸 것으로 본다. 사람이 클릭하는 데는 더 걸린다.
const SELF_RESET_WINDOW: Duration = Duration::from_millis(400);

/// 키스트로크 버퍼 엔트리
#[derive(Debug, Clone)]
pub struct KeystrokeEntry {
    pub keycode: KeyCode,
    pub modifier: ModifierState,
    pub timestamp: Instant,
}

/// 키스트로크 버퍼 (컨텍스트별)
pub struct KeystrokeBuffer {
    entries: VecDeque<KeystrokeEntry>,
    /// 역방향: 이미 commit된 한글 글자 수 (preedit 제외)
    pub committed_chars: usize,
    /// 역방향: 현재 preedit이 있는지
    pub has_preedit: bool,
    /// 라이브 조합(word 모드) 여부 — 호출자가 `engine.is_word_mode()`를 매 키 check 직전에
    /// 반영한다. ATF 순/역방향이 결과의 `replace_composition`(조합 `SetText` 치환) 여부를
    /// 판정할 때 읽는다. 기본 `false`(음절 모드) → 기존 surrounding-text 삭제 경로 바이트 동일.
    pub word_mode: bool,
    /// 마지막 글자 키가 확정한 글자 수(`committed_chars` 에 이미 들어 있다). 그 키의 확정을 막고 교정하는
    /// 호출자가 문서에 실제로 있는 글자 수를 구할 때 쓴다.
    last_commit_chars: usize,
    /// 지금 조합 글자 수와 마지막 글쇠를 누르기 직전의 조합 글자 수. 홀로 남은 받침 뒤에 자음을 치면
    /// 조합이 두 글자(`ㄷㄴ`)로 보인다.
    preedit_chars: usize,
    preedit_chars_before_key: usize,
    /// 비운 뒤로 화면에 나간 확정문과 지금 조합. 시간이 지나 글쇠가 버려져도 글은 화면에 남는다.
    committed: String,
    preedit: String,
    /// 시간이 지나 버린 글쇠가 있다. 확정 글자 수에 남은 글쇠가 내지 않은 글이 섞여 있다.
    expired: bool,
    /// 마지막으로 키를 받은 때
    last_key: Option<Instant>,
    pub(super) word: WordState,
}

/// 모델 판정이 기억하는 낱말 상태. [`KeystrokeBuffer::clear`] 로 지워지지 않는다.
#[allow(clippy::struct_excessive_bools)] // 서로 묶이지 않는 표시들이다
#[derive(Default)]
pub(super) struct WordState {
    /// 이 낱말은 더 판정하지 않는다(이미 고쳤거나, 앞부분을 모른다). 낱말이 끝나면 풀린다.
    pub locked: bool,
    locked_at: Option<Instant>,
    /// 사용자가 되돌렸거나 되돌린 적이 있는 낱말이라 규칙 판정도 하지 않는다. 모델 판정은 `locked` 로 충분하다.
    pub left_as_typed: bool,
    /// 이 낱말을 일부러 안 고친다고 이미 알렸다
    told: bool,
    /// 사용자가 한/영을 바꾸고 바로 친 낱말이다. 고른 언어를 믿고, 끝까지 본 뒤 뚜렷할 때만 고친다.
    pub trusted: bool,
    /// 바로 앞 키가 지우기였다
    pub erased: bool,
    /// 잠긴 낱말의 갈래. 모르면 `None`
    pub kind: Option<Kind>,
    /// 앞 두 낱말의 갈래
    pub context: Context,
    /// 이 낱말의 앞부분을 영문으로 고쳤을 때 그 글쇠들. 뒤에 조사를 이어 쳤으면(`GUI는`) 낱말 끝에서 함께 본다.
    pub fixed_head: VecDeque<KeystrokeEntry>,
}

/// 친 글이 로그에 남지 않게 글쇠는 개수만 보인다.
impl fmt::Debug for KeystrokeBuffer {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("KeystrokeBuffer")
            .field("keys", &self.entries.len())
            .field("committed_chars", &self.committed_chars)
            .field("has_preedit", &self.has_preedit)
            .field("locked", &self.word.locked)
            .field("trusted", &self.word.trusted)
            .field("fixed_head_keys", &self.word.fixed_head.len())
            .finish_non_exhaustive()
    }
}

impl WordState {
    /// 낱말이 빈칸으로 끝났다. 갈래를 모르면 앞 낱말들의 기억을 그대로 둔다.
    pub fn finish(&mut self, kind: Option<Kind>) {
        let mut context = self.context;
        if kind.is_some() {
            context = [kind, context[0]];
        }
        *self = Self {
            context,
            ..Self::default()
        };
    }

    /// 「일부러 안 고침」은 낱말마다 한 번만 알린다.
    pub fn tell_once(&mut self, outcome: AtfOutcome) -> AtfOutcome {
        if !matches!(outcome, AtfOutcome::Suppressed(_)) {
            return outcome;
        }
        if std::mem::replace(&mut self.told, true) { AtfOutcome::NoMatch } else { outcome }
    }

    /// 이 낱말을 더 보지 않는다.
    pub fn lock(&mut self, kind: Option<Kind>) {
        self.locked = true;
        self.locked_at = Some(Instant::now());
        self.kind = kind;
        self.fixed_head.clear();
    }
}

impl Default for KeystrokeBuffer {
    fn default() -> Self {
        Self {
            entries: VecDeque::with_capacity(16),
            committed_chars: 0,
            has_preedit: false,
            word_mode: false,
            last_commit_chars: 0,
            preedit_chars: 0,
            preedit_chars_before_key: 0,
            committed: String::new(),
            preedit: String::new(),
            expired: false,
            last_key: None,
            word: WordState::default(),
        }
    }
}

impl KeystrokeBuffer {
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// 문자 키 추가. 비문자 키(Enter, Backspace 등)면 false 반환.
    /// 세벌식에서는 숫자/특수문자 키에도 자모가 할당되므로
    /// `is_character_key()` (알파벳+숫자+기호) 전체를 허용.
    pub fn push(&mut self, keycode: KeyCode, modifier: ModifierState) -> bool {
        if !keycode.is_character_key() {
            return false;
        }
        // Space는 단어 구분자이므로 버퍼에 넣지 않음
        if keycode == KeyCode::Space {
            return false;
        }

        self.last_commit_chars = 0;
        self.preedit_chars_before_key = self.preedit_chars;
        self.word.erased = false;
        self.note_key();
        self.entries.push_back(KeystrokeEntry {
            keycode,
            modifier,
            timestamp: Instant::now(),
        });
        true
    }

    /// 키를 받았다.
    pub(super) fn note_key(&mut self) {
        self.last_key = Some(Instant::now());
    }

    /// 앱이 입력 상태를 비웠다. `committed` 는 그때 조합하던 글이 확정됐는지다.
    ///
    /// 커서를 옮긴 것(앱 안 클릭)이면 글쇠를 버린다. 남겨 두면 다음 교정이 옮긴 자리의 글을 지운다. 키를 받은 직후라면
    /// 사람이 클릭한 것이 아니라 지우기·교체를 마친 앱이 스스로 보낸 것이다(GTK4 의 Backspace, XIM).
    pub fn note_reset(&mut self, committed: bool) {
        if self.last_key.is_none_or(|at| at.elapsed() > SELF_RESET_WINDOW) {
            self.forget();
        } else if committed {
            self.interrupt_word();
        }
    }

    /// 버퍼 초기화
    pub fn clear(&mut self) {
        self.entries.clear();
        self.committed_chars = 0;
        self.has_preedit = false;
        // word_mode 는 mode 상태(버퍼 내용 아님)지만, 호출자가 매 키 check 직전 재설정하므로
        // 여기선 안전 기본값(false)으로 되돌린다 — clear 후 미설정 경로가 stale true 를 읽어
        // replace_composition 을 잘못 켜는 일을 원천 차단(무회귀 방어).
        self.word_mode = false;
        self.last_commit_chars = 0;
        self.preedit_chars = 0;
        self.preedit_chars_before_key = 0;
        self.committed.clear();
        self.preedit.clear();
        self.expired = false;
    }

    /// 치던 낱말 한가운데서 글이 키 밖의 방법으로 바뀌었다(한자·모음 끌어오기·되돌리기 등). 글쇠를 버리고, 이 낱말의
    /// 나머지는 모델로 판정하지 않는다.
    pub fn interrupt_word(&mut self) {
        self.clear();
        self.word.lock(None);
    }

    /// 이 낱말은 끝까지 친 그대로 둔다.
    pub fn leave_as_typed(&mut self) {
        self.interrupt_word();
        self.word.left_as_typed = true;
    }

    /// 앱이 직접 글자를 지웠다. 몇 글자인지 몰라 이 낱말의 나머지는 판정하지 않는다.
    pub fn note_app_deletion(&mut self) {
        self.interrupt_word();
        self.word.erased = true;
    }

    /// 사용자가 한/영을 바꿨다. 고른 언어를 믿고 다음 낱말은 웬만해서는 고치지 않는다. 방금 지우고 바꿨으면 낱말을 처음부터 다시 치는
    /// 것으로 보고 평소대로 판정한다. 같은 교정이 되풀이되면 호출자가 그것을 보고 배운다(재트리거).
    pub fn note_mode_switch(&mut self) {
        let erased = self.word.erased;
        let mid_word = !erased && (self.word.locked || !self.is_empty());
        self.clear();
        self.word = WordState {
            context: self.word.context,
            trusted: !erased,
            ..WordState::default()
        };
        if mid_word {
            self.word.lock(Some(Kind::EnglishWithSuffix));
        }
    }

    /// [`super::check`] 가 권한 교정을 호출자가 문서에 넣지 않았다(되풀이라 억제했거나 앱이 거절했다). 화면은 친 그대로다.
    pub fn note_fix_dropped(&mut self) {
        self.clear();
        if self.word.locked {
            self.word.lock(None);
        } else {
            // 낱말 끝에서 권한 교정이라 갈래가 이미 문맥에 들어갔다.
            self.word.context = [self.word.context[1], None];
        }
    }

    /// 판정하지 않고 낱말을 끝낸다(상용구에 양보한 낱말 등).
    pub fn end_word(&mut self) {
        self.clear();
        self.word.finish(None);
    }

    /// 낱말과 앞 문맥을 모두 잊는다(줄바꿈·커서 이동·단축키 뒤).
    pub fn forget(&mut self) {
        self.clear();
        self.word = WordState::default();
    }

    /// 낱말 앞부분을 영문으로 고친 뒤 이어 친 글쇠까지 합친 낱말. 고친 적이 없거나 도중에 글이 바뀌었으면 `None`.
    pub(super) fn whole_fixed_word(&self) -> Option<Self> {
        if self.word.fixed_head.is_empty() || self.entries.is_empty() {
            return None;
        }
        Some(Self {
            entries: self
                .word
                .fixed_head
                .iter()
                .chain(&self.entries)
                .cloned()
                .collect(),
            word_mode: self.word_mode,
            word: WordState {
                context: self.word.context,
                ..WordState::default()
            },
            ..Self::default()
        })
    }

    /// 지금 글쇠들을 [`WordState::fixed_head`] 로 남긴다.
    pub(super) fn keep_fixed_head(&mut self) {
        self.word.fixed_head.clone_from(&self.entries);
    }

    /// 마지막 글자 키의 확정을 뺀, 그 키 앞까지 확정된 글자 수.
    #[must_use]
    pub fn committed_before_last_key(&self) -> usize {
        self.committed_chars.saturating_sub(self.last_commit_chars)
    }

    /// 마지막 키스트로크 엔트리를 1개 제거한다(Backspace 동기 축소용). 비어 있으면 false.
    ///
    /// TSF 보유 영문(`english_hold`) 라이브 조합에서 Backspace 가 들어오면, 보유 문자열과
    /// 키스트로크 버퍼 길이를 키당 1자로 함께 줄여(둘 다 -1) 순방향 교정의 `delete_chars`
    /// 매칭 불변식을 유지하기 위한 추가 API. 코어 조합/영문 처리 로직과는 무관.
    pub fn pop_last(&mut self) -> bool {
        self.word.erased = true;
        self.entries.pop_back().is_some()
    }

    /// 현재 키스트로크 수
    #[must_use]
    pub fn len(&self) -> usize {
        self.entries.len()
    }

    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// 엔트리를 Vec으로 복사해서 반환
    #[must_use]
    pub fn entries_vec(&self) -> Vec<KeystrokeEntry> {
        self.entries.iter().cloned().collect()
    }

    /// 시간 윈도우 밖의 오래된 엔트리 제거(규칙 판정). 방금 친 글쇠를 넣은 뒤에 부른다.
    pub fn expire(&mut self, time_window_ms: u32) {
        let now = Instant::now();
        let window = std::time::Duration::from_millis(u64::from(time_window_ms));
        // 낱말의 앞부분이 사라진 때. 그 뒤로 창보다 오래 쉬고 친 글쇠는 새 낱말이다.
        let mut cut = self.word.locked_at;
        while let Some(front) = self.entries.front() {
            if now.duration_since(front.timestamp) > window {
                cut = Some(front.timestamp);
                self.entries.pop_front();
                self.expired = true;
            } else {
                break;
            }
        }
        if let (Some(at), Some(front)) = (cut, self.entries.front()) {
            if front.timestamp.duration_since(at) > window {
                self.word = WordState::default();
            } else if !self.word.locked {
                self.word.lock(None);
                self.word.locked_at = Some(at);
            }
        }
    }

    /// 이웃한 글쇠 사이나 마지막 글쇠 뒤로 `window_ms` 넘게 쉰 적이 있는가.
    pub(super) fn paused(&self, window_ms: u32) -> bool {
        let window = std::time::Duration::from_millis(u64::from(window_ms));
        let times = self.entries.iter().map(|e| e.timestamp);
        let after = times.clone().skip(1).chain([Instant::now()]);
        times.zip(after).any(|(a, b)| b.duration_since(a) > window)
    }

    /// 버퍼의 keycode들을 지정된 영문 레이아웃 기준 ASCII 문자열로 변환
    #[must_use]
    pub fn to_ascii_string(&self, english_layout: &str) -> String {
        let mut s = String::with_capacity(self.entries.len());
        for entry in &self.entries {
            if let Some(c) = entry
                .keycode
                .to_char_for_layout(english_layout, entry.modifier.shift)
            {
                s.push(c);
            }
        }
        s
    }

    /// 여러 글쇠가 내는 글자가 섞여, [`Self::to_ascii_string`] 만으로는 누른 글쇠를 알 수 없는가.
    /// 교정은 글자열로 한글을 되짚으므로 이때 고치면 엉뚱한 글이 들어간다.
    pub(crate) fn has_ambiguous_key(&self, english_layout: &str) -> bool {
        let keymap = crate::keystroke::cached_english_keymap(english_layout);
        keymap.has_shared_chars()
            && self.entries.iter().any(|e| {
                keymap.get_char(e.keycode, e.modifier.shift).is_some_and(|c| keymap.is_shared(c))
            })
    }

    /// commit 발생 시 `committed_chars` 업데이트
    pub fn update_on_commit(&mut self, commit_str: &str) {
        self.last_commit_chars = commit_str.chars().count();
        self.committed_chars += self.last_commit_chars;
        self.committed.push_str(commit_str);
    }

    /// preedit 변경 시 `has_preedit` 업데이트
    pub fn update_on_preedit(&mut self, preedit_str: &str) {
        self.has_preedit = !preedit_str.is_empty();
        self.preedit_chars = preedit_str.chars().count();
        self.preedit.clear();
        self.preedit.push_str(preedit_str);
    }

    /// 글쇠가 버려진 적이 있는가.
    pub(super) fn has_expired_keys(&self) -> bool {
        self.expired
    }

    /// 화면의 글이 `word`(남은 글쇠를 한글로 읽은 글)로 끝나면, 그 가운데 확정된 글자 수.
    ///
    /// 앞 글자의 받침으로 붙었거나 조합이 앞 글까지 품고 있으면 낱말만 떼어 지울 수 없어 `None` 이다.
    pub(super) fn committed_part_of(&self, word: &str) -> Option<usize> {
        let committed = word.strip_suffix(self.preedit.as_str())?;
        self.committed.ends_with(committed).then(|| committed.chars().count())
    }

    /// 마지막 글쇠를 누르기 직전의 조합 글자 수
    #[must_use]
    pub fn preedit_chars_before_key(&self) -> usize {
        self.preedit_chars_before_key
    }
}
