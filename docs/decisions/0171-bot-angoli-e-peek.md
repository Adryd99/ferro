# ADR-0171: Bot del trainer — angoli, programmi di peek, vista, reazione e precisione

- Stato: Accettata
- Data: 2026-11-29
- Milestone: M9
- Precisa: [ADR-0121](0121-controller-fps-da-file-di-scena.md) (il `bot_peek` provvisorio diventa il peek libero dei bot fuori da una sessione)

## Contesto

Il design (§12) vuole bot che "appaiono dietro un angolo con tipi di peek (wide, jiggle, shoulder,
hold), tempo di reazione e precisione regolabili, testa all'altezza reale". Il trainer ha già
`BotBrain` (`reaction_ms`, `peek`), `PeekMotion` e un `bot_peek` provvisorio: fuori lungo la
destra del bot e indietro, poi una pausa casuale. Quel moto è fissato da test di altre onde: lo
scenario `bot_peeks_wide` e il duello di `ferro scenario` (ADR-0160, ADR-0162), i tick del bot e
gli hash di `scenes/range_a.ron` (CLI e trainer), l'hash della camminata di `ferro sim --input`
(lo stream casuale `bot_peek` che il sistema crea a ogni tick fa parte dello stato) e l'HUD della
finestra (`bot_1.PeekMotion.offset`). Restano da decidere: come si descrive un angolo nella
mappa, cosa fa ogni tipo di peek, come il bot vede il giocatore, quando spara e con quale
precisione, dove stanno i suoi parametri.

## Decisione

**Angolo** (`Angle`, componente registrato su un'entità della mappa): la `Transform`
dell'entità è la **copertura**, dove il bot sta nascosto (i piedi; la rotazione è la direzione
in cui guarda mentre sbuca). I campi:

| Campo | Default | Significato |
|-------|---------|-------------|
| `start` | `""` | nome dell'entità con `SpawnPoint` da cui il giocatore tiene l'angolo (vuoto: il giocatore resta dov'è) |
| `side` | `Right` | da che lato del suo sguardo il bot esce (`Left`, `Right`) |
| `shoulder_m` | 0,32 | quanto esce con lo shoulder: si vede la spalla, non la testa |
| `jiggle_m` | 0,8 | quanto esce con il jiggle: la testa appena fuori |
| `hold_m` | 1,0 | dove si ferma a tenere l'angolo |
| `wide_m` | 1,8 | quanto esce con il wide: tutto il corpo allo scoperto |

I default valgono per una copertura 0,5 m dietro lo spigolo visto dallo `start` (il bot è largo
0,44 m, la testa ha raggio 0,14 m, ADR-0121); la mappa li verifica con un test di linea di vista
per ogni angolo (nascosto in copertura e allo shoulder, testa visibile a jiggle, hold e wide).

**Programmi di peek** (bot guidati da una sessione, ADR-0172): moti deterministici lungo la
retta `copertura + direzione × offset`, con la direzione del lato dell'angolo, la velocità
`peek_speed` della difficoltà e due pause estratte dal round: la **pausa in copertura** (prima di
ogni uscita) e la **pausa allo scoperto** (`peek_pause_ms` della difficoltà). `PeekMotion` porta
lo stato con le fasi `Waiting` (in copertura, `wait_ticks` alla prossima uscita), `Out`, il nuovo
`Holding` (fermo alla distanza, `wait_ticks` al ritorno) e `Back`:

| Tipo | Distanza | Allo scoperto | Poi |
|------|----------|---------------|-----|
| `Wide` | `wide_m` | la pausa allo scoperto | torna, aspetta, ripete |
| `Jiggle` | `jiggle_m` | nessuna: torna subito | aspetta, ripete |
| `Shoulder` | `shoulder_m` | la pausa allo scoperto | torna, aspetta, ripete |
| `Hold` | `hold_m` | per sempre | resta a tenere l'angolo |

Un tick: in `Waiting` scala `wait_ticks` e, a zero, passa a `Out` (senza muoversi); in `Out`
l'offset cresce di `peek_speed × dt` e all'arrivo vale la distanza esatta (poi `Back` se non c'è
pausa, altrimenti `Holding`); in `Holding` scala la pausa e a zero passa a `Back`; in `Back`
l'offset cala fino a 0, poi `Waiting` con la pausa in copertura. Il bot sta alla distanza per
1 + pausa tick. Un bot morto o fuori dal round non si muove.

**Peek libero.** Un bot che nessuna sessione guida (le scene di prova come `range_a` e il
percorso del controller FPS) fa il moto di prima, bit per bit: ancora dove sta al primo tick,
esce lungo la propria destra fino a `Peek::reach` (wide 1,5 m a 4 m/s, jiggle 0,4 a 5, shoulder
0,7 a 4,5, hold fermo), torna e aspetta `reaction_ms` più un extra casuale fino al doppio dallo
stream `bot_peek`; il sistema chiede lo stream a ogni tick, anche senza bot, come prima. Non vede
e non spara. Se muore (il percorso) si ferma. Così i test e gli hash delle altre onde restano
validi.

**Vista** (`bot_sight`, `Gameplay`, dopo il moto): per il bot di un round in corso, vivo, con il
giocatore vivo, una linea di vista con il raycast della fisica (solo layer `World`, ADR-0040) dalla
**testa del bot** (il centro della hitbox `head` alla posa del tick, l'altezza reale di
ADR-0121) all'**occhio del giocatore** (origine più `Hitscan::eye_height`, la posa di inizio
tick). Libera se nessun collider del mondo è più vicino del giocatore. `BotRound.seen_since` è
il primo tick della vista continua in corso; si azzera quando la vista si perde (la reazione
riparte) e fuori dal round.

