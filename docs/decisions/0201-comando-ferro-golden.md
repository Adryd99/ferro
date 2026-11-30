# ADR-0201: `ferro golden` — manifest, scoperta dei riferimenti, esecuzione e uscita

- Stato: Accettata
- Data: 2026-11-29
- Milestone: test visivi (onda 5; precisa ADR-0070)

## Contesto

Il design (§9) vuole `ferro golden [--update]`, che confronta gli screenshot con le immagini
golden, e `--update` solo dopo aver guardato le nuove immagini; ADR-0008 e ADR-0070 fissano
l'ambiente canonico, il gate, la metrica, i nomi `golden/<scena>/<camera>_<tick>.png`, i file in
`target/golden-output/`, il bless e lo stato `skipped`; ADR-0111 la cattura offscreen e le viste;
ADR-0200 gli screenshot degli scenari e i loro riferimenti `golden/scenario-<nome>/`. Un PNG nella
cartella non dice da solo cosa rendere: scena, seed, input, dimensione e vista non stanno nel
nome. Vanno fissati il manifest, come si scoprono i riferimenti, cosa è un errore, come si esegue,
cosa si stampa e i codici di uscita.

## Decisione

**Manifest** `content/golden/golden.ron` (formato `golden_manifest` di `ferro validate` e
`ferro schema`, `deny_unknown_fields`):

```ron
Golden(
    scenes: [
        (
            scene: "scenes/style_reference.ron",
            cameras: ["cam_overview", "cam_corner"],
            ticks: [0],                 // default [0]: lo stato dopo il tick 0
            views: ["lit"],             // default ["lit"]; le viste di `ferro shot`
            size: (960, 540),           // default 960 x 540
            seed: 7,                    // default: il seed della scena
            input: "recordings/a.input.ron", // default: nessun input
            tolerance: (max_delta_e: 2.3, max_differing_ratio: 0.0001), // default ADR-0070
        ),
    ],
    scenarios: ["scenarios/headshot_on_course.ron"],
)
```

- `scenes`: ogni voce rende ogni coppia (camera, vista) a ogni tick, con l'app costruita come
  `ferro render` (seed, input di replay) e `HeadlessRun` senza file di esecuzione. Golden:
  `<scena>/<camera>[-<vista>]_<tick>` con `<scena>` il nome del file senza estensione (ADR-0070),
  `/` dei nomi gerarchici sostituito da `-` nella camera e `-<vista>` solo per una vista diversa
  da `lit` (`final` vale `lit`), come i golden del renderer (`overview-ao_0.png`, ADR-0106).
  `cameras` è obbligatorio e non vuoto: i nomi delle golden devono essere noti senza eseguire.
- `scenarios`: gli screenshot di ogni scenario elencato sono golden (ADR-0200): si esegue lo
  scenario con il runner (cartella `<out>/scenarios/<nome>/`, come `ferro scenario`) in modo
  `GoldenMode::Always`. La camera dei nomi è `shot_camera` o la camera di default della scena
  (la prima `primary` nell'ordine del file, ADR-0110), fissata quando si legge il manifest: lo
  scenario si esegue con quella camera come `shot_camera`, così l'immagine e la sua golden hanno
  sempre il nome della stessa camera (anche se il gioco crea o cambia camere durante la corsa).
  Si prendono solo gli screenshot delle golden scelte (tutte, o quelle di `--filter`): gli altri
  non si rendono, non si scrivono in `target/golden-output/` e non si benedicono. Gli
  screenshot non cambiano la simulazione (ADR-0200), quindi lo scenario dà gli stessi stati.
  Le aspettative dello scenario non decidono l'esito di `ferro golden` (lo fa `ferro scenario`);
  uno screenshot non preso è una golden `failed` con il motivo (i codici di uscita sotto).
- **Controlli** (gli stessi in `ferro validate` per `golden/golden.ron`, con riga, colonna e
  campo): formato (campi, tipi); per ogni scena: il file esiste (con il "did you mean"), si
  carica, ogni camera è un'entità con `Camera`, le viste esistono (con il "did you mean"), il
  nome non inizia con `scenario-` (riservato ad ADR-0200), `ticks` non vuoto, lati di `size` fra 1
  e 8192, `input` esiste, `tolerance` valida; per ogni scenario: il file esiste, passa i
  controlli di `ferro validate` e di `ferro scenario` (formato, input, scena, entità nominate,
  `shot_camera` con il "did you mean": gli errori restano nel file dello scenario, con un errore
  in più alla voce `scenarios[i]` del manifest) e ha `shots`. Due voci che producono la stessa
  golden sono un errore, e così due coppie (camera, vista) di una stessa voce che danno lo
  stesso file (`player/eye` e `player-eye`; la camera `cam-ao` e la vista `ao` di `cam`); una
  camera elencata due volte è un avviso e conta una volta. Infine i riferimenti: quelli
  che nessuna voce produce (`orfani`) sono errori, perché non verrebbero mai confrontati; un PNG
  fuori posto o con un nome sbagliato è l'errore di ADR-0070.
- Senza manifest le voci sono zero: ogni riferimento è orfano. Senza manifest e senza
  riferimenti il comando riesce con zero golden.

**`ferro golden [--update] [--filter TEXT] [--out DIR]`**:

- `--filter TEXT` tiene solo le golden il cui identificativo (`scena/camera@tick`) contiene
  `TEXT`, e rende solo le voci che ne hanno almeno una, e di quelle solo le golden scelte (di uno
  scenario solo i suoi screenshot scelti); nessuna corrispondenza è un errore `usage` con gli
  identificativi esistenti. I controlli (orfani compresi) valgono sempre per tutto il manifest.
- **Ambiente**: impostazioni `FERRO_GOLDEN_*` di ADR-0070; `--update` equivale a
  `FERRO_GOLDEN_BLESS=1`. Il GPU si apre una volta (`AdapterRequest::from_env`); senza adapter
  utilizzabile (`RenderError::is_no_adapter`) il gate è `skip` con il motivo dell'adapter, mentre
  un GPU che c'è ma non si apre (il dispositivo) è un errore `internal`. Se il gate non esegue i
  confronti nessuna voce si rende: ogni golden è `skipped`, oppure `failed` con
  `FERRO_GOLDEN_REQUIRE=1` o `--update` (un bless fuori dall'ambiente canonico è rifiutato, mai
  saltato).
- Ogni immagine passa da `GoldenContext::check`: file e stati di ADR-0070, report JSON in
  `target/golden-output/<scena>/<camera>_<tick>.json`. `--update` scrive solo i riferimenti
  mancanti o cambiati, solo nell'ambiente canonico, e l'uscita elenca i file scritti
  (`blessed`): vanno aperti prima del commit (design §9).
- **Uscita umana**: l'adapter e la decisione del gate, una riga per golden (`PASSED`, `FAILED`,
  `MISSING`, `BLESSED`, `SKIPPED`, l'identificativo, il rapporto di pixel diversi e il ΔE massimo
  quando le immagini sono state confrontate, i file da aprire), i file scritti, poi il
  riepilogo (`9 goldens: 8 passed, 1 failed, 0 missing, 0 blessed, 0 skipped`). Uno `skipped` non
  conta mai come superato. **`--json`**: `data` ha `content`, `manifest`, `adapter` (nome,
  backend, driver, oppure `null`), `gate`, `output_root`, `goldens` (per golden: `id`, `scene`,
  `camera`, `tick`, `source` (la scena o lo scenario), `view`, `status`, `message`,
  `comparison`, `reference`, `actual`, `diff`, `compare`, `report`), `blessed`, `summary` e
  `diagnostics` (gli avvisi dei controlli).
