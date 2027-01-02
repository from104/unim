//! 편집 탭의 가변 버퍼.
//!
//! `LayoutProfile`을 사본으로 받아 GUI에서 직접 mutate하다가 "저장" 시
//! `unim_keymap_common::save_profile_json`을 통해 사용자 디렉토리에 직렬화한다.
//!
//! Phase B 이후 신규 메서드(`rule_sets/key_meta` CRUD, `set_language` 등)가 추가된다.

use std::collections::{BTreeMap, HashMap};
use std::path::PathBuf;

use serde::Serialize;
use unim::keystroke::profile::{
    builtin::BUILTIN_NAMES, galma_head_problem, resolve_active_rule_set_names, resolve_inherits,
    CombinationsBlock, GalmaAlt, KeyMeta, LayoutProfile, LayoutRows, LocalizedText, MoachigiSpec, ProfileRegistry, RawTriple, RuleSet,
};
use unim_keymap_common::normalize::{canonical_char, normalize_profile_jamo, JamoScope};
use unim_keymap_common::{inactive_rule_set_warning, save_profile_json, validate_profile, SaveError};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[allow(dead_code)] // Phase D 부터 사용
pub enum ComboKind {
    Cho,
    Jung,
    Jong,
}

pub struct EditorState {
    /// 화면에 보이는 편집 버퍼. `inherits` 가 있으면 해석된(상속 병합된) 모습이고 `inherits` 이름은
    /// 그대로 들고 있다 — 저장할 때만 [`EditorState::to_save_profile`] 이 자기 필드만 추려 쓴다.
    pub buf: LayoutProfile,
    pub original: LayoutProfile,
    pub dirty: bool,
    /// 새로 만들었거나 복제해 아직 디스크에 없는 자판. 편집이 없어도 저장 확인 대상이다.
    pub unsaved_new: bool,
    /// 상속 대상(체인 해석 완료). `None` 이면 `buf` 를 그대로 저장한다.
    base: Option<LayoutProfile>,
    /// 마지막 저장이 남긴 안내 — UI 가 한 번 보여 주고 비운다(`take_save_notes`).
    save_notes: Vec<SaveNote>,
}

/// 저장은 됐지만 사용자에게 알려야 하는 일.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SaveNote {
    /// 부모 항목을 지워서 상속을 끊고 전체를 썼다.
    InheritanceBroken,
    /// 꺼진 규칙 세트에 엔진이 못 읽는 내용이 있다(켜면 터진다). 값은 사유.
    InactiveBroken(String),
    /// 홀로 쌍자음 풀어쓰기를 켰는데 쌍초성 규칙이 꺼진 규칙 세트에만 있다(그 세트를 켜야 동작).
    UnpackNeedsRuleSet,
    /// 갈마들이 자판인데 이중모음을 먼저 만들 글쇠를 정하지 않았다(일부 이중모음을 못 칠 수 있다).
    GalmaNeedsHead,
}

/// JSON 표현이 같은지 — `PartialEq` 가 없는 스키마 타입의 비교용.
fn same<T: Serialize>(a: &T, b: &T) -> bool {
    match (serde_json::to_value(a), serde_json::to_value(b)) {
        (Ok(x), Ok(y)) => x == y,
        _ => false,
    }
}

/// 키 메타 식별자 검사 결과.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KeyIdError {
    /// 비었거나 공백뿐.
    Empty,
    /// 한 글자가 아님(엔진은 한 글자 키만 읽고 나머지는 무시한다).
    NotSingleChar,
    /// 제어 문자·공백.
    Unusable,
    /// 이미 같은 키가 있다(다른 키를 덮어쓰게 된다).
    Duplicate,
}

/// 키 메타 식별자 검증. `existing` 은 이미 등록된 키들, `editing` 은 지금 고치는 원래 키.
pub fn validate_key_id(
    key: &str,
    existing: &[String],
    editing: Option<&str>,
) -> Result<(), KeyIdError> {
    if key.is_empty() {
        return Err(KeyIdError::Empty);
    }
    let mut it = key.chars();
    let c = it.next().unwrap();
    if it.next().is_some() {
        return Err(KeyIdError::NotSingleChar);
    }
    if c.is_control() || c.is_whitespace() {
        return Err(KeyIdError::Unusable);
    }
    if Some(key) != editing && existing.iter().any(|k| k == key) {
        return Err(KeyIdError::Duplicate);
    }
    Ok(())
}

// 일부 메서드는 후속 phase 에서만 사용된다.
#[allow(dead_code)]
impl EditorState {
    /// 상속 해석 없이 연다(새 자판·복제·상속 없는 자판). 조합 자모 표기는 한 규약으로 맞춘다.
    pub fn new(mut profile: LayoutProfile) -> Self {
        normalize_profile_jamo(&mut profile);
        Self {
            original: profile.clone(),
            buf: profile,
            dirty: false,
            unsaved_new: false,
            base: None,
            save_notes: Vec::new(),
        }
    }

    /// 레지스트리로 `inherits` 체인을 해석해 연다. 화면에는 병합된 모습이 보이고, 저장은 자기
    /// 필드만 쓴다. 해석 실패 시 원본 그대로 열고 사유를 함께 돌려준다.
    pub fn with_registry(profile: LayoutProfile, registry: &ProfileRegistry) -> (Self, Option<String>) {
        let Some(inh) = profile.inherits.clone() else {
            return (Self::new(profile), None);
        };
        let resolved = resolve_inherits(&profile, registry);
        let base = registry
            .find_raw(&inh)
            .and_then(|b| resolve_inherits(&b, registry).ok());
        match (resolved, base) {
            (Ok(mut merged), Some(base)) => {
                merged.inherits = Some(inh);
                let mut ed = Self::new(merged);
                ed.base = Some(base);
                (ed, None)
            }
            (Err(e), _) => (Self::new(profile), Some(e.to_string())),
            (Ok(_), None) => (Self::new(profile), Some(format!("inherits base '{inh}' not found"))),
        }
    }

    /// 상속 대상을 바꾼다(기본 탭에서 `inherits` 를 고친 뒤). 해석 못 하면 `None` — 저장은 전체를 쓴다.
    pub fn set_base(&mut self, base: Option<LayoutProfile>) {
        self.base = base;
    }

    /// 상속 대상이 해석돼 있는지.
    pub fn has_base(&self) -> bool {
        self.base.is_some()
    }

