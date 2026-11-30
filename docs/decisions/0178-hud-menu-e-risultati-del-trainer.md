# ADR-0178: HUD, menu e risultati del trainer — chiavi da mostrare, feedback dei colpi, preset dal menu di avvio

- Stato: Accettata
- Data: 2026-11-29
- Milestone: M9
- Precisa: [ADR-0173](0173-statistiche-del-trainer.md) (chiavi nuove di `hud::values`, lo storico
  scritto dal runner) e [ADR-0174](0174-impostazioni-del-giocatore.md) (le impostazioni del file del
  gioco come aggancio `live_settings`)

## Contesto

Con gli agganci di ADR-0176 il trainer giocabile ha bisogno dei suoi contenuti e delle sue regole
di presentazione: l'HUD legato a `hud::KEYS` (fase, round, tempo, salute, munizioni, ricarica, le
misure dopo ogni round, il feedback di uccisione e colpo alla testa), il menu di avvio (sessione
standard o drill, preset di difficoltà), la pausa, le impostazioni, i risultati. Tre cose non sono
decise: l'HUD di ADR-0080 mostra un nodo solo se una chiave è vera (`visible:`) ma non ha
negazioni né confronti, e una chiave che manca si disegna `--` e va nel log, quindi un HUD che legge
le chiavi di una sessione in una scena senza sessione, o le misure di un round che non le ha,
riempie il log; un feedback "colpito" o "ucciso" deve restare a schermo qualche centinaio di
millisecondi, ma gli eventi di un tick si svuotano al tick dopo; il preset scelto nel menu deve
convivere con i drill, che fissano nei valori liberi il tipo di peek e le pause (ADR-0175).

## Decisione

**Bandierine sempre presenti** in `hud::values` (tutte booleane, anche senza sessione o
giocatore), per i `visible:` dell'HUD:

| Chiave | Vera quando |
|--------|-------------|
| `session.active` | la scena ha una sessione (c'è un `SessionState`) |
| `session.live`, `session.waiting`, `session.finished` | la fase della sessione |
| `session.timed` | la sessione è `Seconds(s)` (ha `session.time_left`) |
| `round.ended` | un round è finito e nessun altro è in corso (fra i round e a sessione finita) |
| `round.kill`, `round.death`, `round.timeout` | l'esito di quel round |
| `player.active` | c'è un giocatore (il giocatore della sessione, o la prima entità controllata dall'input): ha le chiavi `player.*` |
| `player.dead` | il giocatore ha salute 0 |
| `weapon.active` | il giocatore ha un'arma: ha `weapon.ammo` e `weapon.magazine` |
| `weapon.reserve_finite` | la riserva è finita (ha `weapon.reserve`) |
| `weapon.reserve_infinite`, `weapon.reloading` | le chiavi di ADR-0173, ora sempre presenti: false senza un'arma |
| `feedback.hit`, `feedback.headshot` | un colpo del giocatore su un bot negli ultimi 250 ms, alla testa |
| `feedback.kill`, `feedback.kill_headshot` | un'uccisione del giocatore nell'ultimo secondo, con il colpo alla testa |
| `feedback.hurt` | un colpo subito negli ultimi 300 ms |

L'HUD legge una chiave di sessione, di round, del giocatore, dell'arma o della riserva solo dentro
un nodo con la sua bandierina: in una scena senza sessione (il percorso) o senza giocatore (il
range) non legge nessuna di quelle chiavi, e manca (`--`) solo una misura che il round non ha
(reazione senza sparo, tempo per uccidere senza uccisione, errore del mirino senza testa vista), o
`session.rounds` di una sessione a tempo.

**Feedback come stato simulato.** Il componente registrato `Feedback` (sul giocatore, aggiunto al
primo colpo) tiene il tick e la hitbox dell'ultimo colpo su un bot, dell'ultima uccisione e
dell'ultimo colpo subito; lo aggiorna `trainer_feedback`, in `Gameplay` dopo `trainer_round_end`,
dagli eventi `Damage` e `Kill` del tick. Le durate sono costanti del trainer (250 ms, 1 s, 300 ms)
convertite in tick per eccesso (ADR-0171); un evento del tick T si vede dalla fine di T per quella
durata. È stato di gioco come gli altri: deterministico, negli snapshot e negli hash, leggibile
dagli scenari; nessun sistema lo legge.

**Schermate** (`content/ui/`, testi in italiano, commenti in inglese):

