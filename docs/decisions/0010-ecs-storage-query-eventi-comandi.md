# ADR-0010: ECS — entità, storage, query, nomi, eventi e command buffer

- Stato: Accettata
- Data: 2026-11-28
- Milestone: M1
- Precisata da: [ADR-0090](0090-nomi-gerarchici-entita.md) (nomi gerarchici `bot_1/weapon`)

## Contesto

Il design (§4) fissa le linee dell'ECS: entità `(index, generation)`, sparse set per tipo con
iterazione ordinata per entità, query con `With`/`Without`, risorse tipizzate, eventi svuotati
a ogni tick, command buffer applicato nella fase `Commands`, nome stabile per le entità di
scena. Non dice come riusare gli indici, come mantenere l'ordine, come controllare i borrow
senza `unsafe`, quando esattamente si svuotano gli eventi, né cosa succede a un comando che
fallisce. Sono scelte che entrano nel determinismo e nelle API usate da tutte le onde
successive (ADR-0006), quindi vanno fissate prima.

## Decisione

**Entità.** `Entity { index: u32, generation: u32 }`, ordinate per `(index, generation)`,
scritte come testo `"3v0"` (indice `v` generazione) in JSON e nei messaggi. L'allocatore usa
gli slot nuovi in ordine crescente e riusa gli indici liberati in ordine **FIFO** (prima
l'indice liberato da più tempo). Il despawn incrementa la generazione; uno slot che arriva a
`u32::MAX` viene ritirato e mai più riusato, così un handle stantio non coincide mai con
un'entità viva.

**Storage.** Uno sparse set per tipo di componente: indice sparso (indice di entità → riga) e
vettori densi di entità e valori **mantenuti ordinati per indice di entità** (inserimento con
ricerca binaria, rimozione che fa scorrere le righe). Ogni iterazione è quindi già in ordine
di entità, senza ordinamenti né dipendenza dalla storia di inserimenti e rimozioni. Costo:
O(1) per lo spawn di entità nuove (in coda), O(n) nel caso peggiore per inserimenti e
rimozioni in mezzo; sufficiente per migliaia di entità.

**Borrow controllati a runtime, senza `unsafe`.** Le mutazioni strutturali (spawn, despawn,
insert, remove) richiedono `&mut World`. Query, risorse, eventi e command buffer funzionano
con `&World`: i valori di ogni componente, ogni risorsa, ogni coda di eventi e il command
buffer stanno in un `RefCell`. Un sistema può tenere più query insieme se non si contendono
lo stesso componente; un conflitto (anche dentro la stessa query, es. `(&A, &mut A)`) è un
panic che nomina la query e il componente. La sola presenza (filtri, `Option`, scelta del
driver) legge gli indici sparsi, che non sono nel `RefCell` e non prendono borrow.

Il controllo vale **anche per un componente che nessuna entità ha ancora avuto** (quindi senza
colonna): la query prende un borrow segnaposto in una tabella del mondo per tipo (lettori o
uno scrittore, la stessa regola del `RefCell`) e lo rilascia quando viene distrutta. Così un
sistema con query in conflitto va in panic già nel primo tick e non solo dopo il primo spawn
di quel componente. Le colonne si creano solo con `&mut World`, che nessuna query viva
permette: un tipo non è mai preso in prestito in entrambi i posti insieme.

**Query.** Elementi `&T`, `&mut T`, `Option<&T>`, `Option<&mut T>` e tuple fino a 8; filtri
`With<T>`, `Without<T>` e loro tuple. La query sceglie come "driver" la colonna richiesta più
piccola (o tutte le entità vive se non ce n'è) e restituisce `(Entity, elementi)` in ordine di
entità. Per `&mut T` usa un cursore che avanza sul vettore denso ordinato: è ciò che permette
di restituire riferimenti mutabili distinti in Rust sicuro.

**Nomi unici.** Il componente `Name(String)` ha un indice nome → entità (e inverso) in
`BTreeMap`. Un nome è fatto di 1–64 lettere ASCII, cifre e `_`, senza cifra iniziale
(`[A-Za-z_][A-Za-z0-9_]*`, la stessa regola dei nomi di tipo): così non va mai tra virgolette
nella CLI, non sembra un id di entità (`3v0`) e lascia liberi i separatori dei percorsi
(`bot_1/head` negli scenari, ADR-0072; `.` nei campi). Un nome che viola la regola
(`EcsError::InvalidName`, con il carattere e la posizione) o già usato da un'altra entità
(`DuplicateName`) è un errore restituito da `spawn`/`insert` prima di toccare il mondo.
`Name` è immutabile: `&mut Name` è un errore di tipo (query e `get_mut`, già con
`cargo check`); si rinomina con `insert`, così l'indice non si desincronizza.

**Tipi e nomi.** `Component`, `Resource` ed `Event` sono trait con una costante `NAME`
generata dai derive (`#[derive(Component)]`, nome del tipo salvo
`#[component(name = "...")]`); i nomi validi sono `[A-Za-z_][A-Za-z0-9_]*`, perché compaiono
nei percorsi `Componente.campo`. `Component` ha anche il tipo associato `Mutability`:
`Mutable` per ogni componente derivato, `Immutable` per `Name`; `&mut T` nelle query e
`World::get_mut` chiedono `Mutable`. `ferro_ecs` implementa i trait per i tipi di `ferro_core`
(`Transform` componente; `SimTime`, `WorldRng`, `DebugLines` risorse).

**Bundle.** Un componente, `()` o una tupla di bundle (fino a 12, annidabili) si passa a
`spawn`, `insert_bundle` e al command buffer. I metodi del trait `Bundle` sono interni:
quello che scrive i componenti salta i controlli (entità viva, nomi) e chiede un gettone che
solo `ferro_ecs` può creare, così dall'esterno non si può rompere un invariante.

**Eventi.** Una coda tipizzata per tipo, creata con `add_event` (o `register_event`, che la
registra anche per il log). `send_event(&self)` accoda con un numero di sequenza globale
(`World::event_seq` dà il prossimo); `events::<E>()` restituisce gli eventi nell'ordine di
invio. **All'inizio di ogni tick** l'app chiama `World::clear_events_before(s)`, dove `s` è
`event_seq` alla fine del tick precedente: si perdono gli eventi di quel tick e restano quelli
inviati **fra due tick** (funzioni di avvio, strumenti, in seguito il loop con finestra), che
appartengono al tick successivo. Un evento inviato nel tick N è quindi visibile ai sistemi che
girano dopo il mittente nel tick N, alla fase `Extract`, al log eventi scritto a fine tick e
agli strumenti dopo il tick; uno inviato fra i tick N − 1 e N lo vedono tutti i sistemi del
tick N. Un sistema che gira prima del mittente non lo vede: decide l'ordine dichiarato dei
sistemi. `World::clear_events()` svuota tutto (test e strumenti).

Un evento indica con `#[event(entity)]` l'entità di cui parla e con `#[event(by)]` quella
che l'ha causato (al più un campo ciascuno, `Entity` o `Option<Entity>`); il mondo ne
registra i nomi al momento dell'invio, per il log (ADR-0014).

**Command buffer.** Uno per mondo (`world.commands()`): spawn con bundle di componenti,
despawn, insert di bundle, remove. `apply_commands()` li applica nell'ordine di invio (quindi
nell'ordine dei sistemi). Un comando che fallisce (entità inesistente, nome duplicato) viene
saltato senza fermare gli altri e finisce in `CommandReport::errors` con indice e
descrizione; il rapporto elenca anche le entità create e distrutte. Lo spawn differito non
restituisce l'entità: la si ritrova per nome o dal rapporto.

**Niente `HashMap`.** Le mappe per `TypeId` sono `BTreeMap` e i contenitori per tipo sono
vettori in ordine di creazione; nulla di ciò che esce dal mondo (snapshot, hash, log) dipende
dall'ordine dei `TypeId`.

## Alternative considerate

- Vettore denso con swap-remove e ordinamento al momento dell'iterazione: rimozioni più veloci,
  ma ordinare richiede `&mut` proprio quando una query ha solo `&World`.
- Archetipi: iterazione più veloce su molte entità, molto più complessi; non servono per le
  scene del trainer.
- Query che prendono `&mut World`: niente `RefCell`, ma un sistema non potrebbe tenere due
  query insieme (es. proiettili e salute).
- Borrow statici con `unsafe` (come Bevy): vietato salvo necessità misurata (CLAUDE.md).
- Entità prenotate subito dai comandi di spawn: più complesso (stato "prenotata ma non viva");
  rinviato finché un sistema non ne ha bisogno.
- Eventi svuotati a fine tick: `Extract` e il renderer non vedrebbero gli eventi del tick.
- Svuotare tutte le code all'inizio del tick: gli eventi delle funzioni di avvio (gli
  `Spawned` delle entità iniziali) e degli strumenti fra due tick andrebbero persi senza
  finire nel log.
- Creare la colonna alla registrazione per avere il borrow anche senza entità: copre solo i
  componenti registrati, non quelli solo visivi o di cache.
- Free list LIFO: riuso più rapido degli stessi indici; FIFO rende più evidenti gli handle
  stantii nei log e nei test.
- Nomi liberi (solo non vuoti): spazi, `.` e `/` nei nomi romperebbero CLI, percorsi e scene
  quando la regola arrivasse dopo M2.
- Immutabilità di `Name` con un'asserzione costante: la vede solo la compilazione completa
  (`cargo build`), non `cargo check`, clippy o l'editor.

## Conseguenze

- Ogni funzione dell'ECS ha test unitari: allocazione e riuso delle generazioni, query con
  filtri e ordine, panic sui conflitti, ordine dei comandi, ciclo di vita degli eventi.
- I sistemi sono `fn(&mut World)`; dentro usano query, risorse ed eventi via `&World` e il
  command buffer per i cambi strutturali durante l'iterazione.
- `ferro_app` chiama, a ogni tick: `clear_events_before(fine del tick precedente)`
  all'inizio, `apply_commands()` nella fase `Commands`, poi log eventi e hash (ADR-0011).
