//! The result of a bench (ADR-0203): `bench.json`, summarized from the measured ticks (the
//! lines of `metrics.jsonl`) and frames (the metrics of each capture).

use std::collections::BTreeMap;

use ferro_app::{MetricsLine, Phase, SystemSummary};
use ferro_core::{Diagnostic, Tick};
use ferro_render::{AdapterInfo, FrameMetrics, GpuBackend, GpuDeviceType};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::key::adapter_key;
use super::stats::{CounterRange, Summary};

/// File name of the report in the output folder.
pub const BENCH_JSON: &str = "bench.json";

/// Version of the format of `bench.json` and of the baselines.
pub const REPORT_VERSION: u32 = 1;

/// The content of `bench.json` and of a baseline.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct BenchReport {
    /// [`REPORT_VERSION`].
    pub version: u32,
    /// What was measured.
    pub setup: BenchSetup,
    /// The build that measured.
    pub build: BuildInfo,
    /// The adapter that rendered.
    pub adapter: BenchAdapter,
    /// Times of the CPU.
    pub cpu: CpuTimes,
    /// Times and counters of the passes.
    pub gpu: GpuTimes,
    /// Frame counters of `FrameMetrics` (all of its integer fields), by name.
    pub counters: BTreeMap<String, CounterRange>,
}

/// What a bench measured: scene, camera, image, frames and input.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct BenchSetup {
    /// The scene (`scenes/fps_course.ron` or `builtin:arena`).
    pub scene: String,
    /// The camera entity of the frames.
    pub camera: String,
    /// The view of the frames (`lit`).
    pub view: String,
    /// Width of the frames in pixels.
    pub width: u32,
    /// Height of the frames in pixels.
    pub height: u32,
    /// Frames measured, one tick each.
    pub frames: u64,
    /// Frames (and ticks) run before, left out of the statistics.
    pub warmup: u64,
    /// Seed of the world RNG.
    pub seed: u64,
    /// Fixed tick rate of the scene.
    pub tick_rate: u32,
    /// The input recording replayed, if any.
    pub input: Option<String>,
    /// The `--set` assignments, in order.
    pub set: Vec<String>,
}

/// The build that measured.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct BuildInfo {
    /// Version of the engine.
    pub version: String,
    /// `debug` or `release`.
    pub profile: String,
    /// Operating system (`windows`, `linux`).
    pub os: String,
    /// CPU architecture (`x86_64`).
    pub arch: String,
    /// Cargo features of the binary (`window`, `audio-device`).
    pub features: Vec<String>,
}

impl BuildInfo {
    /// This build, with the features of the binary that runs it.
    pub fn current(features: Vec<String>) -> Self {
        Self {
            version: env!("CARGO_PKG_VERSION").to_owned(),
            profile: if cfg!(debug_assertions) {
                "debug"
            } else {
                "release"
            }
            .to_owned(),
            os: std::env::consts::OS.to_owned(),
            arch: std::env::consts::ARCH.to_owned(),
            features,
        }
    }
}

/// The adapter of a bench and its key in baseline names.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct BenchAdapter {
    /// Name and backend in baseline names ([`super::adapter_key`]).
    pub key: String,
    /// Adapter name.
    pub name: String,
    /// Graphics API.
    pub backend: GpuBackend,
    /// Hardware or software.
    pub device_type: GpuDeviceType,
    /// Driver name.
    pub driver: String,
    /// Driver details, such as the version.
    pub driver_info: String,
    /// Whether the passes were timed with timestamp queries.
    pub timestamp_queries: bool,
}

impl BenchAdapter {
    /// The adapter `info`, which times the passes if `timestamp_queries`.
    pub fn of(info: &AdapterInfo, timestamp_queries: bool) -> Self {
        Self {
            key: adapter_key(info),
            name: info.name.clone(),
            backend: info.backend,
            device_type: info.device_type,
            driver: info.driver.clone(),
            driver_info: info.driver_info.clone(),
            timestamp_queries,
        }
    }
}

/// Times of the CPU, in milliseconds.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct CpuTimes {
    /// Whole ticks: systems and commands, without the state hash.
    pub tick_ms: Summary,
    /// The extract of each frame (world to render scene).
    pub extract_ms: Summary,
    /// Rendering, waiting for the GPU and reading the image back, per frame (wall time).
    pub capture_ms: Summary,
    /// Every system that ran, in schedule order.
    pub systems: Vec<SystemTimes>,
}