- **Codici di uscita** (ADR-0002): 1 `validation` per manifest, riferimenti o contenuti di una
  voce (scena, camera, input o scenario che non si caricano o non passano i controlli, problema
  di contenuto trovato dall'estrazione) con tutte le diagnostiche, prima di rendere qualsiasi
  cosa quando è possibile; 2 `test_failed` se una golden è `failed` o `missing` (in `data` lo
  stesso documento del successo); 3 `internal` per un GPU che non si apre, un errore del GPU
  durante la cattura o una simulazione che si ferma (un sistema in panic, l'hash dello stato);
  0 altrimenti, anche con golden `skipped` (contate a parte). Una voce di scena si ferma alla
  prima cattura che fallisce, quindi quell'errore è il codice del comando; il runner di uno
  scenario invece registra lo screenshot `failed` (camera sparita, problema di contenuto, errore
  del GPU) o saltato (l'input dello scenario ha fermato la corsa prima del tick) e continua
  (ADR-0200): quello screenshot è una golden `failed` con il motivo (codice 2) e le altre golden
  dello scenario restano nel risultato. Una simulazione che si ferma è `internal` anche in uno
  scenario.

## Alternative considerate

- Solo scoperta dei PNG, senza manifest: il nome non dice seed, input, dimensione né vista, e una
  nuova golden non si potrebbe creare con `--update` prima che il suo PNG esista.
- Manifest accanto a ogni scena (`scenes/x.golden.ron`): sparpaglia le golden; il design le
  raccoglie in `content/golden/`.
- Riferimenti orfani come avviso: resterebbero in LFS senza mai essere confrontati, proprio ciò
  che ADR-0070 vieta per i PNG con nomi sbagliati.
- Tutto `skipped` come uscita 1 o 2: su Windows `ferro golden` fallirebbe sempre; la CI imposta
  `FERRO_GOLDEN_REQUIRE=1` nel job canonico (ADR-0070).
- File di esecuzione (`run.json`, ...) per ogni voce di scena: nessuno li legge; le immagini e i
  report JSON bastano, e un errore della simulazione si riporta comunque.

## Conseguenze

- `ferro_testkit::golden::manifest` ha il formato (`GoldenManifest`, `SceneCase`), l'espansione
  in identificativi e i controlli che non leggono contenuti; la CLI aggiunge quelli che caricano
  scene e scenari (`commands/golden/`), condivisi con `ferro validate`.
- `GoldenId::for_shot` costruisce `<camera>[-<vista>]` (con `/` della camera sostituito da
  `-`); `golden::scenario_scene` costruisce `scenario-<nome>`.
- La CI (richiesta all'integrazione) esegue nel job golden `ferro golden` della variante headless
  con `FERRO_GOLDEN_REQUIRE=1`, e `ferro scenario --all` nei job Linux.
- Test end-to-end su una scena piccola in una copia dei contenuti: confronto superato e fallito
  con i file di differenza (`FERRO_GOLDEN_FORCE=1` su qualsiasi adapter, riferimento reso dalla
  stessa macchina), golden saltate fuori dall'ambiente canonico, `--update` rifiutato fuori
  dall'ambiente canonico, `--filter` (anche su uno scenario con due screenshot: solo quello
  scelto si prende e si scrive), manifest, scenari con errori (codice 1 prima di rendere), orfani
  e riferimenti con nomi sbagliati; nell'ambiente canonico (test ignorato `golden_*`)
  `--update --filter` benedice ed elenca solo il riferimento scelto.
