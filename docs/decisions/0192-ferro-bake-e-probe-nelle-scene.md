# ADR-0192: `ferro bake <scena>`, volume dei probe e probe cotti nel renderer e in `ferro validate`

- Stato: Accettata
- Data: 2026-11-29
- Milestone: M10

## Contesto

ADR-0190 ha la libreria del bake (`BakeScene`, `BakeSettings`, `bake`) e lascia a una fase
successiva l'ingresso costruito dall'estrazione ECS → `RenderScene`; ADR-0191 fissa il file
`.probes`, il percorso `baked/<scena>.probes` e cosa controlla `ferro validate`. ADR-0113 lascia
nell'estrazione un avviso per `Environment.probes` e dice dove si aggiunge il lettore. Il design
(§9) elenca `ferro bake <scena>`; la DoD di M10 (§11) vuole il miglioramento visivo dei probe
confermato su screenshot. Restano da decidere: cosa del mondo entra nel bake (anche le entità
che si muovono?), da dove viene la griglia (i limiti della scena o un volume scritto), la riga di
comando e l'uscita, come l'estrazione carica la griglia (errori, cache, ricarica a caldo) e i
controlli di `ferro validate` su file, volume e bake vecchi.

## Decisione

**Ingresso del bake** (`ferro_app::render::bake_input(mondo, contenuti) -> BakeInput`):

- È l'estrazione del renderer (ADR-0110, ADR-0113) con un `RenderBackend` sulla CPU che tiene i
  dati di ogni caricamento (mesh, texture, materiali, immagine del cielo) al posto del GPU: stesse
  mesh (primitive a misura unitaria, glTF con i selettori), stessi materiali con le texture nello
  spazio colore del loro ruolo, stesse luci locali con il budget di ADR-0100, stesso sole e stesso
  cielo (il `Sky` procedurale, oppure l'HDRI con intensità e rotazione). Lo stato è quello subito
  dopo il caricamento (nessun tick), alle pose correnti (nessuna interpolazione).
- Ogni istanza diventa triangoli in world space (`BakeScene::add_mesh` con la sua matrice) e il
  suo materiale diventa `BakeMaterial::from_textures` con i dati CPU di albedo e ORM (ADR-0190),
  un materiale per handle nell'ordine del primo uso. I materiali `Transparent` restano fuori.
- **Entità che si muovono**: restano fuori le mesh e le luci di un'entità che ha, lei o un suo
  antenato (per `Attachment`), un `CharacterController`, delle `Hitboxes` o un `RigidBody` non
  `Static`: giocatore, bot, porte. Ricevono la luce dei probe a runtime ma non la cambiano; un bot
  cotto lascerebbe il suo rosso e la sua ombra nel punto di partenza anche dopo essersi spostato.
  L'uscita elenca le entità lasciate fuori con il motivo.
- Ogni errore dell'estrazione (materiale, mesh o texture che non si caricano, luce o ambiente
  fuori dai limiti, immagine del cielo non valida) ferma il bake con le sue diagnostiche, come
  fermano `ferro shot` (ADR-0111): un file cotto da una scena rotta resterebbe in giro sbagliato.

**Volume dei probe** (`ferro_scene::ProbeVolume`): un campo facoltativo dell'ambiente, accanto al
file che descrive:

```ron
environment: Environment(
    probes: "baked/fps_course.probes",
    probe_volume: ProbeVolume(min: (-19.5, -0.25, -19.5), max: (19.5, 3.5, 19.5), spacing: 1.0),
),
```

- `min` e `max` sono il primo e l'ultimo probe (gli angoli della griglia, come `ProbeGrid::min` e
  `max`), `spacing` (1 m di default) la distanza massima fra due probe vicini lungo un asse: per
  ogni asse `⌈(max − min) / spacing⌉ + 1` probe, dove una dimensione entro lo 0,01% di un multiplo
  della spaziatura vale quel multiplo e un asse di dimensione 0 ha un probe solo. Il caricatore
  controlla i limiti al campo (`environment.probe_volume.spacing`): valori finiti, `max ≥ min` su
  ogni asse, `spacing > 0`, al più 65 536 probe (il limite di ADR-0102).
