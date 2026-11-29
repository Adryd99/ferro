# ADR-0111: Comandi di render offscreen — `ferro render`, `ferro shot`, `ferro sheet`

- Stato: Accettata
- Data: 2026-11-28
- Milestone: M3
- Precisata da: [ADR-0112](0112-runner-con-finestra.md) (`--input <registrazione>` come in `ferro sim`)

## Contesto

Il design (§9) elenca `ferro render <scena> --shot T1,T2` (simulazione headless con PNG ai tick
indicati), `ferro shot <scena> --camera <nome> --view albedo` (uno screenshot, anche con debug
view) e `ferro sheet <scena> --cameras a,b,c` (contact sheet di più camere o viste); il §6 vuole
accanto a ogni cattura un JSON con camera, tick, impostazioni e metriche. La DoD di M3 chiede che
`ferro shot` produca un PNG corretto con lavapipe. ADR-0002 fissa il contratto della CLI, ADR-0014
i file di un'esecuzione, ADR-0023 la scelta dell'adapter, ADR-0070 i nomi delle golden
(`<camera>_<tick>.png`), ADR-0072 il significato di "tick N", ADR-0110 l'estrazione. Vanno fissati
argomenti, file, nomi, sidecar e codici di uscita.

## Decisione

- **Base comune**: i tre comandi costruiscono l'app come `ferro sim` (scena da file o `builtin:`,
  `--seed`, `--set`), aprono il GPU **prima** di simulare (`AdapterRequest::from_env`, ADR-0023)
  e simulano con `HeadlessRun` esattamente come `ferro sim`: stessi file in `--out` (default
  `out/`), stessi hash, fase `Extract` spenta come in `sim`. Una cattura prende lo stato al tick T
  (dopo il tick T, ADR-0072) con `alpha = 1`, cioè senza interpolazione.
- **`ferro render <scena> --shot T1,T2,...`**: esegue `max(T) + 1` tick (o `--ticks N`, che deve
  coprirli) e cattura a ogni tick elencato (ordine e doppioni non contano); `--camera`, `--view`,
  `--width`, `--height` (default 960 × 540, la risoluzione delle golden), `--hash-every`.
- **`ferro shot <scena> [--camera N] [--view V] [--tick N]`**: una sola immagine; senza `--tick`
  lo stato subito dopo il caricamento (un'esecuzione di 0 tick, come `ferro sim --ticks 0`).
- **`ferro sheet <scena> [--cameras a,b,c] [--views lit,albedo,normals] [--tick N]`**: una cella
  per coppia (camera, vista), righe = camere, colonne = viste, etichetta `camera vista`, composte
  con `ferro_testkit::contact_sheet`; default: tutte le camere della scena in ordine di entità e la
  vista `lit`; celle di 480 × 270.
- **Viste**: `lit` è l'immagine finale (si accetta anche `final`, il nome del renderer); le altre
  sono le debug view del renderer con il loro nome (`albedo`, `normals`, `roughness`, `metallic`,
  `lighting` e quelle di M4), lette con `DebugView::from_str`.
- **File** in `<out>/shots/`: `<camera>_<tick>.png` per `lit`, `<camera>_<tick>_<vista>.png` per le
  altre viste, con `<tick>` = `loaded` per lo stato dopo il caricamento e `/` dei nomi gerarchici
  sostituito da `-` (`player-camera_12.png`): i caratteri delle golden (ADR-0070). La contact
  sheet è `sheet_<tick>.png`. Accanto a ogni PNG un JSON con lo stesso nome: `scene`, `tick`
  (`null` dopo il caricamento), `camera`, `view`, `width`, `height`, `state_hash` dello stato
  catturato, `adapter` (l'`AdapterInfo` del renderer: nome, backend, tipo, driver), `timings`
  (`extract_ms` e `capture_ms` in tempo reale della CPU, `gpu_ms` somma dei tempi GPU delle
  passate o `null`), `warnings` (gli avvisi dell'estrazione, se ce ne sono) e `frame`, il
  `CaptureInfo` del renderer (camera, impostazioni, feature, metriche per passata) con lo stesso
  `tick`. Il JSON della sheet elenca le celle con gli stessi campi. `run.json` elenca anche i
  PNG e i JSON scritti (`HeadlessRun::add_file`).
- **Uscita** (ADR-0002): `--json` dà `scene`, `seed`, `tick_rate`, `ticks`, `final_hash`,
  `duration_ms` (i tick, catture escluse), `out_dir`, `files` (i file dell'esecuzione, immagini
  comprese), `adapter` (`name`, `backend`) e `shots`: per ogni immagine `tick`, `camera`, `view`,
  `width`, `height`, `state_hash`, `png` e `json` (relativi a `--out`); per la sheet `cameras` e
  `views` al posto di `camera` e `view`. Senza `--json` un riassunto breve con i percorsi dei PNG.
- **Codici di uscita**: nessun adapter utilizzabile → 3 con tipo `gpu_unavailable` e il messaggio
  di ADR-0023 (adapter trovati, driver da installare, variabili da impostare); camera assente o
  sconosciuta → 1 `not_found` con l'elenco delle camere; una camera con valori non validi o un
  problema di contenuto trovato dall'estrazione (ADR-0110) → 1 `validation` con le diagnostiche
  (campo `entità:Componente.campo`); vista sconosciuta, dimensione fuori dai limiti o argomenti
  sbagliati → 1 `usage`; un errore del GPU durante la cattura → 3 `internal`. Se una cattura
  fallisce a esecuzione iniziata, l'esecuzione si chiude e i suoi file si scrivono comunque
  (`run.json` riporta l'errore `unfinished` se restavano tick da eseguire).
- **Test**: i test end-to-end che richiedono il GPU scrivono `skipped <test>: <motivo>` sullo
  stderr del processo e passano quando il comando risponde `gpu_unavailable`, salvo
  `FERRO_GPU_REQUIRE=1` (ADR-0023); controllano i PNG con sonde di pixel (cielo in alto,
  pavimento in basso, il bot dove la camera lo proietta).

## Alternative considerate

- Un comando solo con opzioni: il design ne nomina tre e l'agente li legge come verbi diversi.
- Sidecar di `Capture::write` del renderer così com'è: mancano scena, nome della camera, vista e
  hash dello stato; si tiene dentro `frame`.
- Contact sheet con le immagini a piena risoluzione: tre camere per tre viste a 960 × 540 fanno
  un'immagine di quasi 3000 × 1700 pixel, troppo grande da leggere in una volta.
- Fase `Extract` accesa durante `ferro render`: nessun sistema di gioco la usa ancora e i file
  dell'esecuzione resterebbero identici a quelli di `sim` solo per convenzione; si accende quando
  un sistema di `Extract` dovrà preparare dati per il renderer.
- Niente tipo d'errore dedicato al GPU mancante (solo `internal`): l'agente e i test non
  distinguerebbero una macchina senza driver da un bug.

## Conseguenze

- `ferro golden` e gli screenshot degli scenari possono riusare gli stessi nomi e lo stesso
  sidecar.
- Il contratto della CLI ha un tipo d'errore in più, `gpu_unavailable` (codice 3).
- Con lavapipe in WSL o in CI la cattura a 960 × 540 richiede qualche secondo (pipeline compilate
  da LLVM al primo uso): i test usano immagini piccole.
