# ADR-0063: Audio nell'ECS — motore come risorsa, richieste, ascoltatore, emettitori ed eventi nel log

- Stato: Accettata
- Data: 2026-11-28
- Milestone: M8

## Contesto

ADR-0060, ADR-0061 e ADR-0062 definiscono `ferro_audio` senza ECS: il gameplay chiamerebbe
`AudioEngine::play` e l'integratore scriverebbe `take_events()` in `out/events.jsonl`. Il design
vuole invece che l'agente verifichi dal log eventi che "lo sparo è partito al tick 120" (§8), con
tick ed entità come ogni altro evento ECS (§9), e ADR-0007 vuole che ciò che non è simulazione
non scriva mai lo stato simulato. Restano da decidere dove vive il motore, come il gameplay
chiede e ferma un suono, da dove viene l'ascoltatore, come un suono segue un'entità, in che fasi
(ADR-0013) girano i sistemi e come i suoni entrano nel log condiviso (ADR-0014), senza che
`ferro_audio` (strato 3) conosca `ferro_app` (strato 5, ADR-0005).

## Decisione

- **Dipendenze.** `ferro_audio` dipende da `ferro_ecs`. Il modulo `ferro_audio::ecs` contiene
  componenti, eventi, sistemi `fn(&mut World)` e `register`; `ferro_app` li collega con poche
  righe (in un'onda successiva).
- **Motore.** `AudioEngine` (backend in un `Box`, il tipo di default) è una risorsa **non
  registrata**: non entra in snapshot né hash. L'app headless inserisce
  `AudioEngine::null(AudioSettings::for_world(world))`, quella con finestra
  `AudioEngine::new(device_or_null(), AudioSettings::for_world(world))`, poi carica i suoni
  (`load`). `for_world` prende il tick rate da `SimTime` e il seed da `WorldRng`: il seed audio
  di ADR-0061 è il seed del mondo, perché l'hash delle variazioni lo mescola già con tick,
  emettitore e suono. Senza la risorsa i sistemi non fanno nulla: le richieste restano nel log,
  nessun suono parte.
- **Componenti** registrati (stato simulato: li scrivono gioco e scene, l'audio li legge):
  - `AudioListener {}`: la `Transform` della prima entità (in ordine di entità) che lo ha è
    l'ascoltatore; senza nessuna, resta l'ultimo impostato. La `Transform` vale come
    trasformazione nel mondo; una non finita è segnalata una volta e ignorata.
  - `AudioEmitter { sound, volume = 1, pitch = 1 }`: l'entità continua a suonare `sound` dalla
    sua `Transform` finché ha il componente. I sistemi avviano il suono, lo spostano con
    l'entità a ogni tick, lo riavviano quando finisce (un suono non in loop si ripete, con una
    nuova variazione), lo riavviano se il valore del componente cambia e lo fermano quando il
    componente sparisce o l'entità muore (il despawn si applica in `Commands`, quindi lo stop
    arriva al tick successivo e la sua riga ha `entity_id` senza nome). Un valore che il motore
    rifiuta (suono sconosciuto, volume o pitch fuori intervallo) è segnalato una volta e
    riprovato a ogni tick: un suono caricato dopo (hot reload) parte appena esiste, e un play
    rifiutato non cambia nulla nel motore. Quali voci appartengono a quali emettitori lo ricorda
    una risorsa interna non registrata (`AudioState`), controllata con l'emettitore e il suono
    della voce: se il motore cambia o il mondo si ricarica da snapshot gli emettitori ripartono.
- **Richieste** (eventi `#[derive(Event)]` registrati, quindi nel log):
  - `PlaySound { sound, emitter?, position?, volume = 1, pitch = 1 }`, con `emitter` come
    `#[event(entity)]`: l'emettitore della variazione è `EmitterId::from(entity)` (ADR-0061);
    senza `position` vale la `Transform` dell'emettitore, se c'è, altrimenti il suono si sente
    all'ascoltatore. Un suono richiesto non segue l'entità: resta dove è partito, come dice il
    log.
  - `StopSound { emitter?, sound? }`: ferma le voci avviate da richieste che corrispondono a
    entrambi i filtri (un campo assente vale per tutti: `StopSound::all()` ferma tutto). Le voci
    degli `AudioEmitter` non si fermano così: si toglie il componente.
  - Le richieste del tick si eseguono **nell'ordine di invio**, play e stop mescolati (numero di
    sequenza del mondo): uno stop inviato dopo un play dello stesso tick lo ferma, uno inviato
    prima no. Una richiesta rifiutata dal motore è un avviso nel log `tracing`, senza
    `SoundPlayed`.
- **Sistemi** (`ferro_audio::SYSTEMS`, in quest'ordine, ognuno con il nome della sua fase di
  `ferro_app`):
  1. `audio_begin_tick` (`Input`): `AudioEngine::update(SimTime.tick)`;
  2. `audio_listener` (`PostUpdate`): l'ascoltatore dalla `Transform`, dopo gameplay e fisica,
     così i suoni del tick si sentono da dove l'ascoltatore è ora;
  3. `audio_requests` (`PostUpdate`): le richieste in ordine di invio;
  4. `audio_emitters` (`PostUpdate`): gli `AudioEmitter` in ordine di entità (prima gli stop,
     poi avvii e spostamenti);
  5. `audio_log` (`PostUpdate`): `take_events()` reinviati come eventi ECS.

  L'integratore li aggiunge tutti, in ordine, **dopo** i sistemi del gioco: `audio_begin_tick`
  gira così alla fine di `Input`, prima delle fasi in cui si chiedono i suoni, e gli altri vedono
  tutte le richieste del tick (una richiesta inviata da un sistema di `PostUpdate` aggiunto dopo
  andrebbe persa; un sistema di `Input` che chiamasse il motore direttamente userebbe ancora il
  tick precedente). `register(world)` registra componenti ed eventi e crea la risorsa interna;
  ha la firma delle funzioni di avvio (`builder.add_startup("audio", ferro_audio::register)`).
