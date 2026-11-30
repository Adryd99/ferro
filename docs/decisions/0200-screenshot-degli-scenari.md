# ADR-0200: Screenshot degli scenari e loro golden

- Stato: Accettata
- Data: 2026-11-29
- Milestone: test visivi (onda 5; precisa ADR-0072, ADR-0160 e ADR-0162)

## Contesto

Il formato degli scenari (design §9, ADR-0072) ha `shots: [12]`: screenshot alla fine dei tick
elencati, il cui percorso compare nel report di un'aspettativa fallita. ADR-0160 li riporta come
`skipped` finché il runner non ha una cattura offscreen; ora c'è (`ferro_app::render::Offscreen`,
ADR-0111: la stessa cattura di `ferro render --shot`). Restano da decidere: da quale camera e a
che dimensione si cattura, chi apre il GPU e cosa succede senza, dove vanno i file, cosa fa una
cattura che fallisce, come uno screenshot diventa un confronto golden (ADR-0070) e cosa cambia
nell'esito dello scenario, nel report e nella sua riproducibilità. ADR-0162 lasciava aperta
anche la camera come occhio di `look_at`, ora che il componente `Camera` è in `main`.

## Decisione

**Formato** (precisa ADR-0072): due campi facoltativi accanto a `shots`.

- `shot_camera: "cam_overview"`: l'entità della camera (nome completo, ADR-0090); senza, la
  camera di default della scena (ADR-0110: la prima `primary`, altrimenti la prima con `Camera`).
- `shot_size: (1280, 720)`: larghezza e altezza in pixel; senza, 960 × 540 (la dimensione delle
  golden, design §9). Ogni lato va da 1 al limite del renderer (`max_texture_dimension_2d` dei
  limiti predefiniti di WebGPU, 8192, ADR-0023): fuori è un errore di `Scenario::validate`.
- Uno dei due senza `shots` è un avviso (non serve a nulla). La vista è sempre `lit`, l'immagine
  finale: le debug view restano a `ferro shot` e `ferro golden`.
- `ferro validate` e `ferro scenario` controllano che `shot_camera` sia un'entità della scena con
  `Camera` (con il "did you mean" fra le camere della scena).

**Cattura** (precisa ADR-0160):

- Dopo lo `step()` di un tick di `shot_ticks()` il runner cattura il mondo con
  `Offscreen::capture` (stato al tick T, `alpha = 1`, look della scena), come `ferro render`:
  la cattura legge il mondo e non lo scrive, quindi eventi, hash e snapshot non cambiano.
- Chi chiama decide se catturare: `runner::run_with_shots(game, root, scenario, options, shots)`
  riceve `Shots::Capture(ShotCapture { offscreen, golden, mode })` oppure `Shots::Skip(motivo)`.
  `run`, `run_file` e `run_app` non catturano (motivo: lo screenshot lo prende `ferro scenario`),
  così il `cargo test` di un gioco non apre il GPU. Gli screenshot si scrivono come file: senza
  cartella di output (`RunnerOptions::out_dir`) restano `skipped` con il motivo.
- `ferro scenario` apre il GPU una volta (`AdapterRequest::from_env`, ADR-0023) solo se uno degli
  scenari scelti ha `shots`, e riusa lo stesso renderer per tutti (la cache dell'estrazione si
  pota a ogni scenario con `world_rebuilt`). Senza un adapter utilizzabile
  (`RenderError::is_no_adapter`) ogni screenshot è `skipped` con il motivo dell'adapter, e lo
  scenario passa o fallisce per le sue aspettative: uno skip non è mai un successo né un
  fallimento (ADR-0070). Un GPU che c'è ma non si apre (il dispositivo) è un errore `internal`
  del comando (codice 3), come in `ferro render`: non è l'assenza di un adapter.
- **File**: `<cartella dello scenario>/shots/<camera>_<tick>.png` con accanto il JSON di
  ADR-0111 (`ShotSidecar`: scena, tick, camera, vista, dimensioni, hash dello stato, adapter,
  tempi, avvisi, `CaptureInfo`), nomi di `shot_stem` (`/` dei nomi gerarchici sostituito da `-`).
  `run.json` li elenca (`HeadlessRun::add_file`), come `ScenarioRun::files`. All'inizio di
  un'esecuzione con cartella si cancellano i `.png` e i `.json` di `shots/` rimasti da una
  precedente, come gli altri file del runner.
