# ADR-0014: Output di un'esecuzione e comando `ferro sim`

- Stato: Accettata
- Data: 2026-11-28
- Milestone: M1
- Precisata da: [ADR-0063](0063-audio-nell-ecs.md) (righe sonore con la stessa forma; il loro
  `seq` è il numero di eventi del mondo inviati prima, senza consumarne) e da
  [ADR-0099](0099-comandi-della-cli-per-i-contenuti.md) (scene da file, `--from`, `--set`,
  `snapshot.json`)
- Precisata da: [ADR-0111](0111-comandi-di-render-offscreen.md) (`run.json` elenca anche le immagini
  scritte da `ferro render`, `ferro shot` e `ferro sheet`)
- Precisata da: [ADR-0112](0112-runner-con-finestra.md) (le stesse righe in una partita con finestra, più una riga per frame in `metrics.jsonl`)
- Precisata da: [ADR-0203](0203-comando-ferro-bench.md) (`ferro bench` scrive anche `bench.json`
  e ne ricava i tempi per tick e per sistema da `metrics.jsonl`)
- Precisata da: [ADR-0210](0210-modalita-live.md) (righe `LiveEdit` delle modifiche dal vivo in `events.jsonl`)

## Contesto

Il design (§9) vuole che ogni esecuzione scriva in `out/` un `run.json` riassuntivo (comando,
seed, durata, errori, file prodotti), il log degli eventi di gioco con tick ed entità in
`events.jsonl` e le metriche per frame (tempi per sistema) in `metrics.jsonl`; ADR-0002 fissa
`--out` (default `out/`) e il contratto della CLI. Il formato delle righe, quali file sono
riproducibili byte per byte e come la CLI espone `ferro sim` vanno fissati prima che test kit,
audio e scenari li leggano: ADR-0072 legge `events.jsonl` con `tick`, `kind` e i **nomi** delle
entità in `entity` e `by` (`Event(kind: "Kill", by: "player")`), ADR-0061 vi aggiunge gli
eventi sonori.

## Decisione

**Cartella.** `--out DIR` (default `out/`, relativa alla cartella corrente) viene creata se
manca; a ogni esecuzione si riscrivono sempre gli stessi quattro file, così non restano file
vecchi di un'altra esecuzione. Testo UTF-8 con fine riga `\n`. Con la stessa build, scena, seed
e numero di tick `events.jsonl` e `hashes.jsonl` sono identici byte per byte; `run.json` e
`metrics.jsonl` contengono tempi reali e cambiano a ogni esecuzione.

**`events.jsonl`**: una riga per evento registrato (`register_event`), nell'ordine di invio:

```json
{"tick":12,"seq":340,"kind":"Kill","entity":"unit_3","entity_id":"3v0","by":"unit_7","by_id":"7v1","data":{"by":"7v1","victim":"3v0"}}
```

- `tick`: il tick a cui l'evento appartiene, cioè quello in cui è stato inviato o, per un
  evento inviato fra due tick (funzioni di avvio, strumenti), il successivo (ADR-0013);
  `seq`: ordine di invio nel mondo, crescente in tutto il file (non riparte a ogni tick);
- `kind`: nome dell'evento (`Event::NAME`, ad esempio `Spawned`, `Despawned`, `Kill`);
- `entity` ed `entity_id` (facoltativi): **nome** al momento dell'invio e handle dell'entità
  di cui parla l'evento (`#[event(entity)]`); senza nome c'è solo `entity_id`;
- `by` e `by_id` (facoltativi): nome e handle dell'entità che ha causato l'evento
  (`#[event(by)]`, es. chi spara);
- `data`: l'evento in JSON, con le stesse regole dei valori dello snapshot (ADR-0011).

`entity` e `by` portano nomi perché sono i riferimenti stabili di scene e scenari: un
`Event(kind, entity, by)` di ADR-0072 li confronta direttamente con i nomi scritti nello
scenario, e gli altri campi della riga (`seq`, `entity_id`, `by_id`, `data`) gli arrivano come
campi liberi.

**`hashes.jsonl`**: `{"tick":N,"hash":"<16 cifre esadecimali>"}` con l'hash dello stato al tick N
(ADR-0013), per ogni tick con `(N + 1) % K == 0` quando c'è `--hash-every K`, e sempre per
l'ultimo tick. Con `--ticks 0` il file è vuoto.

**`metrics.jsonl`**: una riga per tick, tempi interi in nanosecondi:

```json
{"tick":12,"tick_ns":41200,"hash_ns":30100,"entities":27,"events":3,"systems":{"spawner":900,"apply_commands":1500}}
```

`tick_ns` è la durata del tick (sistemi e comandi), `hash_ns` c'è solo nei tick in cui si è
calcolato l'hash, `entities` è il numero di entità vive dopo il tick, `events` gli eventi
registrati del tick, `systems` il tempo di ogni sistema eseguito, nell'ordine di esecuzione.

**`run.json`**: un oggetto JSON indentato:

