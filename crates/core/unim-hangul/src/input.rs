//! 자판 하나를 골라 글쇠를 받는 입력 문맥.

use std::fmt;

use crate::hangul::input_context::{ComposerType, HangulInputContext};
use crate::hangul::jamo::JamoEnum;
use crate::keystroke::profile::{
    BuildError, ContextCondition, InheritError, KeyMeta, MoachigiSpec, ProfileRegistry, resolve_inherits,
};
use crate::keystroke::{KeyboardMap, ResolvedKoreanKeymap, resolve_korean_keymap_with_rules};

/// 자판이 정해 둔 값을 바꾸는 선택. 기본값은 자판에 적힌 그대로다.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InputOptions {
    /// 켤 규칙 세트. `None` 이면 자판의 기본값, 빈 목록이면 모두 끈다.
    pub active_rule_sets: Option<Vec<String>>,
    /// 모아치기 자판에서 자모를 거꾸로 쳐도 결합한다.
    pub bidirectional_combine: bool,
    /// 모아치기 자판에서 함께 누른 것으로 볼 시간. 0 이면 쓰지 않는다. 시간은 부르는 쪽이 잰다.
    pub chord_window_ms: u16,
    /// 모음 끌어오기에서 같은 모음을 세 번째 치면 되돌린다.
    pub vowel_pull_stretch_cancel: bool,
    /// 홀로 쌍자음 풀어쓰기. `None` 이면 자판의 값.
    pub unpack_lone_double: Option<bool>,
}

impl Default for InputOptions {
    fn default() -> Self {
        Self {
            active_rule_sets: None,
            bidirectional_combine: false,
            chord_window_ms: 0,
            vowel_pull_stretch_cancel: true,
            unpack_lone_double: None,
        }
    }
}

/// 자판을 쓸 수 없는 까닭.
#[derive(Debug)]
pub enum LayoutError {
    NotFound,
    Inherit(InheritError),
    Build(BuildError),
}

impl fmt::Display for LayoutError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NotFound => f.write_str("자판을 찾지 못함"),
            Self::Inherit(e) => write!(f, "상속 해석·검증 실패: {e}"),
            Self::Build(e) => write!(f, "조합기 만들기 실패: {e:?}"),
        }
    }
}

impl std::error::Error for LayoutError {}

/// 자판 이름과 선택으로 조합 문맥을 만든다.
///
/// # Errors
/// 자판이 없거나 명세가 잘못되었으면 [`LayoutError`].
pub fn context_for_layout(
    registry: &ProfileRegistry,
    name: &str,
    options: &InputOptions,
) -> Result<HangulInputContext, LayoutError> {
    let raw = registry.find_raw(name).ok_or(LayoutError::NotFound)?;
    let mut profile = resolve_inherits(&raw, registry).map_err(LayoutError::Inherit)?;
    if let Some(list) = &options.active_rule_sets {
        profile.active_rule_sets = Some(list.clone());
    }
    // 자판 파일의 모아치기 값은 지원 여부만 뜻하고, 켜는 값은 선택에서 온다.
    if profile.moachigi.is_some() {
        profile.moachigi = Some(MoachigiSpec {
            bidirectional_combine: options.bidirectional_combine,
            chord_window_ms: options.chord_window_ms,
        });
    }
    let mut context = HangulInputContext::new_with_profile(&profile).map_err(LayoutError::Build)?;
    context.set_vowel_pull_stretch_cancel(options.vowel_pull_stretch_cancel);
    context.set_unpack_lone_double_override(options.unpack_lone_double);
    Ok(context)
}

/// 룰 B (`key_meta.context_alt`) 의 `to` 한 글자를 **이 자판이 그 키로 내는 자모**로 해석한다.
///
/// `to` 는 호환 자모(`ㅅ`)로 적히는 경우가 많아 역할(초성/종성)이 글자에 없다. 자판 종류와 그 키의
/// 평소 자모(`normal`)로 가른다.
/// - 두벌식: 종성 키가 따로 없고 조합기가 초성→종성을 정하므로 자음은 초성이다
///   (명시 종성 자모가 오면 같은 자음의 초성으로 바꾼다).
/// - 세벌식: 그 키가 평소 **종성**을 내는 키면 자음 `to` 는 종성이다(초성·종성이 서로 다른 키에 있으므로
///   종성 키 자리를 이어받는다). 평소 초성·중성 키면 호환 자음은 초성, 명시 종성 자모는 종성.
///
/// `to` 가 한 글자가 아니거나 자모가 아니면 `None` — 호출자가 키맵의 평소 자모를 쓴다.
#[must_use]
pub fn resolve_context_alt_jamo(
    to: &str,
    composer_type: ComposerType,
    normal: Option<JamoEnum>,
) -> Option<JamoEnum> {
    let mut chars = to.chars();
    let (t, None) = (chars.next()?, chars.next()) else {
        return None;
    };
    let jamo = KeyboardMap::char_to_jamo(t, true)
        .filter(|j| !matches!(j, JamoEnum::Special(_)))?;
    Some(match (composer_type, jamo) {
        (ComposerType::TwoBul, JamoEnum::Jong(jg)) => {
            jg.to_cho().map_or(jamo, JamoEnum::Cho)
        }
        (ComposerType::ThreeBul, JamoEnum::Cho(c)) if matches!(normal, Some(JamoEnum::Jong(_))) => {
            c.to_jong().map_or(jamo, JamoEnum::Jong)
        }
        _ => jamo,
    })
}

