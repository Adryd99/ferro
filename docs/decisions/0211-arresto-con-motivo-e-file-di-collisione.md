# ADR-0211: Arresto con motivo di `HeadlessRun` e file di collisione nelle app dei giochi

- Stato: Accettata
- Data: 2026-11-29
- Milestone: M10 (richieste dell'engine di onde precedenti)
- Precisata da: [ADR-0194](0194-divergenza-tipizzata-arresto-degli-scenari-e-file-del-gioco-headless.md) (`IssueKind::Diverged` aggiunta, gli scenari fermati con `stop_with`)

## Contesto

Tre richieste aperte da onde precedenti. ADR-0122: `HeadlessRun` non sa fermarsi con un motivo
suo, quindi `ferro replay` interrompe il ciclo dei tick, poi aggiunge da sé la riga di
`hashes.jsonl` e riscrive l'ultimo errore di `run.json` dopo `finish`, e il log dice "the run was
finished after N of M ticks"; si chiedeva un `IssueKind::Diverged` con tick e hash. ADR-0162: il
runner degli scenari fa lo stesso per un `look_at` che non si può applicare (toglie l'errore
`unfinished` e mette il suo). ADR-0130: `Game::scene_app_with` deve inserire
`CollisionFiles::new(root)` prima di `AppBuilder::build` (oggi lo fa la CLI dopo, con una seconda
ricostruzione del mondo fisico, e `ferro run` e gli scenari non lo fanno), e un `*.collision.ron`
cambiato deve ricostruire il mondo come scene e prefab.

## Decisione

**`HeadlessRun::stop_with(issue)`** (e `RunRecorder::stop_with(app, issue)`): chi esegue il run lo
chiude prima del tick successivo con il proprio motivo. `issue` diventa l'ultimo errore di
`run.json` (il motivo dell'arresto), `finish` non aggiunge `unfinished`, il rapporto non è
completo (`final_hash` nullo) e il log dice "simulation stopped: <motivo>". Lo stato dopo
l'ultimo tick eseguito si hasha e chiude `hashes.jsonl`, se quel tick non c'è già, così i file
descrivono dove l'esecuzione si è fermata (`snapshot.json` è lo stesso stato). Su un'esecuzione
già finita (tutti i tick eseguiti, o fermata da un problema) non registra nulla e restituisce
`false`: una differenza all'ultimo tick lascia l'esecuzione completa, come dice ADR-0122.

**Il tipo dell'arresto resta `unfinished`.** `IssueKind::Diverged { tick, expected, found }` non
si aggiunge in questa onda: `ferro_testkit` (`runner::capture::run_error`) fa un `match`
esaustivo su `IssueKind`, quindi una variante nuova romperebbe la compilazione di una crate che
questa traccia non può modificare. Un arresto voluto da chi chiama è proprio "il chiamante ha
chiuso il run prima dell'ultimo tick" (la definizione di `unfinished`), con il tick e il motivo
del chiamante: `ferro replay` si ferma con il tick che differisce e il messaggio con i due hash,
quindi `run.json` e `hashes.jsonl` sono quelli che ADR-0122 descrive, scritti da `ferro_app` e
non più corretti dopo. La variante tipizzata (`kind: "diverged"`) resta una richiesta, insieme al
suo ramo in `run_error`.

**File di collisione** (precisa ADR-0130 e ADR-0098):

- `Game::scene_app_with` inserisce `CollisionFiles::new(root)` prima di `build`, accanto al
  motore audio: la ricostruzione del mondo fisico dopo le funzioni di avvio vede già la cartella,
  quindi i corpi dei `CollisionFile` esistono prima del tick 0 in ogni app di un gioco (`ferro
  sim`, `inspect`, `query`, `replay`, gli scenari, la sessione con finestra), con una sola
  ricostruzione e nessun avviso sulla cartella mancante. La CLI non la inserisce più.
- `ReloadPlan::new`: un `*.collision.ron` che la scena usa (fra le sue dipendenze: il loader lo
  registra come asset del campo `CollisionFile.collision`) va in `world`, come scene e prefab; uno
  che la scena non usa resta in `unused`. Una ricostruzione crea una `CollisionFiles` nuova, che
  rilegge i file.

## Alternative considerate

- **`IssueKind::Diverged` aggiunto subito**: la compilazione di `ferro_testkit` (e i cinque
  controlli) si romperebbe finché il runner non riceve il ramo; un `#[non_exhaustive]` non aiuta,
  perché un `match` di un'altra crate vorrebbe comunque un ramo `_`.
- **Il dettaglio della differenza in un campo nuovo di `RunIssue` o `RunReport`**: anche un campo
  nuovo di `RunIssue` rompe il test kit (lo costruisce con un letterale); hash attesi e trovati
  sono già nel messaggio di `run.json` e in `data.check.divergence` di `ferro replay --json`.
- **`stop_with` che non hasha lo stato**: `ferro replay` dovrebbe continuare a scrivere da sé la
  riga di `hashes.jsonl` del tick che differisce.
- **Ogni `*.collision.ron` cambiato ricostruisce il mondo**: un file che la scena non usa farebbe
  ripartire la partita, contro la regola di ADR-0098.

## Conseguenze

- `ferro replay` usa `stop_with` e non riscrive più `run.json` né `hashes.jsonl` dopo `finish`;
  `crates/ferro_cli/src/scenes.rs` non inserisce più `CollisionFiles`.
- Test: `HeadlessRun::stop_with` (motivo, hash dell'ultimo tick, nessun `unfinished`, run già
  finito), la divergenza di `ferro replay` (`tests/replay.rs`, invariato), i corpi dei file di
  collisione al tick 0 con `scene_app_with` e la loro dipendenza che ricostruisce il mondo
  (`crates/ferro_app/tests/scene_app.rs`), la regola del `ReloadPlan`.
- Richieste: `ferro_testkit` può fermare il run con `stop_with` per un `look_at` che non si
  applica (senza togliere l'errore `unfinished`); quando potrà cambiare insieme a `ferro_app`,
  `IssueKind::Diverged { tick, expected, found }` con il suo ramo in `run_error`.
- ADR-0122, ADR-0130, ADR-0098 e ADR-0013 ricevono la riga "Precisata da: ADR-0211".
