# ADR-0052: Input nell'ECS — frame del tick, sorgente, registratore, visuale e helper di gioco

- Stato: Accettata
- Data: 2026-11-28
- Milestone: M6
- Precisata da: [ADR-0140](0140-sottosistemi-nelle-app-dei-giochi.md) (sorgente scelta con `EngineOptions`, binding di default dell'engine, replay al tick rate della registrazione, ponte verso `MoveIntent`)
- Precisata da: [ADR-0162](0162-input-degli-scenari.md) (negli scenari `look_at` è il movimento del mouse del tick, non una scrittura di `ViewAngles`, così la sessione si riproduce)

## Contesto

ADR-0050 e ADR-0051 definiscono frame di input, sorgenti (`InputSource`: accumulatore dal vivo,
replay, script, bot), registrazioni e visuale come tipi puri di `ferro_input`. La definition of
done di M6 chiede che un replay registrato sul PC dell'utente si riproduca identico in headless
(design §11), e la fase `Input` del tick "legge l'input del tick (reale, registrato o da bot)"
(design §4, ADR-0013). Resta da decidere come questi tipi vivono nel mondo ECS:

- cosa è stato simulato (registrato, quindi nello snapshot e nell'hash, ADR-0011) e cosa no;
- chi legge la sorgente e quando, come la alimenta il loop con finestra, come si registra;
- da dove parte la mira di una pressione (ADR-0009: `visuale_ultimo_tick.rotated(press.mouse)`)
  se la fase `Input` ha già ruotato la visuale con il delta dell'intero tick;
- quali azioni leggono gli helper per il gameplay (mira, movimento), visto che l'engine non ha
  nomi speciali (ADR-0050) ma il controller FPS li deve conoscere.

`ferro_input` è allo strato 3 e non conosce `ferro_app` né `ferro_physics` (ADR-0005): il
collegamento alle fasi, al loop con finestra e a `ferro record`/`ferro replay` arriva dopo e
deve costare poche righe.

## Decisione

### Stato simulato (registrato)

| Tipo | Genere | Contenuto |
|------|--------|-----------|
| `InputFrame` | risorsa | il frame del tick in corso; fra due tick quello dell'ultimo tick eseguito |
| `LookSettings` | risorsa | sensibilità, `invert_y`, `max_pitch` (ADR-0050) |
| `ViewAngles` | componente | visuale dell'entità controllata dopo l'input dell'ultimo tick |
| `TickStartView` | componente | visuale all'inizio del tick, prima del suo movimento del mouse |
| `InputControlled` | componente | marcatore (`{}` in JSON) delle entità che l'input ruota |

- **Il frame è stato simulato.** Per continuare uguale dopo uno snapshot non servirebbe (il
  primo sistema del tick successivo lo sovrascrive prima di ogni lettura), ma registrato fa
  dell'hash del tick N un'impronta dell'input del tick N: hash uguali tra sessione dal vivo e
  replay dimostrano che il replay ha visto gli stessi frame, non solo la stessa visuale, e
  `ferro inspect` mostra l'input che ha prodotto uno stato. Uno snapshot preso fra due tick si
  ricarica e continua identico: il frame ricaricato viene sostituito dal frame del tick dopo.
- `LookSettings` è configurazione della simulazione (decide come i count diventano gradi):
  registrata e scritta nelle registrazioni (ADR-0051).
- `TickStartView` è la copia di `ViewAngles` presa da `input_look` prima di ruotarla: è la
  `visuale_ultimo_tick` di ADR-0050, da cui partono i campioni sub-tick. `input_look` la
  aggiunge da sé alle entità controllate che non ce l'hanno: scene e prefab mettono solo
  `InputControlled` e `ViewAngles`. Registrata come gli altri componenti: lo snapshot del tick
  N basta da solo a ricalcolare la mira delle pressioni di quel tick.

### Non registrato

- `ActiveSource`, la sorgente del tick: `Live(InputAccumulator)` (il loop con finestra lo
  alimenta fra due tick), `Replay(ReplaySource)` (sessione registrata o `ScriptedInput`) oppure
  `Custom(Box<dyn InputSource + Send + Sync>)` (bot). Senza sorgente ogni tick ha il frame vuoto.
  Non è stato: lo sono i frame che produce.
- `Bindings`: i frame contengono azioni, non tasti (ADR-0051), quindi la stessa sessione dopo un
  remap dà gli stessi hash. Il loro hash entra nell'header delle registrazioni
  (`bindings_hash`) attraverso il registratore.
- `ActiveRecorder` (facoltativo): finché è nel mondo registra il frame di ogni tick
  (`InputRecorder`, frame sparsi di ADR-0051).

### Sistemi (fase `Input`, in quest'ordine)

1. `input_read`: chiede alla sorgente il frame di `SimTime.tick` e lo mette nella risorsa
   `InputFrame`. Con `Live` chiude il tick aperto dell'accumulatore (`finish_tick`): gli eventi
   spinti fra i tick N − 1 e N appartengono al tick N. Il frame salvato è sempre uno che
   l'input dal vivo potrebbe produrre, così uno snapshot si ricarica sempre (un `NaN` diventa
   `null` nel JSON, che un `f32` rifiuta) e una registrazione si rilegge sempre. I frame di
   `Custom` vengono resi tali con i `Bindings` del mondo, se ci sono, seguendo le regole di
   lettura delle registrazioni (ADR-0051): il `tick` è quello in corso; un movimento del mouse
   non finito (del tick o di una pressione) vale zero; valori `Axis1` e posizioni di stick non
   finiti valgono 0, gli altri si limitano a [-1, 1] e gli zeri si tolgono; l'azione legata a
   `MouseMotion` vale `mouse`; le pressioni restano nel loro ordine, con `at` in [0, 1] mai
   decrescente (un `at` non finito vale il precedente, come per gli eventi grezzi), `alpha` in
   [0, 1] (NaN vale 1, come in `set_shown`) e `ticks_behind` in [1, tick + 1]; i nomi vuoti si
   tolgono. Senza `Bindings` nessuna azione segue il mouse e ogni valore `Axis2` è una
   posizione di stick. I frame dal vivo e quelli delle registrazioni controllate rispettano già
   queste regole e restano come sono.
2. `input_record`: se c'è un `ActiveRecorder`, gli passa il frame del tick.
3. `input_look`: per ogni entità con `InputControlled` e `ViewAngles`, copia la visuale in
   `TickStartView`, poi `ViewAngles = ViewAngles.rotated(frame.mouse, LookSettings)`. La
   visuale gira con i count grezzi del frame (`mouse`, ADR-0050: il controller legge `mouse`),
   che i binding consegnano uguali anche come azione `Look`; campioni sub-tick (`press.mouse`) e
   visuale a schermo (`pending_mouse_delta`) usano gli stessi count, quindi tick, render e mira
   al clic coincidono sempre. Un delta non finito (sorgente esterna difettosa) non ruota. Gli
   stick del gamepad (`LookStick`) non ruotano la visuale in v1: servirebbe una velocità
   angolare per la posizione dello stick, che il trainer non usa.

`ferro_input` espone `SYSTEMS: &[(nome, fase, fn(&mut World))]` con la fase per nome
(`"Input"`, come `Phase::name` di `ferro_app`) e `register(world) -> Result<(), EcsError>`, che
registra i tipi della tabella e inserisce, se mancano, il frame vuoto del tick 0 e le
`LookSettings` di default (0,028 gradi per count, Valorant 0,4: l'esempio di ADR-0050).

### Sorgente e registrazione

- `install_live(world, bindings, look)`: risorse `Bindings`, `LookSettings` e
  `ActiveSource::Live` con un accumulatore costruito sugli stessi binding.
- `install_replay(world, recording)`: `LookSettings` dall'header (ADR-0051) e
  `ActiveSource::Replay`; un tick rate diverso da `SimTime.rate` è un errore (l'app va costruita
  con il tick rate dell'header). Dopo la fine della sessione il replay prosegue inerte: tasti,
  assi e stick restano, pressioni e mouse si fermano, quindi la visuale non ruota più.
- `install_custom(world, source, look)`: una sorgente qualsiasi con le sue impostazioni; per
  registrarla si inseriscono anche i `Bindings` del gioco, che servono pure a `input_read` per
  sapere quale azione segue il mouse.
- `start_recording(world)` solo a `SimTime.tick == 0` (le registrazioni partono dal tick 0,
  ADR-0051) e con `Bindings` e `LookSettings` nel mondo; `finish_recording(world)` toglie il
  registratore e restituisce la registrazione. Il registratore si ferma al primo problema,
  perché da quel tick il replay non riprodurrebbe più la sessione:
  - un frame fuori ordine (registratore inserito a metà, sistemi eseguiti due volte nello
    stesso tick, snapshot ricaricato durante la registrazione);
  - `LookSettings` non identiche bit per bit a quelle dell'header: fanno parte dello stato
    hashato, quindi anche un valore che ruota allo stesso modo (`rotates_like`), come
    `max_pitch: -89` invece di 89 o il preset Valorant 0,4 riapplicato dal menu (0,07 × 0,4 in
    `f64`, che non è 0,028), darebbe al replay, che usa l'header, hash diversi da quel tick;
  - un frame che nessuna registrazione può contenere (i controlli di lettura di ADR-0051 sul
    frame da solo), per esempio con binding cambiati a metà sessione che legano il mouse a
    un'altra azione.

  Allora `finish_recording` restituisce `InputSetupError::Recording { error, recorded }`: il
  problema e, in `recorded`, i tick prima del problema, una registrazione valida che li
  riproduce con gli stessi hash. I messaggi indicano cosa fare: impostazioni e binding si
  fissano prima di `start_recording` e restano tali fino alla fine.

### Helper per il gameplay

- `Aim::at_press(inizio, press, tick, look)`: la visuale al clic
  (`TickStartView.rotated(press.mouse)`), il suo `forward`, `at`, il tick mostrato
  (`press.shown_tick(tick)`) e `alpha`; `press_aims(world, entità, azione)` e
  `fire_aims(world, entità)` restituiscono la mira di ogni pressione del tick in ordine
  cronologico.
- `MoveIntent::from_frame(frame, yaw)`: intenzione di movimento indipendente dal motore fisico;
  `move_intent(world, entità)` usa lo yaw di `ViewAngles` dopo l'input del tick (come in Source,
  dove gli angoli del comando guidano il movimento dello stesso tick). Il ponte verso il
  componente di `ferro_physics` sta in `ferro_app` (lo yaw della fisica è in radianti).
- `shown_view(world, entità)`: la visuale da disegnare ora, `ViewAngles` ruotata dal mouse che
  l'accumulatore dal vivo non ha ancora dato a un tick (`render_view`, ADR-0050).
- `controlled_entity(world)`: la prima entità `InputControlled` in ordine di entità.

Gli helper leggono azioni con i nomi del trainer (`tests/data/bindings.ron`), costanti
documentate di `ferro_input`:

| Costante | Azione | Tipo | Uso |
|----------|--------|------|-----|
| `FIRE` | `Fire` | `Button` | mira di ogni pressione (`fire_aims`) |
| `JUMP` | `Jump` | `Button` | `jump`: premuto nel tick, anche con uno scatto di rotella; tenerlo non risalta |
| `CROUCH` | `Crouch` | `Button` | `crouch`: tenuto a fine tick |
| `WALK` | `Walk` | `Button` | `walk`: tenuto a fine tick |
| `MOVE_FORWARD` | `MoveForward` | `Axis1` | `forward` in [-1, 1], +1 avanti |
| `MOVE_RIGHT` | `MoveRight` | `Axis1` | `right` in [-1, 1], +1 a destra |
| `LOOK` | `Look` | `Axis2` | legata a `MouseMotion`: porta gli stessi count di `mouse` |

Gli assi si limitano a [-1, 1] e un valore non finito vale 0, anche da una sorgente esterna. Un
gioco con altri nomi scrive i propri helper: i frame restano a disposizione.

## Alternative considerate

- Frame non registrato: continua uguale dopo uno snapshot, ma due sessioni con pressioni
  diverse e la stessa visuale avrebbero lo stesso hash, e lo stato non direbbe quale input l'ha
  prodotto.
- Hash dei binding nello stato: un remap cambierebbe tutti gli hash con frame identici, contro
  ADR-0051 (un remap non invalida una registrazione).
- Rotazione a fine tick (`PostUpdate`), come la lettera di ADR-0009 ("poi completa la
  rotazione"): la mira partirebbe da `ViewAngles` senza componenti in più, ma movimento e
  sistemi di gioco del tick vedrebbero la visuale prima del suo input; con `TickStartView` il
  risultato dello sparo è lo stesso.
- Mira calcolata nella fase `Input` e salvata (componente o evento per pressione): dati derivati
  in più nello stato o un evento nel log per ogni pressione di qualsiasi azione; `TickStartView`
  più il frame bastano a calcolarla dove serve.
- Mira e vista di inizio tick in una risorsa per entità: lo snapshot non basterebbe a
  ricalcolare la mira di un tick, e una risorsa indicizzata per entità è meno leggibile di un
  componente.
- Visuale guidata dal valore di `Look` invece che da `mouse`: identici con `Look ← MouseMotion`,
  ma i campioni sub-tick e la visuale a schermo sono in count del mouse; con binding diversi
  tick, render e mira al clic non coinciderebbero più.
- Sorgente come solo `Box<dyn InputSource>`: il loop con finestra non potrebbe raggiungere
  l'accumulatore per spingere gli eventi; un `enum` esplicito è più semplice di un downcast.
- Registrazione a partire da un tick qualsiasi: il replay richiederebbe anche lo stato di
  partenza; ADR-0051 fa partire le registrazioni dal tick 0.
- Nessuna `LookSettings` di default (panic al primo movimento): un mondo senza input dovrebbe
  comunque inserirle; il default è visibile nello snapshot e `install_*` lo sostituisce sempre.
- Errori del registratore come panic del sistema: fermerebbero la partita per un problema che
  riguarda solo il file; restano nel registratore e arrivano a `finish_recording`.
- Registratore che confronta le `LookSettings` con `rotates_like` (prima versione): accettava
  un valore equivalente ma diverso, `finish_recording` riusciva e il replay dava hash diversi
  da quel tick; scartato in revisione. Nemmeno `==` basta: considera uguali 0 e -0, che il JSON
  dello stato scrive diversi.
- `finish_recording` che restituisce solo il problema (prima versione): i tick validi prima
  del problema andavano persi; scartato in revisione.
- Controllo della registrazione intera alla fine (`validate`): l'errore arriverebbe senza una
  parte valida da salvare; il controllo del frame da solo a ogni tick costa poco e lascia
  valida la parte già registrata.
- Scartare i frame non validi di un bot o fermarne la registrazione: il bot non si potrebbe
  registrare; i valori corretti sono quelli che la simulazione userebbe comunque (`MoveIntent`
  limita già gli assi, `input_look` ignora un delta non finito).
- Correggere anche i frame dal vivo e dei replay: sono già validi (l'accumulatore li costruisce
  così, le registrazioni si controllano in lettura) e servirebbe l'azione del mouse di ogni
  sorgente; solo un bot non ha un controllo a monte.

## Conseguenze

- Collegamento in `ferro_app` (onda successiva): `add_startup("input", ferro_input::register)`
  e, per ogni `(nome, fase, sistema)` di `ferro_input::SYSTEMS` nell'ordine, `add_system` con la
  `Phase` di quel nome, prima dei sistemi del gioco nella stessa fase.
- Loop con finestra: fra due tick spinge gli eventi grezzi del tick successivo in
  `ActiveSource::live_mut()`, chiama `set_shown(SimTime.tick, alpha)` dopo aver presentato un
  frame e disegna con `shown_view`. `ferro record` usa `install_live`, `start_recording` prima
  del tick 0 e `finish_recording` alla fine (con `InputSetupError::Recording` salva `recorded`
  e segnala il problema); `ferro replay` costruisce l'app con il tick rate dell'header, chiama
  `install_replay` e poi `check` (ADR-0051) con i binding del gioco.
- Gli scenari (ADR-0072) installano uno `ScriptedInput` come replay; un `look_at` scrive
  `ViewAngles` fra due tick e la mira del tick dopo parte da lì.
- Test (in `crates/ferro_input/tests/ecs.rs`, mondo guidato a mano con il protocollo di
  ADR-0013): visuale tick per tick da uno script, sessione dal vivo con eventi sub-tick
  registrata e riprodotta in un mondo nuovo con frame, mira e hash identici a ogni tick, visuale
  ferma dopo la fine del replay, snapshot a metà ricaricato che continua identico, sessione con
  `LookSettings` equivalenti ma diverse a metà registrata fino a quel tick e riprodotta con gli
  stessi hash, bot con valori non validi la cui sessione si ricarica da uno snapshot, si
  registra e si riproduce identica. Un test fissa l'impronta degli hash della sessione e delle
  mire dei suoi colpi (`forward` usa seno e coseno, con libm), che non sono stato simulato: è la
  stessa su Windows e su Linux, e un valore diverso segnala un cambio di formato dello stato o
  del calcolo della mira, o un comportamento che dipende dalla piattaforma.
