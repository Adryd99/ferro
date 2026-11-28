//! The golden workflow end to end on temporary folders: missing reference, bless, pass,
//! failure with diff outputs, size mismatch, the environment gate (skip, require, force,
//! bless refusal), stale outputs and Git LFS pointers.

use std::path::Path;

use ferro_testkit::compare::ImageTolerance;
use ferro_testkit::golden::{
    AdapterIdentity, GateDecision, GoldenContext, GoldenError, GoldenId, GoldenReport,
    GoldenSettings, GoldenStatus, GoldenSummary, OutputFile,
};
use ferro_testkit::image_io::{ImageIoError, load_rgba, save_png};
use ferro_testkit::{Rgba, RgbaImage};
use tempfile::TempDir;

/// The first lines of a Git LFS pointer file.
const LFS_POINTER: &str = "version https://git-lfs.github.com/spec/v1\n\
                           oid sha256:4d7a214614ab2935c943f9e0ff69d22eadbb8f32b1258daaa5e2ca24d17e2393\n\
                           size 4242\n";

fn nvidia() -> AdapterIdentity {
    AdapterIdentity {
        name: "NVIDIA GeForce RTX 4090".to_owned(),
        driver: "NVIDIA".to_owned(),
        driver_info: "581.57".to_owned(),
        backend: "vulkan".to_owned(),
    }
}

struct Folders {
    _root: TempDir,
    content: std::path::PathBuf,
    output: std::path::PathBuf,
}

fn folders() -> Folders {
    let root = tempfile::tempdir().expect("temp dir");
    let content = root.path().join("content");
    let output = root.path().join("target").join("golden-output");
    Folders {
        _root: root,
        content,
        output,
    }
}

fn context(f: &Folders, bless: bool, gate: GateDecision) -> GoldenContext {
    let settings = GoldenSettings {
        bless,
        ..GoldenSettings::new(&f.output)
    };
    GoldenContext::with_gate(&f.content, settings, gate)
}

fn render() -> RgbaImage {
    RgbaImage::from_fn(64, 36, |x, y| {
        Rgba([(x * 4) as u8, (y * 7) as u8, 128, 255])
    })
}

fn id() -> GoldenId {
    GoldenId::new("style_reference", "main", 12).expect("valid id")
}

fn check(ctx: &GoldenContext, image: &RgbaImage) -> GoldenReport {
    ctx.check(&id(), image, &ImageTolerance::default())
        .expect("check runs")
}

fn report_json(output: &Path) -> serde_json::Value {
    let path = id().output_path(output, OutputFile::Report);
    let text = std::fs::read_to_string(&path).expect("report written");
    serde_json::from_str(&text).expect("report is JSON")
}

#[test]
fn missing_reference_then_bless_then_pass() {
    let f = folders();
    let image = render();

    let missing = check(&context(&f, false, GateDecision::Run), &image);
    assert_eq!(missing.status, GoldenStatus::Missing);
    assert!(
        missing.message.contains("FERRO_GOLDEN_BLESS=1"),
        "{}",
        missing.message
    );
    let actual = id().output_path(&f.output, OutputFile::Actual);
    assert_eq!(missing.actual.as_deref(), Some(actual.as_path()));
    assert_eq!(load_rgba(&actual).expect("render written"), image);
    assert_eq!(report_json(&f.output)["status"], "missing");

    let blessed = check(&context(&f, true, GateDecision::Run), &image);
    assert_eq!(blessed.status, GoldenStatus::Blessed);
    let reference = id().reference_path(&f.content);
    assert_eq!(blessed.reference, reference);
    assert_eq!(load_rgba(&reference).expect("reference written"), image);

    let unchanged = check(&context(&f, true, GateDecision::Run), &image);
    assert_eq!(unchanged.status, GoldenStatus::Passed);
    assert!(
        unchanged.message.contains("unchanged"),
        "{}",
        unchanged.message
    );

    let passed = check(&context(&f, false, GateDecision::Run), &image);
    assert_eq!(passed.status, GoldenStatus::Passed);
    let comparison = passed.comparison.as_ref().expect("compared");
    assert_eq!((comparison.width, comparison.height), (64, 36));
    assert_eq!(comparison.changed_pixels, 0);
    assert!(passed.diff.is_none());
    passed.assert_ok();
    assert_eq!(report_json(&f.output)["comparison"]["passed"], true);
}

