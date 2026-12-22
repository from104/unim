// composer_with_2bul.rs
//! 두벌식 한글 입력 방식의 조합 로직을 구현합니다.
//!
//! 0.2.0+: Rust const 자모 조합 테이블(`JUNG_COMBINATIONS` / `JONG_COMBINATIONS`)과
//! Lazy static `COMBINED_JAMO_2BUL`을 모두 제거. `new()`는 내장 v1 프로필
//! `ko_2bulstd`를 즉시 로드해 `new_with_profile`로 위임한다. 자모 조합 규칙의
//! 단일 source of truth는 `src/keystroke/keymap/ko_2bulstd.json`.

use crate::hangul::composer::BaseHangulComposer;
use crate::hangul::composer::CombinedJamoMap;
use crate::hangul::composer::HangulComposer;
use crate::hangul::composer::JamoMeta;
use crate::hangul::jamo::{Cho, JamoEnum, Jung, Jong};
use crate::hangul::HangulChar;

use std::collections::VecDeque;
use std::ops::ControlFlow;

// ============================================================================
// 2벌식 조합 규칙 검사 헬퍼
// ============================================================================

/// 2벌식 조합 규칙 위반 유형
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Compose2BulViolation {
    /// 초성 없이 [중성 → 종성] - 불가 (예: 'ㅏㄱ')
    JungThenJongWithoutCho,
    /// [종성 → 중성] - 도깨비불 현상으로 처리해야 함
    JongThenJung,
    /// 초성 없이 [중성 → 초성] - 분리해야 함 (예: 'ㅏ' + 'ㄱ')
    JungThenChoWithoutCho,
}

/// 현재 큐 상태에서 2벌식 규칙 위반 여부를 검사합니다.
///
/// # Returns
/// - `Some(위반유형)`: 규칙 위반 시
/// - `None`: 규칙 위반 없음, 조합 계속 가능
fn check_2bul_violation(base: &mut BaseHangulComposer) -> Option<Compose2BulViolation> {
    let queue = base.jamo_queue();
    if queue.is_empty() {
        return None;
    }

    let last = *queue.back().unwrap();
    let prev = if queue.len() > 1 {
        Some(queue[queue.len() - 2])
    } else {
        None
    };

    match (prev, last) {
        // 규칙 1: 초성 없이 중성 뒤에 종성
        (Some(p), l) if p.is_jung() && l.is_jong() && !base.is_filled_cho() => {
            Some(Compose2BulViolation::JungThenJongWithoutCho)
        }
        // 규칙 2: 종성 뒤에 중성 (도깨비불)
        (Some(p), l) if p.is_jong() && l.is_jung() => Some(Compose2BulViolation::JongThenJung),
        // 규칙 3: 초성 없이 중성 뒤에 초성
        (Some(p), l) if p.is_jung() && l.is_cho() && !base.is_filled_cho() => {
            Some(Compose2BulViolation::JungThenChoWithoutCho)
        }
        // 규칙 위반 없음
        _ => None,
    }
}

// ============================================================================
// HangulComposer2Bul 구현
// ============================================================================

/// 두벌식 한글 입력 방식의 조합 로직을 구현한 컴포저입니다.
///
/// # 특징
/// - 도깨비불 현상 처리: 종성 + 중성 입력 시 종성을 분리하여 새 글자의 초성으로 이동
/// - 초성→종성 변환: 초성+중성 상태에서 초성 입력 시 자동으로 종성으로 변환
#[derive(Debug, Default)]
pub struct HangulComposer2Bul {
    base_composer: BaseHangulComposer,
    /// `lone_jong_to_cho_before` 가 종성을 초성으로 바꾼 자음. 지우기로 큐가 그 초성 하나로
    /// 돌아오면 종성으로 되돌려, 키열을 처음부터 다시 넣는 단어 모드 지우기와 같은 상태를 만든다.
    lone_jong_cho: Option<Cho>,
}