/// 글쇠를 받아 조합 중인 글자와 확정된 글자를 내는 입력 문맥.
///
/// 글쇠는 영문 자판이 내는 글자로 받는다(QWERTY 에서 `Shift+R` 은 `'R'`).
/// 모아치기 동시 입력은 글쇠 사이 시간이 필요해 여기서 다루지 않고 순서대로 친 것으로 본다.
pub struct HangulInput {
    /// 글쇠마다 낼 자모와 규칙.
    pub keymap: ResolvedKoreanKeymap,
    /// 조합 상태. 세밀한 제어가 필요할 때 쓴다.
    pub context: HangulInputContext,
}

impl HangulInput {
    /// 내장 자판 이름으로 만든다. 이름은 [`crate::layout::KOREAN_LAYOUT_BUILTINS`].
    ///
    /// # Errors
    /// 그런 자판이 없으면 [`LayoutError::NotFound`].
    pub fn new(layout: &str) -> Result<Self, LayoutError> {
        Self::with_registry(&ProfileRegistry::builtin_only(), layout, "en_qwerty", &InputOptions::default())
    }

    /// 직접 더한 자판이나 QWERTY 가 아닌 영문 자판, 선택을 쓸 때.
    ///
    /// # Errors
    /// 자판이 없거나 명세가 잘못되었으면 [`LayoutError`].
    pub fn with_registry(
        registry: &ProfileRegistry,
        layout: &str,
        english_keymap: &str,
        options: &InputOptions,
    ) -> Result<Self, LayoutError> {
        let name = crate::layout::normalize_korean_layout_name(layout);
        let context = context_for_layout(registry, &name, options)?;
        let keymap =
            resolve_korean_keymap_with_rules(registry, &name, english_keymap, options.active_rule_sets.as_deref());
        Ok(Self { keymap, context })
    }

    /// 글쇠 하나를 친다. 한글 자판이 쓰지 않는 글자면 조합을 닫고 `false` 를 돌려준다.
    /// 그때는 [`take_commit`](Self::take_commit) 의 글 뒤에 부르는 쪽이 그 글자를 넣는다.
    pub fn press(&mut self, key: char) -> bool {
        let normal = self.keymap.keyboard_map.get(&key).copied();
        let meta = self.keymap.key_meta.get(&key);
        let mut chosen = None;
        if let Some(alt) = meta.and_then(|m| m.context_alt.as_ref()) {
            if !condition_holds(&mut self.context, &alt.when) {
                self.context.commit();
                for c in alt.fallback.chars() {
                    self.context.append_to_committed(c);
                }
                return true;
            }
            chosen = resolve_context_alt_jamo(&alt.to, self.context.get_composer_type(), normal);
        }
        if let Some(galma) = meta.and_then(|m| m.galma.as_ref()).filter(|g| !g.is_empty()) {
            chosen = self.context.resolve_galma(galma, normal);
        }
        match chosen.or(normal) {
            Some(JamoEnum::Special(c)) => {
                self.context.commit();
                self.context.append_to_committed(c);
            }
            Some(jamo) => {
                let meta = meta.map(KeyMeta::to_jamo_meta).unwrap_or_default();
                self.context.process_jamo_with_meta(jamo, meta);
            }
            None => {
                self.context.commit();
                let Some(&symbol) = self.keymap.symbols.get(&key) else {
                    return false;
                };
                self.context.append_to_committed(symbol);
            }
        }
        true
    }

    /// 마지막 자모를 지운다. 조합 중인 글자가 없으면 `false` 이고, 앞 글자는 부르는 쪽이 지운다.
    pub fn backspace(&mut self) -> bool {
        self.context.is_composing() && self.context.backspace()
    }

    /// 조합 중인 글자.
    #[must_use]
    pub fn preedit(&self) -> String {
        self.context.get_preedit_display()
    }

    /// 조합 중인 글자가 없는가.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        !self.context.is_composing()
    }

    /// 확정된 글을 꺼내고 비운다.
    pub fn take_commit(&mut self) -> String {
        let text = self.context.get_committed().to_string();
        self.context.clear_committed();
        text
    }

    /// 조합을 닫고, 아직 꺼내지 않은 글까지 모두 꺼낸다.
    pub fn flush(&mut self) -> String {
        self.context.commit();
        self.take_commit()
    }

    /// 조합 중인 글자와 꺼내지 않은 글을 모두 버린다.
    pub fn reset(&mut self) {
        self.context.reset();
    }

    /// 글쇠열을 한꺼번에 친 결과. 조합 상태를 비우고 시작하며, 자판이 쓰지 않는 글자는 그대로 둔다.
    pub fn convert(&mut self, keys: &str) -> String {
        self.context.clear();
        for key in keys.chars() {
            if !self.press(key) {
                self.context.append_to_committed(key);
            }
        }
        self.flush()
    }
}

