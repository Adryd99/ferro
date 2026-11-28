# ADR-0042: Fisica nell'ECS — componenti, risorsa `PhysicsWorld`, sistemi e ripristino

- Stato: Accettata
- Data: 2026-11-28
- Milestone: M5

## Contesto

ADR-0040 ha fissato l'API di `ferro_physics` per id `u64` e ha lasciato all'integrazione con
l'ECS il legame fra entità e corpi; ADR-0041 ha fissato il modello di movimento. Il design (§4,
§8) vuole i componenti `RigidBody`, `Collider` e `CollisionLayers`, lo step nella fase `Physics`
seguito dalla copia delle trasformazioni nell'ECS e, come DoD di M5 (§11), lo scenario "il
giocatore cammina, salta, si ferma contro un muro" e il test di determinismo con la fisica.
Restano da decidere: quali componenti esistono e quando un'entità diventa un corpo o un
personaggio; dove stanno i parametri e l'intento di movimento; come si riconosce un cambiamento
(l'ECS non ha change detection); cosa succede al mondo di rapier, che non fa parte dello stato
hashato, quando un mondo si ricarica da uno snapshot (M2); dove gira il disegno di debug; come il
gameplay interroga la fisica per entità.

## Decisione

**Componenti.** `ferro_physics::ecs::register` li registra, quindi sono stato simulato
(snapshot, hash e JSON Schema, ADR-0011). Sono i tipi di ADR-0040 e ADR-0041 con il derive
`Component`, più `MoveIntent` e `BodyVelocity`:

| Componente | Ruolo |
|------------|-------|
| `RigidBody` | tipo di corpo e opzioni; facoltativo: un'entità con `Collider` e senza `RigidBody` è statica |
| `Collider` | **uno per entità**, per esempio `"Collider": (shape: Box(half_extents: (1, 1, 1)))` |
| `CollisionLayers` | facoltativo: senza, `world()` per i corpi e `player()` per i personaggi |
| `Hitboxes` | volumi di danno, mai dentro rapier (ADR-0040) |
| `CharacterController` | fa dell'entità un personaggio; `RigidBody` e `Collider` sulla stessa entità si ignorano (ADR-0040) |
| `MovementParams` | **per personaggio**, facoltativo: senza, i default di ADR-0041 |
| `MoveIntent` | intento del tick: `forward` e `right` in [-1, 1], `jump`, `crouch`, `walk`, `yaw_degrees` |
| `MoveState` | velocità e `grounded` del personaggio; il sistema lo aggiunge se manca |
| `BodyVelocity` | velocità lineare e angolare di un corpo dinamico; il sistema lo aggiunge se manca |

`PhysicsConfig` (gravità dei corpi dinamici) è una risorsa registrata.

- Un'entità ha un corpo se ha `Transform` e `Collider`, un personaggio se ha `Transform` e
  `CharacterController`; senza `Transform` non c'è corpo, e `RigidBody` da solo non ne crea uno.
  La scala del `Transform` non entra nella fisica: le dimensioni stanno nelle forme (ADR-0040).
- `MoveIntent` lo scrive a ogni tick chi guida il personaggio: il ponte dell'input in
  `ferro_app` (`ferro_input` e `ferro_physics` sono dello stesso strato e non si conoscono,
  ADR-0005) o il gameplay dei bot. `jump` vuol dire "salto chiesto in questo tick"; `yaw_degrees`
  orienta la direzione voluta con la convenzione di `Transform::from_yaw_degrees`. `crouch` si
  trasporta ma nel modello v1 non ha effetto: ADR-0041 non prevede l'accovacciamento, che
  arriverà con velocità, capsula e hitbox propri quando servirà al trainer. Senza `MoveIntent`
  un personaggio sta fermo (non cade nemmeno): un bot immobile ha un intento vuoto.
- L'orientamento di un personaggio resta stato del gameplay, nella rotazione del suo
  `Transform` (ADR-0040): la fisica non la scrive mai.

**Identità.** L'id di un corpo è `index << 32 | generation` della sua entità (`body_id`,
`body_entity`): biiettivo, senza tabelle, uguale in ogni esecuzione e dopo un ripristino; gli id
crescenti sono l'ordine delle entità (ADR-0010), quindi tutto ciò che la fisica elenca per id
esce in ordine di entità. Un handle stantio ha un id diverso da quello dell'entità che riusa lo
slot.