impl HangulComposer2Bul {
    /// 새로운 `HangulComposer2Bul` 인스턴스를 생성합니다.
    ///
    /// 내장 v1 프로필 `ko_2bulstd`(자기 완결 JSON)를 로드해 `new_with_profile`에
    /// 위임한다. JSON은 `src/keystroke/keymap/ko_2bulstd.json`이 단일 source of
    /// truth이며, 빌드 시 `include_str!`로 임베드되므로 런타임 I/O 없음.
    ///
    /// # Panics
    ///
    /// 내장 `ko_2bulstd` 프로필이 깨졌을 때만 멈춘다(빌드에 박힌 JSON 이라 시험이 지킨다).
    #[must_use]
    pub fn new() -> Self {
        let profile = crate::keystroke::profile::load_builtin_profile("ko_2bulstd")
            .expect("builtin ko_2bulstd profile must always parse");
        Self::new_with_profile(&profile)
            .expect("builtin ko_2bulstd profile must always build a valid jamo map")
    }

    /// `LayoutProfile`에서 추출한 조합 규칙을 주입해 생성.
    ///
    /// 0.2.0+: 모든 입력 프로필은 v1. `combinations` + 활성 `rule_sets`가 반영된 맵을
    /// 주입한다. 한국어 프로필은 `combinations` 필수, 영문/기타는 빈 맵으로 시작.
    ///
    /// # Errors
    ///
    /// 실패하면 `crate::keystroke::profile::BuildError` 를 돌려준다.
    pub fn new_with_profile(
        profile: &crate::keystroke::profile::LayoutProfile,
    ) -> Result<Self, crate::keystroke::profile::BuildError> {
        let map = crate::keystroke::profile::build_combined_jamo_map(profile)?;
        let mut composer = HangulComposer2Bul {
            base_composer: BaseHangulComposer::new(),
            lone_jong_cho: None,
        };
        *composer.base_composer.combined_jamo() = map;
        Ok(composer)
    }

    /// 도깨비불 현상 처리
    ///
    /// 종성 다음에 중성이 입력되면:
    /// 1. 마지막 종성을 큐에서 제거
    /// 2. 현재까지의 글자를 완성
    /// 3. 제거된 종성을 초성으로 변환하여 새 글자 시작
    fn handle_dokkaebi_effect(&mut self, jamo: JamoEnum) -> ControlFlow<Option<char>> {
        let last_jamo = self.base_composer.jamo_queue().back().copied();

        if let Some(JamoEnum::Jong(jong)) = last_jamo {
            if jamo.is_jung() {
                // 평행 meta_queue도 동시 pop. 도깨비불 처리는 키 출처와 무관하므로
                // pop된 meta는 폐기.
                self.base_composer.pop_back_synced();
                let completed = self.force_compose_korean();

                if let Ok(new_cho) = jong.to_cho() {
                    self.add_jamo(JamoEnum::Cho(new_cho));
                    self.add_jamo(jamo);
                    return ControlFlow::Break(completed);
                }
            }
        }
        ControlFlow::Continue(())
    }

    /// 초성→종성 변환 처리
    ///
    /// 초성+중성이 채워진 상태에서 초성이 입력되면 종성으로 변환합니다.
    fn handle_cho_after_jung(&mut self, jamo: JamoEnum, meta: JamoMeta) -> ControlFlow<Option<char>> {
        if self.base_composer.is_filled_cho() && self.base_composer.is_filled_jung() {
            if let JamoEnum::Cho(cho) = jamo {
                if let Ok(jong) = cho.to_jong() {
                    return ControlFlow::Break(self.base_composer.add_jamo_with(
                        JamoEnum::Jong(jong),
                        meta,
                        compose_2bul,
                    ));
                }
            }
        }
        ControlFlow::Continue(())
    }

    /// 홀로 남은 종성 뒤 초성이 그 자음과 초성 조합을 이루면 종성을 초성으로 바꾼다.
    ///
    /// 받침 뒤 자음이 겹받침으로 붙지 못하면 앞 음절이 확정되고 그 자음은 종성인 채로 큐에
    /// 홀로 남는다(표준 두벌식의 `한` + `ㄹㅌ` 홀로 자모쌍은 이 상태를 일부러 유지한다).
    /// 순아래 두벌식처럼 초성 조합(ㄱ+ㄱ=ㄲ)이 있는 자판에서는 그 종성이 초성이어야 다음 초성과
    /// 묶인다. 바꾸지 않으면 `강` 뒤 `ㄱㄱㅗ` 가 `강꼬` 가 아니라 `강ㄱ고` 가 된다.
    /// 초성 조합이 없으면 아무것도 바꾸지 않는다. 메타는 유지한다.
    fn lone_jong_to_cho_before(&mut self, jamo: JamoEnum) {
        let JamoEnum::Cho(next) = jamo else {
            return;
        };
        let queue = self.base_composer.jamo_queue();
        let (1, Some(JamoEnum::Jong(jong))) = (queue.len(), queue.front().copied()) else {
            return;
        };
        let Ok(cho) = jong.to_cho() else {
            return;
        };
        let pair = (JamoEnum::Cho(cho), JamoEnum::Cho(next));
        if !matches!(self.base_composer.combined_jamo().get(&pair), Some(JamoEnum::Cho(_))) {
            return;
        }
        let meta = self.base_composer.last_queued_meta().unwrap_or_default();
        self.base_composer.pop_back_synced();
        self.base_composer.push_back_synced(JamoEnum::Cho(cho), meta);
        self.base_composer.clear();
        compose_2bul(&mut self.base_composer);
        self.lone_jong_cho = Some(cho);
    }

