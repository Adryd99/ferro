# ADR-0121: Controller FPS da file di scena — gameplay in ogni app di gioco, occhio con il pitch, giocatore e percorso del trainer

- Stato: Accettata
- Data: 2026-11-28
- Milestone: M5, M6

## Contesto

ADR-0120 ha dato a `ferro_app::gameplay` lo sparo sub-tick (storia delle pose, `evaluate_shot`,
evento `Shot`, sistemi `gameplay_record_poses` e `gameplay_fire_hitscan`, `add_gameplay`) e ha
lasciato alla fase successiva il collegamento nelle app di scena: `add_gameplay` prima dei
sistemi di input e del ponte, il prefab del giocatore con `Hitscan` e il figlio della camera
`player/eye` all'altezza `eye_height`. ADR-0140 ha collegato fisica, input e audio in ogni app di
un `Game` (`Game::builder`: contenuti dell'engine, `add_subsystems`, `setup` del gioco,
`add_audio_systems`), con il ponte `input_bridge` che porta l'intento di movimento nel
`MoveIntent` e lo yaw della visuale nella rotazione del corpo ("il pitch appartiene alla camera
figlia"), e ha previsto che un sistema dell'engine fra il ponte e il gioco si aggiunga dopo
`add_subsystems` e prima del `setup`. ADR-0041 e ADR-0042 danno il modello di movimento e il
personaggio (la capsula del `CharacterController`, niente `Collider`).

La DoD di M5 (design §11) è lo scenario "il giocatore cammina, salta, si ferma contro un muro"
con il test di determinismo della fisica; quella di M6 un replay identico in headless, con il
controller FPS completo. Restano da decidere: dove entra il gameplay nell'ordine dei sistemi di
ogni gioco; chi applica il pitch alla camera e quando; come si descrive il giocatore nei
contenuti; su quale scena e con quali controlli si verifica la DoD.

## Decisione

**Gameplay in ogni app di gioco.** `Game::builder` diventa: `App::builder()`,
`add_scene_content`, **`gameplay::add_gameplay`**, `engine::add_subsystems`, `setup` del gioco,
`engine::add_audio_systems`. Il gameplay va **prima** di `add_subsystems`, non dopo come
suggeriva ADR-0140: `gameplay_record_poses` deve essere il primo sistema del tick, prima di
`input_read` e del ponte che gira il corpo del giocatore (ADR-0120: la posa di inizio tick è lo
stato dopo il tick precedente); gli altri due sistemi sono comunque i primi delle loro fasi,
dove l'engine non aggiunge nulla. L'ordine di ogni app di gioco è quindi:

| Fase | Ordine |
|------|--------|
| `Input` | `gameplay_record_poses`, `input_read`, `input_record`, `input_look`, `input_bridge`, sistemi `Input` del gioco, `audio_begin_tick` |
| `PreUpdate` | `gameplay_eye_pitch`, sistemi del gioco |
| `Gameplay` | `gameplay_fire_hitscan`, sistemi del gioco (vedono gli spari del tick) |
| `Physics`, `PostUpdate`, `Extract` | come in ADR-0140 |

- `gameplay::register` registra solo i tipi del gameplay (`PoseHistory`, `Hitscan`, `Eye`,
  `Shot`); quelli di fisica e input li registra `add_subsystems` subito dopo, comunque prima che
  una scena venga caricata (ADR-0140). Una scena da file nomina quindi `Hitscan` ed `Eye` come
  ogni componente, e `ferro schema` e `ferro validate` li conoscono.
- Le scene `builtin:` restano senza gameplay: la demo `arena` ha un suo evento privato `Shot`, e
  i loro hash non cambiano.
- Registrare un tipo non cambia l'hash di uno stato che non lo usa (lo snapshot elenca solo i
  componenti presenti): le scene senza `Hitboxes`, `Hitscan` né `Eye` hanno gli stessi hash di
  ADR-0140 (camminata del replay `db72b01c5e430eec`, `ferro sim --input` del trainer
  `1d8312c3456e6d36`). Le entità con hitbox o arma hanno la loro `PoseHistory` dal tick 0.