**Sparo del bot** (`bot_fire`, dopo la vista): un bot vede il giocatore da almeno
`reaction_ticks` (il primo sparo al tick `seen_since + reaction_ticks`) e il tick ha raggiunto
`next_shot`: spara, cioè estrae `chance(accuracy)` dallo stream `bot_fire` (un'estrazione per
sparo, nell'ordine delle entità), invia `BotShot { by, target, hit, tick }` e, se colpisce, toglie
`damage` alla `Health` del giocatore (`Damage`, e `Kill` con `part` nullo se lo uccide, ADR-0170);
poi `next_shot = tick + fire_interval_ticks`. Il bot non mira con un raggio: la precisione è la
probabilità di colpire per sparo, come chiede il design.

**Parametri.** `BotBrain` resta com'è (`reaction_ms`, `peek`): è il comportamento del bot fuori da
una sessione e, dentro, quello del round in corso, che il round riscrive con i valori estratti
(ADR-0172). `BotRound` (componente registrato, solo sul bot di una sessione) porta il resto del
round: angolo, `active`, il bersaglio (`target`, il giocatore), direzione, distanza, velocità,
pause in tick, `reaction_ticks`, `accuracy`, `fire_interval_ticks`, `damage`, `seen_since`,
`next_shot`. Tutto viene da `BotBrain` e dai preset di difficoltà in RON; i tempi in millisecondi
diventano tick per eccesso (`ceil(ms × Hz / 1000)`: 250 ms sono 32 tick a 128 Hz).

## Alternative considerate

- **Sostituire il peek libero** con i programmi anche fuori dalle sessioni: un bot senza angolo
  non ha copertura né direzione, e i test e gli hash di tre onde (scenari, duello, HUD) andrebbero
  riscritti senza un bisogno del trainer.
- **Programmi scritti nella mappa** (sequenze di segmenti per angolo): più espressivi, ma i
  quattro tipi del design bastano e la difficoltà deve poterli variare.
- **Vista con il campo visivo del bot**: i bot guardano verso lo `start` del loro angolo; la sola
  linea di vista è ciò che chiede il compito e non lascia casi ambigui.
- **Mira dei bot con un raggio deviato** sulle hitbox del giocatore: il giocatore non ha hitbox
  e la precisione per sparo è ciò che il design chiama "precisione regolabile".
- **Reazione dal primo tick visibile in assoluto** (senza azzerarla quando la vista si perde): un
  jiggle visto per due tick farebbe sparare il bot mentre è già in copertura.
- **Parametri del round dentro `BotBrain`**: cambierebbe i campi del componente fissati dalle
  diagnostiche della CLI e dall'HUD, e mescolerebbe definizione e stato.

## Conseguenze

- `PeekPhase` riceve la variante `Holding`; `PeekMotion` e `BotBrain` non cambiano forma, quindi
  `range_a`, il duello e lo scenario `bot_peeks_wide` restano identici (stessi tick, stesso hash).
- Test: unitari dei programmi (posizioni a tick noti per ogni tipo, pausa allo scoperto,
  ritorno, bot morto o fuori dal round fermo), del peek libero (identico a prima, anche con un
  bot in sessione nella stessa scena), della vista (muro in mezzo, reazione che riparte) e dello
  sparo (reazione, intervallo, precisione 0 e 1, estrazioni deterministiche); il test di linea di
  vista di ogni angolo della mappa.
