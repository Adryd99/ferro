//! The human output of `ferro bench` (ADR-0203): adapter and build, the GPU frame and its
//! passes, the CPU tick and its systems, extract and capture, counters, files and the comparison
//! with the baseline.

use ferro_testkit::bench::{BaselineComparison, CounterStatus, Summary, TimeStatus};

use super::{BenchOutput, percent};

/// The text printed without `--json`.
pub(super) fn summary(output: &BenchOutput<'_>) -> String {
    let report = output.report;
    let setup = &report.setup;
    let adapter = &report.adapter;
    let mut lines = vec![
        format!(
            "bench of {} from `{}` at {}x{}: {} frames after {} of warmup, seed {}",
            setup.scene,
            setup.camera,
            setup.width,
            setup.height,
            setup.frames,
            setup.warmup,
            setup.seed
        ),
        format!(
            "adapter {} ({}, {} {}), {} build {} on {}",
            adapter.name,
            adapter.backend.name(),
            adapter.driver,
            adapter.driver_info,
            report.build.profile,
            report.build.version,
            report.build.os
        ),
    ];
    let gpu = &report.gpu;
    lines.push(match (&gpu.frame_ms, gpu.fps_median, gpu.fps_p95) {
        (Some(frame), Some(median), Some(p95)) => format!(
            "GPU frame: {}; {median:.0} fps at the median, {p95:.0} at p95",
            stats(frame)
        ),
        (Some(frame), _, _) => format!("GPU frame: {}", stats(frame)),
        (None, _, _) => "GPU frame: not timed (the adapter has no timestamp queries)".to_owned(),
    });
    lines.push(format!(
        "  {:<16} {} {:>6} {:>10}",
        "pass",
        columns(["min", "median", "p95", "max"]),
        "draws",
        "triangles"
    ));
    for pass in &gpu.passes {
        let times = pass
            .ms
            .map_or_else(|| columns(["-", "-", "-", "-"]), |ms| time_columns(&ms));
        lines.push(format!(
            "  {:<16} {times} {:>6} {:>10}",
            pass.name, pass.draw_calls, pass.triangles
        ));
    }
    let cpu = &report.cpu;
    lines.push(format!("CPU tick: {}", stats(&cpu.tick_ms)));
    let width = cpu
        .systems
        .iter()
        .map(|system| system.name.len())
        .max()
        .unwrap_or(0)
        .max("system".len());
    lines.push(format!(
        "  {:<width$} {:<10} {}",
        "system",
        "phase",
        columns(["min", "median", "p95", "max"])
    ));
    for system in &cpu.systems {
        lines.push(format!(
            "  {:<width$} {:<10} {}",
            system.name,
            format!("{:?}", system.phase),
            time_columns(&system.ms)
        ));
    }
    lines.push(format!("CPU extract per frame: {}", stats(&cpu.extract_ms)));
    lines.push(format!(
        "CPU capture per frame (render, GPU wait and readback): {}",
        stats(&cpu.capture_ms)
    ));
    let counters: Vec<String> = report
        .counters
        .iter()
        .map(|(name, range)| format!("{name} {}", counter_text(name, range.median)))
        .collect();
    lines.push(format!("counters (median): {}", counters.join(", ")));
    lines.push(format!(
        "files in {}: {}",
        output.out_dir,
        output.files.join(", ")
    ));
    if let Some(baseline) = &output.baseline {
        lines.extend(comparison_lines(&baseline.file, baseline.comparison));
    }
    if let Some(saved) = &output.saved_baseline {
        lines.push(format!("baseline saved: {saved}"));
    }
    lines.join("\n")
}