    /// 디스크에 쓸 모습. 상속 자판이면 상속 대상과 같은 필드는 빼고 자기 필드만 남긴다
    /// (`inherits` 보존). 상속이 없거나 해석 못 했으면 버퍼 그대로.
    pub fn to_save_profile(&self) -> LayoutProfile {
        let (Some(inh), Some(base)) = (self.buf.inherits.as_ref(), self.base.as_ref()) else {
            return self.buf.clone();
        };
        // 상속 병합은 지우기를 표현하지 못한다 — 부모에 있던 것을 지웠다면 상속을 끊고 전체를 쓴다.
        if self.must_break_inheritance() {
            let mut out = self.buf.clone();
            out.inherits = None;
            return out;
        }
        let mut out = self.buf.clone();
        out.inherits = Some(inh.clone());

        let (m, bm) = (&mut out.metadata, &base.metadata);
        if same(&m.display_name, &bm.display_name) {
            m.display_name = None;
        }
        if m.author == bm.author {
            m.author = None;
        }
        if m.version == bm.version {
            m.version = None;
        }
        if m.license == bm.license {
            m.license = None;
        }
        if same(&m.description, &bm.description) {
            m.description = None;
        }
        if m.source_url == bm.source_url {
            m.source_url = None;
        }
        if m.tags == bm.tags {
            m.tags.clear();
        }

        for (o, b) in [
            (&mut out.layout.upper, &base.layout.upper),
            (&mut out.layout.lower, &base.layout.lower),
        ] {
            if o.row1 == b.row1 {
                o.row1.clear();
            }
            if o.row2 == b.row2 {
                o.row2.clear();
            }
            if o.row3 == b.row3 {
                o.row3.clear();
            }
            if o.row4 == b.row4 {
                o.row4.clear();
            }
        }

        if same(&out.combinations, &base.combinations) {
            out.combinations = None;
        }
        // 규칙 세트는 이름 단위로 자식이 통째로 덮는다 — 같은 건 빼고 다른·새 것만 남긴다.
        out.rule_sets
            .retain(|n, rs| base.rule_sets.get(n).is_none_or(|b| !same(rs, b)));
        if out.active_rule_sets == base.active_rule_sets {
            out.active_rule_sets = None;
        }
        // 값까지 비교한다 — 존재 여부만 보면 부모에도 있는 모아치기 설정을 고친 것이 사라진다.
        let same_moachigi = match (&out.moachigi, &base.moachigi) {
            (None, None) => true,
            (Some(a), Some(b)) => {
                a.bidirectional_combine == b.bidirectional_combine && a.chord_window_ms == b.chord_window_ms
            }
            _ => false,
        };
        if same_moachigi {
            out.moachigi = None;
        }
        // 상속 대상과 같은 값은 적지 않는다(상속이 같은 값을 준다).
        if out.unpack_lone_double_on_space == base.unpack_lone_double_on_space {
            out.unpack_lone_double_on_space = None;
        }
        if let Some(km) = out.key_meta.as_mut() {
            let bk = base.key_meta.as_ref();
            km.retain(|k, v| bk.and_then(|b| b.get(k)).is_none_or(|bv| !same(v, bv)));
            if km.is_empty() {
                out.key_meta = None;
            }
        }
        out
    }

    /// 부모에 있던 항목을 사용자가 지웠는지 — 엔진의 `inherits` 병합(자식이 덮거나 더하기만 함)은
    /// 부모 값을 없애는 표현이 없어서, 이 경우 diff 로 저장하면 저장 후 부모 값이 되살아난다.
    pub fn must_break_inheritance(&self) -> bool {
        let (Some(_), Some(base)) = (self.buf.inherits.as_ref(), self.base.as_ref()) else {
            return false;
        };
        let (m, bm) = (&self.buf.metadata, &base.metadata);
        let meta = (bm.display_name.is_some() && m.display_name.is_none())
            || (bm.author.is_some() && m.author.is_none())
            || (bm.version.is_some() && m.version.is_none())
            || (bm.license.is_some() && m.license.is_none())
            || (bm.description.is_some() && m.description.is_none())
            || (bm.source_url.is_some() && m.source_url.is_none())
            || (!bm.tags.is_empty() && m.tags.is_empty());
        let rows = |o: &LayoutRows, b: &LayoutRows| {
            (!b.row1.is_empty() && o.row1.is_empty())
                || (!b.row2.is_empty() && o.row2.is_empty())
                || (!b.row3.is_empty() && o.row3.is_empty())
                || (!b.row4.is_empty() && o.row4.is_empty())
        };
        let layout = rows(&self.buf.layout.upper, &base.layout.upper)
            || rows(&self.buf.layout.lower, &base.layout.lower);
        let key_meta = base.key_meta.as_ref().is_some_and(|bk| {
            bk.keys()
                .any(|k| !self.buf.key_meta.as_ref().is_some_and(|c| c.contains_key(k)))
        });
        meta || layout
            || key_meta
            || (base.combinations.is_some() && self.buf.combinations.is_none())
            || (base.active_rule_sets.is_some() && self.buf.active_rule_sets.is_none())
            || (base.moachigi.is_some() && self.buf.moachigi.is_none())
            || (base.unpack_lone_double_on_space.is_some()
                && self.buf.unpack_lone_double_on_space.is_none())
            || base.rule_sets.keys().any(|n| !self.buf.rule_sets.contains_key(n))
    }

    /// 마지막 저장의 안내를 꺼내 비운다.
    pub fn take_save_notes(&mut self) -> Vec<SaveNote> {
        std::mem::take(&mut self.save_notes)
    }

    /// 기준(`original`)과 실제로 달라졌는지. 고쳤다가 되돌려 같아졌으면 false — `dirty` 가 true 여도.
    pub fn is_modified(&self) -> bool {
        self.dirty && (self.unsaved_new || !self.changes().is_empty())
    }

    /// 새 자판·복제본 표시. 저장하기 전까지 편집 내역이 없어도 버릴 때 확인한다.
    pub fn mark_unsaved_new(&mut self) {
        self.unsaved_new = true;
        self.dirty = true;
    }

    /// 기준과 지금의 차이 목록.
    pub fn changes(&self) -> Vec<super::changes::ChangeItem> {
        super::changes::diff(&self.original, &self.buf)
    }

    pub fn revert(&mut self) {
        self.buf = self.original.clone();
        self.dirty = self.unsaved_new;
    }

    pub fn set_metadata_author(&mut self, author: Option<String>) {
        self.buf.metadata.author = author;
        self.dirty = true;
    }
    pub fn set_metadata_version(&mut self, version: Option<String>) {
        self.buf.metadata.version = version;
        self.dirty = true;
    }
    pub fn set_metadata_description(&mut self, desc: Option<String>) {
        self.buf.metadata.description = desc.map(LocalizedText::Single);
        self.dirty = true;
    }

    pub fn set_supports_moachigi(&mut self, v: bool) {
        self.buf.moachigi = if v { Some(MoachigiSpec::default()) } else { None };
        if v && self.buf.schema_version < 3 {
            self.buf.schema_version = 3;
        }
        self.dirty = true;
    }

    /// 홀로 쌍자음 풀어쓰기 자판 기본값(`unpack_lone_double_on_space`). 켜면 v4 로 올려 저장한다.
    /// 끄면 이미 값이 있을 때만 `false` 로 남기고, 적은 적 없으면 계속 적지 않는다.
    pub fn set_unpack_lone_double_on_space(&mut self, v: bool) {
        if v {
            self.buf.unpack_lone_double_on_space = Some(true);
            self.buf.schema_version = self.buf.schema_version.max(4);
        } else if self.buf.unpack_lone_double_on_space.is_some() {
            self.buf.unpack_lone_double_on_space = Some(false);
        }
        self.dirty = true;
    }

