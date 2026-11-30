# ADR-0013: Game loop — app, fasi, ordine del tick, passo fisso e runner headless

- Stato: Accettata
- Data: 2026-11-28
- Milestone: M1
- Precisata da: [ADR-0095](0095-figli-e-propagazione-delle-trasformazioni.md) (`propagate_transforms` in testa a `PostUpdate`), [ADR-0097](0097-giochi-e-app-da-file-di-scena.md) (tipi dell'app registrati alla creazione del builder, app da file di scena, ripristino da snapshot)
- Precisata da: [ADR-0140](0140-sottosistemi-nelle-app-dei-giochi.md) (`DebugLines` svuotato a ogni tick, `Phase::from_name`, mondo fisico ricostruito dopo l'avvio e dopo un ripristino, righe sonore nel log)
- Precisata da: [ADR-0112](0112-runner-con-finestra.md) (loop con finestra: pausa senza `FixedStep::reset`, eventi distribuiti fra i tick del frame, `RunRecorder` con `Extract` acceso)
- Precisata da: [ADR-0211](0211-arresto-con-motivo-e-file-di-collisione.md) (`HeadlessRun::stop_with`: il run si chiude con il motivo del chiamante)

## Contesto

Il design (§4) fissa tick a passo fisso (default 128 Hz), un accumulatore con al massimo N tick
di recupero per frame, il fattore `alpha` per interpolare, sette fasi in ordine fisso,
sistemi in ordine dichiarato e mai dedotto, simulazione single-thread, e in headless
"esattamente `--ticks N` tick alla massima velocità". Il §9 vuole tempi CPU per sistema e log
con tick e sistema. Non dice come si dichiarano app e sistemi, cosa contiene la fase
`Commands`, quando avanza il tempo simulato rispetto all'hash dello stato, quanto vale N,
come misurare i tempi senza che la simulazione legga l'orologio, né cosa succede quando un
sistema va in panic. ADR-0010 e ADR-0011 fissano già eventi, comandi, snapshot e hash; ADR-0072
(test kit) definisce lo "stato al tick N" come il mondo dopo la fine del tick N.

## Decisione

**App e builder.** `App::builder()` raccoglie tutta la configurazione, poi `build()` crea
l'app oppure restituisce **tutti** gli errori trovati (registrazioni con nomi duplicati,
sistemi con nomi duplicati, non validi o con il nome riservato `apply_commands`, sistemi nella
fase riservata, errori delle funzioni di avvio), non solo il primo:

- registrazione di componenti, risorse ed eventi (registro di reflection, ADR-0011) e
  inserimento di risorse;
- tick rate (default 128 Hz), seed (default 0: lo sovrascrivono la scena e poi `--seed`),
  massimo di tick di recupero per frame (default 8);
- sistemi: un nome unico `[A-Za-z_][A-Za-z0-9_]*` (lo stesso dei tipi: compare nelle
  metriche, nei log e per convenzione come nome dello stream RNG del sistema), una fase e una
  funzione `FnMut(&mut World) + Send` (basta una `fn(&mut World)`);
- funzioni di avvio `FnOnce(&mut World) -> Result<(), EcsError>`, eseguite una volta da
  `build()` dopo registrazioni e risorse, prima del tick 0: creano le entità iniziali
  direttamente sul mondo; i comandi che registrano si applicano subito dopo ciascuna. Se ci
  sono già altri errori di setup non girano affatto: darebbero solo errori a cascata.

L'app registra e inserisce da sé `SimTime` (tick rate scelto) e `WorldRng` (seed scelto):
tempo e RNG sono sempre nello snapshot e nell'hash. Registra anche gli eventi di ciclo di
vita `Spawned` e `Despawned` (sotto).

**Fasi.** `Input`, `PreUpdate`, `Gameplay`, `Physics`, `PostUpdate`, `Commands`, `Extract`.
I sistemi girano per fase in quest'ordine e, dentro una fase, nell'ordine in cui sono stati
aggiunti; nulla è dedotto e tutto è su un thread. `Commands` contiene solo il passo interno
`apply_commands` (nome riservato): aggiungere un sistema in quella fase è un errore di
setup. `Extract` gira solo quando l'app disegna (`App::set_extract(true)`, da M3); `ferro sim`
non lo esegue mai, e i sistemi di `Extract` non scrivono lo stato simulato (ADR-0007).
L'app lo verifica dove può: un sistema di `Extract` che registra comandi o invia eventi
(applicati al tick dopo o contati in `next_event_seq`, cambierebbero lo stato solo quando si
disegna e la stessa partita con e senza finestra divergerebbe) manda in panic il tick con il
nome del sistema; i comandi vengono prima scartati.

**Ordine di un tick** (`App::tick`):

1. `World::clear_events_before(s)` con `s` = `World::event_seq` alla fine del tick precedente
   (0 per il tick 0): si perdono gli eventi di quel tick, restano quelli inviati dopo (fra i
   due tick: funzioni di avvio, strumenti), che appartengono a questo tick;
2. i sistemi di `Input`, `PreUpdate`, `Gameplay`, `Physics`, `PostUpdate`;
3. `Commands`: `World::apply_commands()` in ordine di invio; gli errori dei comandi tornano nel
   rapporto del tick (finiscono in `run.json`, ADR-0014);
4. `Extract`, se attivo;
5. `SimTime` avanza di un tick.

Fra due tick `SimTime.tick` vale quindi il numero di tick completati, cioè l'indice del
prossimo tick. Lo **stato al tick N** (snapshot, hash, scenari di ADR-0072) è il mondo dopo il
passo 5 del tick N e contiene `SimTime.tick = N + 1`. Dopo `--ticks N` il mondo è lo stato al
tick N − 1: il suo hash è il `final_hash` ed è uguale a `world.state_hash()` letto dopo
l'esecuzione (serve al "si ricarica identico" di M2). Gli eventi del tick N restano leggibili
dopo il tick (log eventi, strumenti) fino all'inizio del tick successivo.

**Eventi di ciclo di vita.** `ferro_ecs` invia `Spawned { entity }` quando un'entità ha appena
ricevuto i suoi componenti e `Despawned { entity }` subito prima di rimuoverla (così il log ha
ancora il nome), per ogni spawn e despawn, diretto o da comando, se quei tipi di evento sono
nel mondo. L'app li registra: il log eventi elenca ogni spawn e despawn con tick, entità e
nome (design §9). Poiché i comandi si applicano dopo i sistemi di gioco, gli eventi dei
cambi fatti dai comandi li vedono solo `Extract` e il log; quelli delle funzioni di avvio
appartengono al tick 0 (li vedono i suoi sistemi e il log li scrive con `tick: 0`).

**Driver a passo fisso** (`FixedStep`, logica pura per il loop con finestra di M3): a ogni
frame riceve il tempo reale trascorso (non legge orologi) e dice quanti tick eseguire.
L'accumulatore è intero, in nanosecondi × Hz: un tick vale esattamente 10⁹ unità a qualsiasi
tick rate, quindi niente deriva e test esatti. Al massimo `max_catch_up` tick per frame
(default 8, cioè 62,5 ms a 128 Hz); i tick interi in eccesso si scartano (e si riportano in
`dropped`), la frazione resta. `alpha` è la frazione residua in [0, 1), per interpolare tra il
tick precedente e quello corrente.

**Runner headless** (`run_headless`): esattamente N tick alla massima velocità, senza
`Extract` (spento solo durante i tick: l'impostazione dell'app resta quella di prima); hash
dello stato ogni K tick (opzionale) e sempre alla fine; log eventi, metriche e `run.json`
secondo ADR-0014. I tempi per sistema li misura l'app con `std::time::Instant` attorno a ogni
sistema e vanno solo nelle metriche: non entrano mai nel mondo e i sistemi non li vedono. Un
panic in un sistema viene intercettato (`catch_unwind`) e chiude l'esecuzione con tick,
sistema e messaggio nel rapporto e in `run.json`; la CLI lo traduce nel codice 3.

`run_headless` è `HeadlessRun` portato fino in fondo: `HeadlessRun::new`, poi `step()` un tick
alla volta (stessi file e stesso rapporto), poi `finish()`. Fra due passi chi lo usa accede
all'app (`app_mut`): il runner degli scenari (ADR-0072) mette lì l'input del tick successivo e
prende gli snapshot dei tick richiesti senza riscrivere log, hash e `run.json`. Il tempo
passato fuori dai passi non entra in `duration_ms`; un `finish()` prima di tutti i tick
registra l'errore `unfinished`.

**Log.** Ogni tick gira dentro uno span `tracing` `tick` (livello info, campo `tick`) e ogni
sistema dentro uno span `system` (livello debug, campi `tick` e `system`): con il livello di
default le righe di log scritte durante un tick riportano il tick, con `--log-level debug`
anche il sistema (design §9). Uno span costa circa 0,7 µs: uno per sistema sempre attivo
quasi raddoppierebbe il tempo dei tick della demo.

## Alternative considerate

- Sistemi dell'utente anche in `Commands`, dopo l'applicazione: i comandi che registrano
  aspetterebbero un tick intero; una fase riservata è più semplice da spiegare.
- Hash prima dell'avanzamento di `SimTime`: il `final_hash` non coinciderebbe con l'hash del
  mondo dopo l'esecuzione.
- Accumulatore in secondi `f64`: deriva lenta e test con tolleranze.
- Log di spawn e despawn ricostruito dall'app dal `CommandReport`: perde il nome delle entità
  distrutte e gli spawn diretti.
- Un timer passato ai sistemi: i sistemi vedrebbero l'orologio.
- Span `system` a livello info: sistema sempre nei log, ma circa 5 µs in più per tick nella
  demo (7 sistemi), anche quando nessun sistema scrive log.
- Ordine dei sistemi dedotto dalle dipendenze (come Bevy): vietato dal design.
- Fermarsi al primo errore di setup: con più registrazioni sbagliate servirebbero più giri.
- Comandi o eventi di `Extract` scartati con un errore nel `TickReport` invece del panic: il
  gioco continuerebbe, ma l'errore di progetto si noterebbe solo leggendo i log.
- Runner headless chiuso, senza passi: il runner degli scenari dovrebbe riscrivere log, hash,
  metriche e `run.json`.

## Conseguenze

- I giochi e le crate dei sottosistemi aggiungono sistemi con
  `builder.add_system(Phase::Physics, "physics_step", physics_step)`: l'ordine è la lista in
  codice (in seguito anche `schedule.ron`).
- Il loop con finestra (M3) usa `FixedStep`, esegue `App::tick` quante volte indicato e disegna
  con `alpha`; il rendering attiva `Extract`.
- I test di determinismo confrontano l'hash dello stato al tick N per ogni N; il test kit
  prende snapshot e screenshot nello stesso punto del tick.