    /// 지우기 뒤 큐가 `lone_jong_to_cho_before` 가 바꾼 초성 하나만 남았으면 종성으로 되돌린다.
    fn restore_lone_jong_after_remove(&mut self) {
        let Some(cho) = self.lone_jong_cho else {
            return;
        };
        let queue = self.base_composer.jamo_queue();
        match (queue.len(), queue.front().copied()) {
            (0, _) => self.lone_jong_cho = None,
            (1, Some(JamoEnum::Cho(c))) if c == cho => {
                self.lone_jong_cho = None;
                let Ok(jong) = cho.to_jong() else {
                    return;
                };
                let meta = self.base_composer.last_queued_meta().unwrap_or_default();
                self.base_composer.pop_back_synced();
                self.base_composer.push_back_synced(JamoEnum::Jong(jong), meta);
                self.base_composer.clear();
                compose_2bul(&mut self.base_composer);
            }
            _ => {}
        }
    }

    /// 새 음절이 시작되면(앞 음절 확정) 바꾼 초성 기록은 더 이상 큐 맨 앞을 가리키지 않는다.
    fn forget_lone_jong_if_split(&mut self, completed: Option<char>) -> Option<char> {
        if completed.is_some() {
            self.lone_jong_cho = None;
        }
        completed
    }
}

/// 두벌식 조합 시도: 빈 큐는 비우고, 두벌식 규칙 위반이면 실패, 아니면 기본 조합.
fn compose_2bul(base: &mut BaseHangulComposer) -> bool {
    if base.jamo_queue().is_empty() {
        base.clear();
        return true;
    }
    if check_2bul_violation(base).is_some() {
        return false;
    }
    base.compose_korean()
}

impl HangulComposer for HangulComposer2Bul {
    fn add_jamo(&mut self, jamo: JamoEnum) -> Option<char> {
        if !self.base_composer.is_valid_jamo(&jamo) {
            return None;
        }

        // 0. 홀로 남은 종성 + 초성 조합 → 종성을 초성으로
        self.lone_jong_to_cho_before(jamo);

        // 1. 초성+중성 상태에서 초성 → 종성 변환
        if let ControlFlow::Break(result) = self.handle_cho_after_jung(jamo, JamoMeta::default()) {
            return self.forget_lone_jong_if_split(result);
        }

        // 2. 도깨비불 현상 처리
        if let ControlFlow::Break(result) = self.handle_dokkaebi_effect(jamo) {
            return self.forget_lone_jong_if_split(result);
        }

        // 3. 조합 규칙 검사를 포함한 자모 추가 (default meta — 두벌식은 룰 A 미적용 자판이므로
        //    모든 ㅗ/ㅜ가 결합 가능. press_key가 process_jamo_with_meta로 들어오면
        //    `add_jamo_with_meta` override가 받은 meta를 사용한다.)
        let completed = self
            .base_composer
            .add_jamo_with(jamo, JamoMeta::default(), compose_2bul);
        self.forget_lone_jong_if_split(completed)
    }

    fn add_jamo_with_meta(&mut self, jamo: JamoEnum, meta: JamoMeta) -> Option<char> {
        if !self.base_composer.is_valid_jamo(&jamo) {
            return None;
        }

        self.lone_jong_to_cho_before(jamo);

        // 초성→종성 변환은 받은 meta 를 그대로 싣는다. 도깨비불은 옮겨 간 초성과 들어온 모음을
        // default meta 로 다시 넣는다(기존 동작).
        if let ControlFlow::Break(result) = self.handle_cho_after_jung(jamo, meta) {
            return self.forget_lone_jong_if_split(result);
        }
        if let ControlFlow::Break(result) = self.handle_dokkaebi_effect(jamo) {
            return self.forget_lone_jong_if_split(result);
        }

        let completed = self.base_composer.add_jamo_with(jamo, meta, compose_2bul);
        self.forget_lone_jong_if_split(completed)
    }

