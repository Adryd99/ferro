# ADR-0194: Divergenza tipizzata, arresto degli scenari con motivo e file del gioco nelle esecuzioni headless

- Stato: Accettata
- Data: 2026-11-30
- Milestone: M10 (richieste dell'engine di onde precedenti)
- Precisa: [ADR-0122](0122-ferro-replay.md) (il tipo `diverged` in `run.json`),
  [ADR-0211](0211-arresto-con-motivo-e-file-di-collisione.md) (la variante rimandata e lo stop
  degli scenari), [ADR-0176](0176-agganci-dei-giochi-per-il-gioco-in-finestra.md) (i file del
  gioco scritti da `ferro sim` e dagli scenari)

## Contesto

Tre richieste restavano aperte:

- ADR-0122 e ADR-0211: `IssueKind::Diverged { tick, expected, found }` in `ferro_app`, con il suo
  ramo in `ferro_testkit` (`runner::capture::run_error`, che fa un `match` esaustivo), così che il
  `run.json` di un `ferro replay` che diverge dica `diverged` invece di `unfinished`. ADR-0211 l'ha
  rimandata perché la variante nuova rompeva la compilazione di una crate di un'altra traccia;
  ora `ferro_app`, `ferro_testkit` e la CLI cambiano insieme.
- ADR-0211: il runner degli scenari, quando un `look_at` non si può applicare, interrompe il ciclo
  dei tick, toglie l'errore `unfinished` di `HeadlessRun::finish` e mette il suo; deve fermare il
  run con `HeadlessRun::stop_with`, come `ferro replay`.
- ADR-0176: `ferro sim --out` e `ferro scenario --out` possono chiamare l'aggancio `output` del
  gioco dopo i tick in cui `session_ended` è vero e alla fine, con `hooks::write_game_files`, così
  lo storico delle sessioni del trainer si scrive anche senza finestra.

## Decisione

**Divergenza tipizzata.** `IssueKind` ha la variante `Diverged { expected: Hash64, found: Hash64 }`.
Il tick è quello del problema, `RunIssue::tick`, come per ogni altro tipo: un secondo campo `tick`
nella variante potrebbe dire un'altra cosa. In JSON un problema resta piatto, con il tipo come
testo e le due impronte accanto, solo per `diverged`:

```json
{"tick": 100, "kind": "diverged", "expected": "0123456789abcdef", "found": "...", "message": "..."}
```

Gli altri tipi hanno la forma di sempre. La lettura rifiuta un `diverged` senza le due impronte e
le impronte su un altro tipo (oltre ai campi sconosciuti), con un messaggio che lo dice; lo schema
JSON elenca i sei tipi e i due campi. `IssueKind::name()` dà il nome del tipo. `IssueKind` e
`RunIssue` passano nel modulo `issue` di `ferro_app` (stessi percorsi pubblici). `ferro replay`
si ferma con `Diverged` (il messaggio con le due impronte e il comando che mostra la causa resta);
il codice d'uscita (2, `test_failed`) e `data.check.divergence` non cambiano. Il runner degli
scenari lo riporta come "the state diverged from its reference: <messaggio>".

**Scenari fermati con motivo.** Quando lo script non può preparare il frame del tick `N` (un
`look_at` senza bersaglio, nessuna entità controllata), il runner chiama `stop_with` con il tick `N`,
il tipo `unfinished` (il chiamante ha chiuso il run prima dell'ultimo tick, ADR-0211) e il motivo
dello script: è l'ultimo (e unico) errore di `run.json`, `hashes.jsonl` finisce con l'ultimo tick
eseguito e il log dice "simulation stopped: <motivo>". Il risultato dello scenario non cambia:
`stopped` ha lo stesso tick e lo stesso messaggio, e gli errori del run sono quelli di `run.json`.

**File del gioco senza finestra.** `HeadlessRun` ha `game_session_ended()` (l'aggancio
`session_ended` del gioco dopo il tick appena eseguito) e `write_game_files(motivo)`: chiede i file
all'aggancio `output`, li scrive con `hooks::write_game_files` nella cartella di output del run e li
aggiunge ai `files` di `run.json`. Il nome è `<cartella>/tick-<N>.<estensione>`, con `N` i tick
eseguiti fino a lì: è il nome che la sessione con finestra usa senza orologio (ADR-0176), uguale su
ogni macchina e in ogni esecuzione dello stesso run; un nome preso diventa `tick-<N>-2`, `-3`, ...,
quindi un secondo run nella stessa cartella non cancella lo storico del primo. Senza cartella di
output (gli scenari di `cargo test`) non si scrive nulla. Lo usano:

- `ferro sim`, che ora esegue i tick un passo alla volta: dopo ogni tick in cui una sessione del
  gioco è finita scrive i file di `SessionEnded`, alla fine quelli di `RunEnded` (ciò che è ancora
  aperto); `--out` c'è sempre (default `out/`);
- il runner degli scenari, con un'uscita (`ferro scenario --out`), negli stessi due momenti.

Un gioco che non può dare i suoi file o una scrittura che fallisce finiscono nel log come errore e
il run continua: le aspettative degli scenari e l'hash non dipendono da quei file, che non sono
stato simulato. Il trainer scrive così `sessions/tick-<N>.json`, il riepilogo di `SessionSummary`.

## Alternative considerate

- **`Diverged { tick, expected, found }` come nella richiesta**: il tick ripetuto nella variante e
  in `RunIssue` può essere diverso; con il formato piatto, due campi `tick` nello stesso oggetto.
- **La forma di default di serde per la variante** (`"kind": {"diverged": {...}}`): `kind` non
  sarebbe più sempre un testo per chi legge `run.json`.
- **Le impronte solo nel messaggio** (il compromesso di ADR-0211): un agente dovrebbe analizzare il
  testo per ritrovarle.
- **Un tipo nuovo per l'arresto degli scenari** (`input`): il run è "chiuso dal chiamante prima
  dell'ultimo tick", che è `unfinished`; il messaggio dice perché.
- **Nomi con data e ora UTC anche headless** (come la finestra con l'orologio): due esecuzioni dello
  stesso run darebbero nomi diversi, e i file di una cartella di output non si confronterebbero
  più tra macchine.
- **Sovrascrivere i file del gioco nelle esecuzioni headless** (come `events.jsonl`): un secondo run
  nella stessa cartella cancellerebbe lo storico di una sessione; la regola di ADR-0176 è una sola.
- **I file del gioco anche in `ferro replay`, `ferro render` e nel bench**: nessuno li ha chiesti;
  si aggiungono con una riga dove serviranno (`HeadlessRun::write_game_files`).

## Conseguenze

- `ferro_app`: `IssueKind::Diverged`, `IssueKind::name`, il formato di `RunIssue` in JSON,
  `HeadlessRun::game_session_ended`, `HeadlessRun::write_game_files`, `GameOutputError`.
  `ferro_testkit`: il ramo di `run_error`, `stop_with` nel runner, i file del gioco con `--out`.
  CLI: `ferro replay` con `diverged`, `ferro sim` con i file del gioco.
- I file di `run.json` di un `ferro sim` del trainer elencano anche `sessions/tick-<N>.json` quando
  una sessione finisce o resta aperta dopo almeno un round; gli altri file e gli hash non cambiano.
- Test: forma JSON, lettura e schema dei problemi (`ferro_app`); il ramo di `run_error`; lo
  scenario fermato da un `look_at` con il motivo in `run.json` e l'ultimo tick in `hashes.jsonl`;
  i file del gioco di uno scenario con e senza uscita, senza sovrascrivere; `ferro replay` con
  `diverged`, le due impronte e la lettura di `run.json` come `RunReport`; `ferro sim` di un drill
  del trainer con il riepilogo della sessione in `sessions/` e in `run.json`.
