# Ferro — istruzioni per l'agente

Ferro è un motore 3D in Rust per giochi FPS su PC, sviluppato da un agente AI: niente editor
grafico, tutto si crea, si modifica e si verifica da file di testo e dalla CLI `ferro`.

- Design completo: [docs/design.md](docs/design.md) — non si modifica.
- Decisioni successive: [docs/decisions/](docs/decisions/) (ADR). Un ADR accettato vince sul design.
- Report delle milestone: [docs/milestones/](docs/milestones/).

## Come si lavora

- Milestone nell'ordine del design §11, con le onde parallele di ADR-0006. A fine milestone:
  report in `docs/milestones/Mx.md` (cosa è fatto, screenshot, metriche, decisioni) e si
  prosegue senza attendere conferma (richiesta dell'utente, 2026-11-28).
- Nei casi dubbi scegli l'opzione più semplice coerente con il design e scrivila come ADR in
  `docs/decisions/` **prima** di implementarla. Semplicità batte generalità; annota l'alternativa.
- Nessuna funzione dell'engine senza un bisogno del trainer angoli (`games/angle_trainer`).
- Ogni funzione nuova arriva con il suo test (unitario, scenario o golden). Niente lavoro
  dichiarato finito con un controllo rosso.
- Lavoro visivo: genera gli screenshot e aprili tu stesso (tool Read) prima di dichiararlo
  finito; allegali al report.

## Comandi

| Cosa | Comando |
|------|---------|
| Formattazione | `cargo fmt --all` (controllo: `cargo fmt --all --check`) |
| Lint, variante con finestra | `cargo lint` |
| Lint, variante headless | `cargo lint-headless` |
| Test | `cargo test --workspace` e `cargo test --workspace --no-default-features` |
| CLI da sorgente | `cargo ferro <argomenti>`, es. `cargo ferro --version --json` |
| Gamepad (feature opzionale) | `cargo clippy -p ferro_input --all-targets --features gamepad -- -D warnings` e `cargo test -p ferro_input --features gamepad` |

Un cambiamento è pronto solo con tutti e cinque i controlli verdi (gli stessi della CI).

## Principi (design §1)

1. **Tutto è testo**: scene, prefab, materiali, particelle, input, configurazioni in RON;
   i binari esistono solo come output della pipeline asset.
2. **Deterministico**: stesso seed, stessi input, stessa build → stesso stato a ogni tick.
3. **Headless prima di tutto**: ogni funzione gira senza finestra; il render funziona offscreen
   anche senza GPU (lavapipe).
4. **Osservabile**: stato, eventi, metriche e immagini sempre ispezionabili in JSON o PNG.
5. **Interrogabile**: la CLI `ferro` con output strutturato è l'interfaccia principale.
6. **Errori azionabili**: ogni errore indica file, riga, campo e cosa ci si aspettava.
7. **Moduli piccoli** con interfacce stabili e test propri.

## Regole di determinismo (design §4, ADR-0007)

- La simulazione avanza a tick fissi (default 128 Hz) e non legge mai l'orologio reale; il
  rendering interpola tra due tick.
- Un solo RNG per mondo (`rand_pcg`), seminato dalla scena o da `--seed`; sotto-stream per
  sistema derivati dal seed.
- Vietato iterare `HashMap`/`HashSet` nella simulazione: usa `BTreeMap`, `IndexMap` o vettori
  ordinati per id.
- Vietato leggere ora, variabili d'ambiente o tempi dei thread dentro i sistemi.
- `f32` con la stessa build; niente fast-math né intrinseche che cambiano risultato tra CPU.
- Rapier con la feature `enhanced-determinism`.
- Ordine dei sistemi esplicito, mai dedotto; simulazione single-thread in v1.
- Hash dello stato a ogni tick (componenti serializzati in ordine di entità); il test di
  determinismo esegue lo stesso scenario due volte e confronta gli hash tick per tick.
- Animazione, particelle, decals e interpolazione sono solo visivi: non scrivono mai nello
  stato simulato (ADR-0007).

## Convenzioni di codice

- Rust 1.100.1 bloccato in `rust-toolchain.toml`, edition 2024 (ADR-0003).
- Codice, commenti, log e messaggi della CLI in inglese; documenti in italiano (ADR-0004).
- `thiserror` nelle librerie, `anyhow` solo nel binario CLI.
- Niente `unwrap()` fuori dai test (lint `clippy::unwrap_used`); `expect("motivo")` solo per
  invarianti documentate.
- `unsafe` vietato (lint `unsafe_code = "deny"`), salvo nello storage dell'ECS se misurato e
  necessario: `#[allow(unsafe_code)]` locale e commento `// SAFETY:`.
- Ogni elemento pubblico ha una doc comment (lint `missing_docs`); ogni crate ha i suoi test.
- Strati delle crate (ADR-0005): si dipende solo da strati inferiori; il test `layering` lo
  verifica.
- Feature additive (ADR-0001): `window` e `audio-device` attive di default, `gamepad`
  opzionale; la variante headless è `--no-default-features`. Nella tabella del workspace le
  crate dell'engine hanno `default-features = false`: chi le usa inoltra le feature.
- Contratto della CLI (ADR-0002): su stdout solo il risultato (un documento JSON con
  `--json`), log su stderr, codici di uscita 0/1/2/3.
- Profilo dev: `opt-level = 1` per il nostro codice, `3` per le dipendenze.

## Dipendenze esterne

- Le versioni stanno in `[workspace.dependencies]` del `Cargo.toml` radice; le crate usano
  `nome.workspace = true`. `Cargo.lock` è versionato.
- Prima di usare o aggiornare una crate verifica la versione (`cargo info <crate>`) e leggi la
  documentazione **della versione installata**: il sorgente è in
  `~/.cargo/registry/src/*/<crate>-<versione>/` (esempi, test, CHANGELOG). Non scrivere API a
  memoria: wgpu, winit e altre cambiano spesso.

## Struttura (design §10)

```
crates/        ferro_core ferro_ecs ferro_scene ferro_assets ferro_physics ferro_render
               ferro_audio ferro_input ferro_ui ferro_app ferro_testkit ferro_cli
games/         angle_trainer (src/ e content/: raw processed scenes prefabs materials
               particles sounds style input scenarios golden)
shaders/       WGSL con include condivisi
tools/blender/ script Python della pipeline asset
docs/          design.md, decisions/ (ADR), milestones/ (report)
```

Gli asset pesanti (glb, ktx2, hdr, png, ...) vanno in Git LFS (`.gitattributes`); i file di
testo sono salvati con fine riga LF ovunque, perché gli hash dei contenuti non dipendano dalla
piattaforma.

## Rendering e golden

- Le golden sono canoniche su Linux + lavapipe con Mesa bloccata (ADR-0008); su Windows e GPU
  reali i test golden risultano `skipped`, non superati. Sono test `#[ignore]` con `golden` nel
  nome: `cargo test -- --ignored golden`.
- In WSL (o nel container della CI) imposta sempre:
  `VK_DRIVER_FILES=/usr/share/vulkan/icd.d/lvp_icd.json WGPU_BACKEND=vulkan
  WGPU_ADAPTER_NAME=llvmpipe GALLIUM_OVERRIDE_CPU_CAPS=avx LP_NATIVE_VECTOR_WIDTH=256`.
- `ferro golden --update` (o `FERRO_GOLDEN_BLESS=1`) solo dopo aver aperto e controllato le
  nuove immagini.
- I test GPU senza adapter scrivono `skipped <test>: <motivo>` su stderr e passano;
  `FERRO_GPU_REQUIRE=1` li fa fallire (attivo nei job Linux della CI, ADR-0023). Su Windows un
  test GPU che fallisce con "Out of Memory" mentre un gioco usa la GPU va rieseguito da solo.
- `FERRO_GOLDEN_REQUIRE=1` fa fallire un golden saltato (attivo nella CI);
  `FERRO_GOLDEN_FORCE=1` confronta anche fuori dall'ambiente canonico, segnalando le differenze
  (ADR-0070). Output in `target/golden-output/<scena>/<camera>_<tick>.png` con `.json`,
  `.diff.png`, `.expected.png` e `.compare.png`.
- Lo sparo usa la mira al momento del clic (campione sub-tick, ADR-0009).
