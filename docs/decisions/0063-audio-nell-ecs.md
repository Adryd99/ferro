# ADR-0063: Audio nell'ECS — risorsa, richieste, ascoltatore, emettitori e righe del log

- Stato: Accettata
- Data: 2026-11-28
- Milestone: M8
- Precisata da: [ADR-0140](0140-sottosistemi-nelle-app-dei-giochi.md) (collegamento in `ferro_app`: `register` prima del caricamento della scena, motore dalla cartella dei contenuti, `event_lines`)

## Contesto

ADR-0060, ADR-0061 e ADR-0062 definiscono `ferro_audio` senza ECS: il gameplay chiamerebbe
`AudioEngine::play` e l'integratore scriverebbe `take_events()` in `out/events.jsonl`. Il design
vuole invece che l'agente verifichi dal log eventi che "lo sparo è partito al tick 120" (§8), con
tick ed entità come ogni altro evento ECS (§9), e ADR-0007 vuole che ciò che non è simulazione
non scriva mai lo stato simulato. Restano da decidere dove vive il motore, come il gameplay
chiede e ferma un suono, da dove viene l'ascoltatore, come un suono segue un'entità, in che fasi
(ADR-0013) girano i sistemi e come i suoni entrano nel log condiviso (ADR-0014, che lascia
all'integrazione il `seq` delle altre fonti di eventi). Il tutto senza toccare lo stato
simulato: ADR-0011 mette nell'hash il contatore degli eventi (`next_event_seq`) perché "stesso
hash vuol dire stesso futuro", e il ripristino da snapshot di M2 (`ferro sim --from`) deve
continuare con gli stessi hash; e senza che `ferro_audio` (strato 3) conosca `ferro_app`
(strato 5, ADR-0005).

## Decisione

- **Dipendenze.** `ferro_audio` dipende da `ferro_ecs`. Il modulo `ferro_audio::ecs` contiene
  componenti, eventi di richiesta, sistemi `fn(&mut World)`, `register` ed `event_records`;
  `ferro_app` li collega con poche righe (in un'onda successiva).
- **Motore.** `AudioEngine` (backend in un `Box`, il tipo di default) è una risorsa **non
  registrata**: non entra in snapshot né hash. L'app lo crea e lo carica **prima** di
  `build()`: `AudioEngine::null(..)` in headless, `AudioEngine::new(device_or_null(), ..)` con
  finestra, poi `load` con la `SoundLibrary` del gioco. Un problema dei contenuti è un
  `AudioError` con le sue diagnostiche (file, riga, campo), che l'app riporta come ogni errore
  di contenuto (codice 1); non passa da una funzione di avvio, che restituisce `EcsError`. Seed
  e tick rate non si scelgono lì: `audio_begin_tick` dà al motore a ogni tick quelli del mondo
  (`AudioSettings::for_world`: tick rate da `SimTime`, seed da `WorldRng`). Il seed audio di
  ADR-0061 è quindi sempre il seed del mondo, anche con `--seed`, con il seed della scena o
  dopo un ripristino da snapshot; l'hash delle variazioni lo mescola già con tick, emettitore e
  suono. Senza la risorsa i sistemi non fanno nulla: le richieste restano nel log, nessun suono
  parte.
- **Componenti** registrati (stato simulato: li scrivono gioco e scene, l'audio li legge):
  - `AudioListener {}`: l'ascoltatore è la `Transform` della prima entità, in ordine di entità,
    che ha sia `AudioListener` sia `Transform`; un'entità con `AudioListener` e senza
    `Transform` è saltata e segnalata una volta (finché ce n'è una); senza nessuna, resta
    l'ultimo impostato. La `Transform` vale come trasformazione nel mondo; una non finita è
    segnalata una volta e ignorata.
  - `AudioEmitter { sound, volume = 1, pitch = 1 }`: l'entità continua a suonare `sound` dalla
    sua `Transform` finché ha il componente. I sistemi avviano il suono, lo spostano con
    l'entità a ogni tick, lo riavviano quando finisce (un suono non in loop si ripete, con una
    nuova variazione), lo riavviano se il valore del componente cambia e lo fermano quando il
    componente sparisce o l'entità muore (il despawn si applica in `Commands`, quindi lo stop
    arriva al tick successivo e la sua riga ha `entity_id` senza nome). Un valore che il motore
    rifiuta (suono sconosciuto, volume o pitch fuori intervallo) è segnalato una volta e
    riprovato a ogni tick: un suono caricato dopo (hot reload) parte appena esiste, e un play
    rifiutato non cambia nulla nel motore. Quali voci appartengono a quali emettitori lo ricorda
    una risorsa interna non registrata (`AudioState`), insieme al numero d'istanza del motore
    (`AudioEngine::instance`, mai nel log): con un motore nuovo `AudioState` dimentica le voci
    del vecchio e gli emettitori ripartono, e una voce del nuovo motore con lo stesso handle non
    è mai presa per quella di un emettitore.
- **Richieste** (eventi `#[derive(Event)]` registrati, quindi nel log):
  - `PlaySound { sound, emitter?, position?, volume = 1, pitch = 1 }`, con `emitter` come
    `#[event(entity)]`: l'emettitore della variazione è `EmitterId::from(entity)` (ADR-0061);
    senza `position` vale la `Transform` dell'emettitore, se c'è, altrimenti il suono si sente
    all'ascoltatore. Un suono richiesto non segue l'entità: resta dove è partito, come dice il
    log.
  - `StopSound { emitter?, sound? }`: ferma le voci avviate da richieste `PlaySound` (che
    `AudioState` ricorda finché suonano) che corrispondono a entrambi i filtri; un campo
    assente vale per tutti: `StopSound::all()` le ferma tutte. Le voci degli `AudioEmitter` e
    quelle suonate direttamente sul motore (la musica di un menu) non si fermano così.
  - Le richieste del tick si eseguono **nell'ordine di invio**, play e stop mescolati (numero di
    sequenza del mondo): uno stop inviato dopo un play dello stesso tick lo ferma, uno inviato
    prima no. Una richiesta rifiutata dal motore è un avviso nel log `tracing`, una volta per
    suono e causa finché il suono non suona di nuovo, e non ha una riga sonora.
  - Una richiesta inviata dopo `audio_requests` nel suo tick (da un sistema di gioco aggiunto
    dopo quelli audio) non si esegue mai: resta nel log come richiesta, ed `event_records` la
    segnala una volta con un avviso che dice di aggiungere i sistemi audio dopo quelli del
    gioco.
- **Sistemi** (`ferro_audio::SYSTEMS`, in quest'ordine, ognuno con il nome della sua fase di
  `ferro_app`):
  1. `audio_begin_tick` (`Input`): seed e tick rate del mondo, poi
     `AudioEngine::update(SimTime.tick)`;
  2. `audio_listener` (`PostUpdate`): l'ascoltatore dalla `Transform`, dopo gameplay e fisica,
     così i suoni del tick si sentono da dove l'ascoltatore è ora;
  3. `audio_requests` (`PostUpdate`): le richieste in ordine di invio;
  4. `audio_emitters` (`PostUpdate`): gli `AudioEmitter` in ordine di entità (prima gli stop,
     poi avvii e spostamenti);
  5. `audio_log` (`PostUpdate`): i record del tick (`take_events()`) nella `SoundLog`.

  L'integratore li aggiunge tutti, in ordine, **dopo** i sistemi del gioco: `audio_begin_tick`
  gira così alla fine di `Input`, prima delle fasi in cui si chiedono i suoni, e gli altri vedono
  tutte le richieste del tick (un sistema di `Input` che chiamasse il motore direttamente
  userebbe ancora il tick precedente). `register(world)` registra componenti ed eventi di
  richiesta e aggiunge le risorse non registrate `AudioState` e `SoundLog`; ha la firma delle
  funzioni di avvio (`builder.add_startup("audio", ferro_audio::register)`).
- **Righe sonore del log condiviso.** I record di ADR-0061 (`SoundPlayed`, `SoundStopped`,
  `BusVolumeChanged`) **non** sono eventi del mondo. Ciascuno prenderebbe un numero di
  sequenza, e `next_event_seq` è nell'hash (ADR-0011) mentre ciò che decide i record (voci del
  motore, `AudioState`, volumi dei bus, suoni caricati) non lo è: due mondi con lo stesso hash
  divergerebbero (un mondo ricaricato da snapshot, con un motore nuovo, riavvia i suoi
  emettitori e registra un `SoundPlayed` in più), e un volume cambiato da un menu, un motore
  assente o un suono che non si carica (Git LFS mancante in CI) cambierebbero l'hash. Invece:
  - `audio_log` mette i record del tick nella `SoundLog`, risorsa non registrata, come
    `SoundLine { seq, entity_name, event }`: `entity_name` è il nome dell'entità
    dell'emettitore quando il record entra nel log (come il nome di un evento al suo invio) e
    `seq` è `World::event_seq()` in quel momento, cioè **il numero di eventi del mondo inviati
    prima della riga**.
  - `ferro_audio::event_records(world)` restituisce gli `EventRecord` di
    `World::event_records` con le righe sonore inserite per `seq`: una riga sonora viene prima
    degli eventi del mondo con il suo numero o uno più alto. L'app lo scrive in `events.jsonl`
    dopo ogni tick al posto di `World::event_records`, con la forma di riga di ADR-0014: `kind`
    = `SoundEvent::name` (`SoundPlayed`, `SoundStopped`, `BusVolumeChanged`); `entity` ed
    `entity_id` = nome ed handle dell'entità dell'emettitore (`EmitterId::entity`) per play e
    stop, nessuna entità per un cambio di volume; `data` = il record senza `kind`, scritto come
    i dati degli eventi del mondo (ADR-0011).
  - `seq` è così, per ogni riga, il numero di eventi del mondo inviati prima di essa: unico e
    crescente per gli eventi del mondo (ADR-0014), condiviso dalle righe sonore di un tick, mai
    decrescente nel file. Le righe sonore di un tick vengono dopo gli eventi inviati fino a
    `PostUpdate` e prima di quelli di `Commands` (spawn e despawn dei comandi).
  - Un cambio di volume fatto fra due tick (un menu) entra nel log del tick successivo con
    `data.tick` uguale al tick precedente.
  - Il gameplay non può leggere i record: non sono in nessuna coda del mondo.