- `command` (argomenti, il primo è sempre `ferro`), `scene`, `seed`, `tick_rate`;
- `ticks` (richiesti), `completed_ticks`, `completed` (falso se l'esecuzione si è fermata);
- `duration_ms` (tempo reale dei tick, hash e log compresi), `final_hash` (hash dello stato
  dopo l'ultimo tick completato; `null` se l'esecuzione si è fermata);
- `entities` (vive alla fine), `events` (righe di `events.jsonl`);
- `errors`: `{tick, kind, system?, message}` con `kind` `command` (comando fallito, l'esecuzione
  continua), `panic` (un sistema è andato in panic), `event_log` o `hash` (serializzazione
  fallita), `unfinished` (chi usa `HeadlessRun` l'ha chiusa prima dell'ultimo tick); gli
  ultimi quattro fermano l'esecuzione;
- `systems`: per ogni sistema eseguito `{phase, name, total_ns, mean_ns, max_ns}`;
- `files`: i file scritti, relativi alla cartella.

**`ferro sim <scene> --ticks N [--seed S] [--out DIR] [--hash-every K]`.** In M1 la scena è
`builtin:<nome>`, una scena scritta in codice (`arena`, demo non banale; `empty`); le scene da
file arrivano in M2. Uscita umana: un riassunto breve su stdout. Con `--json`, `data` contiene
`scene`, `seed`, `tick_rate`, `ticks`, `final_hash`, `duration_ms`, `entities`, `events`,
`errors` (numero), `out_dir` e `files`. Codici di uscita (ADR-0002): 0 se tutti i tick sono
stati eseguiti, anche con errori di comando (segnalati come warning e in `run.json`); 1 per
riga di comando sbagliata (`usage`), scena sconosciuta (`not_found`, il messaggio elenca le
scene disponibili) o cartella di output non scrivibile (`io`); 3 (`internal`) se la scena non
si costruisce (per una scena in codice è un bug) o se l'esecuzione si è fermata. Nel documento
di errore `command` è il nome del comando.

**Struttura della CLI.** Un modulo per comando in `crates/ferro_cli/src/commands/`; le
milestone successive aggiungono lì `inspect`, `validate`, `render`, ecc. Ogni comando ha i
suoi test end-to-end in `crates/ferro_cli/tests/`.

**Scene demo.** Le scene in codice dell'engine (`arena`, `empty`) servono a `ferro sim` e ai
test di determinismo di `ferro_app` e della CLI, non sono codice di gioco (design §3): stanno
nel modulo `ferro_app::demo`, nascosto dalla documentazione, e i loro componenti, risorse ed
eventi (`Health`, `Weapon`, `Kill`, ...) sono privati, quindi nessun gioco li può riusare. Il
modulo esporta solo le `BuiltinScene` e il seed della demo. Quando le scene da file (M2) e il
trainer (M9) avranno scene vere, la demo potrà spostarsi in una crate di `games/`.

## Alternative considerate

- Dati dell'evento appiattiti nella riga: un campo `name`, `tick` o `kind` dell'evento
  collide con i campi della riga.
- `entity` come handle e il nome in `name` (prima versione di questo ADR): gli scenari, che
  ragionano per nomi, non potevano confrontare `entity` né trovare chi ha causato l'evento.
- Nomi e handle nello stesso campo (il nome se c'è, altrimenti l'handle): ambiguo da leggere
  e da filtrare.
- Demo in `ferro_cli` o in una crate di `games/`: la CLI è un binario (i test di `ferro_app`
  non potrebbero usarla) e una crate nuova è prematura finché le scene sono in codice.
- Metriche aggregate per secondo simulato: file più piccoli, ma il design chiede le metriche
  per frame (in headless, per tick).
- Tempi in microsecondi decimali: arrotondamenti e cifre spurie; gli interi sono esatti.
- Hash dentro `metrics.jsonl`: mescolerebbe dati riproducibili e tempi reali, e impedirebbe il
  confronto byte per byte.
- `hashes.jsonl` solo con `--hash-every`: un file vecchio resterebbe nella cartella.

## Conseguenze

- Due esecuzioni si confrontano con `cmp out1/hashes.jsonl out2/hashes.jsonl` (o
  `events.jsonl`); il test di determinismo della CLI fa proprio questo.
- Altre fonti di eventi (audio, ADR-0061/0063) scrivono nello stesso file con la stessa forma
  di riga; per un suono l'emettitore diventa `entity_id` (handle) ed `entity` (nome). Le righe
  dei suoni non consumano numeri di sequenza del mondo (ADR-0063): prendono il `seq` degli
  eventi del mondo inviati prima di loro, quindi `seq` non decresce lungo il file ed è unico
  solo per gli eventi del mondo.
- Gli scenari (ADR-0072) leggono `tick`, `kind`, `entity` e `by` (nomi) e trovano gli altri
  campi della riga tra quelli liberi; un test di `ferro_app` analizza una riga con la stessa
  struttura del record del test kit.
