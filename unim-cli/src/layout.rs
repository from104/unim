//! `layout` — 자판 프로필 보기와 검사.

use crate::args::LayoutCommand;
use crate::output::{CliError, CliResult, Reply};
use crate::text;
use rust_i18n::t;
use serde_json::{Value, json};
use std::fmt::Write as _;
use std::path::Path;
use unim::config::{KOREAN_LAYOUT_BUILTINS, normalize_korean_layout_name};
use unim::keystroke::profile::{
    LayoutProfile, ProfileRegistry, build_combined_jamo_map, parse_profile_str, resolve_inherits,
};

pub fn run(command: LayoutCommand) -> CliResult {
    match command {
        LayoutCommand::List => Ok(list()),
        LayoutCommand::Describe { name } => describe(&name),
        LayoutCommand::Validate { file } => validate(&file),
    }
}

/// 상속까지 풀리는 한글 자판인가. 풀지 못하는 자판은 쓸 때 두벌식으로 바뀌므로 고를 수 없게 한다.
fn is_korean(name: &str, registry: &ProfileRegistry) -> bool {
    registry.find_raw(name).is_some_and(|p| p.language == "korean" && resolve_inherits(&p, registry).is_ok())
}

pub fn korean_names(registry: &ProfileRegistry) -> Vec<String> {
    registry.list_names().into_iter().filter(|n| is_korean(n, registry)).collect()
}

fn full_name(short: &str) -> String {
    match short.trim() {
        "anmatae" => "ko_3bul_anmatae".to_string(),
        "3bul_qwerty" => "ko_3bul_qwerty".to_string(),
        other => normalize_korean_layout_name(other),
    }
}

/// 짧은 이름(`2bul`, `390`, `noshift`)도 받아 자판 이름으로 바꾼다.
pub fn resolve_korean(value: &str) -> Result<String, CliError> {
    let name = full_name(value);
    if KOREAN_LAYOUT_BUILTINS.contains(&name.as_str()) {
        return Ok(name);
    }
    let registry = ProfileRegistry::new();
    if is_korean(&name, &registry) {
        return Ok(name);
    }
    let allowed = korean_names(&registry);
    let e = CliError::new("invalid_value", t!("invalid_value", value = value));
    let hint = if let Some(near) = text::closest(&name, allowed.iter().map(String::as_str)) {
        t!("did_you_mean", name = near)
    } else {
        t!("layout_list_hint")
    };
    Err(e.hint(hint).allowed(allowed))
}

fn display_name(p: &LayoutProfile) -> String {
    let name = p.metadata.display_name.as_ref();
    name.map_or_else(|| p.name.clone(), |d| d.resolve(&rust_i18n::locale()).to_string())
}

fn list() -> Reply {
    let registry = ProfileRegistry::new();
    let mut rows = Vec::new();
    let mut data = Vec::new();
    for name in registry.list_names() {
        let Some(p) = registry.find_raw(&name) else { continue };
        let user = registry.is_user_override(&name);
        let source = if user { t!("layout_source_user") } else { t!("layout_source_builtin") };
        rows.push(vec![name.clone(), source.to_string(), p.layout_type.clone(), display_name(&p)]);
        data.push(json!({
            "name": name,
            "source": if user { "user" } else { "builtin" },
            "type": p.layout_type,
            "language": p.language,
            "display_name": display_name(&p),
        }));
    }
    let mut out = text::table(&rows);
    if let Some(dir) = registry.user_dir() {
        let _ = write!(out, "\n\n{}: {}", t!("layout_user_dir_label"), dir.display());
    }
    Reply::new(out, json!({ "user_dir": registry.user_dir(), "layouts": data }))
}