    /// 키 라벨 변경. upper=true면 upper, 아니면 lower.
    pub fn set_key_label(&mut self, upper: bool, row: u8, col: u8, label: String) -> bool {
        let rows = if upper {
            &mut self.buf.layout.upper
        } else {
            &mut self.buf.layout.lower
        };
        let target: &mut Vec<String> = match row {
            0 => &mut rows.row1,
            1 => &mut rows.row2,
            2 => &mut rows.row3,
            3 => &mut rows.row4,
            _ => return false,
        };
        if (col as usize) < target.len() {
            target[col as usize] = label;
            self.dirty = true;
            true
        } else {
            false
        }
    }

    pub fn combos(&self, kind: ComboKind) -> Vec<RawTriple> {
        let block = self.buf.combinations.as_ref();
        match (block, kind) {
            (Some(b), ComboKind::Cho) => b.cho.clone(),
            (Some(b), ComboKind::Jung) => b.jung.clone(),
            (Some(b), ComboKind::Jong) => b.jong.clone(),
            _ => Vec::new(),
        }
    }

    pub fn push_combo(&mut self, kind: ComboKind, triple: RawTriple) {
        let block = self
            .buf
            .combinations
            .get_or_insert_with(CombinationsBlock::default);
        match kind {
            ComboKind::Cho => block.cho.push(triple),
            ComboKind::Jung => block.jung.push(triple),
            ComboKind::Jong => block.jong.push(triple),
        }
        self.dirty = true;
    }

    pub fn update_combo(&mut self, kind: ComboKind, idx: usize, triple: RawTriple) -> bool {
        let Some(block) = self.buf.combinations.as_mut() else { return false };
        let vec_ref: &mut Vec<RawTriple> = match kind {
            ComboKind::Cho => &mut block.cho,
            ComboKind::Jung => &mut block.jung,
            ComboKind::Jong => &mut block.jong,
        };
        if idx < vec_ref.len() {
            vec_ref[idx] = triple;
            self.dirty = true;
            true
        } else {
            false
        }
    }

    pub fn remove_combo(&mut self, kind: ComboKind, idx: usize) -> bool {
        let Some(block) = self.buf.combinations.as_mut() else { return false };
        let vec_ref: &mut Vec<RawTriple> = match kind {
            ComboKind::Cho => &mut block.cho,
            ComboKind::Jung => &mut block.jung,
            ComboKind::Jong => &mut block.jong,
        };
        if idx < vec_ref.len() {
            vec_ref.remove(idx);
            self.dirty = true;
            true
        } else {
            false
        }
    }

    pub fn rule_sets(&self) -> &BTreeMap<String, RuleSet> {
        &self.buf.rule_sets
    }

    /// 규칙 세트의 실제 활성 여부 — 프로필의 `active_rule_sets` 목록이 있으면 그것이 우선한다
    /// (엔진 `resolve_active_rule_set_names` 와 같은 판정).
    pub fn rule_set_effective_active(&self, name: &str) -> bool {
        resolve_active_rule_set_names(&self.buf)
            .iter()
            .any(|n| n == name)
    }

    /// 규칙 세트를 켜고 끈다. `rule_sets.<name>.active` 와 프로필 수준 `active_rule_sets` 목록을
    /// 함께 맞춘다 — 가져온 자판은 목록이 `active` 를 덮어쓰므로 한쪽만 고치면 토글이 먹지 않는다.
    pub fn toggle_rule_set(&mut self, name: &str, active: bool) {
        let Some(rs) = self.buf.rule_sets.get_mut(name) else {
            return;
        };
        rs.active = active;
        if let Some(list) = self.buf.active_rule_sets.as_mut() {
            list.retain(|n| n != name);
            if active {
                list.push(name.to_string());
            }
        }
        self.dirty = true;
    }

    pub fn rename(&mut self, new_name: String) {
        self.buf.name = new_name;
        self.dirty = true;
    }

    /// 저장 — 엔진이 거부할 내용이면 쓰지 않고 `SaveError::Invalid`.
    pub fn save(&mut self, registry: &ProfileRegistry) -> Result<PathBuf, SaveError> {
        let broke = self.must_break_inheritance();
        let out = self.to_save_profile();
        validate_profile(&out, registry).map_err(SaveError::Invalid)?;
        let path = save_profile_json(&out)?;
        if broke {
            // 파일이 더는 상속하지 않는다 — 화면 상태도 맞춘다.
            self.buf.inherits = None;
            self.base = None;
            self.save_notes.push(SaveNote::InheritanceBroken);
        }
        if let Some(why) = inactive_rule_set_warning(&out, registry) {
            self.save_notes.push(SaveNote::InactiveBroken(why));
        }
        if unim_keymap_common::unpack_lone_double_needs_rule_set(&out, registry).is_some() {
            self.save_notes.push(SaveNote::UnpackNeedsRuleSet);
        }
        if galma_head_problem(&self.buf).is_some() {
            self.save_notes.push(SaveNote::GalmaNeedsHead);
        }
        self.dirty = false;
        self.unsaved_new = false;
        self.original = self.buf.clone();
        Ok(path)
    }

    /// 새 이름으로 저장 (Save As). 이름 검증은 호출자(`name_validator`) 책임.
    /// 실패하면 이름을 되돌린다.
    pub fn save_as(&mut self, new_name: String, registry: &ProfileRegistry) -> Result<PathBuf, SaveError> {
        let old = std::mem::replace(&mut self.buf.name, new_name);
        match self.save(registry) {
            Ok(p) => Ok(p),
            Err(e) => {
                self.buf.name = old;
                Err(e)
            }
        }
    }

    // ── 기본 탭 (Phase B) ─────────────────────────────────────────────────

    /// 언어 변경. english 로 바꾸면 한글 전용 필드(`combinations/rule_sets`/
    /// `key_meta/moachigi`)를 비운다.
    pub fn set_language(&mut self, lang: &str) {
        self.buf.language = lang.to_string();
        if lang == "english" {
            self.buf.combinations = None;
            self.buf.rule_sets.clear();
            self.buf.active_rule_sets = None;
            self.buf.key_meta = None;
            self.buf.moachigi = None;
            self.buf.unpack_lone_double_on_space = None;
            if self.buf.schema_version >= 3 {
                self.buf.schema_version = 1;
            }
        }
        self.dirty = true;
    }

    pub fn set_layout_type(&mut self, t: &str) {
        self.buf.layout_type = t.to_string();
        self.dirty = true;
    }

    pub fn set_display_name_ko(&mut self, s: Option<String>) {
        self.buf.metadata.display_name =
            set_localized_lang(self.buf.metadata.display_name.take(), "ko", s);
        self.dirty = true;
    }

    pub fn set_display_name_en(&mut self, s: Option<String>) {
        self.buf.metadata.display_name =
            set_localized_lang(self.buf.metadata.display_name.take(), "en", s);
        self.dirty = true;
    }

    pub fn set_description_ko(&mut self, s: Option<String>) {
        self.buf.metadata.description =
            set_localized_lang(self.buf.metadata.description.take(), "ko", s);
        self.dirty = true;
    }

    pub fn set_description_en(&mut self, s: Option<String>) {
        self.buf.metadata.description =
            set_localized_lang(self.buf.metadata.description.take(), "en", s);
        self.dirty = true;
    }

    pub fn set_license(&mut self, s: Option<String>) {
        self.buf.metadata.license = s.filter(|v| !v.is_empty());
        self.dirty = true;
    }