**`PhysicsWorld` è una risorsa non registrata.** È stato derivato: si ricostruisce dai
componenti e non entra mai negli snapshot né negli hash. Oltre al mondo di rapier contiene la
memoria della sincronizzazione (per ogni corpo i componenti applicati, i layer, la posa applicata
o riscritta per ultima e la velocità) e i problemi aperti; un `PhysicsWorld` nuovo, o la sua
assenza, non ha memoria, e la sincronizzazione ricrea tutti i corpi. I corpi di questa risorsa
appartengono alla sincronizzazione: il gameplay li legge con le query e li cambia attraverso i
componenti.

**Sistemi** (`ferro_physics::ecs::SYSTEMS`: nome, fase di `ferro_app` per nome e
`fn(&mut World)`), in quest'ordine:

1. `physics_sync` (`Physics`): applica la gravità di `PhysicsConfig` (una gravità non finita
   si ignora: la segnala la validazione dei contenuti); rimuove i corpi delle entità sparite o
   che non ne vogliono più uno; poi, in ordine di entità, crea i corpi nuovi e applica i
   cambiamenti confrontando i componenti con quelli applicati l'ultima volta (`PartialEq`):
   `Collider` con `set_colliders`, `RigidBody` con `update_body`, `CollisionLayers` con
   `set_layers`, `CharacterController` con `set_character_controller`; il passaggio fra corpo e
   personaggio rimuove e ricrea. Un `Transform` diverso dalla posa applicata o riscritta per
   ultima è un intervento del gameplay: teletrasporto (`set_pose`) per i corpi statici e
   dinamici, della sola traslazione per i personaggi, **target cinematico** per i corpi
   cinematici, che così seguono il loro `Transform` e spingono i dinamici lungo il percorso. Un
   `BodyVelocity` cambiato dal gameplay si applica al corpo dinamico. Se manca, crea la risorsa
   `PhysicsWorld` con la gravità di `PhysicsConfig`.
2. `physics_characters` (`Physics`): per le entità con `CharacterController` e `MoveIntent`, in
   ordine di entità, `plan_velocity` → `move_character` → `resolve_move` con `MovementParams` (o
   i default) e `MoveState` (ADR-0041).
3. `physics_step` (`Physics`): `step(dt)` con il `dt` di `SimTime`.
4. `physics_write_back` (`Physics`): in ordine di entità, la posa dei corpi dinamici e
   cinematici nel `Transform` (traslazione e rotazione; la scala resta) e la velocità dei
   dinamici in `BodyVelocity`; dei personaggi solo la traslazione (ADR-0040). I corpi statici
   non si muovono da soli e non si riscrivono.
5. `physics_debug_draw` (`Extract`): se la risorsa non registrata `PhysicsDebug` lo chiede
   (`colliders`, `hitboxes`), aggiunge a `DebugLines` i wireframe dei collider (in ordine di id)
   e delle hitbox (in ordine di entità, alla posa del `Transform`). Sta in `Extract` perché gira
   solo quando l'app disegna, cioè quando le righe servono, e non scrive stato simulato
   (ADR-0007, ADR-0013). Svuotare `DebugLines` una volta per frame spetta all'app, che possiede
   il frame.

Tempi: i sistemi di `Gameplay` interrogano il mondo dello step precedente (ADR-0040); un
componente cambiato nel tick N entra nel mondo fisico con il `physics_sync` dello stesso tick;
un'entità creata da un comando nel tick N (applicato in `Commands`) ha il suo corpo dal tick
N + 1.

**Componenti non validi.** Un corpo che non si può creare o cambiare (un valore fuori regola,
per esempio scritto con `set_field`) lascia l'entità senza corpo o con quello di prima; il
problema resta in `PhysicsWorld::issues()` (entità, sistema, errore con il campo) e va nel log
come warning solo quando compare o cambia. La sincronizzazione riprova a ogni tick: le funzioni
di ADR-0040 validano prima di toccare rapier, quindi un tentativo fallito non cambia nulla ed è
deterministico.

**Query del gameplay** (`ferro_physics::ecs`): `raycast`, `raycast_all`, `shapecast`, `overlap`
e `hitscan` prendono `&World`, usano la risorsa e restituiscono entità; il tiratore si esclude
con `QueryFilter::excluding_entity`. `hitscan` prova le `Hitboxes` delle entità alle pose date
dal chiamante (quelle interpolate del clic, ADR-0009); `hitscan_at_transforms` usa le pose
correnti dei `Transform`.

**Ripristino da snapshot.** Un mondo ricaricato non ha `PhysicsWorld` (o ne ha uno vuoto): il
primo `physics_sync` ricrea tutti i corpi dai componenti, in ordine di entità.

