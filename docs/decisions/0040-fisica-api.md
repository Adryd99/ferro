# ADR-0040: API di `ferro_physics` — corpi per id, query deterministiche, hitbox fuori da rapier

- Stato: Accettata
- Data: 2026-11-28
- Milestone: M5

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
  rotation }`, dimensioni nelle forme; l'ECS riscrive solo traslazione e rotazione.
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
- **Hitbox fuori da rapier**: `Hitboxes` (sfere, box e capsule con offset locale, nome e
  moltiplicatore di danno) non sono collider. `hitscan` le prova con parry alle pose passate dal
  chiamante (anche interpolate, ADR-0009), quindi non collidono mai con i collider di movimento.
  Il layer `Hitbox` nel filtro di uno sparo dice "prova le hitbox"; `PhysicsWorld::hitscan`
  combina il raycast sul mondo (i muri bloccano) con le hitbox: vince il più vicino, a parità di
  distanza vince il mondo.
- **Character controller**: corpo cinematico con capsula verticale e origine ai piedi; il
  controller di rapier (step, pendenza massima, snap al suolo, skin) collide solo con il layer
  `World`, mai con sensori né con sé stesso, e restituisce traslazione corretta e `grounded`.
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

## Conseguenze

- L'integrazione ECS (fase `Physics`, design §4) sincronizza i componenti con il mondo, chiama
  `step(dt)` e riscrive le pose in ordine di id; i sistemi di gameplay interrogano il mondo dello
  step precedente.
- Test: determinismo (stesso setup due volte, hash xxh3 delle pose a ogni tick), scenario
  "cammina, salta, si ferma contro un muro", ordinamento delle query, hitscan testa/corpo,
  filtri di layer.