    pub fn set_tags(&mut self, tags: Vec<String>) {
        self.buf.metadata.tags = tags;
        self.dirty = true;
    }

    pub fn set_inherits(&mut self, name: Option<String>) {
        self.buf.inherits = name.filter(|v| !v.is_empty());
        self.dirty = true;
    }

    // ── 확장 탭: rule_sets (Phase E) ──────────────────────────────────────

    /// `rule_set` 이름 목록 (정렬).
    pub fn rule_set_names(&self) -> Vec<String> {
        self.buf.rule_sets.keys().cloned().collect()
    }

    /// 새 `rule_set` 추가. 이미 있으면 false.
    pub fn add_rule_set(&mut self, name: String) -> bool {
        if name.is_empty() || self.buf.rule_sets.contains_key(&name) {
            return false;
        }
        self.buf.rule_sets.insert(name, RuleSet::default());
        self.dirty = true;
        true
    }

    /// `rule_set` 삭제. `active_rule_sets` 목록에서도 제거.
    pub fn remove_rule_set(&mut self, name: &str) -> bool {
        let removed = self.buf.rule_sets.remove(name).is_some();
        if removed {
            if let Some(list) = self.buf.active_rule_sets.as_mut() {
                list.retain(|n| n != name);
            }
            self.dirty = true;
        }
        removed
    }

    /// `rule_set` 설명(ko/en) 설정.
    pub fn set_rule_set_description(&mut self, name: &str, ko: String, en: String) {
        if let Some(rs) = self.buf.rule_sets.get_mut(name) {
            let mut map: BTreeMap<String, String> = BTreeMap::new();
            if !ko.is_empty() {
                map.insert("ko".to_string(), ko);
            }
            if !en.is_empty() {
                map.insert("en".to_string(), en);
            }
            rs.description = if map.is_empty() {
                None
            } else {
                Some(LocalizedText::Map(map))
            };
            self.dirty = true;
        }
    }

    /// `rule_set` 의 조합 목록 (flat — scope 자동판별).
    pub fn rule_set_combos(&self, name: &str) -> Vec<RawTriple> {
        self.buf
            .rule_sets
            .get(name)
            .map(|rs| rs.combinations.clone())
            .unwrap_or_default()
    }

    pub fn push_rule_set_combo(&mut self, name: &str, triple: RawTriple) {
        if let Some(rs) = self.buf.rule_sets.get_mut(name) {
            rs.combinations.push(triple);
            self.dirty = true;
        }
    }

    pub fn update_rule_set_combo(&mut self, name: &str, idx: usize, triple: RawTriple) -> bool {
        if let Some(rs) = self.buf.rule_sets.get_mut(name)
            && idx < rs.combinations.len() {
                rs.combinations[idx] = triple;
                self.dirty = true;
                return true;
            }
        false
    }

    pub fn remove_rule_set_combo(&mut self, name: &str, idx: usize) -> bool {
        if let Some(rs) = self.buf.rule_sets.get_mut(name)
            && idx < rs.combinations.len() {
                rs.combinations.remove(idx);
                self.dirty = true;
                return true;
            }
        false
    }

    // ── 확장 탭: 전역 key_meta (Phase F) ──────────────────────────────────

    /// 전역 `key_meta` 목록 (key, meta) — 키 순 정렬.
    pub fn key_meta_iter(&self) -> Vec<(String, KeyMeta)> {
        let mut v: Vec<(String, KeyMeta)> = self
            .buf
            .key_meta
            .as_ref()
            .map(|m| m.iter().map(|(k, v)| (k.clone(), v.clone())).collect())
            .unwrap_or_default();
        v.sort_by(|a, b| a.0.cmp(&b.0));
        v
    }

    /// 전역 `key_meta` 설정(추가/덮어쓰기).
    pub fn set_key_meta(&mut self, key: String, meta: KeyMeta) {
        self.buf
            .key_meta
            .get_or_insert_with(HashMap::new)
            .insert(key, meta);
        // schema_version 2 이상 필요.
        if self.buf.schema_version < 2 {
            self.buf.schema_version = 2;
        }
        self.dirty = true;
    }

    /// 전역 `key_meta` 제거. 비면 None 으로 정리.
    pub fn remove_key_meta(&mut self, key: &str) -> bool {
        let removed = self
            .buf
            .key_meta
            .as_mut()
            .is_some_and(|m| m.remove(key).is_some());
        if removed {
            if self.buf.key_meta.as_ref().is_some_and(std::collections::HashMap::is_empty) {
                self.buf.key_meta = None;
            }
            self.dirty = true;
        }
        removed
    }

    /// 갈마들이(`galma`)를 쓸 수 있는 자판인지 — 한글 세벌식이고 모아치기가 아니다.
    pub fn can_use_galma(&self) -> bool {
        self.buf.language == "korean" && self.buf.is_three_bul() && self.buf.moachigi.is_none()
    }

    /// 한 글쇠에 모음과 받침이 아래·위로 놓인 자리를 찾아 전역 갈마들이를 채운다. 채운 자리 수를 돌려준다.
    ///
    /// - 아래가 모음, 위가 받침(3-P3 등): 그냥 치면 모음 뒤에서 그 받침, Shift 로 치면 이중모음.
    /// - 아래가 받침, 위가 모음(신세벌식 등): 첫소리 뒤에서 그 모음.
    ///
    /// 이미 `galma` 나 `context_alt` 를 정한 글쇠는 건드리지 않는다.
    pub fn fill_galma_from_shift(&mut self) -> usize {
        if !self.can_use_galma() {
            return 0;
        }
        let Ok(qwerty) = unim::keystroke::profile::load_builtin_profile("en_qwerty") else {
            return 0;
        };
        let one = |s: &str| {
            let mut it = s.chars();
            it.next().filter(|_| it.next().is_none())
        };
        let vowel = |s: &str| one(s).and_then(|c| canonical_char(JamoScope::Jung, c));
        let last = |s: &str| one(s).filter(|c| ('\u{11A8}'..='\u{11C2}').contains(c));
        let rows = |r: &LayoutRows| [r.row1.clone(), r.row2.clone(), r.row3.clone(), r.row4.clone()];
        let taken: std::collections::HashSet<String> = self
            .buf
            .all_key_meta()
            .filter(|(_, m)| m.galma.is_some() || m.context_alt.is_some())
            .map(|(k, _)| k.clone())
            .collect();
        let (lower, upper) = (rows(&self.buf.layout.lower), rows(&self.buf.layout.upper));
        let (q_lower, q_upper) = (rows(&qwerty.layout.lower), rows(&qwerty.layout.upper));
        let mut filled = 0;
        for row in 0..4 {
            for (col, low) in lower[row].iter().enumerate() {
                let (Some(up), Some(key), Some(shift_key)) =
                    (upper[row].get(col), q_lower[row].get(col), q_upper[row].get(col))
                else {
                    continue;
                };
                let entries = if let (Some(v), Some(f)) = (vowel(low), last(up)) {
                    vec![
                        (key, GalmaAlt { jong: Some(f.to_string()), ..GalmaAlt::default() }),
                        (shift_key, GalmaAlt { jung_join: Some(v.to_string()), ..GalmaAlt::default() }),
                    ]
                } else if let (Some(_), Some(v)) = (last(low), vowel(up)) {
                    vec![(key, GalmaAlt { jung: Some(v.to_string()), ..GalmaAlt::default() })]
                } else {
                    continue;
                };
                if taken.contains(key) || taken.contains(shift_key) {
                    continue;
                }
                filled += 1;
                for (k, galma) in entries {
                    let mut meta = self.buf.key_meta.as_ref().and_then(|m| m.get(k)).cloned().unwrap_or_default();
                    meta.galma = Some(galma);
                    self.set_key_meta(k.clone(), meta);
                }
            }
        }
        filled
    }

