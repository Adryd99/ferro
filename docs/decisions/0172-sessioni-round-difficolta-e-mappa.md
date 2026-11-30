# ADR-0172: Sessioni, round e difficoltà del trainer; la mappa blockout

- Stato: Accettata
- Data: 2026-11-29
- Milestone: M9
- Precisata da: [ADR-0173](0173-statistiche-del-trainer.md) (statistiche dei round e della sessione, `SessionStats`, `SessionPlan.fov`), [ADR-0175](0175-drill-e-scenari-del-trainer.md) (drill di un angolo per gli scenari)
- Precisata da: [ADR-0180](0180-bot-e-giocatore-morti.md) (il round rimette in piedi il bot caduto, con hitbox ed evidenziazione)

## Contesto

Il design (§12) vuole difficoltà a preset (facile, medio, difficile, pro) con valori liberi in
RON, statistiche per sessione e una mappa blockout modulare di corridoi e angoli tipici (angolo
stretto, largo, doppio, box) con materiali stilizzati. Servono una sessione fatta di round, la
macchina a stati di un round come stato simulato (snapshot e hash, ADR-0011), i preset con i
valori che li sovrascrivono campo per campo, e la mappa con angoli e partenze del giocatore.
ADR-0170 porta i file di gioco nel mondo come prefab; ADR-0171 definisce angoli e bot.

## Decisione

**Preset di difficoltà** (`content/difficulty/{easy,medium,hard,pro}.ron`): prefab con il
componente `Difficulty`, tutti i campi scritti nel file:

| Campo | Significato |
|-------|-------------|
| `reaction_ms` | `(min, max)`: tempo di reazione del bot, estratto a ogni round |
| `accuracy` | probabilità che uno sparo del bot colpisca, in [0, 1] |
| `peek_speed` | velocità del bot quando esce e rientra, m/s |
| `peek_weights` | `(wide, jiggle, shoulder, hold)`: pesi del tipo di peek estratto a ogni round |
| `peek_pause_ms` | `(min, max)`: quanto resta allo scoperto un wide o uno shoulder |
| `cover_pause_ms` | `(min, max)`: quanto aspetta in copertura prima di ogni uscita |
| `fire_interval_ms` | intervallo fra due spari del bot |
| `damage` | danni di un colpo del bot al giocatore |

Dal facile al pro la reazione scende, precisione, velocità e danni salgono, le pause si
accorciano e i peek difficili (jiggle, wide) pesano di più; un test lo verifica campo per campo.

**Sessione** (`content/sessions/*.ron`): un prefab con il componente `SessionPlan` e il figlio
`difficulty`, istanza di un preset; i **valori liberi** sono gli `overrides` di quel figlio, che
cambiano solo i campi scritti (ADR-0091):

```ron
Prefab(
    components: { "SessionPlan": (length: Rounds(10), order: Shuffled, round_delay_ms: 1500,
                                  round_timeout_ms: 8000) },
    children: [(name: "difficulty", prefab: "difficulty/medium.ron",
                overrides: { "Difficulty": (accuracy: 0.3) })],
)
```

