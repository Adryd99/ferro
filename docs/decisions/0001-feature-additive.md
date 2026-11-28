# ADR-0001: Feature additive al posto di `headless`

- Stato: Accettata
- Data: 2026-11-28
- Milestone: M0

## Contesto

Il design (§10) chiede una "feature `headless` che esclude winit e la finestra" e una CI che
compili entrambe le varianti. In Cargo le feature sono additive: una feature che *toglie* codice
si rompe con l'unificazione delle feature (basta che una crate qualsiasi del grafo la attivi per
toglierla a tutti) ed è un anti-pattern documentato.

## Decisione

- La variante con finestra si ottiene con feature **additive attive di default**:
  - `window`: runner con finestra (winit), `ferro run`, hot reload interattivo;
  - `audio-device`: backend audio reale (kira + cpal); senza, resta solo il backend nullo;
  - `gamepad` (non di default, "opzionale" nel design): gamepad via gilrs.
- La variante **headless** è `--no-default-features`: niente winit, niente dispositivo audio,
  niente librerie di sistema per finestra e audio. Rendering offscreen, simulazione, test e
  tutti i comandi non interattivi funzionano uguale.
- Le crate che le definiscono (`ferro_app`, `ferro_input`, `ferro_audio`, ...) le espongono con
  lo stesso nome; `ferro_cli` le inoltra.
- Nella tabella `[workspace.dependencies]` ogni crate dell'engine ha `default-features = false`:
  chi dipende da una crate con feature dichiara le proprie e le inoltra (per esempio
  `audio-device = ["ferro_audio/audio-device"]` tra i default di `ferro_app`). Altrimenti una
  dipendenza interna riattiverebbe la feature anche con `--no-default-features` (unificazione
  delle feature di Cargo).
- Comandi: `cargo lint` / `cargo test --workspace` (finestra) e `cargo lint-headless` /
  `cargo test --workspace --no-default-features` (headless). La CI esegue entrambe.

## Alternative considerate

- Feature `headless` negativa come nel design: scartata per il problema di unificazione.
- Due binari separati: più complessità senza benefici.

## Conseguenze

- In headless un comando che richiede la finestra (`ferro run`) risponde con errore utente
  (codice 1) che spiega che il binario è stato compilato senza `window`.
- Il job Linux della CI non installa librerie di sistema per finestra e audio quando compila
  la variante headless.
