# ADR-0061: Audio deterministico — variazioni con xxh3 e log degli eventi per tick

- Stato: Accettata
- Data: 2026-11-28
- Milestone: M8

## Contesto

Il design vuole variazioni casuali **seminate** (§8), un backend nullo che registra ogni suono
per verificare in headless che "lo sparo è partito al tick 120" (§8) e un log degli eventi in
`out/events.jsonl` (§9); tutto deve essere uguale a parità di seed e input (§4). Un RNG condiviso
farebbe dipendere il pitch di uno sparo dal numero e dall'ordine degli altri suoni: aggiungere un
passo cambierebbe tutti gli spari successivi. La fine reale di un suono la decide il thread
audio, che non è deterministico e non esiste nel backend nullo.

## Decisione

- **Estrazioni**: ogni valore casuale è `xxh3_64` (crate `xxhash-rust`) con seed = seed audio
  (`AudioSettings::seed`, che l'integratore deriva dal seed del mondo) su 30 byte little-endian:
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
  (solo gli stop espliciti), `bus_volume_changed`. `take_events()` li consegna per
  `out/events.jsonl`. Il backend nullo registra a sua volta ogni evento ricevuto e lo stato
  delle voci attive (stessi valori), per verificare il contratto tra motore e backend.
- I ricalcoli 3D delle voci attive non sono eventi (sarebbero uno per voce per tick). Gli errori
  del dispositivo (limite di suoni, stream) vanno nel log `tracing` e in un contatore, mai nel
  gameplay né nel log eventi.

## Alternative considerate

- Sotto-stream `rand_pcg` dell'audio: il risultato dipende dall'ordine e dal numero delle
  chiamate.
- Fine delle voci letta da kira: non deterministica e diversa tra backend.
- Evento `sound_finished`: raddoppia il log; `end_tick` in `sound_played` basta.

## Conseguenze

- L'integratore (`ferro_app`) chiama `update(tick)` prima dei sistemi del tick e scrive
  `take_events()` in `out/events.jsonl`; gli scenari verificano `sound_played` per tick.
- Due esecuzioni con lo stesso seed e gli stessi play producono log identici byte per byte.
