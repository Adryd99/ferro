# ADR-0022: Shader WGSL — include, embedding, validazione

- Stato: Accettata
- Data: 2026-11-28
- Milestone: M3

## Contesto

Il design (§10) prevede una cartella `shaders/` con "WGSL con include condivisi". WGSL non ha
un preprocessore; gli shader cambiano spesso e un errore deve emergere senza GPU (anche in
CI), con file e riga del sorgente originale.

## Decisione

- I sorgenti stanno in `shaders/` alla radice del repository: un file di ingresso per modulo
  (es. `forward.wgsl`) e file condivisi (es. `common.wgsl`). `shaders/ui/` appartiene a
  `ferro_ui`, che non è obbligata a usare questo meccanismo.
- **Include**: una riga `#include "file.wgsl"` (da sola sulla riga) viene sostituita dal file
  indicato. Ogni file entra al massimo una volta per modulo; un ciclo, un file sconosciuto o
  una direttiva malformata sono errori con file e riga. L'espansione tiene una mappa delle
  righe, così gli errori di naga indicano il file e la riga originali.
- I sorgenti sono incorporati nel binario con `include_str!` ed espansi alla creazione dei
  moduli: i binari non dipendono dalla cartella `shaders/` a runtime.
- **Varianti senza preprocessore**: un punto di ingresso per variante (es. un fragment per
  modello di materiale) e uniform per le scelte per frame (debug view). Ogni programma usato da
  una pipeline (modulo più punti di ingresso) è elencato in `ShaderProgram::ALL`.
- **Validazione**: un test unitario espande, analizza e valida con naga (`wgpu::naga`) ogni
  programma, senza GPU; controlla anche che i punti di ingresso esistano, che le struct uniform
  abbiano gli stessi campi (nome e offset) e la stessa dimensione delle struct Rust e che le
  costanti condivise coincidano.

## Alternative considerate

- `naga_oil` o preprocessori WGSL esistenti: una dipendenza e più funzioni del necessario
  (moduli, define condizionali).
- Espansione in `build.rs`: errori meno leggibili e un passo di build in più.
- Costanti `override` di WGSL per le varianti: si risolvono alla creazione della pipeline e
  la validazione con naga richiederebbe di risolverle per ogni combinazione.

## Conseguenze

- Aggiungere uno shader significa aggiungere il file a `shaders/`, alla tabella dei sorgenti e
  il programma a `ShaderProgram::ALL`; il test lo valida da subito.
- `cargo test -p ferro_render` rileva gli errori di shader anche dove non c'è una GPU.