- **Log condiviso.** I record di ADR-0061 sono essi stessi gli eventi ECS (`impl Event` scritto a
  mano, perché l'emettitore è un `EmitterId` e non un `Entity`): `kind` = `SoundPlayed`,
  `SoundStopped`, `BusVolumeChanged`; `entity`/`entity_id` = l'entità dell'emettitore
  (`EmitterId::entity`) per play e stop, che ora porta anche `emitter`; `data` = il record.
  `audio_log` li invia nel tick in cui il motore li registra e `ferro_app` li scrive in
  `events.jsonl` come ogni evento registrato, `seq` compreso. Un cambio di volume fatto fra due
  tick (un menu) entra nel log del tick successivo con `data.tick` uguale al tick precedente.
- **Stato simulato.** L'audio legge `SimTime`, `Transform`, i propri componenti e le richieste;
  scrive solo `AudioEngine`, la propria risorsa interna (entrambe non registrate) e gli eventi
  sonori. Ogni evento consuma però un numero di sequenza, che è nello snapshot
  (`next_event_seq`, ADR-0011): con gli stessi contenuti, seed e input gli hash coincidono con
  il dispositivo e con il backend nullo (stessi eventi), e cambiano se cambia ciò che si sente
  (contenuti diversi, motore assente, volumi cambiati da un menu durante la partita).
  Componenti e risorse registrati non dipendono mai dall'audio.

## Alternative considerate

- Il gameplay chiama `AudioEngine::play` dalla risorsa: un sistema di gioco dipenderebbe dalla
  presenza del motore e le richieste non sarebbero nel log; con gli eventi il gioco è lo stesso
  con o senza audio.
- Tipi di evento ECS che avvolgono i record (`#[event(entity)] emitter: Option<Entity>` più il
  record): un tipo in più per evento e `data` diverso dal log autonomo, per un'entità che
  `EmitterId` già codifica.
- Righe del log scritte da `ferro_app` con `take_events()` (prima versione di ADR-0061): ogni app
  dovrebbe ripeterlo e l'ordine rispetto agli altri eventi lo deciderebbe chi scrive il file;
  come eventi ECS lo decide il mondo.
- Voci richieste che seguono l'emettitore: spari e passi durano pochi tick e il log dice da dove
  sono partiti; chi deve seguire un'entità usa `AudioEmitter`.
- `AudioEmitter` che suona una volta sola: servirebbe ricordare "già suonato", memoria che si
  perde cambiando motore o ricaricando uno snapshot, e un suono singolo si chiede già con
  `PlaySound`.
- Prima gli stop e poi i play del tick: più semplice, ma uno stop inviato dopo un play nello
  stesso tick (un bot che muore mentre ricarica) non lo fermerebbe.
- Un solo evento di richiesta con un campo azione: `#[event(entity)]` vale solo per i campi di
  una struct e il log avrebbe un solo `kind` per due cose diverse.
- Sistemi in `Extract`: non gira in headless e non può inviare eventi (ADR-0013).
- Eventi sonori senza numero di sequenza del mondo: servirebbe un secondo contatore in
  `ferro_ecs`, e `seq` non sarebbe più l'ordine di tutto il file (ADR-0014).

## Conseguenze

- `ferro_app` collega l'audio con una funzione di avvio (`register`, poi la risorsa
  `AudioEngine` e `load`) e un ciclo su `SYSTEMS` dopo i sistemi del gioco, traducendo il nome
  della fase con `Phase::name`; `ferro_cli` inoltra `audio-device` (ADR-0062).
- Gli scenari (ADR-0072) verificano `Event(kind: "SoundPlayed", entity: "bot_1")` per tick ed
  entità; le righe `PlaySound` mostrano cosa ha chiesto il gioco, le `SoundPlayed` cosa ha
  deciso il motore (variazione, distanza, pan).
- Un replay in headless (M6) ha gli stessi hash della partita registrata solo se carica gli
  stessi suoni e rifà gli stessi cambi di volume: le impostazioni di volume vanno applicate
  prima del tick 0, oppure i loro cambi a partita in corso vanno registrati come input.
- Per mescolare play e stop nell'ordine di invio `audio_requests` legge i numeri di sequenza da
  `World::event_records`, che converte in JSON gli eventi del tick: lo fa solo nei tick con
  entrambi i tipi di richiesta. Un accesso di `ferro_ecs` ai numeri di sequenza di un tipo
  toglierebbe la conversione.
- I test di `ferro_audio` guidano un `World` a mano con il protocollo di ADR-0013 e il backend
  nullo: due esecuzioni danno righe identiche, uguali al log del motore usato da solo; un
  ascoltatore che si muove cambia pan e attenuazione; componenti, risorse e allocatore sono
  identici con e senza i sistemi audio.
