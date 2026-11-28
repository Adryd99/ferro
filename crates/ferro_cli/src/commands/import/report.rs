//! The human output of `ferro import` (ADR-0131): the import report in sections.

use ferro_assets::pipeline::{ImportKind, ImportReport};
use ferro_core::AssetPath;

use super::kind_name;

/// The report as text: what was imported, the tools, the cleanup, the levels of detail, the
/// textures, the collision, the budget checks, the outputs with their hashes, the manifest,
/// the files removed and copied, the work folder and the warnings.
pub fn render(work: &str, kind: ImportKind, staged: &[AssetPath], report: &ImportReport) -> String {
    let mut lines = Vec::new();
    let profile = report
        .profile
        .map(|profile| format!(", profile {profile}"))
        .unwrap_or_default();
    lines.push(format!(
        "imported {} ({}{profile})",
        report.source,
        kind_name(kind)
    ));
    if !report.tools.is_empty() {
        lines.push(format!("tools: {}", report.tools.join(", ")));
    }
    if let Some(cleanup) = &report.cleanup {
        lines.push(format!(
            "cleanup: {} triangles in, {} (removed {}), {} after cleanup, {} in LOD0",
            cleanup.triangles_in,
            count(cleanup.islands, "island"),
            cleanup.islands_removed,
            cleanup.triangles_cleaned,
            cleanup.triangles_out
        ));
    }
    if !report.lods.is_empty() {
        lines.push("levels of detail:".to_owned());
        let rows: Vec<Vec<String>> = report
            .lods
            .iter()
            .map(|lod| {
                vec![
                    lod.mesh.clone(),
                    count(lod.triangles, "triangle"),
                    count(lod.vertices, "vertex"),
                ]
            })
            .collect();
        lines.extend(table(&rows));
    }
    if !report.textures.is_empty() {
        lines.push("textures:".to_owned());
        let rows: Vec<Vec<String>> = report
            .textures
            .iter()
            .map(|texture| {
                vec![
                    texture.path.to_string(),
                    texture.role.to_string(),
                    texture
                        .material
                        .map_or_else(|| "no material".to_owned(), |m| format!("material {m}")),
                    format!("{} px", texture.size),
                    texture.format.clone(),
                    count(texture.mips, "mip"),
                    texture
                        .texel_density
                        .map(|density| format!("{density:.0} px/m"))
                        .unwrap_or_default(),
                ]
            })
            .collect();
        lines.extend(table(&rows));
    }
    if let Some(collision) = &report.collision {
        let file = collision
            .path
            .as_ref()
            .map(|path| format!(" in {path}"))
            .unwrap_or_default();
        lines.push(format!(
            "collision: {}, {}, {}{file}",
            collision.kind.name(),
            count(collision.shapes, "shape"),
            count(collision.points, "point")
        ));
    }
    if !report.checks.is_empty() {
        let verdict = if report.within_budget() {
            "within budget"
        } else {
            "OVER BUDGET"
        };
        let of = report
            .profile
            .map(|profile| format!(" of profile {profile}"))
            .unwrap_or_default();
        lines.push(format!("budget{of}: {verdict}"));
        let rows: Vec<Vec<String>> = report
            .checks
            .iter()
            .map(|check| {
                vec![
                    if check.ok { "ok" } else { "over" }.to_owned(),
                    check.check.clone(),
                    check.value.clone(),
                    check.limit.clone(),
                ]
            })
            .collect();
        lines.extend(table(&rows));
    }
    lines.push("outputs:".to_owned());
    let rows: Vec<Vec<String>> = report
        .outputs
        .iter()
        .map(|output| vec![output.path.to_string(), output.hash.to_string()])
        .collect();
    lines.extend(table(&rows));
    lines.push(format!("manifest: {}", report.manifest));
    if let Some(preview) = &report.preview {
        lines.push(format!("preview: {preview}"));
    }
    list(&mut lines, "removed (no longer produced)", &report.removed);
    list(&mut lines, "copied into raw/", staged);
    lines.push(format!("work folder: {work}"));
    if !report.warnings.is_empty() {
        lines.push("warnings:".to_owned());
        lines.extend(report.warnings.iter().map(|w| format!("  - {w}")));
    }
    lines.join("\n")
}

/// `1 shape`, `2 shapes`, `1 vertex`, `2 vertices`.
fn count(n: usize, noun: &str) -> String {
    match (n, noun) {
        (1, _) => format!("1 {noun}"),
        (_, "vertex") => format!("{n} vertices"),
        _ => format!("{n} {noun}s"),
    }
}

/// `title: a, b` when `paths` is not empty.
fn list(lines: &mut Vec<String>, title: &str, paths: &[AssetPath]) {
    if !paths.is_empty() {
        let names: Vec<String> = paths.iter().map(ToString::to_string).collect();
        lines.push(format!("{title}: {}", names.join(", ")));
    }
}

/// Rows indented by two spaces, with every column but the last padded to its widest cell.
fn table(rows: &[Vec<String>]) -> Vec<String> {
    let columns = rows.iter().map(Vec::len).max().unwrap_or(0);
    let widths: Vec<usize> = (0..columns)
        .map(|column| {
            rows.iter()
                .filter_map(|row| row.get(column))
                .map(|cell| cell.chars().count())
                .max()
                .unwrap_or(0)
        })
        .collect();
    rows.iter()
        .map(|row| {
            let cells: Vec<String> = row
                .iter()
                .enumerate()
                .map(|(column, cell)| format!("{cell:<width$}", width = widths[column]))
                .collect();
            format!("  {}", cells.join("  ")).trim_end().to_owned()
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::{count, table};

    #[test]
    fn tables_pad_their_columns() {
        let rows = vec![
            vec!["lod0".to_owned(), "800 triangles".to_owned()],
            vec!["lod10".to_owned(), "8 triangles".to_owned()],
        ];
        assert_eq!(
            table(&rows),
            ["  lod0   800 triangles", "  lod10  8 triangles"]
        );
        assert_eq!(count(1, "vertex"), "1 vertex");
        assert_eq!(count(3, "vertex"), "3 vertices");
        assert_eq!(count(2, "mip"), "2 mips");
    }
}
