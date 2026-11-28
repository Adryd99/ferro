# ADR-0140: Fisica, input e audio nelle app dei giochi — ordine dei sistemi, ponte input-fisica, `ferro sim --input`

- Stato: Accettata
- Data: 2026-11-28
- Milestone: M5, M6, M8 (collegamento in `ferro_app`)
- Precisata da: [ADR-0121](0121-controller-fps-da-file-di-scena.md) (il gameplay prima dei sottosistemi: `gameplay_record_poses` primo in `Input`, `gameplay_eye_pitch` primo in `PreUpdate`, `gameplay_fire_hitscan` primo in `Gameplay`)

## Contesto

ADR-0042, ADR-0052 e ADR-0063 hanno dato a `ferro_physics`, `ferro_input` e `ferro_audio`
componenti, risorse e sistemi ECS e hanno lasciato a `ferro_app` il collegamento (strati,
ADR-0005): nessuna app li usa, una scena non può contenere un `Collider` o un `AudioEmitter` per
nome e nessuno esegue i loro sistemi. Il design vuole la fase `Input` che legge l'input del tick
"reale, registrato o da bot" (§4), l'opzione comune `--input <recording>` (§9) e il replay in
headless di una sessione registrata (§8, DoD di M6). Restano da decidere: quali app ricevono i
sottosistemi e quando si registrano i loro tipi; l'ordine dei loro sistemi rispetto a quelli del
gioco, che il controller FPS e lo sparo (onda successiva) devono poter inserire fra l'input e la
fisica; come si sceglie la sorgente dell'input e il backend audio; quali binding usa un gioco che
non ne ha; chi ricostruisce il mondo fisico, chi svuota `DebugLines` e chi scrive le righe sonore
del log; come `ferro sim` riceve una registrazione.

## Decisione

**Quali app.** Tutte quelle costruite da un `Game` (`Game::builder`, `Game::scene_app`,
`Game::scene_app_with`). Le scene `builtin:` restano le demo di M1 senza sottosistemi: l'hash
finale di `builtin:arena` (seed 42, 10.000 tick, `13477c35397795eb`) non cambia.

**Modulo `ferro_app::engine`.** `Game::builder` diventa: `App::builder()`, contenuti dell'engine
(`add_scene_content`, ADR-0097), `engine::add_subsystems`, `setup` del gioco,
`engine::add_audio_systems`.

- `add_subsystems` registra i tipi con `AppBuilder::register_with` (subito, non con
  `add_startup`): `Game::scene_app` carica la scena con il registro del builder **prima** di
  `build` (ADR-0097), quindi `Collider`, `InputControlled` o `AudioEmitter` devono essere noti
  già lì. Le tre `register` sono idempotenti e non leggono `SimTime`. Poi aggiunge i sistemi di
  `ferro_input::SYSTEMS`, il ponte `input_bridge` e quelli di `ferro_physics::ecs::SYSTEMS`;
  `add_audio_systems` aggiunge `ferro_audio::SYSTEMS`. La fase di ogni sistema delle liste viene
  dal nome con `Phase::from_name` (anche `FromStr`); un nome sconosciuto è un errore di setup che
  elenca le fasi valide.
