# ADR-0041: Modello di movimento del giocatore e valori di default

- Stato: Accettata
- Data: 2026-11-28
- Milestone: M5
- Precisata da: [ADR-0042](0042-fisica-ecs.md) (`MovementParams` per personaggio, intento di movimento `MoveIntent`)

## Contesto

Il design (§8) vuole i parametri di movimento (accelerazione, attrito, velocità di corsa e di
camminata, counter-strafe) in RON e un character controller cinematico con step, pendenze e snap
al suolo. Il feel finale lo tara l'utente sul suo PC (M9, ADR-0006), ma serve un punto di
partenza che ricordi Valorant e CS2 e che sia verificabile con test unitari.

## Decisione

- **Modello Quake/Source** (quello di CS2), come funzioni pure in `ferro_physics::movement`:
  attrito a terra con `stop_speed`, accelerazione a terra (`accelerate`), accelerazione in aria
  con tetto sulla velocità desiderata (`air_accelerate`), salto come velocità verticale
  istantanea, gravità propria del giocatore (distinta da quella del mondo, che vale per i corpi
  dinamici).
- **Counter-strafe**: a terra, con l'input opposto alla velocità, la componente che nel tick si
  invertirebbe viene azzerata: ci si ferma esattamente a zero per almeno un tick, poi si accelera
  nell'altro verso. Disattivabile (`counter_strafe_stop: false` = Source puro).
- **Un tick**: `plan_velocity` (input → velocità) → `PhysicsWorld::move_character` con
  `velocità · dt` (collisioni, step, snap) → `resolve_move`, che toglie alla velocità la parte
  che entra nei muri toccati dal movimento (`CharacterMove::walls`), come `ClipVelocity` di
  Source; con più piani scivola lungo uno solo se così non entra negli altri, altrimenti
  lungo lo spigolo di due, altrimenti si ferma (`PM_SlideMove` di Quake). Terreno, rampe e
  gradini non tolgono mai velocità. A terra conta solo la velocità orizzontale e ogni muro
  vale come verticale (come Unreal: una pendenza ripida non si sale, sotto un soffitto che
  scende non si passa); in aria valgono le normali vere: si scivola lungo i pendii ripidi e il
  soffitto ferma la salita. Si è "a terra" solo se il controller tocca il suolo e la velocità
  verticale non è positiva (come `CategorizePosition`): il primo tick di un salto non viene
  riassorbito dal suolo; un atterraggio conserva la velocità orizzontale e azzera la
  verticale.
- **Valori di default** (metri, secondi). Le costanti adimensionali di CS2 si usano così come
  sono; le velocità in unità di CS2 si convertono in proporzione alla velocità di corsa (250
  unità/s con il coltello) o con 1 unità = 1,905 cm:

| Parametro | Default | Origine |
|-----------|---------|---------|
| `run_speed` | 6,75 m/s | corsa con il coltello in Valorant (misura della community) |
| `walk_speed` | 3,51 m/s | 52 % della corsa, il rapporto della camminata di CS2 |
| `ground_acceleration` | 5,5 | `sv_accelerate` di CS2 (Δv per tick = a · v_max · dt) |
| `friction` | 5,2 1/s | `sv_friction` di CS2 |
| `stop_speed` | 2,16 m/s | `sv_stopspeed` 80 su 250 unità/s (0,32 della corsa) |
| `air_acceleration` | 12 | `sv_airaccelerate` di CS2 |
| `air_speed_cap` | 0,81 m/s | tetto di 30 su 250 unità/s in aria (0,12 della corsa) |
| `jump_velocity` | 5,75 m/s | `sv_jump_impulse` 301,99 unità/s a 1,905 cm/unità |
| `gravity` | 15,24 m/s² | `sv_gravity` 800 unità/s²; salto di 1,06 m, 0,75 s in aria |
| `counter_strafe_stop` | `true` | arresto netto al counter-strafe |

- **Character controller** (`CharacterController`): raggio 0,3 m (metà larghezza di 32 unità di
  CS2), altezza 1,8 m (testa all'altezza reale, design §12), step 0,35 m (18 unità), pendenza
  massima 45° (CS2 accetta normali con y ≥ 0,7), snap al suolo 0,35 m (come `StayOnGround`, che
  scende di uno step), skin 0,01 m. L'origine del corpo è ai piedi e la capsula galleggia di
  `skin` sopra: un personaggio fermo sul pavimento ha l'origine esattamente sul pavimento.
- Misurati a 128 Hz (test unitari): dalla corsa piena il counter-strafe ferma in 16 tick
  (0,125 s), il rilascio dei tasti in 53 tick (0,41 s); da fermi si arriva al 95 % della corsa
  in 57 tick (0,45 s).
- Misurati con l'intera pipeline del tick (test `ramps_and_stairs`): camminando (3,51 m/s) e
  correndo (6,75 m/s), rampe di 20° e 40° e una scala di 8 gradini da 0,2 × 0,3 m si salgono e
  si scendono nel tempo del piano, senza tick in aria, anche stando addosso a un muro laterale;
  pendenze oltre i 45° fermano il giocatore al loro piede, a velocità zero.

## Alternative considerate

- Accelerazione e decelerazione lineari alla Unreal (il `CharacterMovement` di Valorant):
  parametri non pubblici; il modello Source ha costanti note, documentate e riproducibili.
- Gravità del mondo (9,81 m/s²) anche per il giocatore: salto lento e "fluttuante"; i tactical
  shooter usano una gravità più alta.
- Counter-strafe solo come effetto naturale dell'accelerazione (Source puro): la velocità salta
  oltre lo zero e il tick "fermo" non è garantito, male per un trainer che misura il primo colpo.
- Velocità orizzontale = spostamento reale / `dt` ogni volta che il moto si accorcia (era la
  prima versione, ed è ciò che fa Unreal): ogni accorciamento che non viene da un muro si somma
  tick dopo tick. Su una rampa lo scivolamento di rapier conserva solo cos² del moto, e su uno
  spigolo la capsula sale come su una pendenza: rampe da 20° si salivano a 0,45 m/s, rampe da
  40° e scale da 0,2 m non si salivano affatto. Il taglio contro le normali dei muri non dipende
  da come il controller ha seguito il terreno, e ferma subito anche contro un muro raggiunto a
  metà tick.

## Conseguenze

- `MovementParams` e `CharacterController` sono RON con `deny_unknown_fields` e default per
  campo; `validate()` restituisce diagnostiche con campo, atteso e trovato.
- Ogni funzione del modello ha test unitari; lo scenario "cammina, salta, si ferma contro un
  muro" usa controller e modello insieme. La taratura definitiva arriva dai feedback di M9.
