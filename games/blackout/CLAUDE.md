# Blackout

First-person stealth & dynamic `SpotLight` infiltration demo built on Ferro.

## Sectors
- `scenes/vault_sector.ron` — **Settore 01 — Caveau Centrale**: 2 sweeping `SpotLight` security cameras, 2 corridor patrol drones with moving `SpotLight`s and 3D spatial sonar pings, datacenter cover racks, 2 hackable terminals, 2 exposed security cores, a kinematic armored vault door and emerald extraction bay.
- `scenes/server_wing.ron` — **Settore 02 — Ala Server**: compact high-tension infiltration wing with 1 sweeping camera, 1 crossing patrol drone, 1 terminal, 1 exposed core and rapid vault extraction.

## Controls
- `WASD` + `Shift` (walk) + `Ctrl` / `C` (crouch to reduce spotlight visibility)
- `LMB` (`Fire`) — Silenced EMP pistol (disables cameras/drones for 8 s or destroys exposed security cores)
- `E` (`Interact`) — Hack nearby security terminals (+2 EMP charges)
- `F` / `RMB` (`ToggleFlashlight`) — Tactical flashlight (increases visibility to patrols)
- `R` (`Restart`) — Instant mission restart to retry a zero-alert **FANTASMA** run

## Commands
- Play (Vault Sector): `cargo ferro --game blackout run scenes/vault_sector.ron`
- Play (Server Wing): `cargo ferro --game blackout run scenes/server_wing.ron`
- Validate: `cargo ferro --game blackout validate`
- Bake probes: `cargo ferro --game blackout bake scenes/vault_sector.ron`
- Scenarios: `cargo ferro --game blackout scenario --all --out out/blackout_scenarios`
- Regenerate procedural PBR textures & WAVs: `BLACKOUT_GEN_ASSETS=1 cargo test -p blackout --test assets`
