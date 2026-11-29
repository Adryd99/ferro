//! Benchmarks of a scene (design §6 and §10, ADR-0203): CPU time per tick and per system, GPU
//! time per pass, frame counters, and the comparison with a baseline measured on the same
//! adapter.
//!
//! [`run`] runs a game's app headless with its run files (`HeadlessRun`, ADR-0014) and renders
//! one offscreen frame after every tick (`Offscreen::capture`, ADR-0111); the ticks and frames
//! after the warmup become a [`BenchReport`] (`bench.json`): [`Summary`] statistics (nearest-rank
//! median, p95, min, max, mean) of the tick and system times read back from `metrics.jsonl`, of
//! the extract and the capture, of the GPU time of each pass and of the whole frame, and the
//! [`CounterRange`] of every counter of the frame metrics. [`compare`] checks a report against a
//! baseline (a saved report): a series whose minimum got slower beyond the [`Tolerance`] is a
//! regression (noise only adds time, so the fastest sample is the steadiest cost). Baselines
//! live in the game's content folder as [`baseline_path`] (`bench/<scene>.<adapter key>.json`).

mod baseline;
mod key;
mod report;
mod run;
mod stats;

pub use baseline::{
    BaselineComparison, CounterChange, CounterStatus, DEFAULT_NOISE_FLOOR_MS, DEFAULT_TOLERANCE,
    Incompatible, MAX_TOLERANCE, TimeChange, TimeStatus, Tolerance, check_before, compare,
};
pub use key::{BENCH_DIR, adapter_key, baseline_path, scene_label};
pub use report::{
    BENCH_JSON, BenchAdapter, BenchReport, BenchSetup, BuildInfo, CpuTimes, FrameSample, GpuTimes,
    PassTimes, REPORT_VERSION, Series, SystemTimes,
};
pub use run::{BenchError, BenchOptions, BenchRun, NO_TIMESTAMPS, SHOTS_DIR, run};
pub use stats::{CounterRange, Summary};