- Corpi statici, cinematici e personaggi continuano identici: la loro posa è nel `Transform`, il
  target cinematico viene dal `Transform`, lo stato del personaggio è in `MoveState`, e il
  controller legge solo pose e forme. Il test di ripristino lo verifica hash per hash per 400
  tick dopo uno snapshot preso a terra e per 490 dopo uno preso a metà salto, con una porta
  cinematica in movimento e spawn e despawn prima e dopo lo snapshot. Due eccezioni note,
  assenti dalle scene del trainer: un corpo cinematico del layer `World` che si
  muove a contatto con un personaggio (rapier trascina il personaggio con la velocità del corpo,
  che il `refresh()` del primo tick azzera, come in ogni tick con cambi strutturali, ADR-0040) e
  due superfici colpite dalle cast interne del controller di rapier alla stessa identica distanza
  con normali diverse (rapier sceglie nell'ordine del BVH, che dopo una ricostruzione è un
  altro; le query di Ferro invece non dipendono dal BVH).
- Corpi dinamici: si conservano posa (`Transform`), velocità (`BodyVelocity`) e opzioni
  (`RigidBody`); si perdono il warm start del solver (gli impulsi accumulati dei contatti), i
  manifold e lo stato della narrow phase, il sonno e le isole. Dopo un ripristino continuano in
  modo fisicamente plausibile, non identico bit per bit: misurato, un corpo in volo (senza
  contatti) resta identico, una cassa ferma sul pavimento si scosta di meno di 5 mm in un
  secondo.
- Il trainer non ha bisogno di corpi dinamici nella simulazione: bossoli e detriti sono solo
  visivi (ADR-0007), i bot sono personaggi e il livello è statico. Le sue scene si ricaricano
  quindi identiche (DoD di M2).

## Alternative considerate

- **Un componente con una lista di collider**: corpi composti in un'entità sola, ma la forma
  nel prefab diventa una lista e il trainer non ha corpi composti (un pezzo di livello per
  entità, o un `TriMesh`, bastano). Se serviranno: una lista o entità figlie con la gerarchia di
  M2.
- **`MovementParams` come risorsa**: una taratura sola per tutti; i bot non potrebbero muoversi
  in modo diverso dal giocatore.
- **Registrare il `PhysicsWorld` o mettere lo stato di rapier nello snapshot** (feature
  `serde-serialize`): lo snapshot diventerebbe binario e illeggibile, legato agli interni di
  rapier e molto più grande, e servirebbe solo ai corpi dinamici, che il trainer non usa. Resta
  la strada per un gioco che li voglia ricaricare identici, come file a parte e non hashato.
- **Change detection con contatori di modifica nell'ECS**: `ferro_ecs` non ce l'ha e
  aggiungerla cambierebbe le API di tutte le onde; confrontare i valori costa poco alla scala
  del trainer.
- **Tabella entità ↔ id**: altro stato da tenere allineato e non stabile dopo un ripristino;
  `generation << 32 | index` non seguirebbe l'ordine delle entità.
- **Teletrasporto anche per i cinematici**: un corpo cinematico spostato dal gameplay non
  spingerebbe i dinamici né trascinerebbe i personaggi.
- **Velocità dei cinematici in `BodyVelocity`**: rapier ignora `set_linvel` sui cinematici a
  posizione e il `refresh()` la azzera comunque; deriva dai target.
- **Disegno di debug in `PostUpdate`**: girerebbe anche in headless, dove nessuno disegna.
- **Errori della sincronizzazione come eventi**: entrerebbero nel log eventi e nel contatore
  degli eventi, cioè nello stato; un errore di contenuto non è un evento di gioco, e la
  diagnostica resta interrogabile dalla risorsa e dal log.

## Conseguenze

- `ferro_physics` dipende da `ferro_ecs` (strato 1 sotto il 3, ADR-0005) e da `tracing` per i
  warning.
- Collegamento in `ferro_app` (onda successiva): `register` fra le registrazioni, i sistemi di
  `SYSTEMS` nell'ordine dato con la fase convertita dal nome (`Phase::name`), e il ponte
  dell'input che scrive `MoveIntent` nella fase `Input`.
- Test: lo scenario della DoD di M5 sull'ECS, identico bit per bit allo stesso scenario
  sull'API per id; il determinismo con cambi strutturali a metà esecuzione (despawn, spawn,
  teletrasporto, cambio di layer, di collider e di controller) con gli hash stampati per il
  confronto fra Windows e WSL, risultati uguali (1200 tick: hash finale `e923e845eb5cf565`,
  catena `abbc5829de3441c6`); il ripristino da snapshot con hash identici tick per tick; uno
  sparo sulla testa di un bot; query, sincronizzazione e disegno di debug.