- Il campo non compare nello snapshot quando manca: lo stato, e quindi l'hash, delle scene senza
  volume non cambia. L'estrazione per il renderer lo ignora (non si disegna).
- Si sceglie come dice ADR-0190: probe nel vuoto o chiaramente dentro i solidi, mai su una faccia.
  Lo strato più basso sta poco sotto il pavimento (dentro un pavimento spesso o sotto un piano a
  faccia singola), così quei probe prendono la luce dello strato sopra; le file stanno a metà fra
  le facce dei muri, non su di esse.
- Senza volume `ferro bake` fallisce con un errore che dà i limiti della geometria statica e una
  riga `probe_volume` da adattare.

**Riga di comando**: `ferro bake <scena> [--counts X,Y,Z | --spacing M] [--samples N]
[--bounces B] [--seed S] [--threads T] [--out FILE]`:

- I default sono quelli di ADR-0190 (1024 campioni, 3 rimbalzi, seed 0, tutti i core). `--counts`
  o `--spacing` cambiano la densità del volume per una prova (poi `ferro validate` segnala il file
  come diverso dalla scena); `--seed` è il seed del bake, non quello della scena (la simulazione
  non gira); `--threads` non cambia il risultato. Una scena `builtin:` è un errore `usage`.
- File scritto: `--out` (un percorso del file system); altrimenti quello che la scena nomina in
  `environment.probes` (deve finire in `.probes`); altrimenti `baked/<scena>.probes`
  (`probe_path`, ADR-0191) con un avviso che ricorda di aggiungere il riferimento alla scena, che
  `ferro bake` non riscrive. Il file nasce come file nascosto accanto (`.<nome>.tmp`), rinominato
  alla fine: una sessione con la ricarica a caldo non legge mai un file a metà.
- Un percorso nella cartella dei contenuti il cui file, o una delle sue cartelle, esiste su disco
  con altre maiuscole (`baked/Flat.probes` con `baked/flat.probes` su disco) non si scrive mai
  (ADR-0093): Windows riscriverebbe quel file dandogli il nome nuovo, Linux ne aggiungerebbe un
  secondo, e in tutti e due i casi le scene che usano l'altro nome si rompono sull'altro sistema.
  Errore `validation` al riferimento (`environment.probes`, con riga e colonna e il nome su disco
  come atteso), oppure `usage` per un `--out` scritto così.
- Uscita (ADR-0002): con `--json` scena, file, byte, se la scena lo usa (`referenced`), volume,
  griglia (min, max, conteggi, probe), impostazioni, `input_hash`, l'ingresso (istanze, triangoli,
  materiali, luci, ambiente, entità lasciate fuori con il motivo), il risultato (probe dentro la
  geometria, triangoli e nodi della BVH, raggi, thread) e i tempi (`extract_ms`, `build_seconds`,
  `trace_seconds`, `write_ms`: non entrano mai nel file). Il progresso va nel log ogni 10%.
- Codici di uscita: scena mancante `not_found`; scena che non si carica, errori dell'estrazione,
  volume mancante o non valido, tutti i probe dentro la geometria, file con altre maiuscole →
  `validation` (1) con le diagnostiche; impostazioni fuori dai limiti → `usage` (1) con l'opzione
  che le ha date, anche per una griglia che `--counts` o `--spacing` rendono troppo densa o per
  due probe lungo un asse su cui il volume è piatto (il messaggio nomina l'asse); file non
  scrivibile → `io` (1).

**Probe nel renderer** (precisa ADR-0113):

- `RenderBackend::add_probe_grid(label, &ProbeGrid) -> Result<ProbeGridHandle, RenderError>`, del
  `Renderer`, del backend CPU del bake e dei fake dei test.
- `environment.rs` legge `Environment.probes` con `ContentRoot` (maiuscole esatte) e
  `ProbeFile::parse` e carica la griglia una volta per file (anche i fallimenti restano in cache
  fino a una ricarica); `RenderScene::probes` ha l'handle e l'avviso di ADR-0113 sparisce. Un file
  mancante o rotto, o un puntatore Git LFS non scaricato, è un errore `Environment.probes` con la
  diagnostica del file: il frame si disegna con la luce diffusa del cielo, le catture offscreen
  falliscono (ADR-0111).
- Ricarica a caldo (ADR-0098): il file è una dipendenza della scena, quindi un nuovo `ferro bake`
  con `ferro run` aperto si vede subito (handle nuovo); un file che non si legge più lascia
  l'ultima griglia buona e torna in `ReloadReport::failed`. Una ricostruzione del mondo tiene solo
  il file che il mondo nuovo usa.
- L'estrazione non controlla se il file è vecchio (servirebbe l'ingresso del bake a ogni
  caricamento): lo fa `ferro validate`.

