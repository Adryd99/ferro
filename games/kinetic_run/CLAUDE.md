# Kinetic Run — guida del gioco demo

`kinetic_run` è un parkour FPS e speedrun time-trial sviluppato come seconda dimostrazione
delle capacità di **Ferro**: fisica Rapier 3D deterministica a 128 Hz con movimento in stile
Quake/Source, piattaforme mobili `Kinematic` con trasporto fluido del giocatore, **wall-run e
wall-jump** su pannelli vermiglio, **air-dash** con ricarica istantanea all'abbattimento dei
bersagli, portali laser sbloccabili, ombre solari CSM su architettura sospesa in stile
*Mirror's Edge*, light probe SH L2 cotti (`ferro bake`), audio 3D procedurale e cronometro
speedrun con medaglie (Ferro / Oro / Argento / Bronzo).

## Comandi principali

```sh
# Gioca in finestra (scegli tra Sky Citadel 140 m e Sprint Express 65 m dal menu)
cargo ferro --game kinetic_run run scenes/sky_gauntlet.ron

# Registra una run e verificala in replay deterministico!
cargo ferro --game kinetic_run record scenes/sprint_trial.ron --out out/my_run.input.ron
cargo ferro --game kinetic_run replay out/my_run.input.ron

# Valida tutti i file RON, scenari e probe
cargo ferro --game kinetic_run validate

# Ricalcola i light probe SH L2
cargo ferro --game kinetic_run bake scenes/sky_gauntlet.ron
cargo ferro --game kinetic_run bake scenes/sprint_trial.ron

# Esegui tutti gli scenari deterministici
cargo ferro --game kinetic_run scenario --all

# Benchmark GPU/CPU a 1440p
cargo ferro --game kinetic_run bench scenes/sky_gauntlet.ron

# Test della crate (determinismo, asset, scenari e hook)
cargo test -p kinetic_run
```

## Controlli in gioco

- **WASD**: corsa ad alta velocità e air-strafe
- **Spazio / Rotella giù**: salto · **wall-jump** durante il wall-run sui muri rossi
- **Shift sinistro / Tasto destro del mouse**: **Air-Dash** direzionale (si ricarica subito quando colpisci un bersaglio blu!)
- **Tasto sinistro del mouse**: **Kinetic Pistol** (`-1.5 s` per ogni bersaglio blu distrutto + sblocco portali laser)
- **R**: **Riavvio rapido** istantaneo sulla linea di partenza
- **ESC**: pausa e impostazioni
