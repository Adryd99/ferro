# ADR-0072: Formato degli scenari, semantica dei tick e report

- Stato: Accettata
- Data: 2026-11-28
- Milestone: test kit (onda 1; il runner arriva con `ferro_app`)
- Precisata da: ADR-0160 (runner, esecuzioni fermate, screenshot saltati, `ferro scenario`),
  ADR-0162 (input: registrazioni, script, `look_at`, stessa azione tenuta da due passi)
- Precisata da: [ADR-0200](0200-screenshot-degli-scenari.md) (`shot_camera`, `shot_size`, screenshot presi e loro golden)

## Contesto

Il design (§9) dà un esempio di scenario (`scene`, `seed`, `input: Script([...])`,
`run_ticks`, `expect`, `shots`) e chiede che un fallimento riporti l'asserzione, lo stato reale
e lo screenshot. Il runner che esegue il gioco arriva in un'onda successiva: il formato e la
valutazione delle aspettative si scrivono ora, quindi serve fissare cosa significa "tick N",
cosa può fare uno script e quali dati il runner passa alla valutazione.

## Decisione

- **Formato** (`*.ron` in `content/scenarios/`, `deny_unknown_fields`, JSON Schema): esattamente
  i campi del design. `seed` obbligatorio; `input` è `Script([...])` oppure
  `Recording("recordings/<nome>.input.ron")` (default: script vuoto); `expect` e `shots`
  default vuoti. L'esempio del design è un test che deve passare così com'è.
- **Passi dello script**: `tick` più `look_at` e/o `action`. `look_at: "bot_1/head"` è
  un'entità con una parte opzionale dopo `/` (entità figlia o hitbox, la risolve il runner).
  `action: Fire` è un identificatore RON (anche `"Fire"`) con un insieme aperto: i nomi sono
  quelli delle azioni del gioco (`input/bindings.ron`). `hold_ticks` (default 1) tiene
  premuta l'azione per quel numero di tick a partire da `tick`. Con entrambi, prima la visuale
  poi l'azione. Passi in ordine di tick non decrescente.
- **Tick**: si contano da 0; `run_ticks: 60` simula i tick 0..=59. Lo **stato al tick N** è il
  mondo dopo la fine del tick N (dopo la fase `Commands`): lì si prendono snapshot e
  screenshot. Un input con `tick: N` vale nella fase `Input` del tick N; un evento ha il tick in
  cui è stato emesso. `within_ticks: (a, b)` è inclusivo, con `a <= b`. Ogni tick citato deve
  essere `< run_ticks`. `Scenario::validate` controlla questi vincoli; la valutazione non
  presuppone che siano stati controllati (una finestra vuota è un `error` dello scenario).
- **Aspettative**: `At(tick, entity, check)` valuta un'espressione (ADR-0071) sui componenti
  dell'entità in quello stato; `Event(kind, by, entity, within_ticks)` chiede almeno un evento
  del tipo dato (filtri `by`, `entity`, finestra opzionali); `NoErrors` chiede che il run non
  abbia errori.
- **Dati del run** (`RunRecord`, prodotto dal runner): snapshot solo dei tick di
  `Scenario::snapshot_ticks()` nella forma `{"tick": N, "entities": {"<nome>": {"<Componente>":
  valore}}}`; eventi come le righe di `events.jsonl` (`tick`, `kind`, `entity`, `by` e altri
  campi liberi); errori (`tick` opzionale, `message`); screenshot (tick → percorso).
- **Report**: per ogni aspettativa stato `passed`, `failed` (il gioco non fa ciò che si
  aspettava: controllo falso, entità, componente o campo mancante, valore `null` attraversato,
  evento assente) o `error` (non si è potuto controllare), con tick, messaggio, valori reali
  (i percorsi del controllo, gli eventi dello stesso tipo, gli errori) e lo screenshot del
  tick (o il primo dentro la finestra dell'evento). Un `error` ha `error_source`: `scenario`
  (lo corregge chi scrive lo scenario: controllo di tipo sbagliato, per esempio un numero
  confrontato con una stringa, o finestra di tick vuota) oppure `runner` (lo corregge il
  runner: snapshot mancante, dati di un'entità che non sono un oggetto di componenti). Lo
  scenario passa solo se tutte passano.

## Alternative considerate

- Azioni come enum chiuso nel test kit: duplicherebbe le azioni del gioco.
- Snapshot di ogni tick: memoria proporzionale a `run_ticks` senza bisogno; il determinismo usa
  gli hash per tick, non gli snapshot.
- Dati mancanti come `error`: un bot despawnato è un esito del gameplay, quindi `failed`.

## Conseguenze

- Il runner (con `ferro_app`) deve rispettare la semantica dei tick e produrre un `RunRecord`;
  `ferro scenario` stampa il report ed esce, nell'ordine (ADR-0002): 1 se lo scenario non è
  valido (diagnostica di `parse` o `validate`, oppure un `error` con `error_source: scenario`),
  altrimenti 2 se un'aspettativa è `failed`, altrimenti 3 se resta un `error` con
  `error_source: runner`, altrimenti 0.
- Il formato di `events.jsonl` deve avere almeno `tick` e `kind` per ogni riga.
