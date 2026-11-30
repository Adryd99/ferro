# ADR-0122: `ferro replay` — replay headless di una registrazione e confronto degli hash tick per tick

- Stato: Accettata
- Data: 2026-11-28
- Milestone: M6
- Precisata da: [ADR-0211](0211-arresto-con-motivo-e-file-di-collisione.md) (la divergenza ferma il replay con `HeadlessRun::stop_with`, senza riscrivere i file dopo `finish`)
- Precisata da: [ADR-0194](0194-divergenza-tipizzata-arresto-degli-scenari-e-file-del-gioco-headless.md) (`run.json` con il tipo `diverged` e le due impronte)

## Contesto

Il design (§9) elenca `ferro record` / `ferro replay <file>` fra i comandi e vuole come DoD di M6
che un replay registrato sul PC dell'utente si riproduca identico in headless altrove. ADR-0051
ha fissato il formato delle registrazioni (l'header decide tick rate e impostazioni della
visuale del replay) e annunciato che il test di M6 confronta gli hash di stato quando il
controller FPS esiste (ADR-0121); ADR-0140 ha dato `EngineInput::Replay`, la lettura delle
registrazioni della CLI (percorso di contenuto o file su disco) e `ferro sim --input`; ADR-0014
il formato di `hashes.jsonl`. Restano da decidere: gli argomenti del comando, cosa scrive, come
si confrontano due esecuzioni su macchine diverse, cosa succede alla prima differenza e con quali
codici d'uscita.

## Decisione

**`ferro replay <registrazione> --scene <scena> [--check <hashes.jsonl>] [--out DIR]
[--seed S] [--hash-every K]`.**

- La registrazione si legge come in `ferro sim --input` (ADR-0140): un percorso di contenuto
  (`recordings/a.input.ron`) se il file esiste nella cartella dei contenuti, altrimenti un file
  su disco. La scena è obbligatoria (una registrazione non dice dove è stata fatta) ed è un file
  di scena del gioco; una scena `builtin:` è un errore `usage`.
