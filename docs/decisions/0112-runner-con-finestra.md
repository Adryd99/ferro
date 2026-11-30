# ADR-0112: Runner con finestra — sessione di gioco, `ferro run` e `ferro record`

- Stato: Accettata
- Data: 2026-11-28
- Milestone: M3
- Precisata da: [ADR-0113](0113-m4-nell-estrazione-e-camera-del-giocatore.md) (`render_settings` con lo stile della scena;
  `set_shown` con l'`alpha` del frame estratto; la camera dell'occhio del giocatore)
- Precisata da: [ADR-0176](0176-agganci-dei-giochi-per-il-gioco-in-finestra.md) (menu di avvio e dei risultati, ritorno
  all'avvio, sensibilità dalla partita dopo, mirino del giocatore, chiavi `settings.*`, `run.saved*` e
  `start.*`, avvisi sopra i menu in un pannello in basso), [ADR-0177](0177-file-delle-impostazioni-del-giocatore.md)
  (impostazioni salvate nel file del giocatore)
- Precisata da: [ADR-0210](0210-modalita-live.md) (modalità live: la sessione serve il protocollo fra due tick, `capture_live` dopo il frame, override di stile in `render_settings`)

## Contesto

La DoD di M3 chiede che `ferro run` apra la finestra del gioco su Windows (design §11); il §9 vuole
`ferro run <scena>` con ricarica a caldo e `ferro record`; il §4 un accumulatore a passo fisso con
recupero limitato e il rendering interpolato con `alpha`; il §8 mouse raw, una visuale che ruota fra
due tick, sessioni registrate, HUD e menu (pausa, impostazioni: sensibilità, FOV, volume, frame
cap). Esistono già i pezzi: `FixedStep` e la fase `Extract` (ADR-0013), eventi grezzi datati
dentro il tick, `set_shown`, l'accumulatore dal vivo e la registrazione (ADR-0050..0052), superficie,
`SurfaceLost` e overlay (ADR-0026, ADR-0027), schermate, valori legati e `MenuStack` (ADR-0080),
estrazione e ricarica (ADR-0098, ADR-0110), l'app con `EngineInput::Live`, `AudioOutput::Device` ed
`event_lines` (ADR-0140). Restano da decidere: come si divide il runner fra una parte provabile e la
finestra (i test non aprono mai finestre: l'utente può giocare sullo stesso PC), come si datano gli
eventi e come si distribuiscono fra i tick di un frame, cosa fa la pausa, quali impostazioni ci sono
e dove finiscono, con che chiavi l'HUD legge il mondo, cosa scrive in `out/` una partita in
finestra, cosa succede se la scena cambia mentre si registra, dove salva `ferro record`.

## Decisione

**Due strati.**

- `ferro_app::session` (sempre compilato, senza finestra né GPU): `Session` è la partita. Possiede
  l'app (`Game::scene_app_with` con `EngineInput::Live` e l'audio scelto, fase `Extract` accesa),
  l'estrazione (`RenderExtract`, la parte CPU di ADR-0110), i file dell'esecuzione, il passo fisso,
  menu, impostazioni, registrazione, avvisi e decisioni di ricarica. Riceve l'orologio come
  `Duration` dall'avvio (vero nella finestra, finto nei test), gli ingressi come `SessionInput` e
  il GPU come `RenderBackend`: tutta la logica del loop si prova con orologio, eventi e backend
  finti.
- `ferro_app::window` (feature `window`, `ApplicationHandler` di winit 0.30): apre finestra,
  superficie e renderer, traduce gli eventi di winit con `ferro_input::window` e l'ora di arrivo
  (`Instant`), disegna con `render_to_surface_with` e l'overlay della UI, gestisce
  ridimensionamento, `SurfaceLost`, vsync, frame cap e cattura del cursore. È un adattatore sottile
  senza test automatici: lo prova l'utente con il comando di `docs/milestones/M3.md`.

