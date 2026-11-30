# ADR-0203: `ferro bench` — misura, `bench.json` e baseline per adapter

- Stato: Accettata
- Data: 2026-11-29
- Milestone: test visivi e benchmark (onda 5; precisa ADR-0014 e ADR-0028)

## Contesto

Il design vuole `ferro bench <scena>`, che "misura tempi CPU/GPU per sistema e passata" (§9), timer
GPU per passata con le timestamp query e CPU per sistema esportati in JSON, contatori (draw call,
triangoli, luci visibili, particelle vive, memoria delle texture) e l'obiettivo di 240+ fps a 1440p
sulla GPU dell'utente per scene come il trainer (§6), e un livello di test "Benchmark: tempi per
sistema e passata contro la baseline, su richiesta e prima di ogni milestone" (§10). Esistono già i
pezzi: i tempi per sistema e per tick di `HeadlessRun` in `metrics.jsonl` (ADR-0014; `run.json` ha
solo totale, media e massimo), `FrameMetrics` con tempo GPU, draw call e triangoli per passata e i
contatori del frame (ADR-0028), la cattura offscreen dei comandi di render (ADR-0111). Vanno decisi
cosa si esegue, cosa si misura e con quali statistiche, il file del risultato, dove stanno le
baseline, quando due misure si possono confrontare e quando una differenza è una regressione.

## Decisione

**Comando**: `ferro bench <scena> [--frames N] [--warmup N] [--width W --height H] [--camera C]
[--seed S] [--input REC] [--set ...] [--out DIR] [--baseline [FILE]] [--save-baseline [FILE]]
[--tolerance R] [--noise-floor-ms F] [--json]`.