- **Stato simulato.** L'audio legge `SimTime`, `WorldRng`, `Transform`, i propri componenti e
  le richieste; scrive solo `AudioEngine`, `AudioState` e `SoundLog`, tutte non registrate, e
  non invia eventi. Snapshot e hash, `next_event_seq` compreso, sono quindi identici con e
  senza audio, con il dispositivo o con il backend nullo, con contenuti, volumi o motori
  diversi: "stesso hash, stesso futuro" (ADR-0011) vale per lo stato simulato e per gli eventi
  del mondo, e solo le righe sonore, che non sono nell'hash, dipendono da ciò che si sente.

## Alternative considerate

- Il gameplay chiama `AudioEngine::play` dalla risorsa: un sistema di gioco dipenderebbe dalla
  presenza del motore e le richieste non sarebbero nel log; con gli eventi il gioco è lo stesso
  con o senza audio.
- Record sonori come eventi ECS registrati (prima versione di questo ADR): righe e `seq` dal
  mondo senza codice nell'app, ma ogni record consumava un numero di sequenza dell'hash mentre
  lo stato che li decide non vi entra; due mondi con lo stesso hash potevano divergere, e menu,
  motori e contenuti cambiavano l'hash. In più il gameplay avrebbe potuto leggerli.
- Stato audio registrato (voci, emettitori, volumi, prossimo handle): un mondo ricaricato
  continuerebbe identico anche nelle righe sonore, ma l'audio scriverebbe lo stato simulato,
  l'hash dipenderebbe da contenuti e menu, e un motore nuovo dovrebbe ricostruire voci già a
  metà.