/// Times of one system per tick.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SystemTimes {
    /// Name of the system.
    pub name: String,
    /// Its phase.
    pub phase: Phase,
    /// Its time per tick, in milliseconds.
    pub ms: Summary,
}

/// Times and counters of the passes.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct GpuTimes {
    /// Sum of the pass times of each frame; `None` without timestamp queries.
    pub frame_ms: Option<Summary>,
    /// Frames per second the GPU work allows: 1000 / the median frame.
    pub fps_median: Option<f64>,
    /// The same at the 95th percentile of the frame.
    pub fps_p95: Option<f64>,
    /// Every pass, in execution order.
    pub passes: Vec<PassTimes>,
}

/// Time and counters of one pass.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct PassTimes {
    /// Pass name (`shadow`, `opaque`, ...).
    pub name: String,
    /// GPU time per frame, in milliseconds; `None` without timestamp queries.
    pub ms: Option<Summary>,
    /// Median draw calls per frame.
    pub draw_calls: u64,
    /// Median triangles per frame.
    pub triangles: u64,
}

/// What a bench measured of one frame.
#[derive(Debug, Clone, PartialEq)]
pub struct FrameSample {
    /// The tick that ran before the frame.
    pub tick: Tick,
    /// The extract, in milliseconds.
    pub extract_ms: f64,
    /// Rendering and readback, in milliseconds.
    pub capture_ms: f64,
    /// The renderer's metrics of the frame.
    pub metrics: FrameMetrics,
}

/// One time series of a report, for comparisons: `cpu.tick`, `cpu.system.<name>`,
/// `gpu.pass.<name>`, ...
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Series<'a> {
    /// The name of the series.
    pub name: &'a str,
    /// A prefix of the name (`cpu.system.`), empty for the fixed series.
    pub prefix: &'static str,
    /// Its statistics, `None` when it was not measured.
    pub summary: Option<&'a Summary>,
}

impl Series<'_> {
    /// The full name (`cpu.system.physics_step`).
    pub fn full_name(&self) -> String {
        format!("{}{}", self.prefix, self.name)
    }
}

impl BenchReport {
    /// The report of `ticks` (the `metrics.jsonl` lines of the measured ticks) and `frames`,
    /// with the phase of each system from `systems` (the summaries of `run.json`, in schedule
    /// order); `None` without a tick or a frame.
    pub fn summarize(
        setup: BenchSetup,
        build: BuildInfo,
        adapter: BenchAdapter,
        systems: &[SystemSummary],
        ticks: &[MetricsLine],
        frames: &[FrameSample],
    ) -> Option<Self> {
        let tick_ns: Vec<u64> = ticks.iter().map(|line| line.tick_ns).collect();
        let extract: Vec<f64> = frames.iter().map(|frame| frame.extract_ms).collect();
        let capture: Vec<f64> = frames.iter().map(|frame| frame.capture_ms).collect();
        let cpu = CpuTimes {
            tick_ms: Summary::of_nanos(&tick_ns)?,
            extract_ms: Summary::of(&extract)?,
            capture_ms: Summary::of(&capture)?,
            systems: system_times(systems, ticks),
        };
        Some(Self {
            version: REPORT_VERSION,
            setup,
            build,
            adapter,
            cpu,
            gpu: gpu_times(frames),
            counters: counters(frames),
        })
    }