#[test]
fn a_changed_render_fails_with_diff_expected_and_side_by_side_images() {
    let f = folders();
    save_png(&id().reference_path(&f.content), &render()).expect("reference");
    let mut changed = render();
    for x in 10..20 {
        changed.put_pixel(x, 5, Rgba([255, 255, 255, 255]));
    }
    let report = check(&context(&f, false, GateDecision::Run), &changed);
    assert_eq!(report.status, GoldenStatus::Failed);
    let comparison = report.comparison.as_ref().expect("compared");
    assert_eq!(comparison.differing_pixels, 10);
    assert!(!comparison.passed);
    assert!(report.message.contains("10 pixels"), "{}", report.message);

    let diff = load_rgba(report.diff.as_deref().expect("diff path")).expect("diff written");
    assert_eq!(*diff.get_pixel(15, 5), Rgba([255, 0, 0, 255]));
    assert_ne!(*diff.get_pixel(15, 20), Rgba([255, 0, 0, 255]));
    let expected = load_rgba(&id().output_path(&f.output, OutputFile::Expected)).expect("copy");
    assert_eq!(expected, render());
    let sheet = load_rgba(report.compare.as_deref().expect("compare path")).expect("sheet");
    assert!(sheet.width() > 3 * 64 && sheet.height() > 36);

    let json = report_json(&f.output);
    assert_eq!(json["status"], "failed");
    assert_eq!(json["id"]["camera"], "main");
    assert_eq!(json["gate"]["decision"], "run");
    assert_eq!(json["comparison"]["differing_bounds"]["width"], 10);

    // A looser tolerance accepts the same change, and the failure outputs of the previous run
    // are gone so they cannot be mistaken for this one's.
    let tolerance = ImageTolerance {
        max_differing_ratio: 0.01,
        ..ImageTolerance::default()
    };
    let loose = context(&f, false, GateDecision::Run)
        .check(&id(), &changed, &tolerance)
        .expect("check runs");
    assert_eq!(loose.status, GoldenStatus::Passed);
    for stale in [OutputFile::Diff, OutputFile::Expected, OutputFile::Compare] {
        assert!(!id().output_path(&f.output, stale).exists(), "{stale:?}");
    }
}

#[test]
#[should_panic(expected = "golden failed style_reference/main@12")]
fn assert_ok_panics_on_failure() {
    let f = folders();
    save_png(&id().reference_path(&f.content), &render()).expect("reference");
    let black = RgbaImage::from_pixel(64, 36, Rgba([0, 0, 0, 255]));
    check(&context(&f, false, GateDecision::Run), &black).assert_ok();
}

#[test]
fn a_render_of_another_size_fails_with_both_sizes() {
    let f = folders();
    save_png(&id().reference_path(&f.content), &render()).expect("reference");
    let report = check(
        &context(&f, false, GateDecision::Run),
        &RgbaImage::new(32, 36),
    );
    assert_eq!(report.status, GoldenStatus::Failed);
    assert!(
        report
            .message
            .starts_with("image sizes differ: expected 64x36, actual 32x36"),
        "{}",
        report.message
    );
    assert!(report.comparison.is_none());
}

#[test]
fn outside_the_canonical_environment_goldens_are_skipped_not_passed() {
    let f = folders();
    let gpu = nvidia();
    let ctx = GoldenContext::new(&f.content, GoldenSettings::new(&f.output), &gpu);
    assert!(!ctx.should_render());
    let skipped = check(&ctx, &render());
    assert_eq!(skipped.status, GoldenStatus::Skipped);
    assert!(
        skipped.message.contains("is not `llvmpipe`"),
        "{}",
        skipped.message
    );
    assert!(!f.output.exists(), "a skipped golden writes nothing");
    skipped.assert_ok(); // Prints `golden SKIPPED ...` on stderr, does not panic.
    assert_eq!(ctx.skipped(&id()).expect("skip"), skipped);

    let required = GoldenSettings {
        require: true,
        ..GoldenSettings::new(&f.output)
    };
    let strict = GoldenContext::new(&f.content, required, &gpu)
        .skipped(&id())
        .expect("skip");
    assert_eq!(strict.status, GoldenStatus::Failed);
    assert!(
        strict.message.contains("FERRO_GOLDEN_REQUIRE=1"),
        "{}",
        strict.message
    );

    let summary = GoldenSummary::of(&[skipped.clone(), skipped, strict]);
    assert_eq!((summary.passed, summary.skipped, summary.failed), (0, 2, 1));
    assert!(summary.has_failures());
    assert_eq!(
        summary.to_string(),
        "0 passed, 1 failed, 0 missing, 0 blessed, 2 skipped"
    );
}