**`ferro validate`** (precisa ADR-0191 e ADR-0099):

- Formato `probes` (i file `*.probes`, binari): `ProbeFile::parse` con la sua diagnostica (errore).
  `ferro schema probes` dà lo schema dell'intestazione RON (`ProbeHeader`).
- Il file dei probe è un'uscita del bake: il caricatore della scena non chiede che esista (così
  `ferro bake` cuoce anche una scena che lo nomina prima del primo bake, e `ferro sim` non ne ha
  bisogno), ma lo registra fra le dipendenze (la ricarica a caldo lo vede apparire). Un file
  mancante, o con altre maiuscole, è un errore di `ferro validate` alla riga del riferimento, con
  il "did you mean" della `ContentRoot`; il consiglio di eseguire `ferro bake` solo per un file
  mancante, per le maiuscole quello di correggere il riferimento (il bake non lo scriverebbe).
- Per ogni scena con `environment.probes` e un file che si legge:
  - avviso se la scena non ha `probe_volume` (`ferro bake` non può rifarlo);
  - avviso se `min`, `max` o i conteggi del file non sono quelli del volume (cotto con un altro
    volume, o con `--counts` o `--spacing`): "esegui `ferro bake <scena>`";
  - avviso se `bake.input_hash` è diverso da quello dell'ingresso attuale della scena con le
    impostazioni del file (geometria, materiali, luci o cielo cambiati dopo il bake). Il controllo
    costruisce l'app della scena ed estrae l'ingresso come `ferro bake`; una scena con errori di
    estrazione salta il confronto, un file senza `bake` (fatto a mano) anche.
- Avviso per un file `.probes` (di solito in `baked/`) che nessuna scena della cartella dei
  contenuti usa. Una scena che non si carica (i suoi errori li dà il suo controllo) usa comunque
  il suo file: il valore di `environment.probes` si legge dal testo da solo e il riferimento si
  controlla (file mancante, rotto o con altre maiuscole), ma volume e ingresso del bake si
  confrontano solo quando la scena si carica. Un riferimento con altre maiuscole conta come uso
  del file su disco: resta un errore solo, al riferimento.
- Selezione: senza percorsi tutto; con file o cartelle, i file `.probes` scelti e quelli delle
  scene scelte, con le scene che li usano cercate fra tutte le scene della cartella.

**Determinismo**: l'ingresso di una scena viene da RON, primitive, trasformazioni (glam con
`libm`) e texture decodificate senza funzioni della piattaforma: stesso `input_hash` e stessi byte
del file su Windows e su Linux. Le mesh procedurali (`uv_sphere`, `capsule` e `cylinder` di
`ferro_render::procedural`, quindi la primitiva `Sphere`) prendono seno e coseno da `libm`, non
da `std`: con le funzioni della piattaforma l'ultimo bit di qualche vertice cambiava fra Windows
e Linux, e con lui l'hash dell'ingresso e i byte del file. I test fissano gli hash dei vertici
delle tre mesh e quelli del file di due piccole scene, una di soli cubi e una con una sfera e un
cubo ruotato, uguali sulle due piattaforme.