**Orologio e passo fisso.** Il tempo della partita è l'orologio meno le pause: in pausa non scorre,
quindi alla ripresa non c'è recupero e la frazione di tick raggiunta resta. Parte al primo frame
(creare finestra e GPU non conta come tempo di gioco). A ogni frame `FixedStep` (tick rate e limite
di recupero dell'app, ADR-0013) dice quanti tick eseguire, quanti scartare e `alpha`. I tick interi
in eccesso sono il tempo più vecchio del frame: i tick eseguiti sono gli ultimi intervalli. Con
`--ticks N` la partita si ferma dopo esattamente N tick.

**Eventi nei tick.** Ogni evento grezzo prende l'ora di arrivo; al frame ogni evento va nel tick il
cui intervallo lo contiene, con `at` = frazione dell'intervallo (ADR-0050): prima di eseguire il
tick k del frame si spingono nell'accumulatore gli eventi del suo intervallo, quelli caduti nel
tempo scartato vanno nel primo tick eseguito con `at = 0`, quelli dopo l'ultimo tick eseguito nel
tick aperto con la loro frazione, così `shown_view` vede subito il loro mouse. Prima di ogni tick
l'estrazione conserva le pose (`begin_tick`). Esc è del runner e non arriva mai ai binding del
gioco.

**Frame.** Tick dovuti, poi `FrameRequest`: camera scelta (`--camera` o quella di default), `alpha`
del passo fisso, `rotation` = `shown_view(controllata).rotation()` quando la camera è l'entità
controllata dall'input (`controlled_entity`) o un suo discendente per `Attachment` (la posizione
resta quella interpolata dell'occhio), `fov_y_degrees` dall'impostazione FOV. Dopo il present
`set_shown(SimTime.tick, alpha)` con lo stesso `alpha` (ADR-0050); un frame saltato non lo chiama.

**Pausa e menu.** Esc, o la perdita del focus, apre la schermata `pause` con `MenuStack`: niente
tick, cursore libero e un `FocusLost` nell'accumulatore, che rilascia tasti e pulsanti tenuti
(nessun giocatore riparte camminando). Nei menu frecce o WASD muovono il fuoco e cambiano i valori,
Invio o spazio confermano, Esc o Backspace tornano indietro, il mouse punta e clicca.
`Resume`, `Back` sulla radice e `Play` riprendono; `Open(nome)` apre `ui/<nome>.ron` (o la schermata
dell'engine con quel nome); `Quit` chiude; le azioni `Custom` finiscono nel log come non gestite.
Una schermata senza righe di menu, o che non si carica, si lascia comunque con Esc. Senza un menu
di avvio la partita parte subito.

**Impostazioni** (`PlayerSettings`, chiavi `settings.*` dei menu; valori iniziali dalla riga di
comando, non salvate su disco in v1):

| Chiave | Valore | Dove finisce |
|--------|--------|--------------|
| `settings.sensitivity` | sensibilità di Valorant (0,07 gradi per count × valore) | `LookSettings` del mondo: stato simulato; durante una registrazione la ferma a quel tick (ADR-0052) |
| `settings.fov` | gradi verticali | `FrameRequest::fov_y_degrees` della camera attiva (presentazione, ADR-0110) |
| `settings.volume` | 0–100 | guadagno del bus `Master` (`AudioEngine`, non nello stato) |
| `settings.frame_cap` | frame al secondo, 0 = nessun limite | attesa del loop prima del frame successivo |
| `settings.vsync` | booleano | la finestra ricrea la superficie |

**HUD e valori.** Le schermate sono `ui/hud.ron`, `ui/pause.ron` e `ui/settings.ron` del gioco; per
i menu mancanti si usano quelli dell'engine (`ferro_ui::builtin`), un gioco senza `ui/hud.ron` non
ha HUD. Il runner aggiunge la sua schermata degli avvisi. HUD, avvisi e menu si impaginano in una
`DrawList` sola, disegnata da `render::UiOverlay` (un `UiRenderer` per il formato del frame)
nell'overlay; `end_frame` dopo il present. `Offscreen::capture_with_ui` disegna lo stesso frame
in un'immagine (test e screenshot del report senza finestra).
Chiavi lette dai binding (`ValueSource` del runner):

- `Risorsa.campo` (`SimTime.tick`) ed `entità.Componente.campo` (`bot_1.Health.max`,
  `bot_1-head.Transform.translation.1`): le chiavi della UI ammettono solo lettere, cifre, `_`,
  `-` e `.` (ADR-0080), quindi il percorso parte da ciò che legge, il `/` dei nomi gerarchici si
  scrive `-` (i nomi delle entità non hanno `-`, ADR-0090) e un nome di risorsa registrata vince
  su un nome di entità. Valori del registro di reflection: numeri come `Number`, testi come
  `Text`, booleani come `Bool`; il resto (oggetti, liste, `null`) manca;
- `settings.*` (sopra), `frame.fps` e `frame.ms` (media dell'ultimo secondo e ultimo frame),
  `run.tick`, `run.paused`, `run.recording`, `game.title`, `notice.text`, `notice.visible`.

Una chiave senza valore si disegna `--` e va nel log una volta.

**Avvisi a schermo.** Un problema che il giocatore deve vedere resta in un pannello finché c'è:
un file ricaricato che non si carica (con le sue diagnostiche: file, riga, campo), una scena che non
si ricostruisce, una schermata rotta, gli errori dell'estrazione (entità non disegnate), la
registrazione fermata. Ogni problema va anche nel log, una volta.

**Registrazione.** `--record FILE` (e `ferro record`) chiama `start_recording` prima del tick 0 e
`finish_recording` alla chiusura; con `InputSetupError::Recording { error, recorded }` salva
`recorded`, segnala `error` e l'uscita resta 0. `ferro record <scena> [--out FILE]` è `ferro run
--record` con il file di default `recordings/<scena>-NNN.input.ron` nella cartella dei contenuti
(il primo numero libero da 001, mai sovrascritto), così `ferro sim <scena> --input
recordings/range_a-001.input.ron` la ritrova come percorso di contenuto (ADR-0140); i file di
esecuzione vanno in `--run-out` (default `out/`). Una partita registrata con `--hash-every 1` e il
suo replay con `ferro sim --input --hash-every 1` hanno lo stesso `hashes.jsonl`. Una
registrazione senza tick (finestra o GPU che non si aprono, partita chiusa prima del primo tick,
registrazione fermata al tick 0) non si salva: non c'è niente da riprodurre e `ferro record`
lascerebbe un file vuoto numerato in `recordings/`; il riassunto lo dice.

**File di `out/`** (`--out`, default `out/`): gli stessi di `ferro sim` (ADR-0014): `events.jsonl`
con `event_lines`, `hashes.jsonl` (ogni K tick con `--hash-every`, sempre l'ultimo tick alla
chiusura), `metrics.jsonl`, `run.json` (con `ticks` = tick eseguiti) e `snapshot.json`. In
`metrics.jsonl`, dopo le righe dei tick di un frame, una riga per ogni frame presentato:
`{"frame": n, "tick", "ticks", "dropped", "alpha", "frame_ns", "update_ns", "extract_ns",
"render_ns", "draw_calls", "instances", "triangles"}` (`frame` la distingue; `MetricsEntry` legge
entrambe). La registrazione dei tick è quella di `HeadlessRun`, estratta in `RunRecorder`, che non
prende in prestito l'app e può tenere accesa la fase `Extract`.

**Ricarica a caldo** (`ContentWatcher` a ogni frame, `ReloadPlan`, ADR-0098):

- materiali, texture, mesh, file non usati: `RenderExtract::reload` (l'ultima versione buona resta
  e l'avviso mostra le diagnostiche); schermate della UI caricate: si rileggono (una rotta resta
  la vecchia);
- scena o prefab: si ricostruisce l'app con la stessa scena, seed e impostazioni, si riapplicano i
  `--set`, `world_rebuilt` e i file di `out/` ripartono dal tick 0 (descrivono sempre il mondo
  corrente); se la scena non si carica la partita continua nel mondo vecchio con l'avviso e il
  cambiamento successivo riprova (`ReloadPlan::after_failed_load`);
- in una partita registrata il mondo non si ricostruisce (avviso), neanche dopo che la
  registrazione si è fermata (per esempio per un cambio di sensibilità): la registrazione vive nel
  mondo e resta quella della partita giocata, come i file di `out/`. `input/bindings.ron` e i
  suoni valgono dalla ricostruzione successiva.

**Finestra.** Titolo `<gioco>: <scena>`, `--size WxH` (default 1280 × 720) o `--fullscreen`
(senza bordi). Istanza, superficie e device come l'esempio `window` (ADR-0026); nessun adapter
capace di presentare → `gpu_unavailable` (codice 3). Frame su `RedrawRequested`; `about_to_wait`
chiede il frame successivo subito o, con il frame cap, aspetta (`WaitUntil`, con la risoluzione dei
timer del sistema). Il cursore si cattura (`Locked`, altrimenti `Confined`) e si nasconde solo
mentre si gioca con la finestra a fuoco; il mouse raw (`DeviceEvent::MouseMotion`) passa solo
allora. `SurfaceLost`: prima si rilascia la superficie vecchia, poi se ne crea una nuova, come per
un cambio di vsync. Dopo un frame che la finestra non può presentare (minimizzata o nascosta) il
loop aspetta 20 ms prima del successivo invece di girare a vuoto. `--frames N` chiude dopo N frame
presentati.

**CLI.** `ferro run <scena> [--camera N] [--seed S] [--set ...] [--out DIR] [--hash-every K]
[--record FILE] [--ticks N] [--frames N] [--size WxH] [--fullscreen] [--no-vsync] [--frame-cap
FPS] [--sensitivity V] [--fov G] [--volume P] [--no-reload]` e `ferro record <scena> [--out FILE]
[--run-out DIR] ...` con le stesse opzioni. Senza la feature `window`: errore `usage` (ADR-0001).
Problemi della scena → `validation`, camera sconosciuta → `not_found`, prima di aprire la
finestra. `ferro render`, `ferro shot` e `ferro sheet` accettano `--input <registrazione>`
come `ferro sim` (ADR-0140): l'immagine mostra lo stato del replay. Con `--json`: scena, seed,
tick rate, tick, frame presentati e saltati, hash finale, durata, file, adapter, registrazione
(file, tick, problema; `null` se non salvata) e ricariche. Se la finestra si ferma per un errore,
il messaggio dice cosa è stato scritto, o perché la chiusura della partita non è riuscita.

## Alternative considerate

- Tutto nel gestore di winit: niente si proverebbe senza aprire una finestra.
- Eventi spinti nel tick aperto all'arrivo: con più tick per frame finirebbero tutti nel primo tick
  e gli `at` sarebbero sbagliati.
- Pausa con `FixedStep::reset`: si perde la frazione del tick aperto e gli `at` già spinti non
  corrispondono più al tempo del tick.
- Sensibilità in gradi per count nel menu: esatta ma estranea a chi gioca; Valorant è il gioco di
  riferimento del trainer (design §12) e la conversione è quella di `ferro_input`.
- Righe dei frame in un file a parte (`frames.jsonl`): il design (§9) vuole le metriche per frame in
  `metrics.jsonl`.
- `HeadlessRun` con un'opzione per la fase `Extract`: prende in prestito l'app per tutta
  l'esecuzione, e una ricostruzione del mondo la sostituisce.
- Nuova registrazione a ogni ricostruzione del mondo: lo stesso file conterrebbe solo l'ultimo
  mondo; fermarla salverebbe solo la prima parte della partita.
- Registrazioni di `ferro record` in `out/` (l'inciso di ADR-0140): si perderebbero alla prossima
  esecuzione e `--input` dovrebbe nominarle con il percorso del disco.
- Un menu di avvio: nessun bisogno del trainer per ora (si aggiunge con `Play`).

## Conseguenze

- `ferro_app` dipende da `ferro_ui` (strato 4) e, con la feature `window`, da winit; `ferro_cli`
  ha `run` e `record`.
- `games/angle_trainer/content/ui/` ha HUD, pausa e impostazioni in italiano (ADR-0004); i test del
  trainer accettano i file di `ui/` e `recordings/`.
- Test senza finestra (`crates/ferro_app/tests/session.rs` e unitari): passo fisso e recupero,
  distribuzione e frazione degli eventi, pausa e menu, impostazioni applicate, chiavi dei valori,
  frame cap, avvisi, ricarica (renderer, ricostruzione, scena rotta, registrazione), file di `out/`,
  una partita registrata con eventi finti e riprodotta in headless con gli stessi hash a ogni tick.
- Precisa ADR-0013 (pausa senza `reset`, `RunRecorder`), ADR-0014 (righe dei frame), ADR-0098
  (ricarica in finestra) e ADR-0140 (cartella delle registrazioni di `ferro record`).