`SessionPlan`: `bot` (default `bot_1`) e `player` (default `player`), i nomi delle entità della
scena; `length` (`Rounds(n)` oppure `Seconds(s)`); `angles` (nomi delle entità con `Angle`;
vuoto: ogni angolo della scena, in ordine di entità); `order` (`Fixed`: nell'ordine scritto;
`Shuffled`: ogni angolo una volta per giro, in un ordine estratto dal seed del mondo e rimescolato
a ogni giro); `round_delay_ms` (pausa prima di ogni round, anche il primo); `round_timeout_ms`.
Una scena gioca una sessione con un'entità istanza del file (`(name: "session", prefab:
"sessions/standard.ron")`); se ne ha più d'una, gioca la prima in ordine di entità e le altre
finiscono subito con un problema.

**Stato** (`SessionState`, componente registrato **sull'entità della sessione**, così gli
scenari lo leggono con `At(entity: "session", ...)` e l'HUD con `session.SessionState.<campo>`):
`phase` (`Waiting`, `Live`, `Finished`), `round` (numero del round in corso o dell'ultimo), le
entità risolte (`bot`, `player`, `difficulty`, `angles`), l'ordine del giro (`order`, `next`),
l'angolo del round (`angle`), i tick (`started`, `ends_at` per una sessione a tempo,
`round_started`, `round_ends_at`, `next_round_at`), i risultati (`results`: round, angolo, tipo di
peek, esito, tick di inizio e fine) e i `problems`. Tutto è stato simulato: snapshot, hash e
ripristino come il resto del mondo.

**Macchina a stati.** Tre sistemi: `trainer_session` (il primo del trainer in `PreUpdate`),
`trainer_round_end` (l'ultimo di `Gameplay`) e `trainer_round_start` (fase `Physics`, dopo i
sistemi della fisica dell'engine):

1. **Avvio** (`trainer_session`, il primo tick con un `SessionPlan` senza stato): risolve bot,
   giocatore, angoli con il loro `start` e la difficoltà, controlla i valori
   (`Difficulty::problems`, `SessionPlan::problems`, `Angle::problems` e `Weapon::problems`
   dell'arma del giocatore, ADR-0170); con un problema la sessione finisce subito (`Finished`,
   problemi nello stato e nel log come **errore**, `SessionEnded` con zero round): `ferro validate`
   non controlla questi valori, e il log è l'unico avviso (una seconda sessione della scena è
   solo un avviso). Altrimenti mette `BotRound` inattivo sul bot (da qui il bot non fa più il peek
   libero), prepara l'ordine e aspetta `round_delay_ms` (`Waiting`), almeno fino alla fine del
   tick di avvio.
2. **Inizio di un round** (`trainer_round_start`, **alla fine del tick prima** di
   `next_round_at`): il prossimo angolo dell'ordine; dallo stream `trainer_session`, nell'ordine,
   il tipo di peek (pesi), la reazione, la pausa allo scoperto e quella in copertura. Il bot va
   alla copertura dell'angolo con la sua rotazione, salute piena, `BotBrain` con reazione e tipo
   estratti, `BotRound` attivo e `PeekMotion` in `Waiting` con la pausa in copertura. Il
   giocatore va allo `start` dell'angolo, guardando dove guarda lo `start` (visuale con pitch 0,
   lo stesso pitch all'occhio `Eye`), fermo (`MoveState`), con salute piena e caricatore pieno
   pronto dal primo tick del round. A entrambi si toglie la `PoseHistory`, che riparte dalla
   nuova posa (ADR-0120): uno sparo non prova le hitbox a metà del salto. `phase` diventa
   `Live`, con `round_started` = `next_round_at`; `trainer_session` invia `RoundStarted` nel
   primo tick del round.
3. **Fine di un round** (`trainer_round_end`, nello stesso tick dell'uccisione): bot morto →
   `Kill`; giocatore morto → `Death`; altrimenti allo scadere di `round_timeout_ms` (o del tempo
   della sessione) → `Timeout`. Il bot torna inattivo e resta dov'è, evento `RoundEnded` con
   l'esito e la durata, poi `Waiting` fino a `next_round_at` = tick dopo la fine + pausa, e
   almeno due tick dopo la fine: anche con pausa 0, lo stato del tick in cui il round finisce
   mostra come è finito (il bot morto, `Health.current == 0`).
4. **Fine della sessione**: dopo `n` round, o quando scade il tempo (un round in corso finisce
   come `Timeout`; fra un round e l'altro la sessione finisce nel suo ultimo tick, in
   `trainer_round_start`; nessun round nuovo parte): `Finished` ed evento `SessionEnded` con
   round, uccisioni, morti, timeout e durata, inviato nell'ultimo tick della sessione. Le
   statistiche per round e il riepilogo JSON sono di ADR-0173.

Un round dura esattamente `ceil(timeout × Hz / 1000)` tick, dal suo primo tick.

**Perché il round si piazza alla fine del tick prima.** L'input di un tick (fase `Input`)
parte dallo stato che lo schermo mostra quando il tick inizia: `input_look` copia la visuale in
`TickStartView`, da cui parte la mira sub-tick di ogni pressione (ADR-0009), `input_bridge` fa
l'intento di movimento dallo yaw (ADR-0140), `gameplay_eye_pitch` dà il pitch all'occhio
(ADR-0121), e il `look_at` di uno scenario calcola il movimento del mouse dallo stato del tick
prima (ADR-0162). Un round piazzato in `PreUpdate`, dopo l'input, lasciava tutto questo alla posa
e alla visuale di prima: un clic nel primo tick del round partiva dalla nuova partenza verso dove
il giocatore non guardava più, un `look_at` di quel tick andava perso e la camera teneva il
vecchio pitch per un tick. Piazzato dopo la fisica e prima di `propagate_transforms` (il primo
sistema di `PostUpdate`), lo stato alla fine di quel tick è già il round, con l'occhio e l'arma
del giocatore e i figli del bot al loro posto, e il primo tick del round è un tick come gli
altri. Il corpo del giocatore nella fisica raggiunge la partenza al `physics_sync` del tick dopo,
come in un mondo ricostruito da uno snapshot di quello stato (un test ripristina proprio lì).

**Mappa** (`scenes/trainer_map.ron`, seed 9): quattro corsie affiancate di 8 × 16 m, una per
drill, chiuse da muri alti 3 m, con il giocatore che parte in fondo a ciascuna guardando verso −Z:

| Corsia | Angoli | Cosa allena |
|--------|--------|-------------|
| angolo stretto | `angle_tight` | un tramezzo vicino a sinistra: il bot sbuca a pochi metri |
| angolo largo | `angle_wide` | un blocco lontano a destra: il bot attraversa un'apertura ampia |
| doppio angolo | `angle_double_left`, `angle_double_right` | una porta con due coperture: il giocatore non sa da che lato |
| box | `angle_box` | una cassa alta 2 m nel mezzo: il bot esce da un lato |

I pezzi sono prefab modulari a misura fissa in `prefabs/blockout/` (muro da 4, 2 e 1 m,
copertura da 2 m, angolo 0,4 × 0,4, cassa da 2 m, pavimento 8 × 8): ognuno ha il `Collider`
della sua misura con l'origine a terra e un figlio `mesh` che disegna la stessa forma, così una
scena li posa con posizione e rotazione, senza scala né collider da riscrivere (la fisica non ha
scala, ADR-0040). Materiali stilizzati solo con tinte e parametri di stile
(`materials/blockout_*.ron`): muri chiari, pavimento più scuro, coperture e cassa in colori
d'accento leggibili. Niente texture: verranno generate proceduralmente o importate (M7). Le
camere per gli screenshot arrivano quando il componente `Camera` è in `main` (onda del runtime).

## Alternative considerate

- **Sessione come risorsa**: gli scenari di ADR-0072 leggono solo entità con nome; sull'entità
  della sessione lo stato è anche dove la scena l'ha dichiarato.
- **Preset scelti per nome nel `SessionPlan`** (`difficulty: "hard"`): il file del preset non
  entrerebbe nel mondo (nessuno lo legge, ADR-0170), e gli override campo per campo andrebbero
  riscritti a mano.
- **Ordine casuale con ripetizioni**: un giro che ripete un angolo e ne salta un altro allena
  peggio; il giro rimescolato copre ogni angolo.
- **Giocatore libero fra un round e l'altro**: i round non sarebbero confrontabili e il bot
  potrebbe sbucare dietro le spalle del giocatore; lo `start` dell'angolo dà a ogni round lo stesso
  punto di vista.
- **Round che parte subito al tick dell'uccisione**: niente tempo per vedere l'esito; la pausa
  fra i round è nel piano.
- **Round piazzato in `PreUpdate` rimettendo a posto lo stato dell'input** (`TickStartView`, il
  pitch dell'occhio, `MoveIntent`): tre stati derivati dell'engine riscritti dal gioco, e il
  movimento del mouse del primo tick resterebbe quello calcolato per la visuale di prima (un
  `look_at` girerebbe di quanto serviva dalla vecchia visuale). Piazzare alla fine del tick prima
  non tocca niente dell'engine.
- **Round piazzato in `PostUpdate`**: dopo `propagate_transforms`, occhio, arma e figli del bot
  resterebbero dove erano fino alla fine del tick dopo (e il `look_at` mirerebbe dal vecchio
  occhio).
- **Una mappa unica a corridoi intrecciati**: più bella, ma ogni angolo dipende dagli altri; le
  corsie separate fanno di ogni angolo un drill indipendente e verificabile.
- **Pezzi della mappa dal `block.ron` scalato** (come il percorso): misure scritte due volte
  per pezzo, che si possono contraddire; i pezzi modulari le scrivono una volta.

## Conseguenze

- Nuovi componenti registrati: `Angle`, `BotRound`, `Difficulty`, `SessionPlan`, `SessionState`,
  `Weapon`, `WeaponState`; eventi `BotShot`, `Damage`, `Kill`, `ReloadStarted`, `RoundStarted`,
  `RoundEnded`, `SessionEnded`. Le diagnostiche che elencano i componenti del gioco e i conteggi
  dei file nei test della CLI cambiano: i valori fissati sono aggiornati con i contenuti.
- Un sistema del trainer nella fase `Physics`, `trainer_round_start`, dopo quelli della fisica.
- Test: unitari della macchina a stati (avvio, piazzamento alla fine del tick prima, annuncio nel
  primo tick, fine per uccisione, morte e timeout, pausa anche nulla, sessione a round e a tempo
  anche fra due round, ordine fisso e rimescolato, problemi nel log come errori, arma che non si
  può usare), dell'estrazione dei parametri e dei preset; i contenuti (ogni file valido e usato,
  la mappa, gli angoli con la loro linea di vista, i preset ordinati, la sessione standard
  risolta); lo scenario del primo tick di un round (`round_first_tick`: `look_at` e sparo dalla
  partenza, camera dritta già alla fine del tick prima); il determinismo di una sessione intera
  (hash identici in due esecuzioni, dopo un ripristino a metà di un round e subito dopo un
  piazzamento, fissati e uguali su Windows e Linux).