    fn remove_jamo(&mut self) -> Option<JamoEnum> {
        let removed = self.base_composer.remove_jamo();
        self.restore_lone_jong_after_remove();
        removed
    }

    fn compose_korean(&mut self) -> bool {
        if self.base_composer.jamo_queue().is_empty() {
            self.base_composer.clear();
            return true;
        }

        if check_2bul_violation(&mut self.base_composer).is_some() {
            return false;
        }

        self.base_composer.compose_korean()
    }

    fn force_compose_korean(&mut self) -> Option<char> {
        self.lone_jong_cho = None;
        self.base_composer.force_compose_korean()
    }

    fn is_compose(&self) -> bool {
        self.base_composer.is_compose()
    }

    fn is_new_syllable(&self) -> bool {
        self.base_composer.is_new_syllable()
    }

    fn compose_cho(&mut self) -> bool {
        self.base_composer.compose_cho()
    }

    fn compose_jung(&mut self) -> bool {
        self.base_composer.compose_jung()
    }

    fn compose_jong(&mut self) -> bool {
        self.base_composer.compose_jong()
    }

    fn clear_jamo(&mut self) {
        self.lone_jong_cho = None;
        self.base_composer.clear_jamo();
    }

    fn get_current_cho(&self) -> Option<Cho> {
        self.base_composer.get_current_cho()
    }

    fn get_current_jung(&self) -> Option<Jung> {
        self.base_composer.get_current_jung()
    }

    fn get_current_jong(&self) -> Option<Jong> {
        self.base_composer.get_current_jong()
    }

    fn set_current_cho(&mut self, cho: Option<Cho>) -> bool {
        self.base_composer.set_current_cho(cho)
    }

    fn set_current_jung(&mut self, jung: Option<Jung>) -> bool {
        self.base_composer.set_current_jung(jung)
    }

    fn set_current_jong(&mut self, jong: Option<Jong>) -> bool {
        self.base_composer.set_current_jong(jong)
    }

    fn get_combined_jamo(&self) -> &CombinedJamoMap {
        self.base_composer.get_combined_jamo()
    }

    fn jamo_queue(&mut self) -> &mut VecDeque<JamoEnum> {
        self.base_composer.jamo_queue()
    }

    fn last_queued_meta(&self) -> Option<JamoMeta> {
        self.base_composer.last_queued_meta()
    }

    fn queued_metas(&self) -> Vec<JamoMeta> {
        self.base_composer.queued_metas()
    }

    fn last_jamo_queue(&mut self) -> &mut VecDeque<JamoEnum> {
        self.base_composer.last_jamo_queue()
    }

    fn combined_jamo(&mut self) -> &mut CombinedJamoMap {
        self.base_composer.combined_jamo()
    }

    fn current_korean(&mut self) -> &mut HangulChar {
        self.base_composer.current_korean()
    }

    fn push_back_synced(&mut self, jamo: JamoEnum, meta: JamoMeta) {
        self.base_composer.push_back_synced(jamo, meta);
    }

    fn clear_queues_synced(&mut self) {
        self.lone_jong_cho = None;
        self.base_composer.clear_queues_synced();
    }
}


#[cfg(test)]
mod tests {
    use super::*;

    // === 복모음 조합 테스트 ===

    #[test]
    fn test_2bul_jung_combination_wa() {
        // ㅗ + ㅏ = ㅘ → 과
        let mut c = HangulComposer2Bul::new();
        c.add_jamo(JamoEnum::Cho(Cho::G));
        c.add_jamo(JamoEnum::Jung(Jung::O));
        c.add_jamo(JamoEnum::Jung(Jung::A));
        assert_eq!(c.get_current_jung(), Some(Jung::Wa));
    }

    #[test]
    fn test_2bul_jung_combination_wae() {
        // ㅗ + ㅐ = ㅙ
        let mut c = HangulComposer2Bul::new();
        c.add_jamo(JamoEnum::Cho(Cho::G));
        c.add_jamo(JamoEnum::Jung(Jung::O));
        c.add_jamo(JamoEnum::Jung(Jung::Ae));
        assert_eq!(c.get_current_jung(), Some(Jung::Wae));
    }