fn condition_holds(ctx: &mut HangulInputContext, when: &ContextCondition) -> bool {
    use ContextCondition as C;
    match when {
        C::Empty => !ctx.is_composing(),
        C::Composing => ctx.is_composing(),
        C::ChoseongOnly => ctx.is_only_cho_filled(),
        C::JungseongOnly => ctx.is_only_jung_filled(),
        C::ChoJungFilled => ctx.is_cho_jung_filled(),
        C::JongseongFilled => ctx.is_jong_filled(),
        C::LastIsCho => ctx.last_jamo_is_cho(),
        C::LastIsJung => ctx.last_jamo_is_jung(),
        C::LastIsJong => ctx.last_jamo_is_jong(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_builtin_korean_layout_makes_an_input() {
        let registry = ProfileRegistry::builtin_only();
        let names: Vec<String> = registry
            .list_names()
            .into_iter()
            .filter(|n| n.starts_with("ko_") && !n.starts_with("ko_pad_"))
            .collect();
        assert!(names.len() > 20, "{names:?}");
        for name in names {
            assert!(HangulInput::new(&name).is_ok(), "{name}");
        }
        assert!(matches!(HangulInput::new("ko_none"), Err(LayoutError::NotFound)));
    }

    #[test]
    fn unused_key_closes_composition_and_is_left_to_the_caller() {
        let mut input = HangulInput::new("ko_2bulstd").unwrap();
        for key in "rk".chars() {
            assert!(input.press(key));
        }
        assert_eq!((input.preedit().as_str(), input.is_empty()), ("가", false));
        assert!(!input.press(' '));
        assert_eq!(input.take_commit(), "가");
        assert!(input.is_empty());
        assert!(!input.backspace());
        assert_eq!(input.convert("rk, sk"), "가, 나");
    }

    #[test]
    fn backspace_undoes_one_jamo_and_reset_drops_all() {
        let mut input = HangulInput::new("ko_2bulstd").unwrap();
        for key in "ekfr".chars() {
            input.press(key);
        }
        assert_eq!(input.preedit(), "닭");
        assert!(input.backspace());
        assert_eq!(input.preedit(), "달");
        input.reset();
        assert!(input.is_empty());
        assert_eq!(input.flush(), "");
    }

    /// 받침 ㄲ·ㅆ 글쇠가 둘 다 있는 세벌식에만 연타를 막는 규칙이 있고, 켜도 그 글쇠로는 칠 수 있다.
    #[test]
    fn strict_double_final_exists_exactly_where_both_keys_exist() {
        let registry = ProfileRegistry::builtin_only();
        for name in registry.list_names().iter().filter(|n| n.starts_with("ko_3bul")) {
            let rule = "strict_double_final".to_string();
            let has_rule = registry.find_raw(name).unwrap().rule_sets.contains_key(&rule);
            let make = |on: bool| {
                let active_rule_sets = on.then(|| vec![rule.clone()]);
                let options = InputOptions { active_rule_sets, ..Default::default() };
                HangulInput::with_registry(&registry, name, "en_qwerty", &options).unwrap()
            };
            let (mut loose, mut strict) = (make(false), make(true));
            let all: Vec<char> = (' '..='~').collect();
            let find = |input: &mut HangulInput, prefix: &str, want: &str| {
                all.iter().find(|k| input.convert(&format!("{prefix}{k}")) == want).copied()
            };
            // 홀로 친 받침 ㅇ 도 `ㅇ` 으로 보이므로 뒤에 ㅏ 가 붙는 글쇠를 고른다.
            let open = all
                .iter()
                .filter(|k| loose.convert(&k.to_string()) == "ㅇ")
                .copied()
                .collect::<Vec<_>>()
                .into_iter()
                .find_map(|cho| find(&mut loose, &cho.to_string(), "아").map(|jung| format!("{cho}{jung}")))
                .unwrap_or_else(|| panic!("{name}: 아"));
            let single_keys = ["앆", "았"].map(|w| find(&mut strict, &open, w));
            assert_eq!(has_rule, single_keys.iter().all(Option::is_some) && name != "ko_3bul_anmatae", "{name} {single_keys:?}");
            for (single, double) in [("악", "앆"), ("앗", "았")] {
                let Some(k) = find(&mut loose, &open, single) else { panic!("{name}: {single}") };
                let twice = format!("{open}{k}{k}");
                if name != "ko_3bul_anmatae" {
                    assert_eq!(loose.convert(&twice), double, "{name} {twice}");
                }
                if has_rule {
                    assert_ne!(strict.convert(&twice), double, "{name} {twice}");
                }
            }
        }
    }
}
