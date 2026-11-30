# ADR-0120: Sparo hitscan sub-tick — storia delle pose, valutazione del colpo, evento `Shot`

- Stato: Accettata
- Data: 2026-11-28
- Milestone: M6
- Precisata da: [ADR-0121](0121-controller-fps-da-file-di-scena.md) (collegamento in ogni app di gioco, occhio del controller FPS, hitbox dei bot del trainer)
- Precisata da: [ADR-0170](0170-arma-danni-e-uccisioni-del-trainer.md) (cadenza, munizioni e danni del trainer: il grilletto toglie dal frame le pressioni che l'arma non può sparare)
- Precisata da: [ADR-0155](0155-effetti-e-suono-dello-sparo.md) (gli `Shot` di chi ha `ShotEffects` diventano fiammata, tracciante, impatti, sangue, fori e la richiesta del suono; il quarto sistema `gameplay_shot_effects` e l'hook di ripristino `gameplay_shot_effects_reset`)

## Contesto

ADR-0009 vuole che lo sparo parta con la mira del clic e provi le hitbox nelle posizioni
interpolate che il giocatore vedeva. ADR-0050 precisa il frame mostrato di una pressione nel tick
T: il mondo interpolato con `alpha` dallo stato dopo il tick T − `ticks_behind` − 1 a quello dopo
il tick T − `ticks_behind` (il tick mostrato, `Aim::shown_tick`), e annuncia che il controller FPS
"tiene una breve storia delle posizioni dei bersagli". ADR-0052 dà la mira di ogni pressione
(`press_aims`, `fire_aims`); ADR-0040 e ADR-0042 danno l'hitscan sulle hitbox alle pose scelte dal
chiamante, con i muri che bloccano (`ferro_physics::ecs::hitscan`).

Restano da decidere: dove vive la storia, quanto è lunga e se è stato simulato (ADR-0007), cosa
succede dopo un ripristino da snapshot (ADR-0092); quando si registra rispetto ai sistemi che
muovono le entità; come si interpola; da dove parte il raggio (l'occhio del tiratore); cosa ferma
lo sparo; la forma dell'evento nel log (ADR-0014) e l'arma minima che serve finché danni, cadenza
e munizioni non arrivano con il trainer (M9).

## Decisione

### Storia delle pose (`PoseHistory`)

- Componente registrato di `ferro_app::gameplay`, quindi **stato simulato** (snapshot, hash,
  `ferro inspect`): `PoseHistory { first_tick, poses }`, dove `poses[i]` è la posa (traslazione e
  rotazione, `ferro_physics::Pose`) dell'entità **all'inizio del tick** `first_tick + i`, cioè
  nello stato dopo il tick precedente; tick consecutivi, il più vecchio per primo.
- Non si ricostruisce dallo stato corrente: le pose passate dipendono da come si sono mosse le
  entità (bot con l'RNG, fisica). Registrata, uno snapshot preso fra due tick la contiene e il
  mondo ricaricato spara come l'esecuzione ininterrotta, anche per un clic subito dopo il
  ripristino che mostrava un tick precedente allo snapshot. Per ADR-0007 è stato della
  simulazione: decide il risultato degli spari, non è un dato visivo.
- Ce l'hanno le entità con `Transform` e `Hitboxes` (i bersagli) o `Hitscan` (i tiratori: serve
  all'occhio, sotto). Il sistema la aggiunge quando manca e la toglie a chi non ha più quei
  componenti: scene e prefab non la scrivono.
- **Si registra all'inizio del tick**: `gameplay_record_poses` è il **primo sistema del tick**
  (fase `Input`, prima dei sistemi di `ferro_input` e del ponte verso la fisica). All'inizio del
  tick T il mondo è esattamente lo stato dopo il tick T − 1, con i comandi applicati (spawn,
  despawn) e i cambi fatti fra due tick dagli strumenti: lo stesso stato che il renderer disegna
  dopo il tick (`Extract` gira dopo `Commands`, ADR-0013). Lo stesso tick registrato due volte
  sostituisce l'ultima posa; un buco (tick saltati, componente scritto a mano) fa ripartire la
  storia dalla posa corrente.
- **Lunghezza**: `POSE_HISTORY_LEN` = 17 pose, gli inizi dei tick T − 16 … T, cioè quanto serve a
  una pressione con `ticks_behind` fino a `MAX_TICKS_BEHIND` = 16 (il suo frame interpola fra gli
  inizi dei tick T − 16 e T − 15). Con l'input dal vivo `ticks_behind` non supera i tick eseguiti
  in un frame, quindi il recupero massimo per frame (8 di default, ADR-0013): 16 lascia margine a
  un gioco che lo alzi, e a 128 Hz sono 125 ms. Le registrazioni accettano valori maggiori
  (ADR-0051: fino a `tick + 1`): una pressione più indietro della storia usa la posa più vecchia
  (un limite deterministico), come un'entità comparsa da poco usa la sua prima posa.
- Costo: 17 pose per entità che spara o può essere colpita, circa 1 KB di JSON per entità nello
  snapshot e nell'hash; alla scala del trainer (un giocatore e pochi bot) è trascurabile.

### Posa mostrata

- `shown_pose(world, entità, shown_tick, alpha)`: per il tick mostrato S interpola con `alpha`
  dalla posa all'inizio del tick S (lo stato dopo S − 1) a quella all'inizio del tick S + 1 (lo
  stato dopo S); con `shown_tick` `None` (lo schermo mostrava il mondo prima del tick 0) è la posa
  all'inizio del tick 0. I tick fuori dalla storia si limitano ai suoi estremi; `alpha` si limita
  a [0, 1] (NaN vale 1, come in `set_shown`). Un'entità senza storia usa il `Transform` corrente.
- Interpolazione: `lerp` della traslazione e `slerp` della rotazione di glam, la stessa formula di
  `Transform::interpolate` con cui il renderer disegna fra due tick (un test le confronta bit per
  bit), così le hitbox stanno esattamente dove sono state disegnate. È deterministica: glam usa
  `libm` (tabella delle dipendenze del workspace) e i dati vengono tutti dalla storia e dalla
  registrazione dell'input.

### Valutazione di un colpo

- `evaluate_shot(world, tiratore, aim, eye, range_m) -> Option<ShotImpact>`: un raggio da `eye`
  lungo `aim.forward` (la visuale al clic, ADR-0052) contro il mondo e le `Hitboxes` di ogni entità
  viva alla sua posa mostrata per (`aim.shown_tick`, `aim.alpha`), con
  `ferro_physics::ecs::hitscan`. Il filtro (`shot_filter`) prende i layer `World` e `Hitbox` e
  toglie il corpo del tiratore (collider e hitbox); vince il colpo più vicino, a parità di
  distanza il mondo (ADR-0040). I sensori non fermano mai lo sparo; le capsule di movimento
  (`Player`, `Bot`) e i `Debris` non si colpiscono. `ShotImpact` dice l'entità colpita (un
  bersaglio o un muro), la parte (`part`, il nome della hitbox come lo scrive `Hitboxes`; `None`
  per la geometria), il punto, la normale e la distanza.
- La geometria si prova com'è nel mondo fisico dello step precedente (ADR-0042), senza
  interpolarla: per il livello statico del trainer è la stessa cosa, una porta cinematica si
  prova alla posa di inizio tick.
- **Occhio del tiratore**: dove lo schermo mostrava la camera al clic, cioè la posa mostrata del
  tiratore, con lo stesso (`shown_tick`, `alpha`) dei bersagli, applicata al punto
  `(0, eye_height, 0)` (`Hitscan::eye_height`). Bersagli e camera interpolati insieme danno la
  geometria relativa che il giocatore vedeva; con l'occhio di inizio tick chi spara correndo di
  lato (6,75 m/s) partirebbe fino a 5 cm di lato rispetto al mirino disegnato.

### Arma minima e sistema di sparo

- `Hitscan { range_m, fire_action, eye_height }`, componente registrato: la portata in metri
  (finita e positiva; zero, negativa o NaN non colpisce nulla; l'infinito delle query di ADR-0040
  non passa da uno snapshot JSON), l'azione `Button` che spara (default `Fire`,
  `ferro_input::FIRE`) e l'altezza dell'occhio sopra l'origine del tiratore, i piedi (default
  1,62 m, l'altezza della testa dei bot del trainer: con la visuale orizzontale il mirino sta
  all'altezza delle teste, il "crosshair placement" che il trainer allena). Cadenza, munizioni e
  danni sono regole del gioco (M9).
- `gameplay_fire_hitscan` (fase `Gameplay`, **primo sistema**: dopo l'input, il ponte e
  `PreUpdate`, prima dei sistemi del gioco, che vedono gli spari nello stesso tick, e prima della
  fisica): per ogni entità con `InputControlled` e `Hitscan`, in ordine di entità, ogni pressione
  di `fire_action` del tick, in ordine cronologico (`press_aims`), è uno sparo: occhio,
  `evaluate_shot`, evento `Shot`. Gli spari dello stesso tick non si influenzano (qui non c'è
  danno). Un `InputFrame` che non è quello del tick (`InputFrame.tick` diverso da `SimTime.tick`:
  i sistemi di input non sono girati) non spara, così le sue pressioni non si ripetono.

### Evento `Shot`

Registrato, quindi nel log `events.jsonl` (ADR-0014), e neutro rispetto al gioco:

| Campo | Contenuto |
|-------|-----------|
| `by` | il tiratore (`#[event(by)]`) |
| `entity` | cosa ha colpito per primo, un bersaglio o un muro (`#[event(entity)]`); `null` se nulla entro la portata |
| `part` | la hitbox colpita (`head`); `null` per un muro o un colpo mancato |
| `point`, `normal`, `distance` | punto d'impatto, normale della superficie (zero se il raggio parte dentro), distanza dall'occhio; `null` per un colpo mancato |
| `tick`, `at` | il tick della pressione e la frazione del tick al clic (ADR-0009) |
| `origin`, `direction` | il raggio: l'occhio mostrato e la direzione della mira, così anche la riga di un colpo mancato si legge da sola |

### Registrazione e ordine

`ferro_app::gameplay::register` registra `PoseHistory`, `Hitscan` e `Shot`; fisica e input si
registrano con le loro funzioni. `SYSTEMS` elenca i due sistemi con la loro fase e `add_gameplay`
registra i tipi e aggiunge i sistemi: va chiamata prima che altri sistemi entrino in `Input` e in
`Gameplay`, così i due sistemi sono i primi delle loro fasi. Dopo un ripristino da snapshot serve
`ferro_physics::ecs::rebuild` per i muri (ADR-0042); la storia è già nello snapshot.

## Alternative considerate

- **Storia come risorsa indicizzata per tick** (`tick → [(entità, posa)]`): un solo posto, ma
  handle di entità morte finché non escono dalla finestra e uno snapshot meno leggibile per
  entità; il componente segue spawn e despawn da solo.
- **Storia non registrata, ricostruita dallo stato**: le pose passate non si ricavano dallo stato
  corrente; dopo un ripristino i primi 16 tick sparerebbero contro pose sbagliate.
- **Registrazione alla fine di `PostUpdate`**: perde spawn, despawn e componenti cambiati dai
  comandi del tick e i cambi fatti fra due tick, che lo schermo invece mostra. **Dopo un sistema
  che muove le entità** (i bot in `Gameplay`, il ponte che gira il giocatore in `Input`): salva
  uno stato a metà tick.
- **Hitbox alle pose di fine tick** (`hitscan_at_transforms`): il colpo non andrebbe dove lo
  schermo mostrava il bersaglio (ADR-0009).
- **Occhio di inizio tick, non interpolato**: più semplice, ma fino a 5 cm di errore laterale per
  chi spara correndo; il trainer misura proprio l'errore di mira.
- **Riavvolgere anche il mondo fisico** (muri alla posa mostrata): serve solo a geometria che si
  muove, assente nel trainer, e costerebbe un secondo mondo di rapier.
- **Storia di 9 pose** (`ticks_behind` fino a 8, il recupero di default): più piccola, ma un gioco
  che alza il recupero sparerebbe contro pose limitate. **Storia lunga quanto la sessione**: lo
  stato crescerebbe senza fine.
- **Occhio da un'entità figlia** (`player/eye`): niente doppione dell'altezza, ma il sistema
  dovrebbe cercare il figlio per nome o per `Attachment`; l'altezza nell'arma è esplicita e il
  prefab del giocatore mette il figlio della camera alla stessa altezza.
- **Interpolazione propria** (per esempio nlerp della rotazione): più economica, ma diversa da
  quella del renderer negli ultimi bit; lo sparo deve coincidere con ciò che si vede.
- **Colpo mancato con punto e distanza a fine portata**: righe senza `null`, ma una distanza pari
  alla portata si confonde con un colpo a quella distanza.

## Conseguenze

- Lo stato hashato cresce per le entità con hitbox o arma: gli hash delle scene che ne hanno
  cambiano rispetto a prima (oggi nessuna scena del trainer ha hitbox).
- Collegamento nelle app di scena (fase successiva): `add_gameplay` prima dei sistemi di input e
  del ponte; il prefab del giocatore con `Hitscan` e il figlio della camera `player/eye` a
  `eye_height`. In un'app appena costruita il mondo fisico ha i corpi solo dal `physics_sync` del
  tick 0, dopo `Gameplay`: uno sparo nel tick 0 non vede i muri, a meno che l'app non chiami
  `ferro_physics::ecs::rebuild` dopo aver creato la scena.
- Test in `crates/ferro_app` (unitari e `tests/gameplay_*.rs`, app costruite con le funzioni di
  registrazione e i sistemi dei sottosistemi): un bot che attraversa la visuale colpito alla testa
  dove lo schermo la mostrava e non dove sta al tick, anche con un frame di due tick prima; un muro
  che blocca, e non più dal tick dopo il suo despawn; il più vicino di due bersagli in fila; il
  tiratore che non colpisce sé stesso; ogni sparo, anche mancato, in `events.jsonl` con i nomi;
  spari e hash identici tick per tick in due esecuzioni e dopo un ripristino da snapshot (anche
  per i clic che mostravano tick precedenti allo snapshot). L'impronta degli spari di una sessione
  di 120 tick (bot che scorre e ruota, bot personaggio della fisica, muro, movimento del mouse,
  frame vecchi da uno a tre tick) è fissata nel test: `993d9072e1074f3f`, con hash finale dello
  stato `3b02f30229dfc5db`, uguali su Windows e in WSL (Ubuntu 24.04).