    // ── rule_set 한정 key_meta (Phase F) ─────────────────────────────────

    /// 특정 `rule_set` 의 `key_meta` 목록 (키 순 정렬).
    pub fn rule_set_key_meta_iter(&self, name: &str) -> Vec<(String, KeyMeta)> {
        self.buf
            .rule_sets
            .get(name)
            .and_then(|rs| rs.key_meta.as_ref())
            .map(|m| {
                let mut v: Vec<(String, KeyMeta)> =
                    m.iter().map(|(k, v)| (k.clone(), v.clone())).collect();
                v.sort_by(|a, b| a.0.cmp(&b.0));
                v
            })
            .unwrap_or_default()
    }

    /// `rule_set` 의 `key_meta` 설정(추가/덮어쓰기).
    pub fn set_rule_set_key_meta(&mut self, name: &str, key: String, meta: KeyMeta) {
        if let Some(rs) = self.buf.rule_sets.get_mut(name) {
            rs.key_meta.get_or_insert_with(HashMap::new).insert(key, meta);
            if self.buf.schema_version < 2 {
                self.buf.schema_version = 2;
            }
            self.dirty = true;
        }
    }

    /// `rule_set` 의 `key_meta` 제거. 비면 None 으로 정리.
    pub fn remove_rule_set_key_meta(&mut self, name: &str, key: &str) -> bool {
        if let Some(rs) = self.buf.rule_sets.get_mut(name) {
            let removed = rs
                .key_meta
                .as_mut()
                .is_some_and(|m| m.remove(key).is_some());
            if removed {
                if rs.key_meta.as_ref().is_some_and(std::collections::HashMap::is_empty) {
                    rs.key_meta = None;
                }
                self.dirty = true;
            }
            return removed;
        }
        false
    }
}

/// `LocalizedText` 에서 특정 언어 값을 추출. Single 은 ko 로 간주(편집 UI 편의).
pub fn localized_lang(text: Option<&LocalizedText>, lang: &str) -> String {
    match text {
        Some(LocalizedText::Map(m)) => m.get(lang).cloned().unwrap_or_default(),
        Some(LocalizedText::Single(s)) => {
            if lang == "ko" {
                s.clone()
            } else {
                String::new()
            }
        }
        None => String::new(),
    }
}

/// `LocalizedText` 의 특정 언어 값을 갱신. 빈 값이면 해당 언어 제거. 모두 비면 None.
/// 기존 Single 값은 손실 방지를 위해 `ko` 키로 보존된다.
fn set_localized_lang(
    existing: Option<LocalizedText>,
    lang: &str,
    value: Option<String>,
) -> Option<LocalizedText> {
    let mut map: BTreeMap<String, String> = match existing {
        Some(LocalizedText::Map(m)) => m,
        Some(LocalizedText::Single(s)) => {
            let mut m = BTreeMap::new();
            if !s.is_empty() {
                m.insert("ko".to_string(), s);
            }
            m
        }
        None => BTreeMap::new(),
    };
    match value {
        Some(v) if !v.is_empty() => {
            map.insert(lang.to_string(), v);
        }
        _ => {
            map.remove(lang);
        }
    }
    if map.is_empty() {
        None
    } else {
        Some(LocalizedText::Map(map))
    }
}

/// 외부 헬퍼 — 자판 이름이 빌트인 영역에 속하는지(override 무관).
///
/// 주의: `LayoutProfile.name` 은 JSON `name` 필드 그대로 (예: `"2bulstd"`) 라서
/// `BUILTIN_NAMES` (예: `"ko_2bulstd"`) 와 일치하지 않을 수 있다. 따라서 이 함수는
/// 자판을 *부른 외부 식별자* (드롭다운에서 선택한 이름) 로 호출해야 의미가 있다.
pub fn is_builtin_name(name: &str) -> bool {
    BUILTIN_NAMES.contains(&name)
}

/// 자판 선택 정책 판정 — `name` 이 빌트인 영역에 속하고 동시에 사용자 override
/// 가 없으면 true ('Save' disable, 'Save As' only).
pub fn is_builtin_selection(name: &str, registry: &ProfileRegistry) -> bool {
    is_builtin_name(name) && !registry.is_user_override(name)
}

#[cfg(test)]
mod tests {
    use super::*;
    use unim::keystroke::profile::load_builtin_profile;

    #[test]
    fn unsaved_new_profile_counts_as_modified_without_edits() {
        let p = load_builtin_profile("ko_2bulstd").unwrap();
        let mut ed = EditorState::new(p);
        ed.mark_unsaved_new();
        assert!(ed.is_modified(), "편집 전에도 저장 확인 대상");
        ed.revert();
        assert!(ed.is_modified(), "되돌려도 아직 파일이 없다");
    }

    #[test]
    fn is_modified_follows_real_difference() {
        let p = load_builtin_profile("ko_2bulstd").unwrap();
        let mut ed = EditorState::new(p);
        assert!(!ed.is_modified());
        let before = ed.buf.layout.lower.row2[0].clone();
        ed.set_key_label(false, 1, 0, "x".into());
        assert!(ed.dirty && ed.is_modified());
        assert_eq!(ed.changes().len(), 1);
        // 되돌리면 dirty 는 남아도 달라진 곳은 없다.
        ed.set_key_label(false, 1, 0, before);
        assert!(ed.dirty);
        assert!(!ed.is_modified());
        assert_eq!(ed.changes(), [] as [crate::state::changes::ChangeItem; 0]);
    }

    #[test]
    fn supports_moachigi_forces_v3_schema() {
        let p = load_builtin_profile("ko_2bulstd").unwrap();
        assert_eq!(p.schema_version, 1);
        let mut ed = EditorState::new(p);
        ed.set_supports_moachigi(true);
        assert!(ed.buf.moachigi.is_some());
        assert_eq!(ed.buf.schema_version, 3);
    }

    #[test]
    fn push_then_remove_combo_round_trips() {
        let p = load_builtin_profile("ko_3bul390").unwrap();
        let mut ed = EditorState::new(p);
        let before = ed.combos(ComboKind::Cho).len();
        ed.push_combo(
            ComboKind::Cho,
            RawTriple {
                first: "ㄱ".into(),
                second: "ㄱ".into(),
                result: "ㄲ".into(),
            },
        );
        assert_eq!(ed.combos(ComboKind::Cho).len(), before + 1);
        ed.remove_combo(ComboKind::Cho, before);
        assert_eq!(ed.combos(ComboKind::Cho).len(), before);
    }

    #[test]
    fn set_key_label_oob_returns_false() {
        let p = load_builtin_profile("ko_2bulstd").unwrap();
        let mut ed = EditorState::new(p);
        assert!(!ed.set_key_label(false, 9, 0, "X".into()));
        assert!(!ed.dirty);
    }