fn describe(name: &str) -> CliResult {
    let registry = ProfileRegistry::new();
    let raw = registry
        .find_raw(name)
        .or_else(|| registry.find_raw(&full_name(name)))
        .ok_or_else(|| {
            let names = registry.list_names();
            let hint = if let Some(near) = text::closest(name, names.iter().map(String::as_str)) {
                t!("did_you_mean", name = near)
            } else {
                t!("layout_list_hint")
            };
            CliError::new("not_found", t!("layout_not_found", name = name)).hint(hint)
        })?;
    let p = resolve_inherits(&raw, &registry)
        .map_err(|e| CliError::new("invalid_layout", t!("layout_resolve_failed", error = e)).exit(2))?;
    let locale = rust_i18n::locale().to_string();
    let m = &p.metadata;
    let description = m.description.as_ref().map(|d| d.resolve(&locale).to_string());

    let mut rows = vec![
        vec![t!("layout_name_label").to_string(), p.name.clone()],
        vec![t!("layout_display_name_label").to_string(), display_name(&p)],
        vec![t!("layout_type_label").to_string(), p.layout_type.clone()],
        vec![t!("layout_language_label").to_string(), p.language.clone()],
        vec![t!("layout_schema_label").to_string(), format!("v{}", p.schema_version)],
    ];
    let tags = (!m.tags.is_empty()).then(|| m.tags.join(", "));
    for (label, value) in [
        ("layout_author_label", &m.author),
        ("layout_version_label", &m.version),
        ("layout_license_label", &m.license),
        ("layout_description_label", &description),
        ("layout_tags_label", &tags),
    ] {
        if let Some(v) = value {
            rows.push(vec![t!(label).to_string(), v.clone()]);
        }
    }
    let combos = p.combinations.as_ref().map(|c| (c.cho.len(), c.jung.len(), c.jong.len()));
    let combos_text = combos.map_or_else(
        || t!("layout_combinations_default").to_string(),
        |(cho, jung, jong)| t!("layout_combinations_count", cho = cho, jung = jung, jong = jong).to_string(),
    );
    rows.push(vec![t!("layout_combinations_label").to_string(), combos_text]);
    let mut out = text::table(&rows);

    let mut sets = Vec::new();
    let mut set_rows = Vec::new();
    for (name, set) in &p.rule_sets {
        let active = p.active_rule_sets.as_ref().map_or(set.active, |a| a.contains(name));
        let about = set.description.as_ref().map(|d| d.resolve(&locale).to_string());
        let mark = if active { "✓" } else { "·" };
        set_rows.push(vec![format!("  {mark} {name}"), about.clone().unwrap_or_default()]);
        sets.push(json!({
            "name": name, "active": active, "combinations": set.combinations.len(), "description": about,
        }));
    }
    if !set_rows.is_empty() {
        let _ = write!(out, "\n{}:\n{}", t!("layout_rule_sets_label"), text::table(&set_rows));
    }
    Ok(Reply::new(
        out,
        json!({
            "name": p.name,
            "display_name": display_name(&p),
            "type": p.layout_type,
            "language": p.language,
            "schema_version": p.schema_version,
            "source": if registry.is_user_override(&p.name) { "user" } else { "builtin" },
            "author": m.author,
            "version": m.version,
            "license": m.license,
            "description": description,
            "tags": m.tags,
            "combinations": combos.map(|(cho, jung, jong)| json!({ "cho": cho, "jung": jung, "jong": jong })),
            "rule_sets": sets,
        }),
    ))
}

/// 종료 코드: 0 문제없음, 1 경고만, 2 오류.
fn validate(file: &Path) -> CliResult {
    let data = |profile: Option<&LayoutProfile>, errors: &[String], warnings: &[String]| -> Value {
        json!({
            "file": file,
            "name": profile.map(|p| &p.name),
            "schema_version": profile.map(|p| p.schema_version),
            "errors": errors,
            "warnings": warnings,
        })
    };
    let fail = |code, message: String, profile: Option<&LayoutProfile>, warnings: Vec<String>| {
        let data = data(profile, std::slice::from_ref(&message), &warnings);
        CliError::new(code, format!("{}: {message}", file.display())).data(data).warnings(warnings).exit(2)
    };
    let content = std::fs::read_to_string(file).map_err(|e| {
        let code = if e.kind() == std::io::ErrorKind::NotFound { "file_not_found" } else { "io_error" };
        fail(code, e.to_string(), None, Vec::new())
    })?;
    let raw = parse_profile_str(&content).map_err(|e| fail("invalid_layout", e.to_string(), None, Vec::new()))?;

    let mut warnings = Vec::new();
    let p = if raw.inherits.is_some() {
        resolve_inherits(&raw, &ProfileRegistry::new()).unwrap_or_else(|e| {
            warnings.push(t!("layout_validate_inherits_warn", error = e).to_string());
            raw.clone()
        })
    } else {
        raw
    };
    let unknown = p.active_rule_sets.iter().flatten().filter(|n| !p.rule_sets.contains_key(*n));
    warnings.extend(unknown.map(|n| t!("unknown_rule_set", name = n).to_string()));
    if let Err(e) = build_combined_jamo_map(&p) {
        let message = t!("layout_validate_combinations_err", error = format!("{e:?}")).to_string();
        return Err(fail("invalid_layout", message, Some(&p), warnings));
    }
    let result = data(Some(&p), &[], &warnings);
    if warnings.is_empty() {
        let text = t!("layout_validate_ok", file = file.display(), name = p.name, version = p.schema_version);
        return Ok(Reply::new(text, result));
    }
    let message = t!("layout_validate_warned", file = file.display(), count = warnings.len());
    Err(CliError::new("layout_warnings", message).data(result).warnings(warnings))
}
