//! `AutoTypeFix` 모듈
//!
//! 키스트로크 버퍼 기반 실시간 한영 오타 자동 교정.
//!
//! - 순방향 (영어모드→한글): keycode → 한글 조합 시뮬 → 완성 음절 수 기준 트리거
//! - 역방향 (한글모드→영문): keycode → 영문 복원 → 사전 매칭 + 길이 기준 트리거
//!
//! 트리거 시: 화면의 기존 문자를 삭제하고 교정 결과를 commit.

use std::collections::HashSet;

use std::sync::LazyLock;

use crate::keycode::{KeyCode, ModifierState};

mod buffer;
mod dictionary;
mod forward;
mod reverse;

#[cfg(test)]
mod tests;

pub use buffer::{KeystrokeBuffer, KeystrokeEntry};
pub use dictionary::{count_korean_syllables, dictionary_contains};
pub use forward::{
    check_forward, check_forward_boundary_outcome, check_forward_boundary_outcome_for_config,
    check_forward_for_config, check_forward_outcome, check_forward_outcome_for_config,
};
pub use reverse::{check_reverse, check_reverse_outcome};

/// 영어 사전 (`include_str`! 임베드)
static ENGLISH_WORDS: &str = include_str!("../data/english_words.txt");

/// 영어 사전 `HashSet` (lazy 초기화)
pub(crate) static DICTIONARY: LazyLock<HashSet<&'static str>> = LazyLock::new(|| {
    ENGLISH_WORDS
        .lines()
        .filter(|line| !line.is_empty())
        .collect()
});

/// `AutoTypeFix` 교정 결과
///
/// `Debug` 는 수동 구현이다 — `commit_text`·`corrected`·`original`·`replay_keys` 는 사용자가
/// 친 텍스트(비밀번호 오입력 포함)라 `{:?}` 로 로그·패닉 메시지에 새면 안 된다(`NOTIFY_SPEC` §2.3).
/// 글자 수·불리언만 찍는다.
#[derive(Clone, PartialEq)]
pub struct AutoTypeFixResult {
    /// 삭제할 화면 글자 수
    pub delete_chars: u32,
    /// 시그널로 commit할 텍스트 (마지막 음절 제외)
    pub commit_text: String,
    /// 전체 교정 텍스트 (되돌리기용)
    pub corrected: String,
    /// 원래 텍스트 (되돌리기용)
    pub original: String,
    /// preedit을 비워야 하는지
    pub clear_preedit: bool,
    /// 마지막 음절을 replay할 키스트로크 (순방향: 엔진에 다시 입력하여 preedit 생성)
    pub replay_keys: Vec<(KeyCode, ModifierState)>,
    /// 진행 중 조합(preedit/보유 영문) 자체를 교정 결과로 치환해야 하는지.
    ///
    /// `KeystrokeBuffer::word_mode`(호출자가 `engine.is_word_mode()` 로 설정)가 켜진
    /// 라이브 조합에서만 `true`. 순방향은 word 모드면 `true`(보유 영문 라이브 조합),
    /// 역방향은 `word_mode && committed_chars == 0`(committed=0 단일 라이브 조합)일 때만
    /// `true`. 이때 프런트(Windows TSF)는 surrounding-text 삭제(비협조앱 차단·synth 강등)
    /// 대신 조합 `SetText`(`update_composition`/`end_composition_with_text`)로 치환한다.
    /// `false`(음절 모드/committed 섞임)면 기존 삭제 경로와 바이트 동일 — 무회귀 불변식.
    pub replace_composition: bool,
    /// 단어 경계(Space) 판정이 낸 교정인지. `true` 면 `commit_text == corrected`(단어 전체)이고
    /// `replay_keys` 는 비어 있다 — 마지막 음절을 조합으로 이어 가지 않고 확정한다. 경계 키
    /// (공백)는 이 결과에 들어 있지 않으므로 호출자가 교정 텍스트 뒤에 붙여야 한다.
    pub at_boundary: bool,
}

impl std::fmt::Debug for AutoTypeFixResult {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("AutoTypeFixResult")
            .field("delete_chars", &self.delete_chars)
            .field("commit_text_chars", &self.commit_text.chars().count())
            .field("corrected_chars", &self.corrected.chars().count())
            .field("original_chars", &self.original.chars().count())
            .field("clear_preedit", &self.clear_preedit)
            .field("replay_keys_len", &self.replay_keys.len())
            .field("replace_composition", &self.replace_composition)
            .field("at_boundary", &self.at_boundary)
            .finish()
    }
}

/// ATF 감지 판정 3분: 교정 / 억제(사유) / 미해당.
///
/// 억제는 "교정할 만했으나 학습 규칙이 막은" 경우만이다. 방향 꺼짐·버퍼 짧음·영어 사전
/// 적중 등 단순 "해당 없음"은 [`AtfOutcome::NoMatch`] — 알림 대상이 아니다.
///
/// `Debug` 는 `Fix` 안의 [`AutoTypeFixResult`] 수동 `Debug`(길이만)를 그대로 쓰므로 텍스트가 새지 않는다.
#[derive(Debug)]
pub enum AtfOutcome {
    Fix(AutoTypeFixResult),
    Suppressed(AtfSuppressReason),
    NoMatch,
}

/// ATF 교정이 억제된 사유.
#[non_exhaustive]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AtfSuppressReason {
    /// 학습형 블랙리스트(Tentative|Confirmed) 적중.
    Blacklist,
}

impl AtfOutcome {
    /// 교정 결과만 꺼낸다 (억제·미해당은 `None`).
    #[must_use]
    pub fn into_fix(self) -> Option<AutoTypeFixResult> {
        match self {
            AtfOutcome::Fix(fix) => Some(fix),
            _ => None,
        }
    }

    /// 억제 사유 (억제가 아니면 `None`).
    #[must_use]
    pub fn suppressed(&self) -> Option<AtfSuppressReason> {
        match self {
            AtfOutcome::Suppressed(reason) => Some(*reason),
            _ => None,
        }
    }
}