    #[test]
    fn is_builtin_selection_handles_override() {
        let reg = ProfileRegistry::builtin_only();
        // 사용자 override 없는 빈 registry — 빌트인 식별자는 true.
        assert!(is_builtin_selection("ko_2bulstd", &reg));
        // 사용자 정의 이름은 항상 false.
        assert!(!is_builtin_selection("my_layout", &reg));
    }

    #[test]
    fn set_language_to_english_clears_korean_only_fields() {
        let p = load_builtin_profile("ko_3bul390").unwrap();
        let mut ed = EditorState::new(p);
        assert!(ed.buf.combinations.is_some(), "사전 조건: 한글 조합 존재");
        ed.set_language("english");
        assert_eq!(ed.buf.language, "english");
        assert!(ed.buf.combinations.is_none());
        assert!(ed.buf.rule_sets.is_empty());
        assert!(ed.buf.key_meta.is_none());
        assert!(ed.buf.moachigi.is_none());
        assert!(ed.dirty);
    }

    #[test]
    fn set_display_name_empty_removes_lang() {
        let p = load_builtin_profile("ko_2bulstd").unwrap();
        let mut ed = EditorState::new(p);
        ed.set_display_name_ko(Some("값".into()));
        ed.set_display_name_en(Some("Value".into()));
        ed.set_display_name_ko(None);
        assert_eq!(localized_lang(ed.buf.metadata.display_name.as_ref(), "ko"), "");
        assert_eq!(localized_lang(ed.buf.metadata.display_name.as_ref(), "en"), "Value");
        // en 도 제거하면 전체 None.
        ed.set_display_name_en(Some(String::new()));
        assert!(ed.buf.metadata.display_name.is_none());
    }

    #[test]
    fn set_inherits_none_removes_field() {
        let p = load_builtin_profile("ko_2bulstd").unwrap();
        let mut ed = EditorState::new(p);
        ed.set_inherits(Some("ko_3bul391".into()));
        assert_eq!(ed.buf.inherits.as_deref(), Some("ko_3bul391"));
        ed.set_inherits(None);
        assert!(ed.buf.inherits.is_none());
        ed.set_inherits(Some(String::new()));
        assert!(ed.buf.inherits.is_none(), "빈 문자열도 None");
    }

    #[test]
    fn set_tags_replaces_existing() {
        let p = load_builtin_profile("ko_2bulstd").unwrap();
        let mut ed = EditorState::new(p);
        ed.set_tags(vec!["a".into(), "b".into()]);
        assert_eq!(ed.buf.metadata.tags, vec!["a", "b"]);
        ed.set_tags(vec!["c".into()]);
        assert_eq!(ed.buf.metadata.tags, vec!["c"]);
    }

    #[test]
    fn rule_set_add_rejects_duplicate_name() {
        let p = load_builtin_profile("ko_2bulstd").unwrap();
        let mut ed = EditorState::new(p);
        assert!(ed.add_rule_set("my_set".into()));
        assert!(!ed.add_rule_set("my_set".into()), "중복 거부");
        assert!(ed.rule_set_names().contains(&"my_set".to_string()));
    }

    #[test]
    fn rule_set_remove_clears_from_active_list() {
        let p = load_builtin_profile("ko_2bulstd").unwrap();
        let mut ed = EditorState::new(p);
        ed.add_rule_set("s1".into());
        ed.toggle_rule_set("s1", true);
        ed.buf.active_rule_sets = Some(vec!["s1".into()]);
        assert!(ed.remove_rule_set("s1"));
        assert!(!ed.rule_set_names().contains(&"s1".to_string()));
        assert!(ed
            .buf
            .active_rule_sets
            .as_ref()
            .is_none_or(|l| !l.contains(&"s1".to_string())));
    }

    #[test]
    fn rule_set_combo_push_and_remove() {
        let p = load_builtin_profile("ko_2bulstd").unwrap();
        let mut ed = EditorState::new(p);
        ed.add_rule_set("s1".into());
        ed.push_rule_set_combo(
            "s1",
            RawTriple {
                first: "ㄱ".into(),
                second: "ㄱ".into(),
                result: "ㄲ".into(),
            },
        );
        assert_eq!(ed.rule_set_combos("s1").len(), 1);
        assert!(ed.remove_rule_set_combo("s1", 0));
        assert_eq!(ed.rule_set_combos("s1").len(), 0);
    }

    #[test]
    fn key_meta_set_and_remove_round_trip() {
        let p = load_builtin_profile("ko_2bulstd").unwrap();
        let mut ed = EditorState::new(p);
        let meta = KeyMeta {
            vowel_combine_head: Some(false),
            context_alt: None,
            galma: None,
        };
        ed.set_key_meta("v".into(), meta);
        assert_eq!(ed.key_meta_iter().len(), 1);
        assert!(ed.buf.schema_version >= 2);
        assert!(ed.remove_key_meta("v"));
        assert_eq!(ed.key_meta_iter().len(), 0);
        assert!(ed.buf.key_meta.is_none(), "비면 None 정리");
    }

    #[test]
    fn fill_galma_reads_both_levels_and_saves_as_v5() {
        let mut p = load_builtin_profile("ko_3bul390").unwrap();
        p.schema_version = 2;
        p.key_meta = None;
        p.rule_sets.clear();
        for rows in [&mut p.layout.lower, &mut p.layout.upper] {
            (rows.row1, rows.row2, rows.row4) = (vec![], vec![], vec![]);
        }
        p.layout.lower.row3 = ["ᆼ", "ᆫ", "ㅣ", "ㅏ"].map(String::from).to_vec();
        p.layout.upper.row3 = ["ㅠ", "ᆭ", "ᇂ", "ᇁ"].map(String::from).to_vec();
        let mut ed = EditorState::new(p);
        // 이미 정한 글쇠는 건드리지 않는다.
        let kept = KeyMeta { galma: Some(GalmaAlt { jong: Some("ᆽ".into()), ..Default::default() }), ..Default::default() };
        ed.set_key_meta("f".into(), kept);
        assert_eq!(ed.fill_galma_from_shift(), 2, "a·d 두 자리");
        let get = |k: &str| ed.buf.key_meta.as_ref().unwrap().get(k).and_then(|m| m.galma.clone()).unwrap_or_default();
        assert_eq!(get("a").jung.as_deref(), Some("ㅠ"));
        assert_eq!(get("d").jong.as_deref(), Some("ᇂ"));
        assert_eq!(get("D").jung_join.as_deref(), Some("ㅣ"));
        assert_eq!(get("f").jong.as_deref(), Some("ᆽ"));
        assert!(get("s").is_empty() && get("F").is_empty());
        assert_eq!(unim_keymap_common::serializable::to_raw(&ed.to_save_profile()).schema_version, Some(5));
        assert_eq!(ed.fill_galma_from_shift(), 0, "두 번째는 채울 것이 없다");

        let mut two = EditorState::new(load_builtin_profile("ko_2bulstd").unwrap());
        assert!(!two.can_use_galma() && two.fill_galma_from_shift() == 0);
    }