- **Stati**: `ShotStatus` è `taken` (con `path`, relativo alla cartella dello scenario,
  separatori `/`), `skipped` (con `reason`: nessuna cattura richiesta, nessun adapter, nessuna
  cartella, esecuzione fermata prima del tick) oppure `failed` (con `reason`): la cattura è
  stata tentata e non è riuscita (camera sparita, un problema di contenuto trovato
  dall'estrazione, un errore del GPU). Uno screenshot `failed` fa fallire lo scenario (codice 2):
  è un problema vero del gioco o dei contenuti, non dell'ambiente. Uno screenshot preso non è mai
  "superato" da solo: lo è solo il confronto golden.

**Golden di uno screenshot**:

- Riferimento: `golden/scenario-<nome>/<camera>_<tick>.png`, con `<nome>` il nome dello scenario
  (ADR-0160: il percorso sotto `scenarios/` senza `.ron`) e `/` sostituito da `-` in nome e
  camera (`scenario-headshot_on_course/player-eye_16.png`). Il prefisso `scenario-` è riservato:
  nessuna scena delle golden di `ferro golden` può avere un nome che lo usa (ADR-0201).
- Con `ShotCapture::golden` (un `GoldenContext` di ADR-0070: gate sull'adapter, impostazioni
  `FERRO_GOLDEN_*`, file in `target/golden-output/scenario-<nome>/`) il runner confronta ogni
  screenshot preso: in modo `GoldenMode::IfReference` (quello di `ferro scenario`) solo quando
  il riferimento esiste; in modo `GoldenMode::Always` (quello di `ferro golden`, ADR-0201) sempre,
  quindi un riferimento mancante è `missing` e `--update` lo scrive. Fuori dall'ambiente canonico
  il confronto è `skipped` (o `failed` con `FERRO_GOLDEN_REQUIRE=1`); con `FERRO_GOLDEN_BLESS=1`
  anche `ferro scenario` riscrive i riferimenti che esistono, solo nell'ambiente canonico.
- Il report dello screenshot ha `golden`: `status` (gli stati di ADR-0070), `reference` (il
  percorso nei contenuti), `message` senza percorsi assoluti e `comparison` (i numeri del
  confronto) quando le immagini sono state confrontate. `ScenarioRun::goldens` porta i
  `GoldenReport` completi (con i percorsi dei file di output) per chi chiama la libreria.
- Una golden `failed` o `missing` fa fallire lo scenario (`passed: false`, esito `failed`,
  codice 2), come un'aspettativa fallita; `skipped` e `blessed` no. Il riepilogo di
  `ferro scenario` conta screenshot presi, saltati e falliti e le golden per stato.

**Riproducibilità**: `report.json` resta deterministico su una macchina con la stessa build
(nessun tempo, percorsi relativi); i numeri del confronto e lo stato della golden dipendono
dall'adapter, quindi su GPU diverse `report.json` di uno scenario con screenshot può cambiare
(su Windows la golden è `skipped`, su lavapipe `passed`). Gli scenari senza `shots` restano
identici byte per byte fra Windows e Linux (ADR-0162).

**Occhio di `look_at`** (precisa ADR-0162, l'alternativa che aspettava il componente `Camera`):
l'entità controllata guarda dalla posizione nel mondo del suo primo figlio attaccato con `Camera`
(in ordine di entità), altrimenti del primo con `Eye`, poi da `Hitscan::eye`, poi dalla propria
posizione. Così il bersaglio finisce al centro dell'immagine che la camera del giocatore cattura;
nel prefab del trainer il figlio `eye` ha entrambi i componenti, quindi gli hash non cambiano.

## Alternative considerate

- Screenshot sempre catturati dal runner (anche in `run_file`): il `cargo test` di ogni gioco
  aprirebbe il GPU, lento su lavapipe e fragile su Windows quando un gioco lo occupa.
- Camera e dimensione dentro ogni voce di `shots` (`shots: [(tick: 12, camera: ...)]`): più
  flessibile, ma cambia la forma del campo del design per un bisogno che il trainer non ha.
- Cattura fallita come errore del runner che ferma lo scenario: perderebbe gli esiti del gameplay
  per un problema della sola immagine; come `skipped` passerebbe inosservata.
- Golden confrontata anche senza riferimento in `ferro scenario` (`missing`): ogni screenshot
  di debug diventerebbe un test; le golden degli scenari si dichiarano nel manifest di
  `ferro golden` (ADR-0201), che le crea con `--update`.
- Riferimenti in `golden/scenarios/<nome>/` (cartelle annidate): richiede una scoperta diversa
  da quella di ADR-0070, che conosce un solo livello di cartelle; il prefisso non cambia nulla.

## Conseguenze

- `ferro_testkit` dipende da `ferro_render` (strato 4, sotto il test kit: ADR-0005) per la
  richiesta dell'adapter e l'identità del gate (`AdapterIdentity::of`).
- `Scenario` ha `shot_camera` e `shot_size`; `ShotStatus` ha `failed`; `ShotReport` ha `golden`;
  `RunRecord` ha `failed_shots` e `shot_goldens`; `ScenarioRun` ha `goldens`;
  `runner::SHOTS_UNAVAILABLE` diventa `runner::SHOTS_NOT_REQUESTED`; `runner::scenario_name` è la
  regola del nome di ADR-0160, usata anche dalla CLI. Il riepilogo di `ferro scenario` ha
  `shots_taken`, `shots_failed` e `goldens` accanto a `shots_skipped`.
- Test: il formato e i suoi controlli, la valutazione con golden passate e fallite, il runner
  senza cattura, l'occhio dal figlio con `Camera`; con un GPU (saltati senza adapter, salvo
  `FERRO_GPU_REQUIRE=1`): screenshot presi con PNG e JSON, la stessa corsa senza screenshot con
  gli stessi hash a ogni tick, gli stessi eventi e lo stesso esito, il confronto con un
  riferimento della stessa macchina (`FERRO_GOLDEN_FORCE`), lo screenshot `failed` di una camera
  che sparisce, e `ferro scenario` con uno scenario con `shots` (provati anche su lavapipe in
  WSL).
- ADR-0072, ADR-0160 e ADR-0162 ricevono la riga "Precisata da: ADR-0200".