    /// Every time series, in report order: `cpu.tick`, `cpu.extract`, `cpu.capture`, then
    /// `cpu.system.<name>`, `gpu.frame` and `gpu.pass.<name>`.
    pub fn series(&self) -> Vec<Series<'_>> {
        let mut series = vec![
            fixed("cpu.tick", Some(&self.cpu.tick_ms)),
            fixed("cpu.extract", Some(&self.cpu.extract_ms)),
            fixed("cpu.capture", Some(&self.cpu.capture_ms)),
        ];
        series.extend(self.cpu.systems.iter().map(|system| Series {
            name: &system.name,
            prefix: "cpu.system.",
            summary: Some(&system.ms),
        }));
        series.push(fixed("gpu.frame", self.gpu.frame_ms.as_ref()));
        series.extend(self.gpu.passes.iter().map(|pass| Series {
            name: &pass.name,
            prefix: "gpu.pass.",
            summary: pass.ms.as_ref(),
        }));
        series
    }

    /// The report as pretty JSON with a final newline (`bench.json`, a baseline).
    pub fn to_json(&self) -> Result<String, serde_json::Error> {
        let mut json = serde_json::to_string_pretty(self)?;
        json.push('\n');
        Ok(json)
    }

    /// The report in `text`, the content of the file `file` (named in the diagnostic): a bench
    /// report of [`REPORT_VERSION`].
    pub fn from_json(text: &str, file: &str) -> Result<Self, Diagnostic> {
        let expected = format!("the bench.json of `ferro bench`, version {REPORT_VERSION}");
        let value: Value = serde_json::from_str(text).map_err(|error| {
            Diagnostic::error(format!("not valid JSON: {error}"))
                .in_file(file)
                .at(position(error.line()), position(error.column()))
                .expected(expected.clone())
        })?;
        if value["version"] != REPORT_VERSION {
            return Err(Diagnostic::error(format!(
                "this bench report has version {}; this build reads version {REPORT_VERSION}",
                value["version"]
            ))
            .in_file(file)
            .field("version")
            .expected(REPORT_VERSION.to_string())
            .found(value["version"].to_string()));
        }
        // serde_json reports the line and column of the first wrong field.
        serde_json::from_str(text).map_err(|error| {
            Diagnostic::error(format!("not a bench report: {error}"))
                .in_file(file)
                .at(position(error.line()), position(error.column()))
                .expected(expected)
        })
    }
}

/// A series with a fixed name.
fn fixed<'a>(name: &'static str, summary: Option<&'a Summary>) -> Series<'a> {
    Series {
        name,
        prefix: "",
        summary,
    }
}

/// A line or column of serde_json as a diagnostic position.
fn position(value: usize) -> u32 {
    u32::try_from(value).unwrap_or(u32::MAX)
}

/// The times of every system of `systems` (schedule order) that ran in `ticks`.
fn system_times(systems: &[SystemSummary], ticks: &[MetricsLine]) -> Vec<SystemTimes> {
    systems
        .iter()
        .filter_map(|system| {
            let times: Vec<u64> = ticks
                .iter()
                .filter_map(|line| line.systems.get(&system.name).copied())
                .collect();
            Some(SystemTimes {
                name: system.name.clone(),
                phase: system.phase,
                ms: Summary::of_nanos(&times)?,
            })
        })
        .collect()
}

/// The values of one pass over the frames.
#[derive(Default)]
struct PassValues {
    gpu_ms: Vec<f64>,
    draw_calls: Vec<u64>,
    triangles: Vec<u64>,
}

/// The pass times of `frames`, passes in the order of the first frame that ran them.
fn gpu_times(frames: &[FrameSample]) -> GpuTimes {
    let mut names: Vec<&str> = Vec::new();
    let mut values: Vec<PassValues> = Vec::new();
    let mut frame_ms = Vec::new();
    for frame in frames {
        let passes = &frame.metrics.passes;
        for pass in passes {
            let index = match names.iter().position(|name| *name == pass.name) {
                Some(index) => index,
                None => {
                    names.push(&pass.name);
                    values.push(PassValues::default());
                    values.len() - 1
                }
            };
            let entry = &mut values[index];
            entry.gpu_ms.extend(pass.gpu_ms);
            entry.draw_calls.push(u64::from(pass.draw_calls));
            entry.triangles.push(pass.triangles);
        }
        let times: Option<Vec<f64>> = passes.iter().map(|pass| pass.gpu_ms).collect();
        if let Some(times) = times.filter(|times| !times.is_empty()) {
            frame_ms.push(times.iter().sum::<f64>());
        }
    }
    let frame = Summary::of(&frame_ms);
    let fps = |ms: f64| (ms > 0.0).then(|| (1000.0 / ms * 10.0).round() / 10.0);
    GpuTimes {
        frame_ms: frame,
        fps_median: frame.and_then(|frame| fps(frame.median)),
        fps_p95: frame.and_then(|frame| fps(frame.p95)),
        passes: names
            .into_iter()
            .zip(values)
            .map(|(name, values)| PassTimes {
                name: name.to_owned(),
                ms: Summary::of(&values.gpu_ms),
                draw_calls: CounterRange::of(&values.draw_calls).map_or(0, |range| range.median),
                triangles: CounterRange::of(&values.triangles).map_or(0, |range| range.median),
            })
            .collect(),
    }
}

