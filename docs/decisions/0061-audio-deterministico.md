# ADR-0061: Audio deterministico — variazioni con xxh3 e log degli eventi per tick

- Stato: Accettata
- Data: 2026-11-28
- Milestone: M8
- Precisata da: [ADR-0063](0063-audio-nell-ecs.md) (motore nell'ECS, record come righe del log
  condiviso senza numero di sequenza proprio, seed audio = seed del mondo)

## Contesto

Il design vuole variazioni casuali **seminate** (§8), un backend nullo che registra ogni suono
per verificare in headless che "lo sparo è partito al tick 120" (§8) e un log degli eventi in
`out/events.jsonl` (§9); tutto deve essere uguale a parità di seed e input (§4). Un RNG condiviso
farebbe dipendere il pitch di uno sparo dal numero e dall'ordine degli altri suoni: aggiungere un
passo cambierebbe tutti gli spari successivi. La fine reale di un suono la decide il thread
audio, che non è deterministico e non esiste nel backend nullo.

## Decisione

- **Estrazioni**: ogni valore casuale è `xxh3_64` (crate `xxhash-rust`) con seed = seed audio
  (`AudioSettings::seed`, uguale al seed del mondo: `AudioSettings::for_world`, ADR-0063) su
  30 byte little-endian:
  tick `u64`, emettitore presente `u8` (0/1), id emettitore `u64` (0 se assente),
  `xxh3_64` dell'id del suono `u64`, indice di play `u32`, stream `u8` (0 file, 1 volume,
  2 pitch). Un valore uniforme in `[0, 1)` sono i 24 bit alti dell'hash diviso `2^24`; il file è
  `hash mod numero_di_file`; volume e pitch sono `min + (max − min)·u`.
- L'**indice di play** conta i play dello stesso suono dallo stesso emettitore nello stesso tick
  (0, 1, ...). L'id del suono si aggiunge a (seed, tick, emettitore, indice): due suoni diversi
  dello stesso emettitore nello stesso tick variano in modo indipendente.
- Lo schema di hash è un contratto: i test fissano valori attesi; cambiarlo cambia tutti i log
  registrati e richiede un nuovo ADR.
- **Tempo**: `AudioEngine::update(tick)` si chiama all'inizio di ogni tick, prima dei sistemi; i
  play successivi portano quel tick. La durata di una voce si calcola in tick dal file decodificato
  (`ceil(durata / pitch · Hz)`, almeno 1); `update` rilascia le voci finite. `stop`, `is_playing`
  e il numero di voci attive non dipendono quindi dal dispositivo.
- **Log**: lo registra il motore, non il backend, ed è identico con il dispositivo o con il
  backend nullo. Eventi JSON con `kind`: `sound_played` (tick, handle, sound, file, emitter,
  position, distance, bus, volume, pitch, pan, attenuation, looping, end_tick), `sound_stopped`
  (solo gli stop espliciti: tick, handle, sound, emitter della voce se c'è),
  `bus_volume_changed`. `take_events()` li consegna per `out/events.jsonl`. Il backend nullo
  (`NullBackend::new`) registra a sua volta ogni evento ricevuto e lo stato delle voci attive
  (stessi valori), per verificare il contratto tra motore e backend; dietro `AudioEngine::null`
  e `device_or_null` c'è `NullBackend::without_log`, che tiene solo le voci attive e non
  accumula una seconda copia del log in un'esecuzione lunga.
- I ricalcoli 3D delle voci attive non sono eventi (sarebbero uno per voce per tick). Gli errori
  del dispositivo vanno nel log `tracing` e nel contatore `backend_errors`, mai nel gameplay né
  nel log eventi: sia le richieste rifiutate (limite di suoni di un bus) sia gli errori che
  l'uscita segnala da sola (stream interrotto, dispositivo scollegato), che
  `AudioBackend::take_errors` consegna e `update` svuota a ogni tick.
- **Emettitori ed entità**: un'entità ECS `(index, generation)` è l'emettitore
  `generation << 32 | index` (`EmitterId::from_entity` o `From<Entity>`, `index()`,
  `generation()`, `entity()`): le entità di generazione 0 hanno per id il loro indice e
  l'entità si ritrova senza tabelle.
- **Log condiviso**: nell'ECS i record `SoundPlayed`, `SoundStopped` e `BusVolumeChanged` sono
  righe del log condiviso ma non eventi del mondo (ADR-0063): il sistema `audio_log` li mette
  nella `SoundLog` nel tick in cui il motore li registra, e `ferro_audio::event_records` li
  unisce agli eventi del tick, che `ferro_app` scrive nel suo `out/events.jsonl` (ADR-0014,
  righe `{tick, seq, kind, entity?, entity_id?, by?, by_id?, data}`). `kind` =
  `SoundEvent::name()`; `entity` (nome) ed `entity_id` (handle) sono l'entità dell'emettitore
  (decodificata da `EmitterId`) per play e stop; un cambio di volume non ha entità; `data` = il
  record senza `kind`, con `tick` anche lì; `seq` = il numero di eventi del mondo inviati prima
  della riga, così i suoni non cambiano mai l'hash dello stato. Il formato autonomo con `kind`
  in snake_case resta per test e strumenti senza ECS.

## Alternative considerate

- Sotto-stream `rand_pcg` dell'audio: il risultato dipende dall'ordine e dal numero delle
  chiamate.
- Fine delle voci letta da kira: non deterministica e diversa tra backend.
- Evento `sound_finished`: raddoppia il log; `end_tick` in `sound_played` basta.
- Tabella emettitore → entità in `ferro_app`: stato in più da tenere allineato; un id che
  codifica l'entità basta.
- Righe del log ECS scritte dall'integratore con `take_events()` (prima versione di questo ADR,
  quando l'audio non dipendeva da `ferro_ecs`): ogni app avrebbe ripetuto l'involucro e deciso
  da sé `seq`; con `ferro_audio::event_records` (ADR-0063) involucro, nomi e ordine li dà
  l'audio, e `seq` segue gli eventi del mondo senza consumarne.
- Record come eventi ECS registrati (una versione intermedia di ADR-0063): ogni record
  consumava un numero di sequenza, che è nell'hash, e l'hash dipendeva da ciò che si sente.

## Conseguenze

- Nell'ECS i sistemi di ADR-0063 chiamano `update(tick)` all'inizio del tick e mettono i record
  del motore nelle righe del log; gli scenari verificano `SoundPlayed` per tick ed entità.
- Due esecuzioni con lo stesso seed e gli stessi play producono log identici byte per byte.