    #[test]
    fn test_2bul_jung_combination_oe() {
        // ㅗ + ㅣ = ㅚ
        let mut c = HangulComposer2Bul::new();
        c.add_jamo(JamoEnum::Cho(Cho::G));
        c.add_jamo(JamoEnum::Jung(Jung::O));
        c.add_jamo(JamoEnum::Jung(Jung::I));
        assert_eq!(c.get_current_jung(), Some(Jung::Oe));
    }

    #[test]
    fn test_2bul_jung_combination_weo() {
        // ㅜ + ㅓ = ㅝ
        let mut c = HangulComposer2Bul::new();
        c.add_jamo(JamoEnum::Cho(Cho::G));
        c.add_jamo(JamoEnum::Jung(Jung::U));
        c.add_jamo(JamoEnum::Jung(Jung::Eo));
        assert_eq!(c.get_current_jung(), Some(Jung::Weo));
    }

    #[test]
    fn test_2bul_jung_combination_we() {
        // ㅜ + ㅔ = ㅞ
        let mut c = HangulComposer2Bul::new();
        c.add_jamo(JamoEnum::Cho(Cho::G));
        c.add_jamo(JamoEnum::Jung(Jung::U));
        c.add_jamo(JamoEnum::Jung(Jung::E));
        assert_eq!(c.get_current_jung(), Some(Jung::We));
    }

    #[test]
    fn test_2bul_jung_combination_wi() {
        // ㅜ + ㅣ = ㅟ
        let mut c = HangulComposer2Bul::new();
        c.add_jamo(JamoEnum::Cho(Cho::G));
        c.add_jamo(JamoEnum::Jung(Jung::U));
        c.add_jamo(JamoEnum::Jung(Jung::I));
        assert_eq!(c.get_current_jung(), Some(Jung::Wi));
    }

    #[test]
    fn test_2bul_jung_combination_yi() {
        // ㅡ + ㅣ = ㅢ
        let mut c = HangulComposer2Bul::new();
        c.add_jamo(JamoEnum::Cho(Cho::G));
        c.add_jamo(JamoEnum::Jung(Jung::Eu));
        c.add_jamo(JamoEnum::Jung(Jung::I));
        assert_eq!(c.get_current_jung(), Some(Jung::Yi));
    }

    #[test]
    fn test_2bul_jung_invalid_combination() {
        // ㅏ + ㅓ → 조합 불가 → 음절 분리
        let mut c = HangulComposer2Bul::new();
        c.add_jamo(JamoEnum::Cho(Cho::G));
        c.add_jamo(JamoEnum::Jung(Jung::A));
        let committed = c.add_jamo(JamoEnum::Jung(Jung::Eo));
        // 가 커밋 후 새 음절 시작
        assert!(committed.is_some());
        assert_eq!(committed.unwrap(), '가');
    }

    // === 겹받침 조합 테스트 ===

    #[test]
    fn test_2bul_jong_combination_gs() {
        // ㄱ + ㅅ = ㄳ (종성)
        let mut c = HangulComposer2Bul::new();
        c.add_jamo(JamoEnum::Cho(Cho::G));
        c.add_jamo(JamoEnum::Jung(Jung::A));
        c.add_jamo(JamoEnum::Cho(Cho::G)); // → 종성 ㄱ
        c.add_jamo(JamoEnum::Cho(Cho::S)); // → 겹받침 ㄳ
        assert_eq!(c.get_current_jong(), Some(Jong::GiyeokSiot));
    }

    #[test]
    fn test_2bul_jong_combination_nj() {
        // ㄴ + ㅈ = ㄵ
        let mut c = HangulComposer2Bul::new();
        c.add_jamo(JamoEnum::Cho(Cho::G));
        c.add_jamo(JamoEnum::Jung(Jung::A));
        c.add_jamo(JamoEnum::Cho(Cho::N));
        c.add_jamo(JamoEnum::Cho(Cho::J));
        assert_eq!(c.get_current_jong(), Some(Jong::NieunJieut));
    }