#[test]
fn the_canonical_adapter_runs_and_forcing_never_blesses() {
    let f = folders();
    let lavapipe = AdapterIdentity {
        name: "llvmpipe (LLVM 20.1.2, 256 bits)".to_owned(),
        driver: "llvmpipe".to_owned(),
        driver_info: "Mesa 25.2.8-0ubuntu0.24.04.5 (LLVM 20.1.2)".to_owned(),
        backend: "vulkan".to_owned(),
    };
    let canonical = GoldenSettings {
        cpu_caps: Some("avx".to_owned()),
        ..GoldenSettings::new(&f.output)
    };
    assert_eq!(
        GoldenContext::new(&f.content, canonical, &lavapipe).gate(),
        &GateDecision::Run
    );

    let forced = GateDecision::Forced {
        mismatches: vec!["GALLIUM_OVERRIDE_CPU_CAPS is not set, expected `avx`".to_owned()],
    };
    let refused = check(&context(&f, true, forced.clone()), &render());
    assert_eq!(refused.status, GoldenStatus::Failed);
    assert!(
        refused.message.contains("refusing to bless"),
        "{}",
        refused.message
    );
    assert!(!id().reference_path(&f.content).exists());

    save_png(&id().reference_path(&f.content), &render()).expect("reference");
    let compared = check(&context(&f, false, forced), &render());
    assert_eq!(compared.status, GoldenStatus::Passed);
    assert!(
        compared
            .message
            .contains("FERRO_GOLDEN_FORCE=1 on a non-canonical environment"),
        "{}",
        compared.message
    );
}

#[test]
fn blessing_on_a_skipped_adapter_fails_instead_of_skipping() {
    let f = folders();
    let bless = GoldenSettings {
        bless: true,
        ..GoldenSettings::new(&f.output)
    };
    let ctx = GoldenContext::new(&f.content, bless, &nvidia());
    assert!(
        !ctx.should_render(),
        "nothing to render: the bless is refused"
    );
    for report in [
        ctx.skipped(&id()).expect("skip path"),
        check(&ctx, &render()),
    ] {
        assert_eq!(report.status, GoldenStatus::Failed);
        assert!(
            report.message.starts_with(
                "refusing to bless outside the canonical environment (adapter `NVIDIA GeForce \
                 RTX 4090` (driver `NVIDIA`) is not `llvmpipe` (lavapipe)); bless on Linux + \
                 lavapipe (ADR-0008)"
            ),
            "{}",
            report.message
        );
    }
    assert!(!id().reference_path(&f.content).exists());
    let refused = std::panic::catch_unwind(|| check(&ctx, &render()).assert_ok());
    assert!(refused.is_err(), "a refused bless fails the test");
}

#[test]
fn a_skipped_run_removes_the_outputs_of_an_earlier_run() {
    let f = folders();
    save_png(&id().reference_path(&f.content), &render()).expect("reference");
    let black = RgbaImage::from_pixel(64, 36, Rgba([0, 0, 0, 255]));
    let failed = check(&context(&f, false, GateDecision::Run), &black);
    assert_eq!(failed.status, GoldenStatus::Failed);
    for file in OutputFile::ALL {
        assert!(id().output_path(&f.output, file).is_file(), "{file:?}");
    }
    let skip = GateDecision::Skip {
        mismatches: vec!["backend `dx12`, expected `vulkan`".to_owned()],
    };
    let skipped = check(&context(&f, false, skip), &black);
    assert_eq!(skipped.status, GoldenStatus::Skipped);
    for file in OutputFile::ALL {
        assert!(!id().output_path(&f.output, file).exists(), "{file:?}");
    }
}

#[test]
fn git_lfs_pointers_are_reported_as_such() {
    let f = folders();
    let reference = id().reference_path(&f.content);
    std::fs::create_dir_all(reference.parent().expect("scene folder")).expect("dirs");
    std::fs::write(&reference, LFS_POINTER).expect("pointer");
    for bless in [false, true] {
        let err = context(&f, bless, GateDecision::Run)
            .check(&id(), &render(), &ImageTolerance::default())
            .expect_err("a pointer is not a reference");
        assert!(
            matches!(err, GoldenError::Image(ImageIoError::LfsPointer { .. })),
            "{err}"
        );
        assert!(err.to_string().contains("git lfs pull"), "{err}");
    }
    let text = std::fs::read_to_string(&reference).expect("still the pointer");
    assert_eq!(text, LFS_POINTER, "bless does not overwrite a pointer");
}