## Alternative considerate

- Griglia dai limiti della geometria statica con un margine: nessuna configurazione, ma un
  pavimento piano dà una griglia alta zero (servirebbe un'altezza inventata), un pavimento spesso
  mette lo strato più basso sotto di lui (probe validi e scuri che il riempimento dai vicini
  mescola nella luce del pavimento) e un pavimento grande allarga la griglia dove non serve.
  Restano i limiti nel messaggio d'errore, come punto di partenza.
- Un componente `ProbeVolume` su un'entità, con il box dato dalla trasformazione (centro e scala,
  come i blocchi): un'entità in più nelle scene, e rotazioni e scale negative da vietare; il volume
  descrive il file dei probe e sta bene accanto a lui nell'ambiente.
- Cuocere anche le entità che si muovono (l'estrazione intera): più semplice, ma i bot lasciano
  colore e ombra nel punto di partenza. Una marcatura esplicita delle entità statiche: un
  componente da scrivere su tutta la geometria, quando i componenti della fisica dicono già cosa si
  muove.
- Un'estrazione separata per il bake, senza `RenderBackend`: duplicherebbe la scelta di mesh,
  materiali, texture e cielo, che devono essere quelli disegnati.
- Il percorso `baked/<scena>.probes` sempre, anche quando la scena ne nomina un altro: la scena
  userebbe un file che `ferro bake` non aggiorna.
- Il controllo del file vecchio nell'estrazione: un ingresso del bake a ogni caricamento.
- Scrivere il file direttamente: una sessione aperta potrebbe leggerne metà (l'evento successivo
  lo correggerebbe, ma con un errore a schermo).

## Conseguenze

- Precisa ADR-0191 (il volume nella scena, il file che la scena nomina, i controlli del volume) e
  ADR-0113 (il lettore dei probe nell'estrazione, l'avviso tolto). ADR-0190 resta la libreria.
- `ferro_scene::Environment` ha `probe_volume`; `ferro_app::render` ha `bake_input`, il backend
  CPU e la cache delle griglie; `ferro_render::bake` rende pubblica `ProbeHeader` e scrive il file
  passando da quello temporaneo.
- `scenes/fps_course.ron` del trainer ha probe e volume (`baked/fps_course.probes`, in Git LFS):
  cambia lo stato della scena, quindi gli hash fissati nei test e `course_session.hashes.jsonl`
  (rigenerati come dice M6.md). La mappa del trainer (`scenes/trainer_map.ron`, traccia
  `w4/trainer`) si cuoce quando entra in `main`. Integrazione del 2026-11-30: la mappa è in
  `main`, ma la traccia del trainer (`w5/trainer`) la sta modificando, quindi probe e volume si
  aggiungono dopo che quel lavoro è entrato in `main` (M10.md).
- Con una griglia di 1 m i muri spessi quanto una cella lasciano passare un po' di luce indiretta
  da una parte all'altra (il riempimento dai vicini mescola i due lati, ADR-0190): si vede solo
  nella luce indiretta e si riduce con `spacing` più piccolo.
- Test: estrazione dell'ingresso senza GPU (geometria statica, entità che si muovono, trasparenti,
  texture, luci, cielo e HDRI, errori), griglia dei probe nel frame con cache, errori e ricarica a
  caldo, `ferro bake` end-to-end (JSON, file, hash fissati su Windows e Linux, errori, riferimento,
  nomi con altre maiuscole), `ferro validate` (file rotto, puntatore LFS, volume diverso, bake
  vecchio, file non usato, maiuscole, scena che non si carica).
- `ferro_render::procedural` prende seno e coseno da `libm`: su Windows i vertici di sfere,
  capsule e cilindri possono differire nell'ultimo bit da quelli calcolati prima con `std`. Su
  Linux glibc e `libm` danno gli stessi bit per ogni angolo della primitiva `Sphere` (48 × 24),
  della sfera della scena demo, della capsula e dei cilindri della scena di riferimento (misurato):
  le immagini su lavapipe, e quindi le golden, non cambiano.