    #[test]
    fn test_2bul_jong_combination_rieul_variants() {
        // ㄹ + ㄱ = ㄺ
        let mut c = HangulComposer2Bul::new();
        c.add_jamo(JamoEnum::Cho(Cho::G));
        c.add_jamo(JamoEnum::Jung(Jung::A));
        c.add_jamo(JamoEnum::Cho(Cho::R));
        c.add_jamo(JamoEnum::Cho(Cho::G));
        assert_eq!(c.get_current_jong(), Some(Jong::RieulGiyeok));

        // ㄹ + ㅂ = ㄼ
        let mut c = HangulComposer2Bul::new();
        c.add_jamo(JamoEnum::Cho(Cho::G));
        c.add_jamo(JamoEnum::Jung(Jung::A));
        c.add_jamo(JamoEnum::Cho(Cho::R));
        c.add_jamo(JamoEnum::Cho(Cho::B));
        assert_eq!(c.get_current_jong(), Some(Jong::RieulBieup));

        // ㄹ + ㅎ = ㅀ
        let mut c = HangulComposer2Bul::new();
        c.add_jamo(JamoEnum::Cho(Cho::G));
        c.add_jamo(JamoEnum::Jung(Jung::A));
        c.add_jamo(JamoEnum::Cho(Cho::R));
        c.add_jamo(JamoEnum::Cho(Cho::H));
        assert_eq!(c.get_current_jong(), Some(Jong::RieulHieuh));
    }

    #[test]
    fn test_2bul_jong_combination_bs() {
        // ㅂ + ㅅ = ㅄ
        let mut c = HangulComposer2Bul::new();
        c.add_jamo(JamoEnum::Cho(Cho::G));
        c.add_jamo(JamoEnum::Jung(Jung::A));
        c.add_jamo(JamoEnum::Cho(Cho::B));
        c.add_jamo(JamoEnum::Cho(Cho::S));
        assert_eq!(c.get_current_jong(), Some(Jong::BieupSiot));
    }

    #[test]
    fn test_2bul_jong_invalid_combination() {
        // ㄱ + ㄴ → 겹받침 불가 → 새 음절
        let mut c = HangulComposer2Bul::new();
        c.add_jamo(JamoEnum::Cho(Cho::G));
        c.add_jamo(JamoEnum::Jung(Jung::A));
        c.add_jamo(JamoEnum::Cho(Cho::G)); // 종성 ㄱ
        let committed = c.add_jamo(JamoEnum::Cho(Cho::N)); // 조합 불가
        assert!(committed.is_some());
        assert_eq!(committed.unwrap(), '각');
    }

    // === 도깨비불 현상 테스트 ===

    #[test]
    fn test_2bul_dokkaebi_basic() {
        // 각 + ㅏ → 가 + 가
        let mut c = HangulComposer2Bul::new();
        c.add_jamo(JamoEnum::Cho(Cho::G));
        c.add_jamo(JamoEnum::Jung(Jung::A));
        c.add_jamo(JamoEnum::Cho(Cho::G)); // 각
        let committed = c.add_jamo(JamoEnum::Jung(Jung::A)); // 도깨비불
        assert_eq!(committed, Some('가'));
        assert_eq!(c.get_current_cho(), Some(Cho::G));
        assert_eq!(c.get_current_jung(), Some(Jung::A));
    }

    #[test]
    fn test_2bul_dokkaebi_with_double_jong() {
        // 갈 + ㄱ = 갈ㄱ(ㄺ), 갈ㄱ + ㅏ → 갈 + 가
        let mut c = HangulComposer2Bul::new();
        c.add_jamo(JamoEnum::Cho(Cho::G));
        c.add_jamo(JamoEnum::Jung(Jung::A));
        c.add_jamo(JamoEnum::Cho(Cho::R)); // 갈
        c.add_jamo(JamoEnum::Cho(Cho::G)); // 갈ㄱ(ㄺ)
        assert_eq!(c.get_current_jong(), Some(Jong::RieulGiyeok));
        let committed = c.add_jamo(JamoEnum::Jung(Jung::A)); // 도깨비불
        assert_eq!(committed, Some('갈'));
        assert_eq!(c.get_current_cho(), Some(Cho::G));
        assert_eq!(c.get_current_jung(), Some(Jung::A));
    }

    // === 초성→종성 자동 변환 테스트 ===

