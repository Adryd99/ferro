//! The budget of a profile (design §7, ADR-0032, ADR-0033) as checks and warnings: the model
//! import reports them, and `ferro validate` checks the processed files again with the current
//! configuration (ADR-0131).

use ferro_core::AssetPath;

use crate::pipeline::config::Budget;
use crate::pipeline::report::BudgetCheck;

/// How far above its target a LOD may stay before a warning (seams and open borders stop the
/// simplifier early).
pub const LOD_SLACK: f64 = 1.2;

/// LOD0's triangles against the profile's maximum; `None` for a free budget.
pub fn triangle_check(budget: &Budget, lod0: usize) -> Option<BudgetCheck> {
    let max = budget.triangles.max?;
    Some(BudgetCheck {
        check: "lod0 triangles".to_owned(),
        limit: format!("<= {max}"),
        value: lod0.to_string(),
        ok: u64::try_from(lod0).is_ok_and(|count| count <= u64::from(max)),
    })
}

/// The size of `texture` (its largest side, pixels) against `limit`.
pub fn texture_check(texture: &AssetPath, size: u32, limit: u32) -> BudgetCheck {
    BudgetCheck {
        check: format!("texture size of `{texture}`"),
        limit: format!("<= {limit}"),
        value: size.to_string(),
        ok: size <= limit,
    }
}

/// Every comparison of a model with `budget`: LOD0 (`triangles[0]`) when the budget has a
/// maximum, then every texture (path and size) against `texture_size`.
pub fn budget_checks(
    budget: &Budget,
    triangles: &[usize],
    textures: &[(&AssetPath, u32)],
) -> Vec<BudgetCheck> {
    let lod0 = triangles.first().copied().unwrap_or(0);
    triangle_check(budget, lod0)
        .into_iter()
        .chain(
            textures
                .iter()
                .map(|(path, size)| texture_check(path, *size, budget.texture_size)),
        )
        .collect()
}

/// The warnings about the triangles of the levels of detail (`triangles` starts with LOD0): LODs
/// that did not simplify (no fewer triangles than the level before) or that stayed well above
/// their fraction of LOD0, then LOD0 below the profile's minimum. Warnings, not budget failures:
/// the design's budget is the maximum of LOD0 (ADR-0032).
pub fn lod_warnings(budget: &Budget, triangles: &[usize]) -> Vec<String> {
    let Some(&lod0) = triangles.first() else {
        return Vec::new();
    };
    let mut warnings = level_warnings(&budget.lods, triangles);
    let min = budget.triangles.min;
    if u64::try_from(lod0).is_ok_and(|count| count < u64::from(min)) {
        warnings.push(format!(
            "LOD0 has {lod0} triangles, below the profile's minimum of {min}: check that the \
             model keeps enough detail"
        ));
    }
    warnings
}

/// The warnings of the LODs after LOD0 (`fractions` of the profile, `triangles` from LOD0).
fn level_warnings(fractions: &[f32], triangles: &[usize]) -> Vec<String> {
    let Some(&lod0) = triangles.first() else {
        return Vec::new();
    };
    let mut warnings = Vec::new();
    for (level, (window, &fraction)) in triangles.windows(2).zip(fractions).enumerate() {
        let level = level + 1;
        let [previous, count] = [window[0], window[1]];
        let target = (lod0 as f64 * f64::from(fraction)).round() as usize;
        // Rounded to a tenth of a percent: `0.1f32` reads as 10, not 10.000000149.
        let percent = (f64::from(fraction) * 1000.0).round() / 10.0;
        if count >= previous {
            warnings.push(format!(
                "LOD{level} has {count} triangles, no fewer than LOD{}: UV seams or open borders \
                 stop the simplifier; drop the level from the profile's `lods` or rework the UVs",
                level - 1
            ));
        } else if count as f64 > LOD_SLACK * target as f64 {
            warnings.push(format!(
                "LOD{level} has {count} triangles, above its target of {target} ({percent}% of \
                 LOD0): UV seams or open borders stop the simplifier"
            ));
        }
    }
    warnings
}

#[cfg(test)]
mod tests {
    use ferro_core::AssetPath;

    use super::{budget_checks, level_warnings, lod_warnings, texture_check, triangle_check};
    use crate::meta::ImportProfile;
    use crate::pipeline::config::Budget;

    #[test]
    fn lods_short_of_their_target_are_reported() {
        let fractions = [0.5, 0.25, 0.1];
        assert!(level_warnings(&fractions, &[1000, 500, 250, 100]).is_empty());
        assert!(
            level_warnings(&fractions, &[1000, 500, 250, 119]).is_empty(),
            "within 20% of the target"
        );
        let warnings = level_warnings(&fractions, &[1000, 500, 250, 150]);
        assert_eq!(warnings.len(), 1, "{warnings:?}");
        assert!(
            warnings[0].starts_with("LOD3 has 150 triangles, above its target of 100 (10% of"),
            "{warnings:?}"
        );
        let warnings = level_warnings(&fractions, &[1000, 500, 250, 250]);
        assert!(warnings[0].contains("no fewer than LOD2"), "{warnings:?}");
        assert!(level_warnings(&[], &[12]).is_empty());
        assert!(level_warnings(&fractions, &[]).is_empty());
    }

    #[test]
    fn checks_compare_lod0_and_textures_with_the_profile() {
        let prop = Budget::of(ImportProfile::Prop);
        let albedo = AssetPath::parse("processed/props/crate_albedo.ktx2").expect("valid");
        let checks = budget_checks(&prop, &[5001, 2500], &[(&albedo, 1024)]);
        let summary: Vec<(&str, &str, &str, bool)> = checks
            .iter()
            .map(|c| (c.check.as_str(), c.limit.as_str(), c.value.as_str(), c.ok))
            .collect();
        assert_eq!(
            summary,
            [
                ("lod0 triangles", "<= 5000", "5001", false),
                (
                    "texture size of `processed/props/crate_albedo.ktx2`",
                    "<= 1024",
                    "1024",
                    true
                ),
            ]
        );
        let architecture = Budget::of(ImportProfile::Architecture);
        assert_eq!(triangle_check(&architecture, 1_000_000), None, "free");
        assert!(!texture_check(&albedo, 2048, 1024).ok);
        // Below the minimum is a warning after the LOD warnings.
        let warnings = lod_warnings(&prop, &[400, 400]);
        assert_eq!(warnings.len(), 2, "{warnings:?}");
        assert!(warnings[0].starts_with("LOD1 has 400"), "{warnings:?}");
        assert!(warnings[1].contains("below the profile's minimum of 500"));
        assert!(lod_warnings(&prop, &[]).is_empty());
    }
}