- `hud.ron`: in alto la sessione (round e round totali, secondi del round o del prossimo round,
  uccisi, morti, scaduti, il tempo di una sessione a tempo), a destra precisione e reazione media,
  in basso a sinistra la salute con la barra, in basso a destra munizioni, caricatore, riserva
  (`∞` o i colpi) e `RICARICA`; sotto il mirino, dopo ogni round, l'esito e le misure del round
  (reazione, tempo per uccidere, errore del mirino, peek); intorno al mirino l'hit marker (bianco,
  rosso alla testa) e la scritta dell'uccisione; un velo rosso per i colpi subiti e uno scuro da
  morto; il mirino del giocatore (ADR-0176).
- `start.ron`: `start.scene` (sessione standard sulla mappa o un drill di `scenes/drills/`),
  `start.difficulty` (della scena o un preset), GIOCA, IMPOSTAZIONI, ESCI.
- `pause.ron`: RIPRENDI, IMPOSTAZIONI, TORNA ALL'AVVIO (`Custom("start")`), ESCI.
- `settings.ron`: sensibilità di Valorant e di CS2 (due cursori della stessa sensibilità),
  inversione, FOV orizzontale a 16:9, colore, spessore, lunghezza, distanza, punto e contorno del
  mirino, volume, limite fps, vsync; la nota che sensibilità e inversione valgono dalla partita dopo.
- `results.ron`: il riepilogo della sessione (`stats.*`, `session.*`) e il file dello storico
  (`run.saved_file`); GIOCA ANCORA, TORNA ALL'AVVIO, ESCI.

**Preset dal menu di avvio** (aggancio `launch`): `start.difficulty` vuoto lascia il bot della
scena; un percorso (`difficulty/pro.ron`) dà al `Difficulty` di ogni sessione della scena i valori
del preset **tranne `peek_weights`**, che restano quelli della scena. La scena decide quali peek
(il drill uno solo, la mappa il suo mix), il preset decide come gioca il bot (reazione,
precisione, velocità, pause, cadenza, danni). Un preset che non si legge o che una sessione non
può usare (`Difficulty::problems`) è un errore del menu, con file, riga e campo, e la partita non
parte.

**Agganci del trainer** (`play::hooks`): `live_settings` è `settings.ron` (`Settings::live`:
sensibilità com'è scritta, inversione, FOV verticale, mirino); `hud_values` è `hud::values`;
`session_ended` è vero nel tick di un `SessionEnded`; `output` dà il riepilogo JSON
(`SessionSummary`, ADR-0173) di ogni sessione finita nel tick e, alla fine di un mondo, di ogni
sessione ancora aperta che ha giocato almeno un round, nella cartella `sessions/` dell'output: con
`ferro run` (`--out out`) lo storico è `out/sessions/AAAA-MM-GG_hh-mm-ss.json`.

## Alternative considerate

- **Condizioni nell'HUD** (`visible: "session.phase == live"`): un'estensione di `ferro_ui` per un
  bisogno che poche bandierine coprono.
- **Etichette in italiano calcolate dal gioco** (`round.outcome_label`): testi dell'interfaccia nel
  codice Rust; le bandierine lasciano i testi nei file RON. `round.peek` resta la parola inglese,
  che i giocatori di Valorant usano così (wide, jiggle, shoulder, hold).
- **Feedback dagli eventi nel runner**: il runner non sa quali eventi sono colpi, e uno stato a lato
  del mondo non si vedrebbe negli snapshot né in un replay.
- **Preset che sostituisce tutto**: un drill "solo wide" giocato a "pro" farebbe tutti i peek;
  **preset solo per la mappa**: i drill non si potrebbero allenare a un'altra difficoltà.
- **Storico in `content/`** o nella cartella dell'utente: ADR-0173 e ADR-0176 lo vogliono nella
  cartella di output dell'esecuzione, dove stanno anche gli altri file della partita.

## Conseguenze

- Nuovo componente `Feedback` e nuovo sistema `trainer_feedback` (`Gameplay`, dopo
  `trainer_round_end`): gli hash di ogni scena in cui il giocatore colpisce o è colpito cambiano
  (percorso, scenari, sessioni) e si rimisurano su Windows e su Linux.
- I conteggi e gli elenchi dei file del trainer nei test della CLI (`validate`, schermate e suoni
  nuovi) si aggiornano.
- Test: bandierine e feedback (unitari di `hud` e `feedback`), le schermate del trainer valide e
  legate a chiavi che esistono, HUD, menu di avvio con preset e drill, risultati con lo storico,
  impostazioni salvate in una sessione con l'orologio finto (`tests/play.rs`); le stesse
  schermate disegnate sopra la mappa con la cattura offscreen della sessione
  (`tests/screens_gpu.rs`: avvio, round in corso, pannello del round, pausa, impostazioni,
  risultati, PNG in `target/tmp/angle_trainer_screens/`, saltato senza adapter).