/// Every integer field of the frames' `FrameMetrics` but `passes`, by name: the counters of
/// ADR-0028 and any the renderer adds.
fn counters(frames: &[FrameSample]) -> BTreeMap<String, CounterRange> {
    let mut values: BTreeMap<String, Vec<u64>> = BTreeMap::new();
    for frame in frames {
        let Ok(Value::Object(fields)) = serde_json::to_value(&frame.metrics) else {
            continue;
        };
        for (name, value) in fields {
            if let Some(count) = value.as_u64().filter(|_| name != "passes") {
                values.entry(name).or_default().push(count);
            }
        }
    }
    values
        .into_iter()
        .filter_map(|(name, values)| Some((name, CounterRange::of(&values)?)))
        .collect()
}

/// Reports with known numbers, also used by the tests of the comparison.
#[cfg(test)]
pub(crate) mod tests {
    use ferro_app::{MetricsLine, Phase, SystemSummary};
    use ferro_core::Tick;
    use ferro_render::{AdapterInfo, FrameMetrics, GpuBackend, GpuDeviceType, PassMetrics};
    use serde_json::json;

    use super::{BenchAdapter, BenchReport, BenchSetup, BuildInfo, FrameSample};

    pub(crate) fn setup() -> BenchSetup {
        BenchSetup {
            scene: "scenes/fps_course.ron".to_owned(),
            camera: "player/eye".to_owned(),
            view: "lit".to_owned(),
            width: 2560,
            height: 1440,
            frames: 4,
            warmup: 1,
            seed: 7,
            tick_rate: 128,
            input: None,
            set: Vec::new(),
        }
    }

    pub(crate) fn adapter() -> BenchAdapter {
        BenchAdapter::of(
            &AdapterInfo {
                name: "AMD Radeon RX 9070 XT".to_owned(),
                backend: GpuBackend::Vulkan,
                device_type: GpuDeviceType::DiscreteGpu,
                vendor: 0x1002,
                device: 0x7550,
                driver: "AMD proprietary driver".to_owned(),
                driver_info: "25.10.1".to_owned(),
            },
            true,
        )
    }

    /// The line of `metrics.jsonl` of a tick whose systems took these nanoseconds.
    pub(crate) fn line(tick: u64, physics: u64, audio: Option<u64>) -> MetricsLine {
        let mut systems = serde_json::Map::new();
        systems.insert("physics_step".to_owned(), json!(physics));
        if let Some(audio) = audio {
            systems.insert("audio_log".to_owned(), json!(audio));
        }
        let line = json!({
            "tick": tick,
            "tick_ns": physics + audio.unwrap_or(0) + 500,
            "entities": 3,
            "events": 0,
            "systems": systems,
        });
        serde_json::from_value(line).expect("a metrics line")
    }

    fn frame(tick: u64, opaque: Option<f64>, draws: u32) -> FrameSample {
        let pass = |name: &str, gpu_ms, draw_calls, triangles| PassMetrics {
            name: name.to_owned(),
            draw_calls,
            triangles,
            gpu_ms,
        };
        let mut metrics = FrameMetrics {
            draw_calls: draws + 1,
            instances: 6,
            visible_lights: 2,
            triangles: 11_404,
            texture_bytes: 4096,
            target_bytes: 8192,
            passes: vec![
                pass("opaque", opaque, draws, 11_403),
                pass("tonemap", opaque.map(|_| 0.1), 1, 1),
            ],
            ..FrameMetrics::default()
        };
        metrics.culled_instances = u32::try_from(tick % 2).expect("small");
        FrameSample {
            tick: Tick(tick),
            extract_ms: 0.05 * tick as f64,
            capture_ms: 4.0 + tick as f64,
            metrics,
        }
    }

    fn systems() -> Vec<SystemSummary> {
        ["physics_step", "audio_log", "never_ran"]
            .into_iter()
            .map(|name| SystemSummary {
                phase: if name == "physics_step" {
                    Phase::Physics
                } else {
                    Phase::PostUpdate
                },
                name: name.to_owned(),
                total_ns: 1,
                mean_ns: 1,
                max_ns: 1,
            })
            .collect()
    }