**Occhio e pitch.** Il componente registrato **`Eye`** (un marcatore, `()` in RON, `{}` in JSON)
segna il figlio agganciato in cui sta la camera. Il sistema **`gameplay_eye_pitch`** (fase
`PreUpdate`, il primo) dà, in ordine di entità, a ogni entità con `Eye` e `Attachment` la
rotazione locale `Quat::from_rotation_x(pitch)` del `ViewAngles` del genitore, cioè la visuale
dopo l'input del tick; traslazione e scala restano quelle del file. Un occhio il cui genitore non
ha visuale resta com'è. `propagate_transforms`, primo sistema di `PostUpdate`, gli dà poi la posa
nel mondo: la posizione del corpo più l'altezza dell'occhio, la rotazione yaw del corpo (dal
ponte) per pitch dell'occhio, che è `ViewAngles::rotation()` (a meno della normalizzazione di
`mul_transform`). L'occhio è stato simulato come ogni figlio (snapshot e hash): dipende solo
dalla visuale, quindi è deterministico.

- `PreUpdate` perché è il primo punto dopo `input_look` raggiungibile senza un secondo aggancio
  in `Game::builder`, ed è prima dei sistemi del gioco e della propagazione. Un sistema del gioco
  che cambiasse la visuale più avanti nel tick (oggi nessuno) si vedrebbe sull'occhio al tick
  dopo; gli strumenti che la cambiano fra due tick (lo `look_at` degli scenari) si vedono al tick
  successivo, come ogni loro modifica. Fra un tick e l'altro il renderer orienta la camera con
  `ferro_input::shown_view`, che aggiunge il mouse non ancora consumato (ADR-0050).
- L'occhio non è l'origine degli spari: lo sparo parte dalla posa mostrata del tiratore più
  `Hitscan::eye_height` (ADR-0120). Il prefab mette l'occhio alla stessa altezza e un test dei
  contenuti del trainer lo verifica.

**Giocatore del trainer** (`prefabs/player.ron`): `CharacterController` e `MovementParams` con
tutti i valori di ADR-0041 scritti nel file (lì si tara il feel, M9), `CollisionLayers` del
giocatore, `InputControlled`, `ViewAngles`, `Hitscan` (200 m, `Fire`, occhio a 1,62 m); nessun
`Collider` né `RigidBody` (ADR-0042: la capsula è il controller). Il figlio `eye` sta a
`(0, 1,62, 0)` con `Eye`; la `Camera` del renderer gli si aggiunge quando il componente arriva
(onda del runtime). L'orientamento iniziale si scrive come override di `ViewAngles`: il ponte
sostituisce a ogni tick la rotazione del corpo con lo yaw della visuale, quindi lo `yaw_deg` della
trasformazione del giocatore vale solo fino al primo tick.

**Controlli del trainer** (`input/bindings.ron`): le azioni di `ferro_input::actions` sui tasti
di Valorant e CS2, gli stessi dei binding di default dell'engine; il file esiste perché il gioco
deve poter cambiare i suoi tasti (design §8) e perché le registrazioni del trainer portino l'hash
dei suoi binding.

**Percorso** (`scenes/fps_course.ron`, seed 7): pavimento 40 × 40 m con il piano a y = 0, muro
largo 10 m e alto 3 con la faccia a z = −14, gradone di 0,6 m (più alto dello step di 0,35, più
basso del salto di 1,06) fra x = 3 e 7, il bot `bot_1` fermo (`Hold`) a (−3, 0, −10), il
giocatore all'origine che guarda verso −Z. I pezzi di livello usano `prefabs/block.ron` (un cubo
di 1 m con il suo `Collider`): la fisica non ha scala (ADR-0040), quindi una scena dà la misura
due volte, come scala della trasformazione (ciò che si vede) e come semiassi del collider (ciò
che ferma giocatore e spari). I bot del trainer (`prefabs/bot.ron`) hanno ora le `Hitboxes` del
design (§5, §8), fisse al corpo (ADR-0007) e uguali alle primitive disegnate: testa (sfera di
0,14 m a 1,62 m, ×4), busto (×1) e gambe (×0,75).