- Il replay dura tutti i `ticks` della registrazione (da 0 a `ticks` − 1), al suo tick rate e
  con le sue `LookSettings` (`EngineInput::Replay`), e scrive gli stessi file di `ferro sim`
  (`run.json`, `events.jsonl`, `metrics.jsonl`, `hashes.jsonl` secondo `--hash-every` e
  l'ultimo tick, `snapshot.json`). `--seed` sostituisce il seed della scena. Per riprodurne una
  parte, o continuarla da uno snapshot, c'è `ferro sim --input` con `--ticks` e `--from`.
- **Registrazioni che non si adattano**: errore `validation` (codice 1) con le diagnostiche
  prima di eseguire un tick: file che non si legge (versione, tick rate zero, sensibilità non
  positiva, frame fuori ordine: riga e campo, ADR-0051) o che non si adatta ai binding del gioco
  (azione sconosciuta o di un altro tipo, un'altra azione sul mouse: file, campo e riga del
  campo, ADR-0140). Un tick rate o una sensibilità diversi da quelli della simulazione non
  possono esserci: li decide l'header.

**`--check FILE`**: FILE è il `hashes.jsonl` di un'esecuzione precedente della stessa
registrazione nella stessa scena (di norma `ferro replay --hash-every 1` su un'altra macchina).
Si trova come la registrazione: un percorso di contenuto (`recordings/a.hashes.jsonl`, accanto
alla registrazione) se il file esiste nella cartella dei contenuti, altrimenti un file su disco
(un percorso relativo parte dalla cartella corrente).

- Si legge prima del replay: righe che non sono `{"tick":N,"hash":"<16 cifre>"}`, tick non
  crescenti o un file senza hash sono errori `validation` con file e riga; un tick oltre la fine
  della registrazione pure (quegli hash non sono di un replay di questa registrazione), e così un
  riferimento senza l'hash dell'ultimo tick della registrazione: è quello di un'esecuzione
  fermata prima (una divergenza, un'interruzione) o più corta, che controllerebbe solo una parte
  del replay e darebbe codice 0 per il resto. Ogni esecuzione completa scrive l'hash dell'ultimo
  tick, qualunque sia `--hash-every`. Un file che non è né nella cartella dei contenuti né su
  disco è `not_found` (con il "forse intendevi" della cartella dei contenuti); una cartella
  (quella di un'esecuzione) è un errore `usage` che nomina il suo `hashes.jsonl`.
- Durante il replay, dopo ogni tick di cui il riferimento ha l'hash, si calcola l'hash dello stato
  e si confronta, qualunque sia `--hash-every` (che decide solo cosa scrive `hashes.jsonl`).
- Tutti uguali: codice 0 e `data.check` con `reference`, `hashes`, `identical`, `first_tick` e
  `last_tick`.
- **Alla prima differenza il replay si ferma** a quel tick e scrive i suoi file:
  `snapshot.json` è lo stato al tick che differisce, `hashes.jsonl` finisce con il suo hash (anche
  senza `--hash-every`) e l'ultimo errore di `run.json` (`unfinished`, l'esecuzione finita prima
  della fine) ha quel tick e un messaggio con i due hash; la cartella dell'esecuzione dice da sola
  perché si è fermata. Se la differenza è all'ultimo tick l'esecuzione è completa e `run.json` lo
  dice: il suo hash finale è quello diverso. Codice 2 (`test_failed`) con il tick, i due hash e i
  comandi che mostrano la causa: sulla macchina del riferimento `ferro [--game G] [--content C]
  sim <scena> --input <registrazione> --seed S --ticks N+1 --out <dir>` scrive lo stesso stato in
  `<dir>/snapshot.json` (gioco e cartella dei contenuti se erano dati, sempre il seed del replay,
  anche quando è quello della scena), e `ferro diff <dir>/snapshot.json <out>/snapshot.json`
  elenca i campi diversi. I percorsi del messaggio usano `/`; un argomento con spazi o caratteri
  della shell è fra virgolette. Con `--json` il `data` dell'errore è il riepilogo del replay con
  `check.divergence` (`tick`, `expected`, `found`).

**Uscita** (`--json`): `data` ha `scene`, `recording`, `seed`, `tick_rate`, `recording_ticks`,
`ticks` (eseguiti), `final_hash` (dello stato in cui il replay è finito), `duration_ms`,
`entities`, `events`, `errors` (comandi falliti), `out_dir`, `files` e, con `--check`, `check`.
Il testo umano ha le stesse righe di `ferro sim` più quella del confronto.

**Registrazione della DoD di M6.** `games/angle_trainer/content/recordings/course_session.input.ron`
è una sessione di 768 tick sul percorso di ADR-0121 (rotazione verso il bot, due colpi in testa
di cui uno con il frame di due tick prima, camminata, corsa con il mouse mai fermo, salto, muro,
strafe lungo il muro, colpo sul muro, counter-strafe), scritta da `ScriptedInput` in un test del
trainer che la confronta con il file; accanto, `course_session.hashes.jsonl` sono gli hash di ogni
tick del suo replay su Windows (`--hash-every 1`). Il test del trainer e quello della CLI la
riproducono con `--check` su ogni piattaforma: in WSL sono la DoD di M6. La parte manuale (una
sessione giocata dall'utente con `ferro run --record`, dell'onda del runtime) è in
`docs/milestones/M6.md`.

## Alternative considerate

- **Confronto fino alla fine con l'elenco dei tick diversi**: dopo la prima divergenza ogni tick
  differisce; serve lo stato al primo tick diverso, che lo stop lascia in `snapshot.json`.
- **Confronto anche di `events.jsonl`**: gli eventi non sono nello stato, ma ciò che conta di
  uno sparo per il gioco (danni, M9) lo diventa; con la stessa build i file di due esecuzioni sono
  identici byte per byte (ADR-0014) e si confrontano con un `diff`. Un `--check` su una cartella
  di esecuzione resta possibile se servirà.
- **Il riferimento come cartella di un'esecuzione** invece del solo `hashes.jsonl`: più comodo
  per gli snapshot, ma il file degli hash è ciò che si conserva accanto a una registrazione.
- **`ferro replay` come alias di `ferro sim --input`**: `--from` e `--set` cambiano lo stato e
  renderebbero il confronto senza senso; il comando ha un solo scopo.
- **`--ticks`**: la sessione registrata è l'unità che si confronta; `ferro sim --input --ticks`
  copre il replay parziale.
- **Suggerire `ferro inspect --tick N`** per lo stato alla divergenza: `inspect` non riceve ancora
  una registrazione, quindi mostrerebbe la scena senza input; `ferro sim --input --ticks N+1`
  scrive lo stesso stato.

## Conseguenze

- `crates/ferro_cli/src/commands/replay/` (argomenti ed esecuzione, `reference.rs` per il file
  degli hash, `check.rs` per il confronto); test end-to-end in `crates/ferro_cli/tests/replay.rs`
  (sessione di M6 identica agli hash di Windows con il riferimento come percorso di contenuto,
  stessi file di `ferro sim --input`, divergenza con codice 2, snapshot, ultimo hash e `run.json`
  del tick, il comando suggerito eseguito con seed e cartella dei contenuti propri e `ferro diff
  --check` senza differenze, registrazioni e riferimenti sbagliati, troncati o mancanti con
  codice 1).
- `HeadlessRun` non sa ancora fermarsi con un motivo suo: `ferro replay` interrompe il ciclo dei
  tick, poi scrive la riga di `hashes.jsonl` e riscrive `run.json` dopo `finish`, e il log di
  `HeadlessRun` dice ancora "the run was finished after N of M ticks". Quando `ferro_app` avrà un
  arresto con motivo (`IssueKind::Diverged` con tick e hash, richiesta), il comando lo userà e
  `run.json` avrà quel tipo invece di `unfinished`.
- Quando `ferro inspect` riceverà `--input`, il suggerimento della divergenza potrà nominarlo.
- Quando `ferro run --record` (onda del runtime) scriverà anche gli hash della sessione dal
  vivo, `ferro replay --check` confronterà direttamente la partita dell'utente con il replay.