    #[test]
    fn rule_set_key_meta_independent_from_global() {
        let p = load_builtin_profile("ko_2bulstd").unwrap();
        let mut ed = EditorState::new(p);
        ed.add_rule_set("vowel_strict".into());
        ed.set_rule_set_key_meta(
            "vowel_strict",
            "v".into(),
            KeyMeta {
                vowel_combine_head: Some(false),
                context_alt: None,
                galma: None,
            },
        );
        // rule_set 한정 — 전역에는 영향 없음.
        assert_eq!(ed.rule_set_key_meta_iter("vowel_strict").len(), 1);
        assert_eq!(ed.key_meta_iter().len(), 0);
        assert!(ed.remove_rule_set_key_meta("vowel_strict", "v"));
        assert_eq!(ed.rule_set_key_meta_iter("vowel_strict").len(), 0);
    }

    // ── 저장·상속·정규화 (임시 UNIM_CONFIG_DIR) ──────────────────────────────

    use crate::helpers::test_env::with_temp_config;
    use unim::keystroke::profile::parse_profile_str;

    fn registry_in(layouts: &std::path::Path) -> ProfileRegistry {
        let mut r = ProfileRegistry::with_user_dir(layouts.to_path_buf());
        r.scan();
        r
    }

    #[test]
    fn save_and_save_as_persist_to_user_dir() {
        with_temp_config(|_, layouts| {
            let reg = registry_in(layouts);
            let mut p = load_builtin_profile("ko_2bulstd").unwrap();
            p.name = "t_save".into();
            let mut ed = EditorState::new(p);
            ed.set_metadata_author(Some("me".into()));
            let path = ed.save(&reg).unwrap();
            assert_eq!(path, layouts.join("t_save.json"));
            assert!(!ed.dirty);
            let back = parse_profile_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
            assert_eq!(back.metadata.author.as_deref(), Some("me"));

            let path2 = ed.save_as("t_save2".into(), &reg).unwrap();
            assert_eq!(path2, layouts.join("t_save2.json"));
            assert_eq!(ed.buf.name, "t_save2");

            // 나쁜 이름은 저장 실패 + 이름 복원.
            assert!(ed.save_as("../escape".into(), &reg).is_err());
            assert_eq!(ed.buf.name, "t_save2");
            assert!(!layouts.parent().unwrap().join("escape.json").exists());
        });
    }

