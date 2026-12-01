# Ricochet Lab

First-person Rapier 3D physics puzzle, high-restitution bouncing orb and demolition sandbox demo built on Ferro.

## Chambers
- `scenes/chamber_demolition.ron` — **Camera 01 — Demolizione, Sponde & Gravità**: 10-crate dynamic pyramid fortress, angled amber bank-shot walls behind a carbon shield, localized `LowGravityZone` bay, and Companion Cube pressure plate puzzle.
- `scenes/chamber_ricochet.ron` — **Camera 02 — Reazione a Catena Domino & Rimbalzi**: 6-monolith deterministic domino cascade, calibrated right-wall amber bank-shot corridor (`require_bounces: 1`), Companion Cube pedestal with catcher & pressure plate, and sandbox low-gravity bay.

## Controls
- `WASD` + `Space` — Move and jump
- `LMB` (`Fire`) — Launch a pooled high-restitution CCD `RicochetOrb`
- `RMB` (`Impulse`) — Fire a radial kinetic shockwave at the aimed point
- `G` (`ToggleGravity`) — Toggle chamber-wide Earth / Moon gravity (`-9.81` vs `-2.0 m/s²`)
- `R` (`Restart`) — Instant full-chamber physics reset

## Commands
- Play (Chamber 01): `cargo ferro --game ricochet_lab run scenes/chamber_demolition.ron`
- Play (Chamber 02): `cargo ferro --game ricochet_lab run scenes/chamber_ricochet.ron`
- Validate: `cargo ferro --game ricochet_lab validate`
- Bake probes: `cargo ferro --game ricochet_lab bake scenes/chamber_demolition.ron`
- Scenarios: `cargo ferro --game ricochet_lab scenario --all --out out/ricochet_scenarios`
- Regenerate procedural PBR textures & WAVs: `RICOCHET_GEN_ASSETS=1 cargo test -p ricochet_lab --test assets`
