# ADR-0173: Statistiche del trainer — visibilità, reazione, precisione, storico e valori dell'HUD

- Stato: Accettata
- Data: 2026-11-29
- Milestone: M9
- Precisata da: [ADR-0176](0176-agganci-dei-giochi-per-il-gioco-in-finestra.md) (lo storico scritto dal runner
  con l'aggancio `output`), [ADR-0178](0178-hud-menu-e-risultati-del-trainer.md) (bandierine sempre
  presenti fra i valori dell'HUD, `feedback.*`)
- Precisa: [ADR-0172](0172-sessioni-round-difficolta-e-mappa.md) (le statistiche negli eventi dei round e in un componente accanto allo stato della sessione)

## Contesto

Il design (§12) vuole per il trainer "tempo di reazione, tempo per uccidere, precisione del primo
colpo, errore di posizionamento del mirino rispetto alla testa al momento del peek, storico per
sessione in JSON". ADR-0172 ha rimandato le statistiche alla seconda fase di M9, "negli stessi
eventi e in un componente accanto allo stato". Le statistiche si calcolano nella simulazione e
solo dallo stato simulato (design §4): due esecuzioni con lo stesso input danno gli stessi
numeri, su ogni piattaforma, e un replay li ricalcola uguali. Restano da decidere: quando la
testa del bot è "visibile" al giocatore, da quale istante parte una reazione e quale sparo è il
primo, dove stanno i valori di un round e quelli della sessione, come si scrive lo storico senza
che la simulazione legga l'orologio o scriva file, e quali valori legge l'HUD.

## Decisione

**Visibilità.** La testa del bot di un round in corso è visibile al giocatore nel tick T se, con
bot e giocatore vivi:

- c'è **linea di vista** (`clear_line`, solo layer `World`) dall'occhio del giocatore (i piedi più
  `Hitscan::eye_height`, alla posa di inizio tick) al centro della hitbox `head` alla posa del
  tick, dopo il moto del bot: è lo stesso segmento con cui il bot vede il giocatore (ADR-0171),
  quindi i due si vedono nello stesso tick;
- la testa è **nel campo visivo**: nello spazio della visuale (`ViewAngles` dopo l'input del
  tick, −Z avanti) sta davanti all'occhio e dentro il frustum del FOV della sessione con rapporto
  16:9 (`|x| ≤ z·tan(H/2)`, `|y| ≤ z·tan(V/2)`).

Il FOV è `SessionPlan.fov` (un `FovSetting` come quello delle impostazioni, ADR-0174; default
`Valorant`, 103° orizzontali a 16:9), non quello delle impostazioni del giocatore: le
impostazioni non sono stato simulato, e un hash fissato o un replay non devono dipendere da un
file personale. Un giocatore con un altro FOV vede diversamente solo ai bordi dello schermo, dove
nessuno tiene un angolo. Tangenti e angoli si calcolano con `libm`.

**Misure di un round** (`RoundStats`), nel sistema `trainer_stats` (fase `Gameplay`, dopo
`bot_fire`, prima di `trainer_round_end`), che a ogni tick del round prima conta gli spari del
tick e poi guarda la visibilità:

| Campo | Significato |
|-------|-------------|
| `visible_at` | V, il primo tick del round con la testa visibile |
| `placement_error_deg` | nel tick V, l'angolo in gradi fra la direzione della visuale e quella occhio→testa (`atan2(|f × d|, f · d)`) |
| `shots`, `hits`, `headshots` | gli spari del giocatore nel round, quelli che hanno colpito il bot (qualsiasi hitbox) e quelli alla testa |
| `first_shot` | il primo sparo di un tick dopo V: `tick`, `at` (frazione del tick della pressione) e `part` (la hitbox del bot colpita, `null` se ha mancato il bot) |
| `reaction_ms` | da V al primo sparo: `(S − V + at) × 1000 / Hz` |
| `time_to_kill_ms` | da V allo sparo che uccide il bot (un `Kill` del giocatore nel tick K): `(K − V + at) × 1000 / Hz`, con la frazione dello sparo del giocatore sul bot in quel tick |

Un bot spara al tick V + `reaction_ticks` (ADR-0171): misurare il giocatore dallo stesso V rende
confrontabili i due tempi (a parità di reazione vince il giocatore, i cui spari si risolvono
prima nel tick, ADR-0170). Gli spari del tick V o di prima (pre-fire, prima che la testa si
vedesse) contano in `shots` e `hits` ma non sono il primo colpo. Senza V non ci sono reazione,
tempo per uccidere né errore del mirino; un bot ucciso prima di V non ha tempo per uccidere.
Gli spari fra un round e l'altro non contano. Tempi in millisecondi come `f32`, calcolati in
`f64`: 20 tick a 128 Hz sono esattamente 156,25 ms.

**Dove stanno.**

- `RoundResult` (nei `results` di `SessionState`) e l'evento `RoundEnded` ricevono `stats`, le
  misure del round; `RoundEnded` anche `peek`.
- `SessionStats`, componente registrato **sull'entità della sessione** accanto a `SessionState`:
  `current` (le misure del round in corso, o dell'ultimo finché non ne parte un altro) e
  `summary` (`StatsSummary`): round, spari, colpi, colpi alla testa, `accuracy` (colpi su spari,
  in %), `first_shot_accuracy` (primi colpi a segno su primi colpi, in %), `headshot_rate` (colpi
  alla testa su colpi, in %), medie di `reaction_ms`, `time_to_kill_ms` e
  `placement_error_deg` sui round che li hanno. Il riepilogo si ricalcola a ogni fine round dai
  risultati, in ordine, con somme in `f64`: esatto e indipendente da come ci si è arrivati.
- `SessionEnded` riceve `stats`, il riepilogo finale.

Il compito parlava di una risorsa: sull'entità della sessione il riepilogo lo leggono gli scenari
(`At(entity: "session", check: "SessionStats.summary.reaction_ms == 156.25")`) e l'HUD, come lo
stato della sessione (ADR-0172).

**Storico in JSON.** `SessionSummary::of(world, session)` raccoglie dallo stato simulato il
riepilogo di una sessione: nome dell'entità, tick rate, fase, durata, il preset usato (i valori
dopo i valori liberi), ogni round con l'angolo per nome, il peek, l'esito, i tick e le misure, i
totali e il riepilogo. `SessionSummary::write(path)` lo scrive in JSON leggibile (LF, newline
finale). Lo chiama chi esegue il gioco, alla fine della sessione (`SessionEnded`): il runner con
finestra, uno strumento o un test, che sceglie il nome del file, anche con data e ora. La
simulazione non legge l'orologio e non scrive file. Oggi lo chiamano solo i test: i runner
generici (`ferro sim`, `ferro scenario`, poi `ferro run`) non conoscono i tipi del trainer, e un
`Game` non ha un aggancio per scrivere i suoi file alla fine di un'esecuzione (richiesta sotto).

**Valori dell'HUD.** `hud::values(world)` restituisce un `ferro_ui::Values` (chiave → numero,
testo o booleano, ADR-0080) letto dallo stato simulato, mai scritto: il gioco in finestra lo
passa al layout a ogni frame. La sessione è la prima entità con `SessionState`, il giocatore
quello della sessione (senza sessione il primo `InputControlled`), l'arma il suo figlio con
`Weapon`. Una chiave senza valore (niente sessione, nessuna reazione misurata, una riserva
infinita) manca, e l'HUD mostra `--`. Ogni chiave ha sempre lo stesso tipo di valore, qualunque
sia il contenuto: `hud::KEYS` le elenca con il tipo (`ValueKind`: `Number`, `Text`, `Bool`) e
`hud::kind_of` lo dà per nome, così l'HUD sa se una chiave va in un numero formattato, in una
barra o in un testo. Le chiavi:

