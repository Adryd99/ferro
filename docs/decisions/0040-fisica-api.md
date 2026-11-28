# ADR-0040: API di `ferro_physics` — corpi per id, query deterministiche, hitbox fuori da rapier

- Stato: Accettata
- Data: 2026-11-28
- Milestone: M5
- Precisata da: [ADR-0042](0042-fisica-ecs.md) (integrazione con l'ECS: componenti, id delle entità, sistemi, ripristino; broad phase senza ottimizzazione incrementale, perché dopo `refresh()` le query vedano tutti i collider)

## Contesto

Il design (§8) chiede un wrapper di rapier con corpi, collider, layer, character controller,
hitscan su hitbox separate dai collider di movimento e query "con risultati ordinati e
deterministici". Non dice come l'ECS (che arriva dopo) collega entità e corpi, quando una
modifica diventa visibile alle query, come si rompono i pareggi tra risultati alla stessa
distanza, né dove vivono le hitbox. ADR-0007 vuole le hitbox solidali alla trasformazione
dell'entità; ADR-0009 vuole che lo sparo le provi nelle posizioni interpolate viste dal
giocatore, non in quelle di fine tick.

## Decisione

- **Identità**: ogni corpo ha un id utente opaco `u64` (l'ECS ci metterà l'entità).
  `PhysicsWorld` tiene una `BTreeMap<u64, …>`, quindi ogni lettura "di tutti i corpi" esce in
  ordine di id. L'id sta anche nello `user_data` di rapier: corpo = `id`, collider =
  `id | indice_del_collider << 64`.
- **Corpi**: un corpo per id con N collider (`RigidBody` + `[Collider]` + `CollisionLayers`).
  `Static` → `Fixed` di rapier, `Kinematic` → `KinematicPositionBased` (si muove solo con
  `set_kinematic_target`), `Dynamic`. La fisica non ha scala: pose `Pose { translation,
  rotation }`, dimensioni nelle forme; l'ECS riscrive le pose con `write_back`, che tocca solo
  traslazione e rotazione (dei personaggi solo la traslazione, sotto).
- **Step**: `step(dt)` solo quando chiamato, con il `dt` del tick fisso; gravità in
  `PhysicsConfig` (RON). Single-thread, `enhanced-determinism`, mai la feature `parallel`.
- **Visibilità delle modifiche**: aggiunte, rimozioni, teletrasporti e cambi di collider o
  layer entrano nelle strutture delle query allo `step` successivo oppure con `refresh()`, che
  esegue uno step di rapier con `dt = 0` (applica le modifiche senza far passare tempo). Le
  query sono `&self` e pure: non toccano mai il mondo, così una query aggiunta per debug non
  cambia la simulazione. `refresh()` fa parte della sequenza deterministica di chiamate.
  `move_character` lo chiama da sé, perché modifica comunque il mondo.
- **Layer**: sei layer con nome, `World`, `Player`, `Bot`, `Hitbox`, `Trigger`, `Debris`, sui
  bit 0..5 dei gruppi di rapier; in RON sono liste di nomi (`membership: [Player]`). Due
  collider interagiscono se ciascuno ha nel `filter` un layer della `membership` dell'altro
  (modalità AND di rapier). Una query colpisce un collider se la sua `membership` interseca i
  layer della query; l'id escluso opzionale toglie tutti i collider di quel corpo.
- **Ordine e pareggi**: raycast e shapecast valutano ogni candidato del BVH e prendono il minimo
  per (distanza, id, indice del collider); `raycast_all` è ordinato con la stessa chiave;
  `overlap` restituisce id unici in ordine crescente. Il risultato non dipende dalla forma del
  BVH né dall'ordine di inserimento. Input degenere (direzione nulla, valori non finiti) non
  colpisce nulla.
- **Distanze e sensori**: `max_distance = f32::INFINITY` vuol dire "senza limite" in tutte le
  query e nello sparo (internamente `f32::MAX`); distanze negative o NaN non colpiscono nulla.
  Le query vedono solo collider solidi; i sensori (volumi trigger) solo con
  `QueryFilter::with_sensors()`, per esempio un overlap che cerca i trigger. Lo sparo non si
  ferma mai su un sensore. Uno shapecast che parte già compenetrato restituisce distanza 0,
  normale nulla e come punto la posizione di partenza, come un raggio che parte dentro un
  solido (la geometria di penetrazione di parry è una stima, per due sfere nemmeno unitaria).
- **Hitbox fuori da rapier**: `Hitboxes` (sfere, box e capsule con offset locale, nome e
  moltiplicatore di danno) non sono collider. `hitscan` le prova con parry alle pose passate dal
  chiamante (anche interpolate, ADR-0009), quindi non collidono mai con i collider di movimento.
  Il layer `Hitbox` nel filtro di uno sparo dice "prova le hitbox"; `PhysicsWorld::hitscan`
  combina il raycast sul mondo (i muri bloccano) con le hitbox: vince il più vicino, a parità di
  distanza vince il mondo.
- **Character controller**: corpo cinematico con capsula verticale e origine ai piedi; collide
  solo con il layer `World`, mai con sensori né con sé stesso, e restituisce traslazione
  corretta, `grounded` e le normali dei muri toccati (`walls`: superfici non percorribili,
  cioè muri, pendenze oltre il limite e soffitti; mai terreno, rampe o gradini saliti, né lo
  spigolo su cui si atterra), su cui `resolve_move` taglia la velocità (ADR-0041). Il corpo del
  personaggio non ruota mai: l'orientamento è stato del gameplay, nella rotazione dell'entità a
  cui sono solidali le hitbox (ADR-0007); `set_pose` e `set_kinematic_target` ne usano solo la
  traslazione, la sua posa si rilegge con rotazione identità e `write_back` ne copia solo la
  traslazione, così la riscrittura dell'ECS non azzera lo yaw a ogni tick. `update_body` e
  `set_colliders` rifiutano i personaggi (`CharacterBody`): un personaggio dinamico ignorerebbe
  i target cinematici e un'altra forma non corrisponderebbe ai calcoli di step e snap; si
  cambiano con `set_character_controller`, `set_layers` e `set_pose`. Lo scivolamento su muri e
  pendenze è il `KinematicCharacterController` di rapier; step e snap al suolo sono nostri,
  sopra di esso:
  - **step**: passaggio su/lato/giù come Quake e PhysX. L'autostep di rapier misura lo step
    `min_width` più avanti ma avanza solo dello spostamento del tick: a 128 Hz una capsula si
    sposta di pochi centimetri, ricade sullo spigolo e scivola indietro. Come lo `StepMove` di
    Source, il passaggio si tenta ogni volta che a terra lo scivolamento accorcia il moto
    (gradino, spigolo su cui la capsula rotonda sale come su una pendenza, rampa: su una
    pendenza lo scivolamento di rapier conserva solo cos² dello spostamento) e vince solo se va
    più lontano: rampe percorribili e scale si salgono con tutto lo spostamento orizzontale.
    Accetta l'atterraggio su terreno percorribile o sullo spigolo di un piano percorribile
    (sonda poco oltre lo spigolo), mai su una rampa ripida, e mai più in alto di `step_height`
    rispetto ai piedi di inizio tick;
  - **snap al suolo**: i cast verso il basso partono 5 cm sopra la capsula. Lo snap di rapier
    parte dentro la skin e su box grandi l'errore di GJK si accumula tick dopo tick (misurato:
    la capsula affonda di 13 cm in 27 s su un box di 400 m). Lo snap solleva la capsula di al
    più 1 mm per tick e solo da terreno percorribile (per annullare l'errore di GJK), mai da una
    pendenza ripida. A terra la componente verso il basso della traslazione richiesta si ignora
    (ci pensa lo snap) e lo scivolamento può far salire solo lungo una rampa percorribile: le
    piccole spinte lungo la normale che rapier applica a ogni contatto (`normal_nudge_factor`,
    0,1 mm) altrimenti si sommano e, spingendo contro il piede di un pendio di 50-60°, la
    capsula lo risaliva di 1,5 m in 10 s;
  - **muri sfiorati**: un muro a cui la capsula è appoggiata sta dentro la skin, quindi un cast
    verticale (snap, sollevamento e atterraggio dello step) può fermarsi su di esso anche se non
    blocca un moto verticale. Se la normale colpita è quasi perpendicolare al cast (entro 3°),
    il cast si ripete una skin più in là dal muro (due volte in un angolo). Prima i piedi
    oscillavano di 3-7 mm contro muri e angoli, e una scala percorsa stando addosso a un muro
    richiedeva 2,5 volte il tempo, con un centinaio di tick in aria.
- **Forme grandi**: le shape cast del controller (GJK) perdono precisione sui pezzi grandi.
  Misurato correndo per tutta la lunghezza di un pavimento: un box o un trimesh di 400 m di lato
  sbaglia di meno di 0,1 mm; di 800 m i piedi affondano fino a 30 cm (19 cm sul trimesh); di
  2000 m fino a 20 cm, con tick senza suolo. `Collider::validate` dà un warning (non un errore)
  per ogni pezzo oltre `MAX_PRECISE_SIZE` = 200 m di lato (box, hull, singolo triangolo di un
  trimesh, sfera, capsula): metà della misura risultata precisa, così la geometria del livello
  si divide presto.
- **Debug**: wireframe di collider e hitbox in `ferro_core::DebugLines`, in ordine di id, con un
  colore per tipo di corpo (statico, dinamico, cinematico, sensore, hitbox).

## Alternative considerate

- Hitbox come sensori nel layer `Hitbox` dentro rapier: per provarle nelle pose interpolate
  andrebbero spostate prima di ogni sparo e rimesse a posto, con il BVH da aggiornare; più codice
  e più rischio per il determinismo.
- Query che applicano da sole le modifiche in sospeso (`&mut self`): comode, ma una query di
  debug cambierebbe lo stato interno di rapier e quindi la simulazione.
- Aggiornare il BVH a ogni modifica (`set_aabb`): costo per chiamata e dipendenza da dettagli
  interni di rapier.
- `cast_ray`/`cast_shape` di rapier per il risultato più vicino: a parità di distanza vince
  l'ordine di visita del BVH, che dipende dalla storia degli inserimenti.
- `autostep` e `snap_to_ground` di rapier così come sono: con una capsula a 128 Hz non salgono
  gli step e affondano nei box grandi (sopra). Un cilindro o un box al posto della capsula fanno
  funzionare l'autostep, ma la capsula scorre meglio sugli spigoli ed è la forma richiesta.

## Conseguenze

- L'integrazione ECS (fase `Physics`, design §4) sincronizza i componenti con il mondo, chiama
  `step(dt)` e riscrive le pose in ordine di id con `write_back`; i sistemi di gameplay
  interrogano il mondo dello step precedente. Le entità con `CharacterController` diventano
  personaggi (`add_character`), mai corpi con `RigidBody` + `Collider`.
- Test: determinismo (stesso setup due volte, hash xxh3 delle pose a ogni tick), scenario
  "cammina, salta, si ferma contro un muro", ordinamento delle query, hitscan testa/corpo,
  filtri di layer.
