# ADR-0121: Controller FPS da file di scena — gameplay in ogni app di gioco, occhio con il pitch, giocatore e percorso del trainer

- Stato: Accettata
- Data: 2026-11-28
- Milestone: M5, M6
- Precisata da: [ADR-0113](0113-m4-nell-estrazione-e-camera-del-giocatore.md) (l'occhio del giocatore porta la camera primaria)
- Precisata da: [ADR-0170](0170-arma-danni-e-uccisioni-del-trainer.md) (il giocatore ha `Health` e il fucile come figlio `weapon`), [ADR-0171](0171-bot-angoli-e-peek.md) (il `bot_peek` provvisorio diventa il peek libero dei bot fuori da una sessione)
- Precisata da: [ADR-0155](0155-effetti-e-suono-dello-sparo.md) (`add_gameplay` aggiunge `gameplay_shot_effects` subito dopo `propagate_transforms` in `PostUpdate` e l'hook di ripristino `gameplay_shot_effects_reset`; il giocatore del trainer ha `ShotEffects`, ADR-0156)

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
che ferma giocatore e spari).

**Hitbox dei bot** (`prefabs/bot.ron`, design §5, §8): fisse al corpo (ADR-0007) e **uguali ai
volumi disegnati**, così uno sparo colpisce la parte che incontra sullo schermo. La testa è la
sfera disegnata (raggio 0,14 m a 1,62 m, da 1,48 a 1,76 m, ×4); busto (×1) e gambe (×0,75)
dividono a 0,75 m la scatola disegnata come corpo (0,44 × 1,5 × 0,3 m, da 0 a 1,5 m): busto
`Box(half_extents: (0.22, 0.375, 0.15))` a 1,125 m, gambe uguali a 0,375 m. La scatola nasconde
i 2 cm più bassi della sfera e vince il volume in cui il raggio entra prima (ADR-0040), quindi il
mento visibile è testa e la cima del corpo è busto, come si vede. Il busto dell'esempio del design
(semiassi (0,22, 0,4, 0,15) a 1,15 m, fino a 1,55 m) non si usa: con le primitive del trainer
coprirebbe i 7 cm più bassi della testa visibile, davanti alla sfera, e un colpo al mento
conterebbe come busto. Un test dei contenuti verifica che le hitbox siano i volumi disegnati e
spara al mento, alla cima del corpo e ai bordi.

**DoD di M5 come test** (`games/angle_trainer/tests/fps_controller.rs`): una sessione scritta
con `ScriptedInput` e riprodotta dall'engine (`EngineInput::Replay`) sul percorso: corsa in
avanti, salto alla piena velocità, corsa contro il muro tenendo il tasto, rilascio. Si controlla
ogni tick con i valori del giocatore letti dall'app (`MovementParams` e `CharacterController` di
`prefabs/player.ron`, dove si tara il feel), non con i default dell'engine: dritto, mai sotto il
pavimento né dentro il muro; velocità crescente fino a quella di corsa; salto che parte nel tick
premuto, alto quanto l'arco integrato al tick rate (Eulero semi-implicito, la gravità già nel tick
dello stacco: l'apice discreto, 1,0624 m con i valori di ADR-0041 contro 1,085 del conto
continuo), in aria quanto quell'arco o un tick in meno (l'atterraggio anticipato, sotto) ed entro
0,03 s da 2v/g, con la velocità orizzontale conservata; arresto a raggio più skin dalla faccia del
muro, fermo finché il tasto è tenuto. Poi gli hash identici in due esecuzioni e dopo un ripristino
(dopo il caricamento, in corsa, in aria, contro il muro), e l'hash finale e la catena degli hash
di ogni tick fissati nel test, uguali su Windows e Linux. Un salto con altri valori (impulso 7,
gravità 20) mostra che le attese seguono la taratura. Lo stesso percorso verifica il gradone
(fermati dalla faccia camminando, sopra con un salto in corsa), l'occhio che segue corpo e visuale
e uno sparo dall'occhio che colpisce la testa del bot.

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
- **Hitbox del busto fino al fondo della testa** (1,48 m) con il corpo disegnato fino a 1,5: i
  2 cm in cima al corpo disegnato non avrebbero hitbox e un colpo lì lo attraverserebbe.
  **Accorciare il corpo disegnato** fino a 1,48 m, per volumi che non si toccano: cambierebbe ciò
  che si vede (e le immagini delle altre onde) per un caso che la regola del volume più vicino già
  risolve. **Gambe più strette del corpo** (come una figura vera): un colpo sul bordo disegnato
  passerebbe; la forma vera arriva con il modello del bot (M7), e con lei le sue hitbox.
- **Nessun `input/bindings.ron` nel trainer** (i default dell'engine sono uguali): le
  registrazioni non porterebbero i binding del gioco e cambiare un tasto vorrebbe dire cambiare
  l'engine.

## Conseguenze

- Precisa ADR-0140 (tabella dell'ordine: il gameplay prima dei sottosistemi) e ADR-0120
  (collegamento nelle app di scena fatto).
- Gli hash delle scene del trainer con bot cambiano: i bot hanno hitbox e quindi `PoseHistory`.
  `scenes/range_a.ron` dopo 1000 tick passa da `cd02602291d2ff35` a `18e8268d4afcdc23`
  (fissato nei test di `angle_trainer` e della CLI, uguale su Windows e Linux).
- Misurato sul percorso (test di M5): salto alto 1,062 m e 95 tick in aria (0,742 s); il muro si
  raggiunge al tick 278 e il giocatore si ferma a z = −13,690, cioè a raggio più skin dalla
  faccia. Il controller dà "a terra" già nel tick in cui il suolo entra nella caduta del tick,
  con i piedi qualche centimetro sopra (2,6 cm sul pavimento, 3,8 sul gradone) e la velocità
  verticale azzerata, e poggia il tick dopo: un tick in meno in aria rispetto al conto continuo
  (0,755 s), entro i valori di ADR-0041; il comportamento è di `ferro_physics`.
- Test: ordine dei sistemi di un gioco e tipi registrati (`crates/ferro_app/tests/scene_app.rs`),
  occhio (`gameplay::eye`), contenuti del trainer (`tests/content.rs`: ogni file valido e usato,
  il percorso, l'altezza dell'occhio, le hitbox uguali ai volumi disegnati e i colpi al mento,
  alla cima del corpo e ai bordi), DoD di M5 (`tests/fps_controller.rs`: la camminata di 384 tick
  ha hash finale `d1d0548c84bca70a` e catena degli hash `d2f7211226497796`, uguali su Windows e
  Linux).
- Il replay della DoD di M6 (`ferro replay`) è ADR-0122.
