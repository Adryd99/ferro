# ADR-0179: Suoni del trainer — generati dal codice, chiesti nella simulazione

- Stato: Accettata
- Data: 2026-11-29
- Milestone: M9

## Contesto

Il trainer giocabile vuole i suoni dei colpi, della testa, dell'uccisione, della ricarica, degli
spari dei bot e dell'inizio e della fine dei round (§12, M9). L'audio dell'engine c'è (ADR-0060..
0063, ADR-0140): eventi sonori in RON, variazioni deterministiche, `PlaySound` come evento del
mondo con le righe sonore in `events.jsonl`, backend nullo in headless. Mancano i file audio: il
repository non ne ha, gli asset esterni si scaricano solo con l'approvazione dell'utente, e il
suono dello sparo del giocatore è dell'onda degli effetti (dagli eventi `Shot`). Restano da
decidere: come nascono i file, dove si chiedono i suoni, quali sono 2D e quali 3D, da dove si
sentono.

## Decisione

**File generati dal codice.** `games/angle_trainer/tests/sounds.rs` sintetizza i sette WAV
(mono, PCM a 16 bit, 48 kHz, da 0,08 a 0,6 s): toni, rumore bianco da uno xorshift a 32 bit fisso e
filtri passa-basso a un polo, inviluppi esponenziali, tutto con `libm` (gli stessi byte su ogni
piattaforma), picco normalizzato a 0,8 del fondo scala e coda che si spegne a zero (l'ultimo
campione è 0). `FERRO_SOUND_BLESS=1 cargo test -p angle_trainer --test sounds` li scrive in
`content/sounds/` (Git LFS, `.gitattributes`); è la stessa variabile con cui l'onda degli effetti
rigenera lo sparo del giocatore (`sounds/gunshot.wav`, `--test content`, ADR-0156), così
`FERRO_SOUND_BLESS=1 cargo test -p angle_trainer` rifà tutti i suoni del trainer. Senza la variabile il test controlla che i file siano esattamente ciò che il
codice produce (un puntatore LFS non scaricato è detto come tale), che durata e picco siano nei
limiti e che ogni suono del trainer si legga e si decodifichi. Nessun download.

| Suono | Evento | Spazio | Com'è fatto |
|-------|--------|--------|-------------|
| `sounds/hit.ron` | `Damage` del giocatore su un bot, corpo o gambe | 2D | un tick acuto (2,2 kHz) con un clic di rumore |
| `sounds/headshot.ron` | `Damage` del giocatore sulla testa | 2D | un "ding" di tre parziali (2,6, 4,0, 5,3 kHz) |
| `sounds/kill.ron` | `Kill` del giocatore | 2D | due toni che salgono (784, 1175 Hz) |
| `sounds/reload.ron` | `ReloadStarted` | 2D | due clic meccanici e un colpo sordo |
| `sounds/bot_shot.ron` | `BotShot` | 3D dal bot (2–60 m, `Inverse`) | uno schiocco di rumore filtrato su un colpo basso |
| `sounds/round_start.ron` | `RoundStarted` | 2D | un bip acuto (1046 Hz) |
| `sounds/round_end.ron` | `RoundEnded` | 2D | due toni che scendono (784, 523 Hz) |

Volumi e altezze hanno piccole variazioni (`volume`, `pitch` dei file RON, ADR-0061); i suoni del
giocatore suonano sul bus `Sfx` come gli altri, quindi il volume del menu li regola.

**Chiesti nella simulazione.** `trainer_sounds`, l'ultimo sistema del trainer in `Gameplay` (dopo
`trainer_feedback`, prima dei sistemi audio di `PostUpdate`), invia un `PlaySound` per ogni evento
del tick della tabella, nell'ordine della tabella e degli eventi: con il giocatore come
emettitore per i suoi suoni (le variazioni dipendono da lui), con il bot per il suo sparo (si
sente da dove sta), senza emettitore per i round. Il colpo di un bot sul giocatore non ha un suono
suo: si sente lo sparo. Le richieste sono eventi del mondo (cambiano `next_event_seq` e quindi gli
hash) e le righe `SoundPlayed` del motore finiscono in `events.jsonl` con il loro tick: uno
scenario può verificare `Event(kind: "PlaySound", ...)` come ogni altro evento.

**Ascoltatore.** L'occhio del giocatore (`prefabs/player.ron`, figlio `eye`) ha `AudioListener`:
un suono 3D si sente dalla posizione e dalla direzione della camera.

## Alternative considerate

- **Suoni scaricati** (librerie CC0): servirebbe l'approvazione dell'utente per ogni download, e i
  file non si potrebbero rifare né verificare; la sintesi basta per suoni di interfaccia e un
  colpo.
- **Generatore come strumento della CLI** (`ferro synth`): un comando dell'engine per sette file di
  un gioco; il test del gioco li scrive e li controlla.
- **Suoni chiesti fuori dalla simulazione** (dal runner, guardando gli eventi): non sarebbero nel
  log degli eventi con il loro tick e non si vedrebbero in headless (ADR-0063 vuole le richieste
  come eventi).
- **Colpi e uccisioni in 3D** dal bot: in Valorant e CS2 il segnale del colpo è un suono
  d'interfaccia, uguale da ogni distanza; lo sparo del bot è l'unico che deve dire da dove viene.

## Conseguenze

- Il trainer dipende da `ferro_audio` (le richieste); `content/sounds/` ha sette eventi sonori e
  sette WAV in Git LFS. Gli hash di ogni scena in cui succedono questi eventi cambiano (sessioni,
  scenari, il percorso del controller FPS, la sessione registrata di M6) e si rimisurano su Windows
  e su Linux; l'onda degli effetti aggiunge a sua volta il suono dello sparo.
- I conteggi dei file dei contenuti nei test della CLI cambiano (sette eventi sonori nuovi).
- Test: unitari di `trainer_sounds` (ogni evento con il suo suono, emettitore e ordine; un tick
  senza eventi), `tests/sounds.rs` (file uguali al codice, durata e picco, tutti caricati), le righe
  sonore di una sessione in `events.jsonl` (`tests/play.rs`).
