//! 자판 프로필 명령

use rust_i18n::t;
use std::process;
use unim::keystroke::profile::{
    build_combined_jamo_map, parse_profile_str, resolve_inherits, ProfileRegistry,
};

// ============================================================================
// Layout 서브커맨드 (자판 프로필 관리)
// ============================================================================

pub(super) fn layout_list() {
    let reg = ProfileRegistry::new();
    let names = reg.list_names();

    println!("{}", t!("layout_list_title"));
    if let Some(dir) = reg.user_dir() {
        println!("  {}: {}", t!("layout_user_dir_label"), dir.display());
    }
    println!();

    let locale = rust_i18n::locale().to_string();
    for name in &names {
        let source_label = if reg.is_user_override(name) {
            t!("layout_source_user")
        } else {
            t!("layout_source_builtin")
        };
        let display = reg
            .find_raw(name).map_or_else(|| name.clone(), |p| {
                let dn = p
                    .metadata
                    .display_name
                    .as_ref().map_or_else(|| name.clone(), |d| d.resolve(&locale).to_string());
                format!("{dn} [{}]", p.layout_type)
            });

        println!("  [{source_label}] {name:<20} {display}");
    }
    println!();
    println!("{}: {}", t!("layout_total_label"), names.len());
}

pub(super) fn layout_describe(name: &str) {
    let reg = ProfileRegistry::new();
    let Some(raw) = reg.find_raw(name) else {
        eprintln!(
            "{}: {}",
            t!("error_label"),
            t!("layout_not_found", name = name)
        );
        process::exit(1);
    };

    let profile = match resolve_inherits(&raw, &reg) {
        Ok(p) => p,
        Err(e) => {
            eprintln!(
                "{}: {}",
                t!("error_label"),
                t!("layout_resolve_failed", err = e.to_string())
            );
            process::exit(2);
        }
    };

    println!("{}: {}", t!("layout_name_label"), profile.name);
    println!("{}: v{}", t!("layout_schema_label"), profile.schema_version);
    println!("{}: {}", t!("layout_type_label"), profile.layout_type);
    println!("{}: {}", t!("layout_language_label"), profile.language);

    let locale = rust_i18n::locale().to_string();
    if let Some(dn) = profile.metadata.display_name.as_ref() {
        println!(
            "{}: {}",
            t!("layout_display_name_label"),
            dn.resolve(&locale)
        );
    }
    if let Some(author) = profile.metadata.author.as_deref() {
        println!("{}: {}", t!("layout_author_label"), author);
    }
    if let Some(ver) = profile.metadata.version.as_deref() {
        println!("{}: {}", t!("layout_version_label"), ver);
    }
    if let Some(license) = profile.metadata.license.as_deref() {
        println!("{}: {}", t!("layout_license_label"), license);
    }
    if let Some(desc) = profile.metadata.description.as_ref() {
        println!(
            "{}: {}",
            t!("layout_description_label"),
            desc.resolve(&locale)
        );
    }
    if !profile.metadata.tags.is_empty() {
        println!(
            "{}: {}",
            t!("layout_tags_label"),
            profile.metadata.tags.join(", ")
        );
    }

    println!();
    if let Some(combos) = profile.combinations.as_ref() {
        println!(
            "{}: cho {}, jung {}, jong {}",
            t!("layout_combinations_label"),
            combos.cho.len(),
            combos.jung.len(),
            combos.jong.len()
        );
    } else {
        println!(
            "{}: {}",
            t!("layout_combinations_label"),
            t!("layout_combinations_fallback")
        );
    }

    if profile.rule_sets.is_empty() {
        println!("{}: {}", t!("layout_rule_sets_label"), t!("not_set"));
    } else {
        println!("{}:", t!("layout_rule_sets_label"));
        for (set_name, rs) in &profile.rule_sets {
            let active_mark = if rs.active { "✓" } else { "·" };
            let desc = rs
                .description
                .as_ref()
                .map(|d| format!(" — {}", d.resolve(&locale))).unwrap_or_default();
            println!(
                "  {} {} ({} combinations){}",
                active_mark,
                set_name,
                rs.combinations.len(),
                desc
            );
        }
    }

    if let Some(active) = profile.active_rule_sets.as_ref() {
        println!("{}: {}", t!("layout_active_sets_label"), active.join(", "));
    }
}

/// Validate result code: 0=ok, 1=warnings only, 2=errors.
pub(super) fn layout_validate(file: &std::path::Path) -> i32 {
    let content = match std::fs::read_to_string(file) {
        Ok(s) => s,
        Err(e) => {
            eprintln!(
                "{}: {}",
                t!("error_label"),
                t!(
                    "layout_validate_read_err",
                    file = file.display().to_string(),
                    err = e.to_string()
                )
            );
            return 2;
        }
    };

    let profile = match parse_profile_str(&content) {
        Ok(p) => p,
        Err(e) => {
            eprintln!(
                "{}: {}",
                t!("error_label"),
                t!("layout_validate_parse_err", err = e.to_string())
            );
            return 2;
        }
    };

    let mut errors: Vec<String> = Vec::new();
    let mut warnings: Vec<String> = Vec::new();

    let resolved = if profile.inherits.is_some() {
        let reg = ProfileRegistry::new();
        match resolve_inherits(&profile, &reg) {
            Ok(p) => p,
            Err(e) => {
                warnings
                    .push(t!("layout_validate_inherits_warn", err = e.to_string()).into_owned());
                profile.clone()
            }
        }
    } else {
        profile.clone()
    };

    if let Err(e) = build_combined_jamo_map(&resolved) {
        errors.push(t!("layout_validate_combinations_err", err = format!("{e:?}")).into_owned());
    }

    if let Some(active) = resolved.active_rule_sets.as_ref() {
        for name in active {
            if !resolved.rule_sets.contains_key(name) {
                warnings
                    .push(t!("layout_validate_unknown_set", name = name.clone()).into_owned());
            }
        }
    }

    println!("{}: {}", t!("layout_validate_file_label"), file.display());
    println!(
        "{}: {} (v{})",
        t!("layout_name_label"),
        resolved.name,
        resolved.schema_version
    );

    if errors.is_empty() && warnings.is_empty() {
        println!("{}", t!("layout_validate_ok"));
        return 0;
    }

    for w in &warnings {
        println!("  {} {}", t!("layout_validate_warn_prefix"), w);
    }
    for e in &errors {
        eprintln!("  {} {}", t!("layout_validate_err_prefix"), e);
    }

    if errors.is_empty() {
        println!(
            "{} ({} warnings)",
            t!("layout_validate_warnings_only"),
            warnings.len()
        );
        1
    } else {
        eprintln!(
            "{} ({} errors, {} warnings)",
            t!("layout_validate_failed"),
            errors.len(),
            warnings.len()
        );
        2
    }
}