    pub(crate) fn report() -> BenchReport {
        let ticks = [
            line(1, 2_000, Some(100)),
            line(2, 4_000, None),
            line(3, 3_000, Some(300)),
            line(4, 1_000, Some(200)),
        ];
        let frames = [
            frame(1, Some(0.4), 30),
            frame(2, Some(0.5), 32),
            frame(3, Some(0.3), 32),
            frame(4, Some(0.6), 31),
        ];
        BenchReport::summarize(
            setup(),
            BuildInfo::current(vec!["window".to_owned()]),
            adapter(),
            &systems(),
            &ticks,
            &frames,
        )
        .expect("samples")
    }

    #[test]
    fn a_report_summarizes_ticks_systems_frames_passes_and_counters() {
        let report = report();
        assert_eq!(report.version, 1);
        assert_eq!(report.adapter.key, "amd-radeon-rx-9070-xt-vulkan");
        let cpu = &report.cpu;
        assert_eq!(cpu.tick_ms.samples, 4);
        // 2.6, 4.5, 3.8 and 1.7 µs: the median is the value of rank 2.
        assert_eq!(cpu.tick_ms.median, 0.0026);
        let systems: Vec<(&str, Phase, u64)> = cpu
            .systems
            .iter()
            .map(|s| (s.name.as_str(), s.phase, s.ms.samples))
            .collect();
        assert_eq!(
            systems,
            [
                ("physics_step", Phase::Physics, 4),
                ("audio_log", Phase::PostUpdate, 3)
            ],
            "schedule order; a system that never ran is left out"
        );
        assert_eq!(cpu.systems[0].ms.median, 0.002);
        assert_eq!(cpu.systems[0].ms.max, 0.004);
        assert_eq!((cpu.capture_ms.min, cpu.capture_ms.max), (5.0, 8.0));
        let gpu = &report.gpu;
        let frame = gpu.frame_ms.expect("timestamps");
        assert_eq!((frame.min, frame.median, frame.max), (0.4, 0.5, 0.7));
        assert_eq!(gpu.fps_median, Some(2000.0));
        assert_eq!(gpu.fps_p95, Some(1428.6));
        let passes: Vec<(&str, u64, u64)> = gpu
            .passes
            .iter()
            .map(|p| (p.name.as_str(), p.draw_calls, p.triangles))
            .collect();
        assert_eq!(passes, [("opaque", 31, 11_403), ("tonemap", 1, 1)]);
        assert_eq!(gpu.passes[0].ms.map(|ms| ms.median), Some(0.4));
        let counters: Vec<&str> = report.counters.keys().map(String::as_str).collect();
        // Every integer field of the metrics but the passes: the counters of ADR-0028 and any
        // the renderer adds (live particles and visible decals with the effects of M8).
        let metrics = serde_json::to_value(FrameMetrics::default()).expect("JSON");
        let mut integers: Vec<&str> = metrics
            .as_object()
            .expect("an object")
            .iter()
            .filter(|(_, value)| value.is_u64())
            .map(|(name, _)| name.as_str())
            .collect();
        integers.sort_unstable();
        assert_eq!(counters, integers);
        for counter in [
            "culled_instances",
            "draw_calls",
            "instances",
            "target_bytes",
            "texture_bytes",
            "triangles",
            "visible_lights",
        ] {
            assert!(counters.contains(&counter), "{counter} in {counters:?}");
        }
        let culled = report.counters["culled_instances"];
        assert_eq!((culled.min, culled.median, culled.max), (0, 0, 1));
        assert_eq!(report.counters["draw_calls"].median, 32);
    }

    #[test]
    fn without_timestamps_the_gpu_times_are_none_and_the_counters_stay() {
        let frames = [frame(1, None, 30), frame(2, None, 30)];
        let ticks = [line(1, 1_000, None), line(2, 1_000, None)];
        let report = BenchReport::summarize(
            setup(),
            BuildInfo::current(Vec::new()),
            adapter(),
            &systems(),
            &ticks,
            &frames,
        )
        .expect("samples");
        assert_eq!(report.gpu.frame_ms, None);
        assert_eq!((report.gpu.fps_median, report.gpu.fps_p95), (None, None));
        assert!(report.gpu.passes.iter().all(|pass| pass.ms.is_none()));
        assert_eq!(report.gpu.passes[0].draw_calls, 30);
        assert!(
            report
                .series()
                .iter()
                .any(|s| s.name == "gpu.frame" && s.summary.is_none())
        );
        assert_eq!(
            BenchReport::summarize(
                setup(),
                BuildInfo::current(Vec::new()),
                adapter(),
                &systems(),
                &[],
                &frames
            ),
            None,
            "no tick"
        );
    }