- **Contratto d'ordine.** Dentro una fase i sistemi girano nell'ordine di aggiunta (ADR-0013): i
  sistemi dell'engine si aggiungono prima del `setup` del gioco, quelli audio dopo. Quindi:

  | Fase | Ordine |
  |------|--------|
  | `Input` | `input_read`, `input_record`, `input_look`, `input_bridge`, sistemi `Input` del gioco, `audio_begin_tick` |
  | `PreUpdate`, `Gameplay` | solo il gioco: vedono frame, visuale e `MoveIntent` del tick e possono cambiare l'intento prima della fisica (qui vanno controller FPS e sparo) |
  | `Physics` | `physics_sync`, `physics_characters`, `physics_step`, `physics_write_back`, poi i sistemi `Physics` del gioco (vedono le pose del tick) |
  | `PostUpdate` | `propagate_transforms` (ADR-0095), sistemi del gioco, `audio_listener`, `audio_requests`, `audio_emitters`, `audio_log` |
  | `Extract` | `physics_debug_draw`, poi i sistemi del gioco (l'estrazione del renderer) |

  Un sistema dell'engine che deve stare fra il ponte e il gioco (onda del gameplay) si aggiunge in
  `Game::builder` dopo `add_subsystems` e prima del `setup`.

**Opzioni** (`EngineOptions`, dati semplici con campi pubblici; `Game::scene_app` usa i default,
`Game::scene_app_with(root, scena, seed, opzioni)` le riceve):

- `audio: AudioOutput`: `Null` (default: i suoni vanno solo nel log) o `Device`
  (`device_or_null()`, che ripiega sul nullo con un avviso). Il motore si crea **prima** di
  `build` dalla cartella dei contenuti passata (`SoundLibrary::load_dir` e `AudioEngine::load`,
  ADR-0063) con `AudioSettings` di default: `audio_begin_tick` gli dà seed e tick rate del mondo
  a ogni tick. Senza cartella `sounds/` la libreria è vuota; un problema dei suoni è
  `EngineError::Sounds` con le diagnostiche (file, riga, campo). `ferro_app` ha la feature
  `audio-device` (default) che la inoltra a `ferro_audio` (ADR-0001, ADR-0062).
- `input: EngineInput`: `None` (default: nessuna sorgente, ogni tick ha il frame vuoto e nulla si
  muove), `Replay(Replay)`, `Custom { source, look }` (bot, test) oppure `Live(LookSettings)`, che
  il runner con finestra usa con `install_live` e i binding del gioco, poi spinge gli eventi
  grezzi in `ActiveSource::live_mut` (nessun codice winit qui). La sorgente si installa dopo
  `build` (serve `SimTime`), quindi dopo la funzione di avvio della scena: le `LookSettings` di
  una registrazione vincono sempre.
- **Binding del gioco** (`game_bindings`): `input/bindings.ron` della cartella dei contenuti con
  `Bindings::from_ron`; se il file manca, i **binding di default dell'engine**
  (`DEFAULT_BINDINGS`: le azioni di `ferro_input::actions` su WASD, mouse, spazio e rotella,
  Ctrl, Shift). `ferro_input` non ha binding di default (il suo `Bindings::default()` è vuoto:
  ogni replay fallirebbe il controllo). Si leggono solo per le sorgenti che li usano (`Replay`,
  `Custom`, `Live`): un file di binding sbagliato non ferma una simulazione senza input. Un
  problema è `EngineError::Bindings`. `Custom` riceve anche la risorsa `Bindings`, così
  `input_read` rende i suoi frame validi e la sessione si può registrare.
- **Replay.** `Replay { recording, file, text }`: `Replay::parse` legge il testo di un file
  (`InputRecording::from_ron`, diagnostiche con la riga), `Replay::new` prende una registrazione
  fatta in codice (`ScriptedInput`). L'app gira al tick rate dell'header e `install_replay` mette
  le sue `LookSettings` (ADR-0051: l'header decide la simulazione del replay); prima di `build`
  `Replay::check` esegue `InputRecording::check` con i binding del gioco. Con almeno un errore
  (azione sconosciuta o di un altro tipo, un'altra azione legata al mouse) l'app non si
  costruisce: `EngineError::Recording` porta tutti i problemi, avvisi compresi, con file, campo
  e, per un file letto, la riga del campo (`SourceMap`, ADR-0093); senza errori gli avvisi
  (hash dei binding diverso) vanno nel log.

**Ponte input-fisica** (`input_bridge`, fase `Input`, dopo `input_look`): per ogni entità con
`InputControlled`, `CharacterController` e `ViewAngles`, in ordine di entità,
`ferro_input::move_intent` diventa il componente `ferro_physics::MoveIntent` (`forward`, `right`,
`jump` premuto nel tick, `crouch` e `walk` tenuti, `yaw_degrees` = yaw della visuale dopo il mouse
del tick; aggiunto se manca) e `Transform.rotation` diventa la sola rotazione di yaw
(`Transform::from_yaw_degrees`): il pitch appartiene alla camera figlia. Senza `ViewAngles` il
ponte non scrive nulla e il personaggio resta fermo; un personaggio senza `InputControlled` (un
bot) riceve l'intento dal gameplay.

**Stato derivato della fisica.** `PhysicsWorld` non è nello snapshot (ADR-0042): l'app chiama
`ferro_physics::ecs::rebuild` dopo le funzioni di avvio di `build`, se il mondo ha la risorsa
(cioè la fisica è collegata), e `add_subsystems` registra lo stesso passo come hook di
ripristino `physics_rebuild` (`engine::PHYSICS_REBUILD`, ADR-0097), che `App::restore` esegue
dopo ogni ripristino riuscito; non cambia lo stato simulato, come chiede la regola degli hook.
Il mondo fisico nasce quindi sempre dai
componenti prima del primo tick, allo stesso modo in un'app nuova e in una ripristinata: uno
snapshot preso subito dopo il caricamento continua identico, e un corpo dinamico ripristinato in
volo continua identico tick per tick (il test ripristina al tick 100 una cassa che cade e si
ferma sul pavimento).

**`DebugLines`.** `App::tick` lo svuota (se c'è) all'inizio di ogni tick, insieme agli eventi del
tick precedente (ADR-0042): dopo i tick di un frame restano le righe dell'ultimo. Vale per ogni
app e non tocca l'hash (la risorsa non è registrata).

**Righe del log.** `event_lines(world, tick)` restituisce le righe di `events.jsonl` del tick
appena eseguito: `ferro_audio::event_records` (eventi del mondo con le righe sonore inserite per
`seq`, ADR-0063) come `EventLine`. `HeadlessRun` la usa per il file e per i conteggi; il runner con
finestra e quello degli scenari la riusano. Senza audio coincide con `World::event_records`.

**`ferro sim <scena> --input <file.input.ron>`** (ADR-0099). Il file è un percorso di contenuto
(`recordings/a.input.ron`) se esiste nella cartella dei contenuti, altrimenti un percorso del file
system, anche fuori dalla cartella (le registrazioni di `ferro record` stanno in `out/`); un file
che non esiste è `not_found`. Problemi di lettura o di controllo: errore `validation` (codice 1)
con le diagnostiche. Senza `--ticks` l'esecuzione dura i `ticks` della registrazione (con
`--from`, fino alla sua fine: `ticks` meno il tick dello snapshot); senza `--input` `--ticks`
resta obbligatorio. Una scena `builtin:` con `--input` è un errore `usage`. Con `--json` `data`
ha anche `input` (il nome del file).

**Hash.** Le app dei giochi registrano ora anche le risorse `PhysicsConfig`, `InputFrame` e
`LookSettings`, che entrano in snapshot e hash: l'hash di ogni scena da file cambia rispetto a M2.
Quello di `scenes/range_a.ron` dopo 1000 tick passa da `3e58cd53b94a881b` a `cd02602291d2ff35`
(fissato nei test di `angle_trainer` e della CLI; `docs/milestones/M2.md` resta la storia).

## Alternative considerate

- Registrazioni con `add_startup`, come suggerivano gli ADR dei sottosistemi: le funzioni di avvio
  girano in `build`, dopo il caricamento della scena, che non riconoscerebbe `Collider`.
- Ancore con nome o liste d'ordine esplicite per i sistemi dell'engine: più API; l'ordine di
  aggiunta è già il contratto di ADR-0013 e basta per tutti i casi di oggi.
- Sistemi di fisica dopo quelli `Physics` del gioco: i sistemi del gioco in quella fase
  vedrebbero le pose del tick precedente, contro "step, poi copia delle trasformazioni" (§4).
- Sorgente dell'input in una funzione di avvio: un errore di installazione diventerebbe un
  `EcsError` senza contesto, e la scena potrebbe ancora sostituire le `LookSettings` del replay.
- `DebugLines` svuotato da un sistema in testa a `Input`: comparirebbe nelle metriche e solo
  nelle app che lo aggiungono.
- `rebuild` solo dopo `App::restore`: nell'esecuzione originale i corpi nascerebbero nel primo
  `physics_sync`, dopo il gameplay del tick 0, e uno snapshot preso subito dopo il caricamento
  potrebbe divergere.
- Binding letti sempre: un `bindings.ron` sbagliato fermerebbe ogni `ferro sim`; binding di
  default vuoti: ogni replay fallirebbe il controllo.
- Tick rate dell'app al posto di quello della registrazione, con il controllo che segnala la
  differenza: contro ADR-0051 (l'header decide la simulazione del replay).
- Registrazioni solo dentro la cartella dei contenuti, come le scene: `ferro record` scrive
  fuori, e il replay di una sessione appena registrata dovrebbe copiarla prima.

## Conseguenze

- API per le altre onde: `Game::scene_app_with`, `EngineOptions`, `EngineInput`, `AudioOutput`,
  `Replay`, `EngineError`, `engine::game_bindings`, `engine::load_audio`, `engine::input_bridge`
  (`INPUT_BRIDGE`), `engine::add_subsystems` e `engine::add_audio_systems`, `event_lines`,
  `Phase::from_name`.
- `ferro_app` dipende da `ferro_physics`, `ferro_input` e `ferro_audio` (strato 3 sotto il 5).
- Precisano ADR-0013 (`DebugLines`, `Phase::from_name`, `rebuild` in `build` e `restore`),
  ADR-0042, ADR-0052, ADR-0063, ADR-0097 e ADR-0099.
- Test in `crates/ferro_app/tests/engine.rs` (fisica: caduta e riposo, due esecuzioni identiche,
  ripristino al tick 100 identico; personaggio guidato da un replay letto da file; riga sonora con
  il suo `seq` in `events.jsonl`; `DebugLines` che non cresce; ordine dei sistemi; binding) e in
  `crates/ferro_cli/tests/sim_input.rs` (`ferro sim --input` da percorso di contenuto e da file
  system, durata della registrazione, azione sconosciuta con codice 1). Gli hash finali sono
  fissati nei test e uguali su Windows e Linux (WSL, 2026-11-28): cassa che cade, 600 tick,
  `cba5f29992d16e88`; camminata del replay senza sistemi di gioco, 192 tick, `db72b01c5e430eec`;
  `ferro sim --input` della stessa camminata con il trainer, `1d8312c3456e6d36` (il `bot_peek`
  del trainer crea il suo stream casuale, che è stato di `WorldRng`).