**DoD di M5 come test** (`games/angle_trainer/tests/fps_controller.rs`): una sessione scritta
con `ScriptedInput` e riprodotta dall'engine (`EngineInput::Replay`) sul percorso: corsa in
avanti, salto alla piena velocità, corsa contro il muro tenendo il tasto, rilascio. Si controlla
ogni tick (dritto, mai sotto il pavimento né dentro il muro; velocità crescente fino alla corsa;
salto che parte nel tick premuto, altezza e tempo in aria di ADR-0041, velocità orizzontale
conservata in aria; arresto a raggio più skin dalla faccia del muro, fermo finché il tasto è
tenuto), gli hash identici in due esecuzioni e dopo un ripristino (dopo il caricamento, in corsa,
in aria, contro il muro), e l'hash finale e la catena degli hash di ogni tick fissati nel test,
uguali su Windows e Linux. Lo stesso percorso verifica il gradone (fermati dalla faccia
camminando, sopra con un salto in corsa), l'occhio che segue corpo e visuale e uno sparo
dall'occhio che colpisce la testa del bot.

## Alternative considerate

- **`add_gameplay` dopo `add_subsystems`**, come suggeriva ADR-0140: `gameplay_record_poses`
  girerebbe dopo il ponte, che ha già girato il giocatore, e registrerebbe una posa a metà tick
  (scartato da ADR-0120). **Dividere `add_gameplay`** in due chiamate (la storia prima
  dell'input, il resto dopo il ponte): più API per lo stesso ordine.
- **Pitch come primo sistema di `PostUpdate`**, prima della propagazione: rompe "propagazione
  prima di tutto in `PostUpdate`" di ADR-0095 e la tabella di ADR-0140. **In `Input` dopo
  `input_look`**: serve un secondo aggancio dopo `add_subsystems`.
- **Pitch sul corpo** (rotazione completa nel `Transform` del giocatore): inclinerebbe capsula e
  hitbox del giocatore; ADR-0140 mette sul corpo solo lo yaw.
- **Occhio cercato per nome** (`<giocatore>/eye`): una convenzione nascosta nei nomi dei
  contenuti; il marcatore si vede nel prefab e in `ferro schema`.
- **Altezza dell'occhio presa da `Hitscan`** (il sistema scrive anche la traslazione): niente
  doppione di 1,62 m, ma il sistema sovrascriverebbe ciò che il file dice; il test dei contenuti
  basta finché c'è un solo giocatore.
- **Camera senza entità**, dalla sola `shown_view`: la camera non avrebbe una posizione nella
  scena né un posto per il componente `Camera`.
- **Un prefab per ogni pezzo di livello** (muro, gradone): più file per la stessa forma, finché
  i pezzi del blockout non vengono importati (M7).
- **Nessun `input/bindings.ron` nel trainer** (i default dell'engine sono uguali): le
  registrazioni non porterebbero i binding del gioco e cambiare un tasto vorrebbe dire cambiare
  l'engine.

## Conseguenze

- Precisa ADR-0140 (tabella dell'ordine: il gameplay prima dei sottosistemi) e ADR-0120
  (collegamento nelle app di scena fatto).
- Gli hash delle scene del trainer con bot cambiano: i bot hanno hitbox e quindi `PoseHistory`.
  `scenes/range_a.ron` dopo 1000 tick passa da `cd02602291d2ff35` a `fa9a02f7a813775d`
  (fissato nei test di `angle_trainer` e della CLI, uguale su Windows e Linux).
- Misurato sul percorso (test di M5): salto alto 1,062 m e 95 tick in aria (0,742 s); il muro si
  raggiunge al tick 278 e il giocatore si ferma a z = −13,690, cioè a raggio più skin dalla
  faccia. Il controller dà "a terra" già nel tick in cui il suolo entra nella caduta del tick,
  con i piedi qualche centimetro sopra (2,6 cm sul pavimento, 3,8 sul gradone) e la velocità
  verticale azzerata, e poggia il tick dopo: un tick in meno in aria rispetto al conto continuo
  (0,755 s), entro i valori di ADR-0041; il comportamento è di `ferro_physics`.
- Test: ordine dei sistemi di un gioco e tipi registrati (`crates/ferro_app/tests/scene_app.rs`),
  occhio (`gameplay::eye`), contenuti del trainer (`tests/content.rs`: ogni file valido e usato,
  il percorso, l'altezza dell'occhio, le hitbox della testa), DoD di M5
  (`tests/fps_controller.rs`: la camminata di 384 tick ha hash finale `a8d58d4128183d6f` e
  catena degli hash `9dfd58a50ebfd18c`, uguali su Windows e Linux).
- Il replay della DoD di M6 (`ferro replay`) è ADR-0122.