    #[test]
    fn the_series_have_stable_names() {
        let report = report();
        let names: Vec<String> = report.series().iter().map(|s| s.full_name()).collect();
        assert_eq!(
            names,
            [
                "cpu.tick",
                "cpu.extract",
                "cpu.capture",
                "cpu.system.physics_step",
                "cpu.system.audio_log",
                "gpu.frame",
                "gpu.pass.opaque",
                "gpu.pass.tonemap"
            ]
        );
    }

    /// The field names of the object `value`, sorted.
    fn fields(value: &serde_json::Value) -> Vec<&str> {
        let mut names: Vec<&str> = value
            .as_object()
            .unwrap_or_else(|| panic!("an object: {value}"))
            .keys()
            .map(String::as_str)
            .collect();
        names.sort_unstable();
        names
    }

    #[test]
    fn bench_json_has_the_shape_of_the_adr() {
        let json = serde_json::to_value(report()).expect("JSON");
        assert_eq!(
            fields(&json),
            [
                "adapter", "build", "counters", "cpu", "gpu", "setup", "version"
            ]
        );
        assert_eq!(
            fields(&json["setup"]),
            [
                "camera",
                "frames",
                "height",
                "input",
                "scene",
                "seed",
                "set",
                "tick_rate",
                "view",
                "warmup",
                "width"
            ]
        );
        assert_eq!(
            fields(&json["build"]),
            ["arch", "features", "os", "profile", "version"]
        );
        assert_eq!(
            fields(&json["adapter"]),
            [
                "backend",
                "device_type",
                "driver",
                "driver_info",
                "key",
                "name",
                "timestamp_queries"
            ]
        );
        assert_eq!(json["adapter"]["backend"], "vulkan");
        assert_eq!(json["adapter"]["device_type"], "discrete_gpu");
        assert_eq!(
            fields(&json["cpu"]),
            ["capture_ms", "extract_ms", "systems", "tick_ms"]
        );
        let summary = ["max", "mean", "median", "min", "p95", "samples"];
        for series in [
            &json["cpu"]["tick_ms"],
            &json["cpu"]["extract_ms"],
            &json["cpu"]["capture_ms"],
            &json["cpu"]["systems"][0]["ms"],
            &json["gpu"]["frame_ms"],
            &json["gpu"]["passes"][0]["ms"],
        ] {
            assert_eq!(fields(series), summary, "{series}");
        }
        assert_eq!(fields(&json["cpu"]["systems"][0]), ["ms", "name", "phase"]);
        assert_eq!(json["cpu"]["systems"][0]["phase"], "Physics");
        assert_eq!(
            fields(&json["gpu"]),
            ["fps_median", "fps_p95", "frame_ms", "passes"]
        );
        assert_eq!(
            fields(&json["gpu"]["passes"][0]),
            ["draw_calls", "ms", "name", "triangles"]
        );
        assert_eq!(
            fields(&json["counters"]["draw_calls"]),
            ["max", "median", "min"]
        );
    }

    #[test]
    fn reports_round_trip_through_json_and_bad_files_point_at_the_problem() {
        let report = report();
        let json = report.to_json().expect("json");
        assert!(json.ends_with("}\n") && json.starts_with("{\n  \"version\": 1,"));
        assert_eq!(BenchReport::from_json(&json, "bench.json"), Ok(report));
        let broken = BenchReport::from_json("{\"version\": 1,\n  \"setup\": 3}", "base.json")
            .expect_err("not a report");
        assert_eq!(broken.file.as_deref(), Some("base.json"));
        assert_eq!(broken.line, Some(2), "{broken}");
        assert!(
            broken.message.starts_with("not a bench report: "),
            "{broken}"
        );
        let future = BenchReport::from_json("{\"version\": 2}", "base.json").expect_err("v2");
        assert_eq!(future.field.as_deref(), Some("version"));
        assert_eq!(
            (future.expected.as_deref(), future.found.as_deref()),
            (Some("1"), Some("2"))
        );
        let text = BenchReport::from_json("not json", "base.json").expect_err("text");
        assert!(text.message.starts_with("not valid JSON: "), "{text}");
        assert_eq!(text.line, Some(1));
    }
}
