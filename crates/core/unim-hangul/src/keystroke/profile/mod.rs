//! 자판 프로필 v1 스키마 — 로더·해석·병합.
//!
//! 전체 기획: `docs/archive/plans/LAYOUT_PROFILE_V1.md`
//! 구현 하네스: `docs/archive/plans/LAYOUT_PROFILE_V1_IMPL.md`
//!
//! # 스키마 정책 (0.2.0+)
//! v0 (legacy) 스키마는 더 이상 지원하지 않는다. JSON에 v1 마커
//! (`schema_version`, `metadata`, `inherits`, `combinations`, `rule_sets`,
//! `active_rule_sets`) 중 하나라도 존재해야 v1으로 인정된다. 모두 부재한 v0
//! JSON은 `LoadError::UnsupportedSchema`로 거부된다.
//!
//! # 구성
//! - `schema` — `RawProfile` / `LayoutProfile` serde 타입.
//! - `loader` — JSON 문자열·내장 이름·v0 거부.
//! - `builder` — combinations + 활성 `rule_sets` 병합 → `CombinedJamoMap`.
//! - `registry` — 내장 + `~/.config/unim/layouts/*.json` 통합 네임스페이스 + mtime hot-reload.
//! - `inherit` — 재귀 체인 해석 + 행·규칙세트·metadata 병합 + 순환 탐지.

pub mod builder;
pub mod builtin;
pub mod inherit;
pub mod keypad;
pub mod keypad_english;
pub mod loader;
pub mod localized;
pub mod registry;
pub mod schema;

pub use builder::{
    build_combined_jamo_map, build_key_meta_char_map, resolve_active_rule_set_names,
    unpack_lone_double_targets, vowel_pull_targets, BuildError,
};
pub use inherit::{
    galma_head_problem, resolve as resolve_inherits, unpack_lone_double_problem, validate_resolved, vowel_pull_problem,
    InheritError,
};
pub use keypad::{parse_keypad_str, KeypadProfile, PadPos, BUILTIN_KEYPAD_NAMES};
pub use loader::{load_builtin_profile, parse_profile_str, LoadError, MAX_SCHEMA_VERSION};
pub use localized::LocalizedText;
pub use registry::{user_dir_fingerprint, user_dir_fingerprint_in, ProfileRegistry, ScanReport};
pub use schema::{
    CombinationsBlock, ContextAlt, ContextCondition, GalmaAlt, KeyLayout, KeyMeta, LayoutMetadata,
    LayoutProfile, LayoutRows, MoachigiSpec, RawPair, RawTriple, ReinterpretTriple, RuleSet,
};
