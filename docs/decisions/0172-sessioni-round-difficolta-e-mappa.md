# ADR-0172: Sessioni, round e difficoltà del trainer; la mappa blockout

- Stato: Accettata
- Data: 2026-11-29
- Milestone: M9
- Precisata da: [ADR-0173](0173-statistiche-del-trainer.md) (statistiche dei round e della sessione, `SessionStats`, `SessionPlan.fov`), [ADR-0175](0175-drill-e-scenari-del-trainer.md) (drill di un angolo per gli scenari)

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

**Macchina a stati.** `trainer_session` (prima di `PreUpdate` del trainer) e
`trainer_round_end` (ultimo di `Gameplay`):

1. **Avvio** (il primo tick con un `SessionPlan` senza stato): risolve bot, giocatore, angoli con
   il loro `start` e la difficoltà, controlla i valori (`Difficulty::problems`,
   `SessionPlan::problems`, `Angle::problems`); con un problema la sessione finisce subito
   (`Finished`, problemi nello stato e nel log, `SessionEnded` con zero round). Altrimenti mette
   `BotRound` inattivo sul bot (da qui il bot non fa più il peek libero), prepara l'ordine e
   aspetta `round_delay_ms` (`Waiting`).
2. **Inizio di un round** (al tick `next_round_at`): il prossimo angolo dell'ordine; dallo stream
   `trainer_session`, nell'ordine, il tipo di peek (pesi), la reazione, la pausa allo scoperto e
   quella in copertura. Il bot va alla copertura dell'angolo con la sua rotazione, salute piena,
   `BotBrain` con reazione e tipo estratti, `BotRound` attivo e `PeekMotion` in `Waiting` con la
   pausa in copertura. Il giocatore va allo `start` dell'angolo, guardando dove guarda lo `start`
   (visuale con pitch 0), fermo (`MoveState`), con salute piena e caricatore pieno. A entrambi si
   toglie la `PoseHistory`, che riparte dalla nuova posa (ADR-0120): uno sparo non prova le
   hitbox a metà del salto. `phase` diventa `Live`, evento `RoundStarted`.
3. **Fine di un round** (`trainer_round_end`, nello stesso tick dell'uccisione): bot morto →
   `Kill`; giocatore morto → `Death`; altrimenti allo scadere di `round_timeout_ms` (o del tempo
   della sessione) → `Timeout`. Il bot torna inattivo e resta dov'è, evento `RoundEnded` con
   l'esito e la durata, poi `Waiting` fino a `next_round_at` = tick dopo la fine + pausa.
4. **Fine della sessione**: dopo `n` round, o quando scade il tempo (un round in corso finisce
   come `Timeout`, nessun round nuovo parte): `Finished` ed evento `SessionEnded` con round,
   uccisioni, morti, timeout e durata. Le statistiche per round (reazione, tempo per uccidere,
   precisione del primo colpo, errore del mirino) e il riepilogo JSON scritto fuori dalla
   simulazione arrivano nella seconda fase di M9, negli stessi eventi e in un componente accanto
   allo stato.

Un round dura esattamente `ceil(timeout × Hz / 1000)` tick, dal tick in cui parte.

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
- **Una mappa unica a corridoi intrecciati**: più bella, ma ogni angolo dipende dagli altri; le
  corsie separate fanno di ogni angolo un drill indipendente e verificabile.
- **Pezzi della mappa dal `block.ron` scalato** (come il percorso): misure scritte due volte
  per pezzo, che si possono contraddire; i pezzi modulari le scrivono una volta.

## Conseguenze

- Nuovi componenti registrati: `Angle`, `BotRound`, `Difficulty`, `SessionPlan`, `SessionState`,
  `Weapon`, `WeaponState`; eventi `BotShot`, `Damage`, `Kill`, `ReloadStarted`, `RoundStarted`,
  `RoundEnded`, `SessionEnded`. Le diagnostiche che elencano i componenti del gioco e i conteggi
  dei file dei test della CLI cambiano (richiesta per chi possiede la CLI).
- Test: unitari della macchina a stati (avvio, inizio, fine per uccisione, morte e timeout,
  pausa, sessione a round e a tempo, ordine fisso e rimescolato, problemi), dell'estrazione dei
  parametri e dei preset; i contenuti (ogni file valido e usato, la mappa, gli angoli con la loro
  linea di vista, i preset ordinati, la sessione standard risolta); il determinismo di una sessione
  intera (hash identici in due esecuzioni, dopo un ripristino a metà sessione, fissati e uguali su
  Windows e Linux).
