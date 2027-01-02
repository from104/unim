//! 갈마들이 — 자판 명세 v5 `key_meta.<글쇠>.galma` (3-P3·신세벌식 등).
//!
//! 글쇠 하나가 조합 차례에 따라 모음도 받침도 된다. 규칙은
//! `docs/dev/architecture/LAYOUT_PROFILE_V5.md` §2 가 정한다.
//!
//! | 조합 중인 글 | 내는 자모 |
//! | --- | --- |
//! | 없음 | 배열 칸 |
//! | 첫소리만 | 모음 후보, 없으면 배열 칸 |
//! | 모음 있음, 받침 없음 | `jung_join` 이 앞 모음과 합쳐지면 그것 → 이중모음 우선 글쇠 뒤에서 합쳐지는 모음 후보 → (첫소리가 있으면) 받침 후보 → 배열 칸 |
//! | 받침 있음 | 겹받침이 되는 받침 후보, 아니면 배열 칸 |
//!
//! 지금 조합 상태만 보고 정한다. 따로 기억하는 것이 없어 ⌫ 뒤에도 남은 자모로 다시 판정된다.

use super::HangulInputContext;
use crate::hangul::jamo::JamoEnum;
use crate::keystroke::profile::GalmaAlt;
use crate::keystroke::KeyboardMap;

impl HangulInputContext {
    /// 지금 조합 상태에서 갈마들이 글쇠가 낼 자모. `normal` 은 배열 칸의 자모.
    pub(crate) fn resolve_galma(&mut self, g: &GalmaAlt, normal: Option<JamoEnum>) -> Option<JamoEnum> {
        let parse = |s: &Option<String>| {
            s.as_ref()
                .and_then(|s| s.chars().next())
                .and_then(|c| KeyboardMap::char_to_jamo(c, true))
        };
        let vowel = parse(&g.jung).or(normal).filter(JamoEnum::is_jung);
        let last = parse(&g.jong).or(normal).filter(JamoEnum::is_jong);
        let cho = self.composer.get_current_cho();

        if let Some(jong) = self.composer.get_current_jong() {
            return self.joining(JamoEnum::Jong(jong), last).or(normal);
        }
        let Some(jung) = self.composer.get_current_jung() else {
            return if cho.is_some() { vowel.or(normal) } else { normal };
        };

        // 이중모음을 허락할지는 조합기와 같이 첫 모음이 온 글쇠가 정한다(룰 A).
        let metas = self.composer.queued_metas();
        let head = self
            .composer
            .jamo_queue()
            .iter()
            .zip(metas)
            .find(|(j, _)| j.is_jung())
            .map(|(_, m)| m)
            .unwrap_or_default();
        if head.vowel_combine_head {
            let joined = self.joining(JamoEnum::Jung(jung), parse(&g.jung_join));
            if joined.is_some() {
                return joined;
            }
            if head.vowel_first {
                let joined = self.joining(JamoEnum::Jung(jung), vowel);
                if joined.is_some() {
                    return joined;
                }
            }
        }
        if cho.is_some() { last.or(normal) } else { normal }
    }

    /// `next` 가 `cur` 뒤에서 겹자모가 되면 `next`.
    fn joining(&self, cur: JamoEnum, next: Option<JamoEnum>) -> Option<JamoEnum> {
        next.filter(|n| self.composer.get_combined_jamo().contains_key(&(cur, *n)))
    }
}
