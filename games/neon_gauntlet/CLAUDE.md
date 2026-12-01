# Neon Gauntlet — guida del gioco demo

`neon_gauntlet` è un arena FPS al neon sviluppato come prima dimostrazione delle capacità di
**Ferro**: Forward+ PBR stilizzato con oltre 20 luci locali dinamiche (`PointLight` e
`SpotLight`), light probe SH L2 precalcolati (`ferro bake`), materiali `Emissive` con bloom
dual-filter, particelle GPU compute con collisione depth, decals, fisica Rapier 3D a 128 Hz
(movimento arena, 4 jump-pad smeraldo, cyber-dash, 6 barili esplosivi dinamici con reazioni a
catena), audio 3D spazializzato procedurale (Kira), HUD e menu completi in RON.

## Comandi principali

```sh
# Giocare in finestra (con menu di avvio, hot reload e impostazioni)
cargo ferro --game neon_gauntlet run scenes/neon_arena.ron

# Giocare con modalità live JSON-RPC
cargo ferro --game neon_gauntlet run scenes/neon_arena.ron --live

# Validare tutti i file RON, asset e probe
cargo ferro --game neon_gauntlet validate

# Ricalcolare i light probe SH L2 (1445 probe in ~0.15 s)
cargo ferro --game neon_gauntlet bake scenes/neon_arena.ron

# Eseguire tutti gli scenari deterministici (con screenshot)
cargo ferro --game neon_gauntlet scenario --all

# Benchmark GPU/CPU (target 240+ fps a 1440p)
cargo ferro --release --game neon_gauntlet bench scenes/neon_arena.ron

# Test della crate (determinismo, scenari, asset procedurali, hook e UI)
cargo test -p neon_gauntlet
```

## Controlli in gioco

- **WASD**: movimento (alta velocità arena + controllo aereo)
- **Spazio / Rotella giù**: salto
- **Shift sinistro / Tasto destro del mouse**: **Cyber-Dash** direzionale (cooldown 1.6 s)
- **Tasto sinistro del mouse**: **Pulse Rifle** automatico (×3 danno critico sui nuclei luminosi)
- **R**: ricarica manuale
- **ESC**: pausa e impostazioni (sensibilità Valorant/CS2, FOV, mirino, audio, FPS cap)

## Architettura del gioco (`src/`)

- `components.rs`: `Health`, `Enemy` (`Striker`, `Sentinel`, `Bastion`), `ExplosiveBarrel`,
  `JumpPad`, `HealthPickup`, `DashAbility`, `SpinProp`.
- `weapon.rs`: `PulseWeapon`, `WeaponState`, `neon_trigger` (fuoco automatico e ricarica).
- `combat.rs`: `neon_damage`, `neon_barrel_blast` (AoE, reazioni a catena, impulsi fisici
  dinamici su barili vicini, flash e particelle), `neon_dead_player`.
- `movement.rs`: `neon_jump_pads`, `neon_dash`, `neon_pickups`, `neon_spin_props`.
- `ai.rs`: `neon_enemy_ai` (droni volanti in orbita 3D, sentinelle terrestri, torrette
  corazzate con `SpotLight` direzionale, raycast di linea di vista deterministico).
- `arena.rs`: `neon_arena_init`, `neon_arena_flow` (5 ondate crescenti, modalità Standard /
  Blitz / Infinita, 3 difficoltà, moltiplicatore combo fino a ×5).
- `feedback.rs`, `sounds.rs`, `hud.rs`, `settings.rs`, `summary.rs`, `play.rs`: HUD, audio
  2D/3D, riepilogo JSON in `sessions/` e hook della finestra.