    #[test]
    fn test_2bul_cho_to_jong_conversion() {
        // 가 + ㄱ(초성) → 각(종성으로 변환)
        let mut c = HangulComposer2Bul::new();
        c.add_jamo(JamoEnum::Cho(Cho::G));
        c.add_jamo(JamoEnum::Jung(Jung::A));
        let committed = c.add_jamo(JamoEnum::Cho(Cho::G));
        assert!(committed.is_none()); // 커밋 없이 종성으로 들어감
        assert_eq!(c.get_current_jong(), Some(Jong::Giyeok));
    }

    // === 중성만 입력 (초성 없이) ===

    #[test]
    fn test_2bul_jung_only() {
        let mut c = HangulComposer2Bul::new();
        c.add_jamo(JamoEnum::Jung(Jung::A));
        assert_eq!(c.get_current_jung(), Some(Jung::A));
        assert_eq!(c.get_current_cho(), None);
    }

    #[test]
    fn test_2bul_jung_then_cho_without_cho() {
        // ㅏ + ㄱ → 'ㅏ' 분리 후 새 음절 'ㄱ'
        let mut c = HangulComposer2Bul::new();
        c.add_jamo(JamoEnum::Jung(Jung::A));
        let committed = c.add_jamo(JamoEnum::Cho(Cho::G));
        assert!(committed.is_some()); // ㅏ 커밋
        assert_eq!(c.get_current_cho(), Some(Cho::G));
    }

    // === Special 문자 입력 무시 ===

    #[test]
    fn test_2bul_special_jamo_ignored() {
        let mut c = HangulComposer2Bul::new();
        let result = c.add_jamo(JamoEnum::Special('!'));
        assert!(result.is_none());
        assert!(!c.is_compose());
    }

    // === Force compose 테스트 ===

    #[test]
    fn test_2bul_force_compose() {
        let mut c = HangulComposer2Bul::new();
        c.add_jamo(JamoEnum::Cho(Cho::H));
        c.add_jamo(JamoEnum::Jung(Jung::A));
        c.add_jamo(JamoEnum::Cho(Cho::N)); // 한
        let ch = c.force_compose_korean();
        assert_eq!(ch, Some('한'));
        assert!(!c.is_compose());
    }

    // === 같은 초성 반복 (조합 규칙 없는 쌍) ===

    #[test]
    fn test_2bul_cho_repeat_emits_compat() {
        // 두벌식 ko_2bulstd는 cho combinations이 비어 있으므로 ㄱ+ㄱ는 분리 경로.
        // incomplete syllable(cho 단독)도 호환자모 'ㄱ'로 commit 흘려보내야
        // GTK/Qt frontend가 preedit dedup 없이 두 번째 'ㄱ'을 표시할 수 있다.
        let mut c = HangulComposer2Bul::new();
        let first = c.add_jamo(JamoEnum::Cho(Cho::G));
        assert_eq!(first, None);
        let second = c.add_jamo(JamoEnum::Cho(Cho::G));
        assert_eq!(second, Some('ㄱ'));
        assert_eq!(c.get_current_cho(), Some(Cho::G));
    }

    #[test]
    fn test_2bul_cho_repeat_nieun() {
        // ㄴ+ㄴ도 동일 — 두벌식에 cho 조합 규칙이 없다.
        let mut c = HangulComposer2Bul::new();
        assert_eq!(c.add_jamo(JamoEnum::Cho(Cho::N)), None);
        assert_eq!(c.add_jamo(JamoEnum::Cho(Cho::N)), Some('ㄴ'));
        assert_eq!(c.get_current_cho(), Some(Cho::N));
    }

    // === 연속 음절 테스트 ===

    #[test]
    fn test_2bul_continuous_syllables() {
        // 한글 입력: ㅎㅏㄴㄱㅡㄹ → 한글
        let mut c = HangulComposer2Bul::new();
        c.add_jamo(JamoEnum::Cho(Cho::H));
        c.add_jamo(JamoEnum::Jung(Jung::A));
        c.add_jamo(JamoEnum::Cho(Cho::N)); // 한
        let committed1 = c.add_jamo(JamoEnum::Cho(Cho::G)); // 한 + ㄱ → 새 음절
        assert_eq!(committed1, Some('한'));
        c.add_jamo(JamoEnum::Jung(Jung::Eu)); // 그
        c.add_jamo(JamoEnum::Cho(Cho::R)); // 글
        let ch = c.force_compose_korean();
        assert_eq!(ch, Some('글'));
    }
}