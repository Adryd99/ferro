<div align="center">

# Ferro

**A deterministic 3D FPS engine in Rust, built to be developed by AI agents.**
**The command line is the editor.**

[![CI](https://github.com/Adryd99/ferro/actions/workflows/ci.yml/badge.svg)](https://github.com/Adryd99/ferro/actions/workflows/ci.yml)
[![License: MIT OR Apache-2.0](https://img.shields.io/badge/license-MIT%20OR%20Apache--2.0-blue.svg)](#license)
[![Rust 1.100](https://img.shields.io/badge/rust-1.100-orange.svg)](rust-toolchain.toml)
![Platforms: Windows | Linux](https://img.shields.io/badge/platforms-Windows%20%7C%20Linux-lightgrey.svg)
[![Renderer: wgpu](https://img.shields.io/badge/renderer-wgpu-5b4cc4.svg)](https://wgpu.rs)

[Showcase](#showcase) · [Features](#features) · [Quick start](#quick-start) ·
[The agent workflow](#the-agent-workflow) · [Architecture](#architecture) ·
[Status](#status) · [Leggi in italiano](README.it.md)

![Neon Gauntlet: a neon arena lit by more than twenty dynamic lights](docs/media/neon_gauntlet-arena.png)

</div>

## What is Ferro?

Ferro is a 3D engine for first-person games on PC, written in Rust, whose only developer is meant
to be an AI coding agent. It has no graphical editor. Scenes, prefabs, materials, particle effects,
HUD screens and gameplay tests are plain [RON](https://github.com/ron-rs/ron) text files, and
everything an agent needs to check its own work is one CLI command away: headless simulation,
state dumps and queries, screenshots from any camera, golden-image comparisons, benchmarks and
deterministic replays. Every command prints readable text for people and a single JSON document for
agents (`--json`), with meaningful exit codes.

The engine was itself built that way: by Claude Code agents working in parallel tracks from a
[design document](docs/design.md), with every architectural choice recorded in an
[ADR](docs/decisions/) and every milestone closed by a [report](docs/milestones/) with screenshots
and measurements. Five games have been built on it so far.

### Highlights

- **The CLI is the editor.** `sim`, `inspect`, `query`, `diff`, `shot`, `sheet`, `render`,
  `scenario`, `golden`, `bench`, `replay`, `validate`, `schema`, `import`, `bake`, `live`.
- **Deterministic by construction.** Fixed 128 Hz tick, seeded RNG, `libm` math, ordered ECS
  iteration. The simulated state is hashed every tick, and an input recording replays to the same
  hashes on Windows and Linux.
- **Verifiable without a window.** Gameplay scenarios with expectations, golden images rendered on
  Mesa lavapipe, per-pass GPU timings against per-adapter baselines — all in CI.
- **A modern stylized renderer.** Clustered Forward+, cascaded shadows, image-based lighting,
  baked light probes, GTAO, bloom, GPU particles and decals, on wgpu.
- **Agent-first ergonomics.** Every error names the file, line and field with a did-you-mean;
  every format has a JSON Schema; `ferro new` scaffolds a game with its own agent instructions; a
  local live mode lets an agent inspect and tune a game while a person plays it.

## Showcase

Every game below is a separate crate in [`games/`](games/), written by agents against the engine's
public API and content formats, with its own scenarios, tests and `CLAUDE.md`.

### Neon Gauntlet — arena shooter

<table><tr>
<td width="50%"><img src="docs/media/neon_gauntlet-arena.png" alt="Neon Gauntlet arena from above"></td>
<td width="50%"><img src="docs/media/neon_gauntlet-balcony.png" alt="Neon Gauntlet arena from the balcony"></td>
</tr></table>

A wave-based neon arena: more than twenty dynamic point and spot lights, emissive materials with
bloom, baked light probes, flying drones, sentinels and armored turrets with line-of-sight AI,
jump pads, a directional dash and explosive barrels with physics chain reactions.
`cargo ferro --game neon_gauntlet run scenes/neon_arena.ron`

### Kinetic Run — parkour time trial

<table><tr>
<td width="50%"><img src="docs/media/kinetic_run-start.png" alt="Kinetic Run start line"></td>
<td width="50%"><img src="docs/media/kinetic_run-bridge.png" alt="Kinetic Run floating platforms"></td>
</tr></table>

A speedrun course of suspended architecture: Quake/Source-style movement, wall-running and
wall-jumps, an air dash recharged by hitting targets, moving kinematic platforms that carry the
player, laser gates and medal times — with deterministic replays of every run.
`cargo ferro --game kinetic_run run scenes/sky_gauntlet.ron`

### Blackout — stealth infiltration

<table><tr>
<td width="50%"><img src="docs/media/blackout-servers.png" alt="Blackout server room"></td>
<td width="50%"><img src="docs/media/blackout-atrium.png" alt="Blackout vault atrium"></td>
</tr></table>

A dark vault lit only by what hunts you: sweeping security cameras and patrol drones carry real
spot lights, and being seen is a matter of light and line of sight. Crouch, hack terminals, disable
cameras with an EMP pistol and extract without raising the alarm.
`cargo ferro --game blackout run scenes/vault_sector.ron`

### Ricochet Lab — physics puzzles

<table><tr>
<td width="50%"><img src="docs/media/ricochet_lab-demolition.png" alt="Ricochet Lab demolition chamber"></td>
<td width="50%"><img src="docs/media/ricochet_lab-domino.png" alt="Ricochet Lab domino chamber"></td>
</tr></table>

Test chambers built around the physics engine: high-restitution orbs that bank off angled walls,
crate pyramids to demolish, domino cascades, low-gravity zones, pressure plates and a radial
shockwave — all deterministic, so every puzzle has a replayable solution.
`cargo ferro --game ricochet_lab run scenes/chamber_demolition.ron`

### Angle Trainer — the reference game

<table><tr>
<td width="50%"><img src="docs/milestones/img/M9/windows-round_live.png" alt="Angle trainer: a round in progress"></td>
<td width="50%"><img src="docs/milestones/img/m4-overview.png" alt="The style reference scene"></td>
</tr></table>

The first game and the engine's yardstick: practice clearing corners against bots that peek like in
tactical shooters (wide, jiggle, shoulder, hold), with sub-tick hit registration, difficulty presets,
reaction-time and crosshair-placement statistics, and sensitivity imported from Valorant or CS2.
`cargo run --release -p ferro_cli --bin ferro -- --game angle_trainer run scenes/trainer_map.ron`

## Features

| Area | What you get |
|---|---|
| **Rendering** | wgpu and WGSL; clustered Forward+ with an explicit pass list; MSAA 4x; stable cascaded sun shadows with soft PCF; point and spot lights; IBL from an HDRI or a procedural sky; SH light probes baked by a deterministic CPU path tracer (`ferro bake`); GTAO; dual-filter bloom; AgX or ACES tonemapping; 3D LUT grading; stylized PBR (rim, wrap, specular clamp, saturation); enemy highlight; GPU particles defined in RON; box-projected decals with a bullet-hole ring; 11 debug views; offscreen capture and contact sheets |
| **Simulation** | sparse-set ECS with reflection, events, command buffers, snapshots, restore and state diffs; scenes and prefabs with typed overrides and hot reload; fixed 128 Hz step with render interpolation |
| **Physics** | rapier3d with enhanced determinism, a character controller with a Quake-style movement model, raycasts and shape casts with layers, hitboxes, collision shapes generated on import |
| **Gameplay** | sub-tick hitscan shooting (the shot goes where the screen showed the target at the click), pose history for lag-free hit registration |
| **Input** | action bindings in RON, raw mouse, sensitivity conversion from Valorant and CS2, input recording and replay |
| **Audio** | kira backend with 3D spatialization and buses; a null backend and a deterministic sound log for headless runs |
| **UI** | HUD and menus in RON with value bindings, custom crosshairs, pause and settings menus |
| **Assets** | `ferro import` for models (headless Blender), tileable materials and HDRIs: LODs, collision, KTX2 BC7/BC5, delighting, per-profile budgets, license manifests, preview contact sheets |
| **Testing** | gameplay scenarios with expectations, golden images on Mesa lavapipe with a perceptual metric, benchmarks with per-adapter baselines, determinism checks on every commit |
| **Live mode** | `ferro run --live` opens a local JSON-RPC socket: read state, change parameters and take screenshots while someone plays |

## Quick start

**Requirements:** Rust through `rustup` (the toolchain is pinned and installs itself), Git LFS,
the MSVC build tools on Windows, and on Linux Mesa lavapipe (`mesa-vulkan-drivers`) for the headless
GPU tests. A Vulkan or DX12 GPU is needed to play.

```sh
git lfs install
git clone https://github.com/Adryd99/ferro.git
cd ferro

# play a game (release build: the first one takes a few minutes)
cargo run --release -p ferro_cli --bin ferro -- --game neon_gauntlet run scenes/neon_arena.ron

# list every command
cargo ferro --help
```

Make your own game:

```sh
cargo ferro new my_game                   # games/my_game with content folders, a scene and a CLAUDE.md
cargo ferro --game my_game validate       # check every content file
cargo ferro --game my_game run scenes/empty.ron
```

## The agent workflow

An agent never needs to open a window to know whether its change works. A typical loop on the
trainer:

```sh
# simulate 1000 ticks headless and get the final state hash
cargo ferro --game angle_trainer sim scenes/trainer_map.ron --ticks 1000 --json
# dump one entity, or filter entities by component values, at a tick
cargo ferro --game angle_trainer inspect scenes/trainer_map.ron --tick 300 --entity bot_1
cargo ferro --game angle_trainer query scenes/trainer_map.ron --tick 300 "Health.current < 50"
# look at it: one camera, or a contact sheet of cameras and debug views
cargo ferro --game angle_trainer shot scenes/trainer_map.ron --camera cam_overview
cargo ferro --game angle_trainer sheet scenes/trainer_map.ron --cameras cam_overview --views lit,albedo,normals
# check it: gameplay tests, golden images, performance against a baseline
cargo ferro --game angle_trainer scenario --all
cargo ferro --game angle_trainer golden
cargo ferro --game angle_trainer bench scenes/trainer_map.ron --width 2560 --height 1440 --baseline <file>
```

A gameplay test is a RON file:

```ron
Scenario(
    scene: "scenes/range_a.ron",
    seed: 7,
    input: Script([
        (tick: 0,  look_at: "bot_1/head"),
        (tick: 10, action: Fire),
    ]),
    run_ticks: 60,
    expect: [
        At(tick: 12, entity: "bot_1", check: "Health.current == 0"),
        Event(kind: "Kill", by: "player", within_ticks: (10, 14)),
        NoErrors,
    ],
    shots: [12],
)
```

Errors are written to be acted on:

```text
scenes/valle.ron:249:37: error: `processed/props/ore.glb` does not exist in the content folder
(field `entities[36].components.MeshRenderer.mesh`, expected an existing file under the content
folder, found nothing)
```

Exit codes are stable: `0` ok, `1` user or validation error, `2` test failed, `3` internal error.

## Architecture

Thirteen small crates in strict layers: each depends only on the ones below it.

| Layer | Crate | Responsibility |
|---|---|---|
| CLI | `ferro_cli` | the `ferro` binary: every command |
| Orchestration | `ferro_app`, `ferro_testkit` | game loop, headless and windowed sessions, live mode; scenarios, goldens, benchmarks |
| Subsystems | `ferro_render`, `ferro_physics`, `ferro_assets`, `ferro_input`, `ferro_audio`, `ferro_ui` | wgpu renderer, rapier, asset pipeline, input, kira, HUD |
| Content | `ferro_scene` | scenes, prefabs and materials in RON, validation, JSON Schema, hot reload |
| ECS | `ferro_ecs`, `ferro_macros` | entities, components, events, reflection, snapshots |
| Foundation | `ferro_core` | math, time, ids, deterministic RNG, content tools |

A game is a crate that registers its components and systems and points at a content folder; the
engine contains no game logic. See the [design document](docs/design.md) and the
[decision records](docs/decisions/).

### Determinism

- Fixed 128 Hz simulation; rendering interpolates between ticks.
- Seeded, per-system random streams; no clock or environment reads inside the simulation.
- `glam` with `libm` and scalar math, so floating-point results match across platforms.
- Ordered iteration everywhere (no hash-map order), events with a world-wide sequence number.
- An xxh3 hash of the whole simulated state every tick, compared across runs, restores and
  platforms in the test suite.

### Performance

Measured offscreen at 2560×1440 on an AMD Radeon RX 9070 XT, the angle trainer's map renders in
1.9 ms of GPU time per frame (median, 2.9 ms worst case), well inside the 4.17 ms budget of the
240 fps target. The simulation costs about 37 µs per tick. Benchmarks keep per-adapter baselines so
regressions fail the check. Details in the [M9 report](docs/milestones/M9.md).

## Status

Ferro is **early and experimental** (v0.1): the APIs will change. All eleven milestones of the
[roadmap](docs/design.md#11-roadmap) are implemented and tested on Windows and Linux; what remains
is hands-on validation by human players.

| Milestone | Scope | |
|---|---|---|
| M0–M2 | workspace and CI, ECS and game loop, scenes and reflection | done |
| M3–M4 | base renderer, light and style | done |
| M5–M6 | physics, input and FPS controller, deterministic replays | done |
| M7 | asset pipeline | done |
| M8 | particles, decals, audio, HUD | done |
| M9 | the angle trainer vertical slice | done, play-testing |
| M10 | light probe baking, benchmarks, live mode | done |

## How it was built

Ferro is also an experiment in agent-driven software development. The design document fixed the
architecture, the determinism rules and eleven milestones, each closed by a definition of done that
a CLI command can verify. Agents worked in parallel git worktrees, one track per subsystem; every
track ended with an independent review whose findings were verified adversarially before being
fixed, and an integrator merged the tracks after the full checks on Windows and Linux. Most design
documents are in Italian; code, comments and messages are in English.

## Contributing

Issues and pull requests are welcome, from people and from agents. Read [`CLAUDE.md`](CLAUDE.md)
first: it holds the engine's rules (determinism, layering, a test for every feature). An
architectural change starts as an ADR in [`docs/decisions/`](docs/decisions/). Before opening a pull
request, run the same checks as CI:

```sh
cargo fmt --all --check
cargo lint && cargo lint-headless
cargo test --workspace
cargo test --workspace --no-default-features
```

## License

Licensed under either of

- Apache License, Version 2.0 ([LICENSE-APACHE](LICENSE-APACHE) or
  <http://www.apache.org/licenses/LICENSE-2.0>)
- MIT license ([LICENSE-MIT](LICENSE-MIT) or <http://opensource.org/licenses/MIT>)

at your option.

Unless you explicitly state otherwise, any contribution intentionally submitted for inclusion in
the work by you, as defined in the Apache-2.0 license, shall be dual licensed as above, without
any additional terms or conditions.