- Eventi "solo log" in `ferro_ecs` (registrati per il log, senza numero di sequenza
  nell'hash): è la forma generale di `SoundLog` più `event_records`, con la stessa regola per
  `seq`; quando esisteranno, `audio_log` li invierà e l'app tornerà a scrivere
  `World::event_records`.
- Un secondo contatore per le righe sonore, così che ogni `seq` del file sia unico: andrebbe in
  `ferro_ecs` o nell'app, e per un'esecuzione ripresa da snapshot andrebbe salvato anch'esso.
- Un file a parte (`out/sounds.jsonl`): il design vuole i suoni nel log eventi (§9).
- Righe scritte dall'app con `take_events()` (prima versione di ADR-0061): ogni app
  ripeterebbe conversione, nomi e ordine; `event_records` li dà già pronti.
- Motore creato e caricato in una funzione di avvio: `load` restituisce un `AudioError`, che in
  un `EcsError` perderebbe file, riga e campo; seed e tick rate letti una volta all'avvio non
  seguirebbero un ripristino da snapshot.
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
- Avviso per le richieste in ritardo dentro `audio_log`: vedrebbe solo quelle inviate fra
  `audio_requests` e `audio_log`, non quelle di un sistema aggiunto dopo tutti i sistemi audio,
  che `event_records`, chiamato dopo il tick, vede.

## Conseguenze

- `ferro_app` collega l'audio così: motore creato e caricato prima di `build()` e inserito
  come risorsa; `builder.add_startup("audio", ferro_audio::register)`; un ciclo su `SYSTEMS`
  dopo i sistemi del gioco, traducendo il nome della fase con `Phase::name`; dopo ogni tick
  `ferro_audio::event_records(world)` al posto di `World::event_records` per `events.jsonl` e
  il conteggio `events`. `ferro_cli` inoltra `audio-device` (ADR-0062). Con gli eventi "solo
  log" in `ferro_ecs` l'ultimo passo sparirebbe.
- Gli scenari (ADR-0072) verificano `Event(kind: "SoundPlayed", entity: "bot_1")` per tick ed
  entità; le righe `PlaySound` mostrano cosa ha chiesto il gioco, le `SoundPlayed` cosa ha
  deciso il motore (variazione, distanza, pan).
- Replay (M6) e ripresa da snapshot (M2) hanno gli stessi hash dell'esecuzione originale
  qualunque audio ci sia. Le righe sonore coincidono solo con gli stessi suoni caricati e gli
  stessi cambi di volume (un motore nuovo riavvia gli emettitori): chi confronta due
  `events.jsonl` confronta anche ciò che si sente.
- Per mescolare play e stop nell'ordine di invio `audio_requests` legge i numeri di sequenza da
  `World::event_records`, che converte in JSON gli eventi del tick: lo fa solo nei tick con
  entrambi i tipi di richiesta. Un accesso di `ferro_ecs` ai numeri di sequenza di un tipo
  toglierebbe la conversione.
- I test di `ferro_audio` guidano un `World` a mano con il protocollo di ADR-0013 e il backend
  nullo: due esecuzioni danno righe identiche, uguali al log del motore usato da solo; un
  ascoltatore che si muove cambia pan e attenuazione; snapshot e hash sono identici con e senza
  i sistemi audio, e mondi con lo stesso hash restano uguali quando a uno si cambiano motore,
  volume di un bus o suoni caricati.
