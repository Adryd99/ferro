# ADR-0160: Runner degli scenari e comando `ferro scenario`

- Stato: Accettata
- Data: 2026-11-28
- Milestone: test kit (onda 3; precisa ADR-0072)
- Precisata da: [ADR-0162](0162-input-degli-scenari.md) (input degli scenari, sessione registrata)
- Precisata da: [ADR-0200](0200-screenshot-degli-scenari.md) (screenshot con la cattura offscreen e loro golden)

## Contesto

ADR-0072 fissa il formato degli scenari, la semantica dei tick (lo stato al tick N è il mondo
dopo la fase `Commands` del tick N), i dati del run (`RunRecord`), il report e i codici di uscita
di `ferro scenario`; ADR-0013 offre `HeadlessRun` a passi proprio per il runner, ADR-0014 i file
di un'esecuzione, ADR-0099 l'envelope `test_failed` e i controlli di `ferro validate` sugli
scenari. Mancano: dove vive il runner e come costruisce il gioco, come diventano `RunRecord` lo
snapshot dell'ECS, gli eventi e gli errori, cosa succede quando l'esecuzione si ferma, cosa fare
di input e screenshot finché il collegamento dell'input (ADR-0140) e la cattura offscreen non sono
in `main`, quali file scrive, come `ferro scenario` sceglie e riporta più scenari.

## Decisione

**Runner** (`ferro_testkit::runner`, strato 6 sopra `ferro_app`, ADR-0005):