    #[test]
    fn inherits_profile_shows_resolved_and_saves_only_own_fields() {
        with_temp_config(|_, layouts| {
            let child = r#"{
                "schema_version": 1, "language": "korean", "name": "child_t", "type": "3bul",
                "inherits": "ko_3bul390",
                "metadata": {"author": "kid"},
                "layout": {"upper": {"1st":[],"2nd":[],"3rd":[],"4th":[]},
                           "lower": {"1st":[],"2nd":[],"3rd":[],"4th":[]}}
            }"#;
            std::fs::write(layouts.join("child_t.json"), child).unwrap();
            let reg = registry_in(layouts);
            let raw = reg.find_raw("child_t").unwrap();
            assert!(raw.layout.lower.row2.is_empty(), "사전 조건: 자식 파일은 키 행이 비어 있다");

            let (mut ed, err) = EditorState::with_registry(raw, &reg);
            assert!(err.is_none(), "{err:?}");
            assert!(!ed.buf.layout.lower.row2.is_empty(), "상속된 키 배열이 화면에 보여야 한다");
            assert!(ed.buf.combinations.is_some());
            assert_eq!(ed.buf.inherits.as_deref(), Some("ko_3bul390"));
            assert!(!ed.dirty);

            assert!(ed.set_key_label(false, 1, 0, "Z".into()));
            ed.save(&reg).unwrap();

            let v: serde_json::Value =
                serde_json::from_str(&std::fs::read_to_string(layouts.join("child_t.json")).unwrap())
                    .unwrap();
            assert_eq!(v["inherits"], "ko_3bul390", "inherits 보존");
            assert!(v.get("combinations").is_none_or(serde_json::Value::is_null), "상속분 조합은 쓰지 않는다");
            assert_eq!(v["layout"]["lower"]["2nd"][0], "Z");
            let empty = |x: &serde_json::Value| x.is_null() || x.as_array().is_some_and(std::vec::Vec::is_empty);
            assert!(empty(&v["layout"]["lower"]["1st"]), "안 고친 행은 상속에 맡긴다");
            assert_eq!(v["metadata"]["author"], "kid");

            // 다시 열면 고친 키 + 상속분이 함께 보인다.
            let mut reg2 = registry_in(layouts);
            reg2.scan();
            let (ed2, err2) = EditorState::with_registry(reg2.find_raw("child_t").unwrap(), &reg2);
            assert!(err2.is_none());
            assert_eq!(ed2.buf.layout.lower.row2[0], "Z");
            assert!(ed2.buf.combinations.is_some());
        });
    }

    const EMPTY_ROWS: &str = r#""layout": {"upper": {"1st":[],"2nd":[],"3rd":[],"4th":[]},
                           "lower": {"1st":[],"2nd":[],"3rd":[],"4th":[]}}"#;

    /// 부모(`par_t`, 모아치기·작성자 보유) → 자식(`kid_t`) 사용자 파일 둘을 만들고 자식을 연다.
    fn open_kid(layouts: &std::path::Path) -> (EditorState, ProfileRegistry) {
        let par = format!(
            r#"{{"schema_version": 3, "language": "korean", "name": "par_t", "type": "3bul",
                "inherits": "ko_3bul390", "supports_moachigi": true,
                "metadata": {{"author": "papa", "tags": ["a"]}}, {EMPTY_ROWS}}}"#
        );
        let kid = format!(
            r#"{{"schema_version": 3, "language": "korean", "name": "kid_t", "type": "3bul",
                "inherits": "par_t", "metadata": {{"version": "1"}}, {EMPTY_ROWS}}}"#
        );
        std::fs::write(layouts.join("par_t.json"), par).unwrap();
        std::fs::write(layouts.join("kid_t.json"), kid).unwrap();
        let reg = registry_in(layouts);
        let (ed, err) = EditorState::with_registry(reg.find_raw("kid_t").unwrap(), &reg);
        assert!(err.is_none(), "{err:?}");
        (ed, reg)
    }

    #[test]
    fn inherited_moachigi_edit_is_compared_by_value() {
        with_temp_config(|_, layouts| {
            let (mut ed, _) = open_kid(layouts);
            assert!(ed.buf.moachigi.is_some(), "부모의 모아치기가 보여야 한다");
            // 값이 같으면 상속에 맡긴다.
            assert!(ed.to_save_profile().moachigi.is_none());
            // 값이 다르면 자기 필드로 남긴다(존재 여부만 보면 사라진다).
            ed.buf.moachigi.as_mut().unwrap().chord_window_ms = 7;
            assert!(!ed.must_break_inheritance());
            assert_eq!(ed.to_save_profile().moachigi.unwrap().chord_window_ms, 7);
        });
    }

    #[test]
    fn unpack_lone_double_switch_saves_v4_and_roundtrips() {
        with_temp_config(|_, layouts| {
            let (mut ed, reg) = open_kid(layouts);
            ed.buf.schema_version = 1;
            assert!(!ed.buf.unpack_lone_double_on_space.unwrap_or(false));
            // 끈 채로 두면 값을 적지 않는다(상속분도 없음).
            ed.set_unpack_lone_double_on_space(false);
            assert!(ed.to_save_profile().unpack_lone_double_on_space.is_none());
            // 켜면 v4 로 올려 저장한다.
            ed.set_unpack_lone_double_on_space(true);
            assert_eq!(ed.buf.unpack_lone_double_on_space, Some(true));
            assert!(ed.buf.schema_version >= 4);
            ed.save(&reg).unwrap();
            let text = std::fs::read_to_string(layouts.join("kid_t.json")).unwrap();
            let v: serde_json::Value = serde_json::from_str(&text).unwrap();
            assert_eq!(v["unpack_lone_double_on_space"], true);
            assert_eq!(v["schema_version"], 4);

            let mut reg2 = registry_in(layouts);
            reg2.scan();
            let (mut ed2, err) = EditorState::with_registry(reg2.find_raw("kid_t").unwrap(), &reg2);
            assert!(err.is_none(), "{err:?}");
            assert_eq!(ed2.buf.unpack_lone_double_on_space, Some(true));
            // 끄면 명시적으로 false 를 남긴다(값이 이미 있었으므로).
            ed2.set_unpack_lone_double_on_space(false);
            assert_eq!(ed2.buf.unpack_lone_double_on_space, Some(false));
            assert_eq!(ed2.to_save_profile().unpack_lone_double_on_space, Some(false));
        });
    }

    #[test]
    fn deleting_inherited_items_breaks_inheritance_and_roundtrips() {
        with_temp_config(|_, layouts| {
            let (mut ed, reg) = open_kid(layouts);
            assert!(!ed.must_break_inheritance(), "안 지우면 상속 유지");
            let gone = ed.buf.rule_sets.keys().next().cloned().expect("상속된 규칙 세트");
            ed.buf.rule_sets.remove(&gone);
            ed.set_metadata_author(None);
            ed.buf.metadata.tags.clear();
            assert!(ed.must_break_inheritance());
            ed.save(&reg).unwrap();
            assert!(ed.take_save_notes().contains(&SaveNote::InheritanceBroken));
            assert!(ed.buf.inherits.is_none());

            let mut reg2 = registry_in(layouts);
            reg2.scan();
            let (ed2, err) = EditorState::with_registry(reg2.find_raw("kid_t").unwrap(), &reg2);
            assert!(err.is_none());
            assert!(!ed2.buf.rule_sets.contains_key(&gone), "지운 세트가 되살아나면 안 된다");
            assert!(ed2.buf.metadata.author.is_none());
            assert_eq!(ed2.buf.metadata.tags, [] as [std::string::String; 0]);
            assert_eq!(ed2.buf.metadata.version.as_deref(), Some("1"));
            assert!(ed2.buf.moachigi.is_some(), "지우지 않은 상속분은 그대로 남는다");
            assert_ne!(ed2.buf.layout.lower.row2, [] as [std::string::String; 0]);
        });
    }

    #[test]
    fn deleting_inherited_key_meta_breaks_inheritance() {
        with_temp_config(|_, layouts| {
            let par = format!(
                r#"{{"schema_version": 2, "language": "korean", "name": "par_k", "type": "3bul",
                    "inherits": "ko_3bul390",
                    "key_meta": {{"/": {{"vowel_combine_head": true}}}}, {EMPTY_ROWS}}}"#
            );
            let kid = format!(
                r#"{{"schema_version": 2, "language": "korean", "name": "kid_k", "type": "3bul",
                    "inherits": "par_k", {EMPTY_ROWS}}}"#
            );
            std::fs::write(layouts.join("par_k.json"), par).unwrap();
            std::fs::write(layouts.join("kid_k.json"), kid).unwrap();
            let reg = registry_in(layouts);
            let (mut ed, err) = EditorState::with_registry(reg.find_raw("kid_k").unwrap(), &reg);
            assert!(err.is_none(), "{err:?}");
            assert!(ed.buf.key_meta.as_ref().is_some_and(|m| m.contains_key("/")), "상속된 키 메타");
            assert!(!ed.must_break_inheritance());
            ed.buf.key_meta.as_mut().unwrap().remove("/");
            assert!(ed.must_break_inheritance());
            ed.save(&reg).unwrap();
            let mut reg2 = registry_in(layouts);
            reg2.scan();
            let (ed2, _) = EditorState::with_registry(reg2.find_raw("kid_k").unwrap(), &reg2);
            assert!(!ed2.buf.key_meta.as_ref().is_some_and(|m| m.contains_key("/")));
        });
    }

    #[test]
    fn unresolvable_inherits_opens_raw_with_reason() {
        let reg = ProfileRegistry::builtin_only();
        let mut p = load_builtin_profile("ko_2bulstd").unwrap();
        p.inherits = Some("nope_base".into());
        let (ed, err) = EditorState::with_registry(p, &reg);
        assert!(err.is_some());
        assert!(!ed.has_base());
    }

    #[test]
    fn toggle_keeps_profile_level_active_list_in_sync() {
        let mut p = load_builtin_profile("ko_3bul390").unwrap();
        let names: Vec<String> = p.rule_sets.keys().cloned().collect();
        assert_ne!(names, [] as [std::string::String; 0]);
        let target = names[0].clone();
        // 가져온 자판 — 목록이 active 를 덮는다.
        p.active_rule_sets = Some(vec![]);
        let mut ed = EditorState::new(p);
        assert!(!ed.rule_set_effective_active(&target));
        ed.toggle_rule_set(&target, true);
        assert!(ed.rule_set_effective_active(&target), "목록이 있어도 토글이 먹어야 한다");
        assert!(ed.buf.active_rule_sets.as_ref().unwrap().contains(&target));
        ed.toggle_rule_set(&target, false);
        assert!(!ed.rule_set_effective_active(&target));
        // 목록이 없으면 active 필드만.
        let mut p = load_builtin_profile("ko_3bul390").unwrap();
        p.active_rule_sets = None;
        let mut ed = EditorState::new(p);
        ed.toggle_rule_set(&target, true);
        assert!(ed.rule_set_effective_active(&target));
        assert!(ed.buf.active_rule_sets.is_none());
    }

    #[test]
    fn key_id_validation() {
        let ex = vec!["a".to_string(), "/".to_string()];
        assert_eq!(validate_key_id("", &ex, None), Err(KeyIdError::Empty));
        assert_eq!(validate_key_id("ab", &ex, None), Err(KeyIdError::NotSingleChar));
        assert_eq!(validate_key_id(" ", &ex, None), Err(KeyIdError::Unusable));
        assert_eq!(validate_key_id("a", &ex, None), Err(KeyIdError::Duplicate));
        // 자기 자신을 그대로 두는 편집은 허용, 다른 키로 바꾸다 기존 키와 겹치면 거부.
        assert_eq!(validate_key_id("a", &ex, Some("a")), Ok(()));
        assert_eq!(validate_key_id("/", &ex, Some("a")), Err(KeyIdError::Duplicate));
        assert_eq!(validate_key_id("q", &ex, Some("a")), Ok(()));
        assert_eq!(validate_key_id("ㄱ", &ex, None), Ok(()));
    }
}