| Chiave | Valore |
|--------|--------|
| `session.phase` | `waiting`, `live`, `finished` |
| `session.round`, `session.rounds` | il round in corso o l'ultimo; i round di una sessione `Rounds(n)` |
| `session.time_left` | secondi che restano a una sessione `Seconds(s)` |
| `session.round_time_left` | secondi che restano al round in corso |
| `session.next_round_in` | secondi al prossimo round, fra un round e l'altro |
| `session.kills`, `session.deaths`, `session.timeouts` | i round finiti così |
| `player.health`, `player.health_max`, `player.alive` | la salute del giocatore |
| `weapon.ammo`, `weapon.magazine`, `weapon.reserve`, `weapon.reloading` | l'arma (numeri; `reloading` booleano); `reserve` manca per una riserva infinita |
| `weapon.reserve_infinite` | booleano: la riserva è infinita (l'HUD mostra `∞`) |
| `round.visible` | la testa si è vista nel round |
| `round.reaction_ms`, `round.time_to_kill_ms`, `round.placement_error_deg` | le misure del round |
| `round.first_shot` | la parte colpita dal primo colpo (`head`, `body`, `legs`) o `miss` |
| `round.peek`, `round.outcome` | il peek del round; l'esito dell'ultimo round finito |
| `stats.rounds`, `stats.shots`, `stats.hits`, `stats.headshots` | i totali della sessione |
| `stats.accuracy`, `stats.first_shot_accuracy`, `stats.headshot_rate` | in % |
| `stats.reaction_ms`, `stats.time_to_kill_ms`, `stats.placement_error_deg` | le medie |

## Alternative considerate

- **Visibilità con la sola linea di vista**: una testa alle spalle del giocatore sarebbe "vista" e
  la reazione partirebbe prima che il giocatore possa vederla.
- **Visibilità di una parte qualsiasi della testa o del corpo**: più fedele per un bordo appena
  scoperto, ma servono più raggi e la misura dipende dalla forma del bot; il centro della testa è
  il punto da cui il bot vede e il punto che il mirino deve raggiungere.
- **Visibilità in `PostUpdate`, con la posa del giocatore dopo la fisica**: l'occhio sarebbe
  aggiornato di un tick, ma bot e giocatore non si vedrebbero più nello stesso tick, e la fine del
  round (in `Gameplay`) userebbe le misure del tick prima.
- **FOV dalle impostazioni del giocatore**: lo stato simulato dipenderebbe da un file personale;
  i replay e gli hash dei test cambierebbero con il FOV di chi gioca.
- **Reazione da V + 1** (la fine del tick V, quando lo stato si può disegnare): una latenza di un
  tick uguale in ogni misura, e un tempo non confrontabile con la reazione dei bot.
- **Il primo sparo del round, anche prima di V**: un pre-fire darebbe una reazione negativa.
- **Statistiche in una risorsa**: gli scenari leggono solo entità con nome; con più sessioni nella
  scena (ADR-0172) ognuna ha le sue.
- **Medie aggiornate a ogni round** (media mobile): l'arrotondamento dipenderebbe dalla storia;
  ricalcolarle dai risultati costa poco ed è esatto.
- **Storico scritto da un sistema** a fine sessione: un sistema che scrive file e sceglie un nome
  con la data romperebbe il determinismo; chi esegue sa dove e come chiamarlo.
- **Valori dell'HUD come chiavi generiche `entità.Componente.campo`**: l'HUD le può già leggere
  dallo stato, ma medie e percentuali si calcolano, e nomi stabili (`stats.accuracy`, l'esempio
  del design) non cambiano se cambia un componente.

## Conseguenze

- Nuovo sistema `trainer_stats` (`Gameplay`, dopo `bot_fire`); nuovo componente `SessionStats`;
  `RoundResult`, `RoundEnded` e `SessionEnded` cambiano forma; `SessionPlan` riceve `fov` e
  `SessionState` riceve `ended` (l'ultimo tick di una sessione finita, per lo storico). Gli
  hash delle sessioni cambiano (tests/session.rs); quelli di `range_a` e del percorso del
  controller FPS no, perché lì non c'è una sessione.
- La crate del trainer dipende da `ferro_ui` (i valori dell'HUD e il mirino, ADR-0174), `libm`,
  `serde_json` e `thiserror`.
- Richiesta all'engine (`ferro_app`, CLI): un aggancio del `Game` chiamato alla fine di
  un'esecuzione (o a ogni `SessionEnded`) con `&World` e la cartella di output, dove il gioco
  scrive i suoi file e il runner sceglie il nome (`ferro sim --out`, `ferro scenario --out`, il
  runner con finestra). Finché manca, nessun comando scrive lo storico JSON: lo producono
  `SessionSummary::of` e `write`, chiamati dai test (`tests/session.rs`).
- Test: unitari della visibilità (davanti, dietro, fuori dal frustum, muro in mezzo), dell'errore
  del mirino, dei tempi, del riepilogo e dei valori dell'HUD; gli scenari con input scriptato
  (reazione ed errore del mirino noti per costruzione); il riepilogo JSON di una sessione intera.