- L'app si costruisce come in `ferro render` (scena da file o `builtin:`, `--seed`, `--input`,
  `--set`, file di collisione) e gira con `HeadlessRun` per `warmup + frames` tick, con i file
  dell'esecuzione in `--out` (default `out/`). Dopo **ogni tick** si rende un frame offscreen della
  camera (`Offscreen::capture`: stato al tick, `alpha = 1`, look della scena, vista `lit`), a
  2560 × 1440 di default (la risoluzione dell'obiettivo del design). Default 300 frame misurati
  dopo 30 di riscaldamento.
- I primi `warmup` frame (e i loro tick) non entrano nelle statistiche: il primo frame crea le
  pipeline e carica i contenuti, i primi tick riempiono le cache (nella build `--release` il tick
  0 di `fps_course` costa circa sei volte la mediana dei tick) e intanto il clock della GPU sale.
- Un tick per frame: il bench misura il costo di un tick e di un frame, non un frame rate in tempo
  reale (quello è `ferro run`, che dipende dall'orologio e dal vsync).

**Cosa si misura** (tutto in millisecondi):

- **CPU per tick e per sistema**: `tick_ns` e `systems` delle righe di `metrics.jsonl` dei tick
  misurati, cioè i tempi che `HeadlessRun` registra (ADR-0014; l'hash dello stato è fuori), con la
  fase del sistema da `run.json`.
- **CPU per frame**: `extract` (dal mondo alla `RenderScene`) e `capture` (registrazione, invio,
  attesa della GPU e lettura dell'immagine: è un limite superiore del costo CPU del render, non il
  costo CPU da solo, perché la cattura legge sempre l'immagine).
- **GPU per passata**: il `gpu_ms` di ogni passata (timestamp, ADR-0028) e il **frame** come loro
  somma (lo stesso `timings.gpu_ms` dei sidecar). Senza timestamp query (`timestamp_queries:
  false`) i tempi GPU sono `null` e il comando lo avvisa.
- **Statistiche** di ogni serie: `samples`, `min`, `median`, `p95`, `max`, `mean`, arrotondati al
  nanosecondo. I percentili sono per rango più vicino (il valore di rango ⌈p · n⌉ fra i campioni
  ordinati): sono sempre un campione vero; la mediana è il p50.
- **Contatori**: ogni campo intero di `FrameMetrics` tranne `passes` (oggi `draw_calls`,
  `instances`, `culled_instances`, `visible_lights`, `triangles`, `texture_bytes`,
  `target_bytes`; con gli effetti di M8 anche particelle vive e decals), con minimo, mediana e
  massimo sui frame misurati; per passata anche draw call e triangoli (mediana). La lista si legge
  dal JSON delle metriche: un contatore nuovo del renderer entra nel bench senza cambiarlo.
- **fps della GPU**: 1000 / mediana del frame GPU (e lo stesso al p95): quanti frame al secondo
  permette il lavoro della GPU da solo, il numero da confrontare con l'obiettivo di 240 fps. La CPU
  non entra in questo numero perché `capture` contiene la lettura dell'immagine.

**File** in `--out`: i file di `ferro sim` (`run.json`, `events.jsonl`, `metrics.jsonl`,
`hashes.jsonl`, `snapshot.json`), `bench.json` e l'immagine dell'ultimo frame misurato con il suo
sidecar (`shots/<camera>_<tick>.png`, ADR-0111), per vedere cosa è stato misurato; `run.json` li
elenca (`bench.json` solo quando ogni frame è stato misurato: un frame che non si rende o una
simulazione che si ferma chiudono l'esecuzione con i suoi file, senza report). Prima di misurare
si cancella il `bench.json` di un'esecuzione precedente, così un bench che non finisce non lascia
un report che sembri suo; le immagini di `shots/` restano (`out/` è anche la cartella di
`ferro render`, `ferro shot` e `ferro sheet`, che le accumulano) e `run.json` dice quali sono di
questa esecuzione. `bench.json` (JSON indentato, `\n`, a capo finale):

```json
{
  "version": 1,
  "setup": {"scene": "scenes/fps_course.ron", "camera": "player/eye", "view": "lit",
            "width": 2560, "height": 1440, "frames": 300, "warmup": 30, "seed": 7,
            "tick_rate": 128, "input": null, "set": []},
  "build": {"version": "0.1.0", "profile": "release", "os": "windows", "arch": "x86_64",
            "features": ["window", "audio-device"]},
  "adapter": {"key": "amd-radeon-rx-9070-xt-vulkan", "name": "AMD Radeon RX 9070 XT",
              "backend": "vulkan", "device_type": "discrete_gpu", "driver": "...",
              "driver_info": "...", "timestamp_queries": true},
  "cpu": {"tick_ms": {"samples": 300, "min": 0.0, "median": 0.0, "p95": 0.0, "max": 0.0,
                      "mean": 0.0},
          "extract_ms": {...}, "capture_ms": {...},
          "systems": [{"name": "physics_step", "phase": "Physics", "ms": {...}}]},
  "gpu": {"frame_ms": {...}, "fps_median": 812.3, "fps_p95": 760.1,
          "passes": [{"name": "shadow", "ms": {...}, "draw_calls": 24, "triangles": 33612}]},
  "counters": {"draw_calls": {"min": 33, "median": 33, "max": 33}}
}
```

**Baseline**: una baseline è un `bench.json` salvato.

- Posizione predefinita nella cartella dei contenuti: `bench/<scena>.<adapter>.json`, con `<scena>`
  il nome del file della scena senza estensione (come le golden, ADR-0070; `builtin:arena` diventa
  `builtin-arena`) e `<adapter>` la **chiave dell'adapter**: nome e backend in minuscolo, ogni
  sequenza di caratteri che non sono lettere o cifre ASCII sostituita da un `-`
  (`amd-radeon-rx-9070-xt-vulkan`, `llvmpipe-llvm-20-1-2-256-bits-vulkan`). Il driver non è nella
  chiave: un aggiornamento dei driver renderebbe orfane tutte le baseline; il confronto lo
  segnala. La CPU non è nella chiave: una baseline è di una macchina, e quelle nei contenuti del
  trainer sono del PC dell'utente.
- `--save-baseline [FILE]` scrive il report come baseline (senza valore: il file predefinito,
  creando `bench/`); `--baseline [FILE]` confronta con una baseline (senza valore: il file
  predefinito, che deve esistere). `FILE` è un percorso del file system, relativo alla cartella
  corrente. La baseline si legge e si controlla **prima** di misurare.
- Il file predefinito non ha il profilo della build nel nome, quindi `--save-baseline` senza
  `FILE` non sostituisce una baseline di un altro profilo: prima di misurare è un errore `usage`
  (codice 1) che nomina i due profili e la build da usare. Così `cargo ferro bench ...
  --save-baseline` (una build debug) non sovrascrive la baseline release dei contenuti, che ogni
  `--baseline` di una build release rifiuterebbe poi come non confrontabile. Un file che manca o
  che non è un report si sostituisce.
- **Confrontabili**: stessa scena, camera, vista, dimensione, seed, input, `--set`, chiave
  dell'adapter e profilo della build (`debug` o `release`); altrimenti l'errore `validation`
  (codice 1) elenca le differenze. Versione, sistema operativo, feature, driver, timestamp query,
  `frames`, `warmup` e tick rate diversi sono avvisi: il confronto si fa lo stesso.
- **Regola**: per ogni serie di tempi presente in entrambe (`cpu.tick`, `cpu.extract`,
  `cpu.capture`, `cpu.system.<nome>`, `gpu.frame`, `gpu.pass.<nome>`) si confrontano i
  **minimi**: `regressed` se il minimo nuovo supera quello della baseline di più della
  tolleranza relativa **e** di più della soglia di rumore assoluta; `improved` nel senso opposto;
  `same` altrimenti; `new` e `missing` per le serie presenti da una parte sola. Il minimo è il
  costo di un tick, di un sistema o di una passata senza il rumore, che si somma sempre (un clock
  della GPU più basso, la CPU occupata da altri processi); l'esecuzione è deterministica, quindi
  le due misure rendono gli stessi frame. Mediana, p95 e massimo si mostrano soltanto.
- **Tolleranza**: default `--tolerance 0.25` (25 %) e `--noise-floor-ms 0.05`, scelti sulle misure
  (RX 9070 XT, Vulkan, 2560 × 1440, build `--release`, 300 frame dopo 30 di riscaldamento):
  - tre esecuzioni consecutive per ognuna delle tre scene del trainer, con il PC poco carico:
    mediane GPU del frame uguali entro lo 0,2 %, p95 fino al 26 % (alcuni frame trovano la GPU a
    un clock più basso), mediane CPU dei tick (0,02–0,06 ms) fino al 40 %, sotto la soglia di
    rumore; le misure di M4, con 3 frame di riscaldamento, variavano fino al 40 %;
  - una verifica delle stesse scene con il PC carico di build: in `style_reference` le mediane di
    tutte le passate sono salite insieme del 17–31 % (la GPU è rimasta a un clock più basso per
    quasi tutta l'esecuzione: le nuove mediane valevano i p95 della baseline) e quella della
    cattura del 48 %, mentre i minimi sono rimasti entro il 4,4 % (cattura +0,5 %); in `range_a`
    minimi e mediane sono scesi del 7–15 % (un clock più alto), in `fps_course` sono rimasti
    entro il 4 %. Con le mediane quella verifica sarebbe stata una regressione falsa
    (`gpu.pass.ssao` +27,5 %, `cpu.capture` +47,9 %).

  Il 25 % segnala un peggioramento vero (una passata o un sistema più lenti di un quarto) senza
  scattare sulle variazioni del clock; 0,05 ms sono l'1,2 % del frame da 4,17 ms dei 240 fps. I
  contatori si confrontano per mediana come `same` o `changed`: informano, non falliscono
  (cambiano con i contenuti).
- Con almeno una regressione il comando esce con 2 (`test_failed`, in `data` lo stesso documento
  del successo); `--save-baseline` scrive comunque il file chiesto, dopo il confronto.

**Uscita**: testo con adapter, build, frame GPU (minimo, mediana, p95, massimo, fps), tabella
delle passate, tick e sistemi della CPU, estrazione e cattura (con le stesse quattro
statistiche), contatori, file e l'esito del confronto con il minimo prima e dopo di ogni serie
`regressed`, `improved`, `new` o `missing`. Con `--json`, `data` ha `report` (il contenuto di
`bench.json`), `out_dir`, `files`, `warnings` (avvisi dell'estrazione e dell'adapter, ognuno una
volta), `baseline` (`file` e `comparison`: tolleranza, conteggi, serie con i minimi, contatori,
avvisi) e `saved_baseline`. Codici (ADR-0002): 0 misura riuscita senza regressioni; 1
scena, argomenti o baseline non validi o non confrontabili, baseline predefinita mancante; 2
regressione; 3 nessun adapter (`gpu_unavailable`), errore del GPU o simulazione che si ferma.

## Alternative considerate

- Frame senza lettura dell'immagine: i tempi della CPU per frame sarebbero quelli del render da
  solo e la GPU non resterebbe ferma fra un frame e l'altro (meno variazioni di clock), ma serve
  un'API nuova del renderer (`Renderer` sa solo catturare o presentare su una finestra); i tempi
  GPU per passata sono comunque giusti. Richiesta all'integrazione.
- Un frame rate reale con più tick per frame e interpolazione: dipende dall'orologio e non si
  ripete; per giocare c'è `ferro run`.
- Confronto delle mediane (la prima versione di questo ADR): sono il costo tipico, ma si spostano
  tutte insieme con il clock della GPU e con il carico della CPU (la verifica sopra), mentre il
  minimo cambia quando cambia il lavoro. Una regressione che tocca solo una parte dei frame non
  sposta il minimo: si vede nelle mediane e nei p95, che l'uscita mostra.
- Confronto dei p95 o dei massimi: ancora più rumorosi della mediana; si mostrano soltanto.
- Contatori che falliscono il confronto: ogni modifica ai contenuti richiederebbe una nuova
  baseline senza che il gioco vada più lento.
- Chiave dell'adapter con la versione del driver o la CPU: baseline orfane a ogni aggiornamento,
  e la CPU non ha un nome portabile nella libreria standard.
- Baseline in RON: `bench.json` è un output dell'esecuzione (osservabilità: JSON, design §9) e la
  baseline è lo stesso documento.
- Profilo della build nel nome predefinito (`bench/<scena>.<adapter>.<profilo>.json`) o
  `--save-baseline` senza `FILE` sempre rifiutato in una build debug: il primo raddoppia i file
  per baseline che nei contenuti sono solo release, il secondo impedisce la baseline predefinita
  anche dove non ce n'è una da proteggere (i test della CLI girano in debug).
- Cancellare all'inizio anche le immagini di `shots/`, come il runner degli scenari: la
  cartella predefinita `out/` è condivisa con i comandi di render, le cui immagini resterebbero
  cancellate da un bench.
- Media e deviazione standard al posto dei percentili: la media risente dei picchi (un frame che
  aspetta il sistema operativo) più della mediana.

## Conseguenze

- `ferro_testkit::bench` ha l'esecuzione (`bench::run` su un'app e un `Offscreen`), le statistiche,
  il report (`BenchReport`, `bench.json`), la chiave dell'adapter, il percorso delle baseline e il
  confronto; `ferro_cli` il comando (`commands/bench`).
- `content/bench/` del trainer contiene le baseline delle sue scene misurate sulla GPU dell'utente
  a 2560 × 1440 con una build `--release`; il test dei contenuti del trainer la esclude come
  `golden/`, e un test della CLI controlla che ogni baseline sia un report valido di una scena che
  esiste, con il nome giusto. Prima misura (2026-11-29, RX 9070 XT, Vulkan, driver 26.11.2,
  `cargo build --release -p ferro_cli`, poi `ferro bench <scena> --save-baseline`): mediana del
  frame GPU 0,905 ms per `fps_course` (circa 1100 fps di sola GPU), 0,867 ms per `range_a`
  (circa 1150) e 1,047 ms per `style_reference` (circa 955, come la tabella di M4 per la stessa
  camera); tick della CPU 0,02–0,05 ms, estrazione 0,01–0,02 ms, cattura con la lettura
  dell'immagine circa 12 ms. Il frame GPU sta ampiamente dentro i 4,17 ms dell'obiettivo di
  240 fps a 1440p (circa 4 volte di margine); il frame del bench non ha HUD né presentazione, che
  aggiunge `ferro run`.
- Una baseline si rinnova con `ferro bench <scena> --save-baseline` (build `--release`) dopo un
  cambiamento voluto del renderer o dei contenuti che la rende `improved` o non confrontabile.
- Test: statistiche, report e confronto con numeri sintetici (regressione, miglioramento, soglia
  di rumore, un clock più basso che sposta le mediane ma non il minimo, serie nuove e mancanti,
  contatori, incompatibilità); una misura breve su una scena
  piccola con un GPU (saltata senza adapter, salvo `FERRO_GPU_REQUIRE=1`), con `bench.json`, i file,
  una baseline salvata e riletta, una regressione (codice 2) e una baseline non confrontabile
  (codice 1).