- `run(game, root, scenario, options)` costruisce l'app con `Game::scene_app_with(root, scene,
  Some(seed), opzioni)`: il seed dello scenario (obbligatorio) vince su quello della scena, e le
  opzioni portano l'input dello scenario (ADR-0162). `run_app(app, scenario, options)` esegue
  un'app già costruita dalla scena, che deve essere nuova (tick 0), avere il seed dello scenario
  e uno scenario senza input, altrimenti errore (i tick dello scenario contano da 0).
- Prima di eseguire: `Scenario::validate`; con almeno un errore non gira nulla
  (`RunnerError::Invalid` con le diagnostiche). I controlli sui contenuti (la scena si carica, le
  entità nominate esistono) restano in `ferro validate`, che `ferro scenario` esegue prima.
- **Tick**: `HeadlessRun` con `ticks = run_ticks` e `hash_every = 1`, così `hashes.jsonl` ha
  l'hash di ogni tick (il confronto tick per tick del design §10). Dopo ogni `step()` che
  completa il tick T il runner legge le righe degli eventi del tick (le stesse che `HeadlessRun`
  scrive: `ferro_app::event_lines`, eventi del mondo e righe sonore, ADR-0140), lo snapshot se T
  è in `snapshot_ticks()` e lo screenshot se T è in `shot_ticks()`.
- **Snapshot**: dallo `Snapshot` dell'ECS, per ogni entità **con nome** il nome diventa la chiave
  e l'oggetto dei suoi componenti il valore (`Name` escluso, come nello snapshot dell'ECS); le
  entità senza nome e le risorse non ci sono, perché le aspettative nominano entità.
- **Eventi**: ogni riga diventa un `EventRecord` passando per il suo JSON, quindi `tick`, `kind`,
  `entity` e `by` (nomi) e gli altri campi della riga fra quelli liberi, come in `events.jsonl`.
- **Errori**: ogni `RunIssue` del rapporto diventa un `RunError` con il tick e un messaggio che
  dice il tipo (`system `x` panicked: ...`, il testo dell'errore del comando, `the event log
  failed: ...`, `the state hash failed: ...`). Un'esecuzione che si ferma (panic, log eventi o
  hash falliti) imposta `RunRecord.stopped_at` al tick dell'errore: un `At` a quel tick o dopo
  è `failed` ("the run stopped at tick N"), non un errore del runner, e il report ha `stopped`.
  **Uno scenario la cui esecuzione si è fermata non passa** anche se ogni aspettativa passa: un
  gioco che va in panic non supera un test.
- **Screenshot**: finché la cattura offscreen non arriva al runner (onda successiva), ogni tick
  di `shots` compare nel report come `skipped` con il motivo, mai come preso o superato
  (ADR-0070: uno skip non è un successo); `RunRecord.shots` resta vuoto e `skipped_shots` porta
  i motivi. Il riepilogo conta gli screenshot saltati.
- **Input**: registrazioni e script, i loro controlli e la sessione registrata di uno script
  sono in ADR-0162. (Nel primo passo, prima del collegamento di ADR-0140, uno scenario con
  input era un errore del runner che non eseguiva nulla: un input ignorato in silenzio darebbe
  esiti falsi.)
- **File** (con `out_dir`): quelli di `HeadlessRun` (`events.jsonl`, `hashes.jsonl`,
  `metrics.jsonl`, `run.json`, `snapshot.json` con lo stato all'ultimo tick), poi
  `snapshot_<T>.json` per ogni tick di `snapshot_ticks()` (lo snapshot completo dell'ECS nel
  formato di `ferro inspect --out`, che `ferro diff` e `ferro sim --from` accettano), per uno
  script `session.input.ron` (ADR-0162) e `report.json` (`ScenarioResult`: file, scena, seed,
  `run_ticks`, tick completati, hash finale, esito e report). All'inizio si cancellano i
  `snapshot_<n>.json`, `session.input.ron` e il `report.json` di un'esecuzione precedente, così
  la cartella mostra solo l'ultima. `files` di `run.json` elenca i file di `HeadlessRun`
  (scritto prima degli altri); `ScenarioRun::files` e l'uscita di `ferro scenario` li elencano
  tutti, in ordine di nome.
- **Determinismo**: due esecuzioni dello stesso scenario con la stessa build danno lo stesso
  `ScenarioResult` e gli stessi `events.jsonl`, `hashes.jsonl`, snapshot e `report.json` byte per
  byte; `run.json` e `metrics.jsonl` contengono tempi reali (ADR-0014). Il report non contiene
  tempi né percorsi assoluti, salvo il file di uno scenario fuori dalla cartella dei contenuti,
  che resta come indicato.
- **Esito** (`ScenarioOutcome`): `passed` se ogni aspettativa passa e l'esecuzione non si è
  fermata; `failed` se un'aspettativa è `failed` o l'esecuzione si è fermata; altrimenti `error`.

**`ferro scenario <file> | --all [--out DIR]`**:

- `<file>` è un percorso di contenuto (`scenarios/bot_peeks_wide.ron`) se esiste nella cartella
  dei contenuti, altrimenti un percorso del file system, anche fuori dalla cartella (uno scenario
  scritto al volo usa comunque scene e prefab del gioco); un file che non esiste è `not_found`
  con il "did you mean", o con il motivo per cui l'argomento non è un percorso di contenuto
  (`\` come separatore, `./` all'inizio), come in `ferro sim`. `--all` prende ogni `.ron` sotto `scenarios/`, ricorsivamente, in ordine
  di percorso; senza scenari il comando riesce con zero scenari. `<file>` e `--all` si escludono;
  nessuno dei due è un errore `usage`.
- **Nome** di uno scenario: il percorso sotto `scenarios/` senza `.ron` (`sub/peek`), altrimenti
  il nome del file senza `.ron`. I file vanno in `<out>/scenarios/<nome>/` (default `out`).
- **Prima di eseguire** ogni scenario scelto riceve i controlli di `ferro validate` (parse,
  `validate` con le posizioni, l'input con i binding e la scena del gioco come dice ADR-0162, la
  scena si carica, le entità nominate esistono). Con almeno un errore il comando esce con
  `validation` (codice 1) e tutte le diagnostiche, senza eseguire nulla (`2 scenarios invalid (1
  error); nothing was run`): uno scenario è non valido quando i suoi controlli trovano un
  errore, anche in un file che usa (i binding del gioco, la sua registrazione), e l'errore di
  un file usato da più scenari compare una volta. Gli avvisi compaiono nel risultato. Un
  problema che solo la costruzione dell'app trova (un file dei suoni rotto) è anch'esso
  `validation`, con il messaggio del runner, che nomina lo scenario.
- **Uscita umana** (stdout): per scenario una riga `PASSED|FAILED|ERROR <file> (scene <scena>,
  seed <s>, <n> ticks)`, poi per aspettativa `[i] passed|failed|error[ (fonte)] <aspettativa
  come scritta>` con il messaggio (tick e valori trovati), per quelle non superate anche
  `actual:` e lo screenshot, poi l'esecuzione fermata, gli screenshot e la cartella; uno
  scenario che non ha girato è una riga `ERROR <file>: not run: <motivo>`; infine una riga di
  riepilogo (`2 scenarios: 2 passed, 0 failed, 0 errors; 15 expectations: ...`, più gli
  screenshot saltati). **`--json`**: `data` ha `content` (la cartella), `scenarios`, `summary`
  (scenari e aspettative per esito, `shots_skipped`) e `diagnostics` (gli avvisi). Uno scenario
  eseguito è `{name, out_dir, files, ...}` con, allo stesso livello, i campi di `report.json`
  (`file`, `scene`, `seed`, `run_ticks`, `completed_ticks`, `final_hash`, `outcome`, `report`);
  uno che non ha potuto girare è `{name, file, outcome: "error", error_source: "runner",
  message}` e non ha cartella.
- **Codici di uscita** su tutti gli scenari, nell'ordine di ADR-0072: 1 (`validation`) se
  un'aspettativa è un `error` dello scenario, con una diagnostica per ognuna (file, campo
  `expect[i].check` o `expect[i].within_ticks`, posizione); 2 (`test_failed`) se un'aspettativa è
  `failed` o un'esecuzione si è fermata; 3 (`internal`) se resta un errore del runner (anche uno
  scenario che non ha potuto girare); 0 altrimenti. In un fallimento `data` contiene lo stesso
  documento del successo; in uscita umana i risultati vanno comunque su stdout prima della riga
  `error:` su stderr, come `ferro diff --check`. Un `--out` non scrivibile è `io`.

## Alternative considerate

- Runner nella CLI: i giochi non potrebbero eseguire i propri scenari in `cargo test` (ADR-0005).
- L'app costruita dalla CLI con `scenes::load` e `--set`: il runner deve scegliere le opzioni di
  costruzione (sorgente dell'input di ADR-0140) dallo scenario; la CLI mappa solo gli errori.
- Entità senza nome nello snapshot con l'handle come chiave: chiavi instabili tra scene e mai
  scritte negli scenari.
- Un'esecuzione fermata che passa se le aspettative passano: un panic nell'ultimo tick
  passerebbe inosservato senza `NoErrors`.
- Input ignorato o screenshot segnati come presi finché mancano: esiti falsi.
- `snapshot_<T>.json` solo su richiesta: costano uno snapshot per tick di `At`, e un `failed` si
  indaga subito con `ferro diff`.
- Hash solo all'ultimo tick come `ferro sim`: il confronto di determinismo tick per tick
  richiederebbe un'altra esecuzione.

## Conseguenze

- `ferro_testkit` dipende da `ferro_app` e `ferro_ecs`; `RunRecord` riceve `stopped_at` e
  `skipped_shots`, `ScenarioReport` riceve `stopped` e `shots` (ADR-0072 riceve la riga
  "Precisata da: ADR-0160").
- Il secondo passo (ADR-0162) collega l'input: registrazioni con la sorgente di replay di
  ADR-0140, script per l'entità controllata, `look_at` risolto prima come nome di entità e poi
  come entità più hitbox; le righe degli eventi vengono da `ferro_app::event_lines`.
- Gli screenshot degli scenari, `ferro golden` e `ferro bench` arrivano con la cattura offscreen
  in `main`: allora `shots` diventa `taken` con il percorso relativo alla cartella dello scenario.
- Gli scenari d'esempio del trainer stanno in `games/angle_trainer/content/scenarios/`
  (`bot_peeks_wide.ron`: il movimento provvisorio di `bot_peek` di `bot_1` con `At` a tick noti;
  `headshot_on_course.ron`: lo script di ADR-0162, un colpo alla testa di `bot_1`;
  `range_spawns.ron`: gli `Spawned` della scena, gli override e `NoErrors`) e sono test
  end-to-end della CLI (`crates/ferro_cli/tests/scenario.rs`, che fissa anche l'hash del loro
  stato finale); il loro report è lo stesso su Windows e Linux. `ferro scenario --all` sul
  trainer esegue anche gli scenari che altre onde aggiungono: il test vuole che passino tutti
  e che gli esempi ci siano, con i loro hash, senza contarli. Il test dei contenuti del trainer
  salta `scenarios/`, che controlla `ferro validate`. Chi cambia `bot_peek`, la scena o lo
  stato simulato dell'engine (gli hash sono cambiati con ADR-0140 e con l'onda del gameplay,
  ADR-0120) aggiorna i tick e gli hash degli esempi.