/// The lines of the comparison with the baseline `file`.
fn comparison_lines(file: &str, comparison: &BaselineComparison) -> Vec<String> {
    let tolerance = comparison.tolerance;
    let verdict = if comparison.passed() {
        "passed"
    } else {
        "REGRESSED"
    };
    let mut lines = vec![format!(
        "baseline {file}: {verdict}, {} regressed, {} improved (the minimum of each series; \
         tolerance {:.0} %, noise floor {} ms)",
        comparison.regressed,
        comparison.improved,
        tolerance.relative * 100.0,
        ms_text(tolerance.noise_floor_ms)
    )];
    for change in &comparison.times {
        let label = match change.status {
            TimeStatus::Regressed => "REGRESSED",
            TimeStatus::Improved => "IMPROVED",
            TimeStatus::New => "NEW",
            TimeStatus::Missing => "MISSING",
            TimeStatus::Same => continue,
        };
        let value = |ms: Option<f64>| ms.map_or_else(|| "-".to_owned(), ms_text);
        let relative = change
            .change
            .map(|change| format!(" ({})", percent(change)))
            .unwrap_or_default();
        lines.push(format!(
            "  {label:<9} {} min {} -> {} ms{relative}",
            change.series,
            value(change.baseline_ms),
            value(change.current_ms)
        ));
    }
    let counters: Vec<String> = comparison
        .counters
        .iter()
        .filter(|change| change.status != CounterStatus::Same)
        .map(|change| {
            let value = |count: Option<u64>| {
                count.map_or_else(
                    || "-".to_owned(),
                    |count| counter_text(&change.counter, count),
                )
            };
            format!(
                "{} {} -> {}",
                change.counter,
                value(change.baseline),
                value(change.current)
            )
        })
        .collect();
    if !counters.is_empty() {
        lines.push(format!("  counters changed: {}", counters.join(", ")));
    }
    lines.extend(
        comparison
            .warnings
            .iter()
            .map(|warning| format!("  warning: {warning}")),
    );
    lines
}

/// `min 1.1000 ms, median 1.2340 ms, p95 1.4560 ms, max 2.0000 ms`.
fn stats(summary: &Summary) -> String {
    format!(
        "min {} ms, median {} ms, p95 {} ms, max {} ms",
        ms_text(summary.min),
        ms_text(summary.median),
        ms_text(summary.p95),
        ms_text(summary.max)
    )
}

/// Four right-aligned table cells.
fn columns(cells: [&str; 4]) -> String {
    let [a, b, c, d] = cells;
    format!("{a:>9} {b:>9} {c:>9} {d:>9}")
}

/// The minimum, median, p95 and maximum of `summary` as table cells.
fn time_columns(summary: &Summary) -> String {
    let [a, b, c, d] = [summary.min, summary.median, summary.p95, summary.max].map(ms_text);
    columns([&a, &b, &c, &d])
}

/// Milliseconds with four decimals (100 ns).
fn ms_text(ms: f64) -> String {
    format!("{ms:.4}")
}

/// A counter's value: bytes in MiB, the rest as an integer.
fn counter_text(name: &str, value: u64) -> String {
    if name.ends_with("_bytes") {
        format!("{:.1} MiB", value as f64 / (1024.0 * 1024.0))
    } else {
        value.to_string()
    }
}

#[cfg(test)]
mod tests {
    use ferro_testkit::bench::Summary;

    use super::{counter_text, ms_text, stats, time_columns};

    #[test]
    fn numbers_are_printed_with_their_units() {
        assert_eq!(ms_text(1.23456), "1.2346");
        assert_eq!(ms_text(0.0001), "0.0001");
        assert_eq!(counter_text("texture_bytes", 12_582_912), "12.0 MiB");
        assert_eq!(counter_text("draw_calls", 33), "33");
        let summary = Summary::of(&[0.5, 0.25, 2.0]).expect("values");
        assert_eq!(
            stats(&summary),
            "min 0.2500 ms, median 0.5000 ms, p95 2.0000 ms, max 2.0000 ms",
            "the minimum first: the comparison uses it"
        );
        assert_eq!(
            time_columns(&summary),
            "   0.2500    0.5000    2.0000    2.0000"
        );
    }
}
