# Ferro

**A 3D FPS engine in Rust built to be developed by AI agents.** There is no graphical editor:
the command line is the editor. Scenes, prefabs, materials, particles, HUD and gameplay tests are
plain RON text files, and every result an agent needs to check its own work is a CLI command away —
headless simulation, state dumps, screenshots, golden images, benchmarks — with human-readable
output by default and `--json` for agents.

[![CI](https://github.com/Adryd99/ferro/actions/workflows/ci.yml/badge.svg)](https://github.com/Adryd99/ferro/actions/workflows/ci.yml)
[![License: MIT OR Apache-2.0](https://img.shields.io/badge/license-MIT%20OR%20Apache--2.0-blue.svg)](#license)

*[Leggi in italiano](README.it.md)*

![The style reference scene](docs/milestones/img/m4-overview.png)

The engine itself was written by Claude Code agents working in parallel tracks, each with an
independent adversarial review, from a [design document](docs/design.md) and
[100+ architecture decision records](docs/decisions/). The first game built on it is an
**angle trainer**: practice clearing corners against bots that peek like in tactical shooters.

> **Status:** early and experimental (v0.1). All eleven milestones of the roadmap are implemented
> and tested on Windows and Linux; the hands-on checks of a human player (feel, look at 240+ fps)
> are in progress. APIs will change. See [docs/milestones/](docs/milestones/).

## Why it is different

- **The CLI is the editor.** `ferro sim`, `inspect`, `query`, `diff`, `shot`, `sheet`, `render`,
  `scenario`, `golden`, `bench`, `replay`, `validate`, `schema`… Every command has meaningful exit
  codes (0 ok, 1 user error, 2 test failed, 3 internal error).
- **Deterministic by construction.** Fixed 128 Hz tick, seeded RNG, libm math, ordered ECS
  iteration. The simulated state is hashed every tick: the same input recording replays to the
  same hashes on Windows and Linux, which is checked in CI.
- **Everything is verifiable headless.** Gameplay scenarios in RON with expectations
  (`At(tick: 12, entity: "bot_1", check: "Health.current == 0")`), golden images rendered on
  Mesa lavapipe, per-pass GPU timings with per-adapter baselines.
- **Designed for agents.** Errors name the file, line and field with a did-you-mean; JSON Schema
  for every format; a [`CLAUDE.md`](CLAUDE.md) with the rules an agent must follow;
  `ferro new <game>` scaffolds a game with its own agent instructions. A local live mode
  (`ferro run --live`) lets an agent read state, tweak parameters and take screenshots while a
  person plays.

## Features

- **Rendering** (wgpu, WGSL): clustered Forward+, MSAA 4x, stable cascaded sun shadows,
  point and spot lights, image-based lighting from an HDRI or a procedural sky, baked SH light
  probes (deterministic CPU path tracer, `ferro bake`), GTAO, bloom, AgX/ACES tonemapping, LUT
  grading, a stylized PBR model (rim, wrap, saturation), enemy highlight, GPU particles from RON,
  box-projected decals with a bullet-hole ring, debug views, offscreen capture and contact sheets.
- **Simulation**: sparse-set ECS with reflection, snapshots and restore; scenes and prefabs with
  overrides; hot reload; rapier physics with a character controller and hitboxes; sub-tick
  hitscan shooting (the shot goes where the screen showed the target at the click).
- **Input, audio, UI**: action bindings, raw mouse, sensitivity conversion from Valorant and CS2,
  input recording and replay; kira audio with a null backend for headless runs; HUD and menus
  in RON.
- **Asset pipeline**: `ferro import` for models (Blender headless), textures and HDRIs, with
  LODs, collision shapes, KTX2, budgets per profile and license manifests.

| | |
|---|---|
| ![The angle trainer: a round in progress](docs/milestones/img/M9/windows-round_live.png) | ![Light probes: before and after the bake](docs/milestones/img/m10-course-after.png) |
| The angle trainer: a round in progress | The trainer course with baked light probes |

![Shot effects: muzzle flash and tracer, sparks, bullet hole, hit on the head](docs/milestones/img/M8/m8_shot_effects-windows-details.png)

## Quick start

Requirements: Rust through `rustup` (the toolchain is pinned in `rust-toolchain.toml`), Git LFS,
on Windows the MSVC build tools, on Linux Mesa lavapipe (`mesa-vulkan-drivers`) for the headless
GPU tests.

```sh
git lfs install
git clone https://github.com/Adryd99/ferro.git && cd ferro

# play the angle trainer (Windows or Linux with a GPU)
cargo run --release -p ferro_cli --bin ferro -- run scenes/trainer_map.ron

# the agent's view of the same game
cargo ferro --help
cargo ferro sim scenes/trainer_map.ron --ticks 1000 --json
cargo ferro shot scenes/trainer_map.ron --camera cam_overview
cargo ferro scenario --all

# start a new game crate under games/
cargo ferro new my_game
```

Checks (the same as CI):

```sh
cargo fmt --all --check
cargo lint && cargo lint-headless
cargo test --workspace
cargo test --workspace --no-default-features
```

## Layout

```text
crates/ferro_core     math, time, ids, deterministic RNG, content tools
crates/ferro_ecs      entities, components, events, reflection, snapshots
crates/ferro_scene    scenes, prefabs and materials in RON, validation, JSON Schema
crates/ferro_assets   asset database, glTF, KTX2, manifests, import pipeline
crates/ferro_physics  rapier wrapper, character controller, hitboxes, raycasts
crates/ferro_render   wgpu renderer: passes, lights, IBL, probes, particles, decals
crates/ferro_audio    kira backend and null backend, deterministic sound log
crates/ferro_input    actions, raw mouse, recordings and replay
crates/ferro_ui       HUD and menus from RON
crates/ferro_app      game loop, headless and windowed sessions, live mode
crates/ferro_testkit  scenarios, golden images, benchmarks
crates/ferro_cli      the `ferro` binary
games/angle_trainer   the first game
docs/                 design, decisions (ADRs), milestone reports
```

## How it was built

Ferro is also an experiment in agent-driven development. The [design document](docs/design.md)
fixed the architecture, the determinism rules and eleven milestones, each closed by a definition
of done that a CLI command can verify. Agents worked in parallel git worktrees, one track per
subsystem; every track ended with an independent review whose findings were verified
adversarially before being fixed, and an integrator merged the tracks with the full checks on
Windows and Linux. Every decision not in the design is an [ADR](docs/decisions/), and every
milestone has a [report](docs/milestones/) with screenshots and measurements. Most documents are
in Italian; code, comments and messages are in English.

## Contributing

Issues and pull requests are welcome, from people and from agents. Read [`CLAUDE.md`](CLAUDE.md)
first: it holds the engine's rules (determinism, layering, tests for every feature). An
architecture change starts as an ADR in `docs/decisions/`.

## License

Licensed under either of

- Apache License, Version 2.0 ([LICENSE-APACHE](LICENSE-APACHE) or
  <http://www.apache.org/licenses/LICENSE-2.0>)
- MIT license ([LICENSE-MIT](LICENSE-MIT) or <http://opensource.org/licenses/MIT>)

at your option.

Unless you explicitly state otherwise, any contribution intentionally submitted for inclusion in
the work by you, as defined in the Apache-2.0 license, shall be dual licensed as above, without
any additional terms or conditions.
