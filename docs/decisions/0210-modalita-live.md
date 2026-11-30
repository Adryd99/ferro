# ADR-0210: Modalità live — socket JSON-RPC locale nella partita con finestra

- Stato: Accettata
- Data: 2026-11-29
- Milestone: M10
- Precisata da: [ADR-0176](0176-agganci-dei-giochi-per-il-gioco-in-finestra.md) (all'integrazione con il
  gioco in finestra del trainer: `settings.set` segue le regole del menu, quindi sensibilità e
  inversione valgono dal prossimo mondo costruito e non fermano più una registrazione; `settings.get`
  e `settings.set` hanno tutte le chiavi del menu, anche `sensitivity_cs2`, `invert_y`,
  `fov_horizontal` e `crosshair_*`; il file del giocatore, ADR-0177, si scrive solo dal menu;
  `resume` è rifiutato, `-32003`, mentre il menu di avvio o i risultati sono la radice dei menu;
  uno `step` il cui tick chiude una sessione del gioco scrive i file del gioco, apre i risultati e
  si ferma lì; `live.json` non si riscrive, quindi il suo `scene` resta la scena con cui la partita
  è partita anche dopo che `Play` del menu di avvio ne ha costruita un'altra, `start.scene`: la
  scena giocata ora la dice `handshake`)

## Contesto

Il design (§9, «Modalità live») vuole che il gioco in finestra sul PC dell'utente apra un socket
locale JSON-RPC, così l'agente legge lo stato, cambia un parametro e scatta uno screenshot mentre
l'utente gioca, per tarare feel e grafica insieme; il §11 la mette in M10. Esistono già: la
sessione di gioco senza finestra guidata da un orologio del chiamante (`Session`, ADR-0112), lo
snapshot e le modifiche per campo del registro di reflection (ADR-0011), `ferro inspect`, `ferro
query` e `--set` (ADR-0099), le catture offscreen e i loro nomi (ADR-0111), i file di
un'esecuzione (ADR-0014). Restano da decidere: trasporto, framing e autenticazione; quali thread
toccano il mondo e in quale punto del tick si applicano le richieste; i metodi con parametri e
risultati; come una modifica dello stato resta visibile nei file dell'esecuzione; come si
scatta uno screenshot della finestra; come la CLI si collega.

## Decisione

**Avvio.** `ferro run <scena> --live [--port P]` (e `ferro record`, che ha le stesse opzioni)
apre un server TCP **solo su `127.0.0.1`**, alla porta P o, senza `--port`, a una porta libera
scelta dal sistema. Prima di aprire la finestra la sessione scrive `<out>/live.json` (la
cartella di `--out`, default `out/`):

```json
{"protocol": 1, "address": "127.0.0.1:54321", "port": 54321, "token": "<32 cifre esadecimali>",
 "pid": 1234, "game": "angle_trainer", "scene": "scenes/fps_course.ron"}
```

Il file si scrive intero (file temporaneo e rinomina), con permessi `0600` su Unix; il token è
nuovo a ogni partita (128 bit dalle chiavi SipHash di `std`, seminate dal generatore del
sistema operativo: nessuna dipendenza nuova). Alla chiusura della sessione il server si ferma e
`live.json` si cancella; quello di una partita andata in crash resta, e `ferro live` dice che
nessuno ascolta. Una porta occupata o un `live.json` non scrivibile sono un errore `io` prima di
aprire la finestra. Il server scrive nella cartella dei file dell'esecuzione: una sessione il cui
server ha un'altra cartella non parte (`SessionError::LiveFolder`), perché `run.json` elencherebbe
screenshot che non gli stanno accanto.

**Trasporto.** JSON-RPC 2.0, un messaggio per riga (JSON UTF-8 terminato da `\n`, al massimo
1 MiB per riga) su una connessione TCP; risponde una riga per richiesta, nell'ordine. Ogni
richiesta porta il token in `params.token` (i parametri sono sempre un oggetto, per nome): senza
token o con un token sbagliato la risposta è l'errore `-32001` e non succede nulla. Membri della
richiesta diversi da `jsonrpc`, `method`, `params` e `id` sono una richiesta non valida (un
`token` fuori da `params` riceve il messaggio che dice dove va). Le notifiche (senza `id`) si
eseguono senza risposta; i batch (array, al massimo 64 richieste: oltre è `-32600` e non si
esegue nulla) sono ammessi e le loro chiamate arrivano alla sessione insieme, quindi si
applicano allo stesso confine fra due tick, nell'ordine. Al massimo 8 connessioni insieme; una
connessione occupa il suo posto solo finché il client c'è: si chiude (con un errore `-32001`
senza id) se entro 10 s dall'apertura non manda una richiesta con il token giusto, e quando il
client chiude mentre aspetta una risposta della sessione smette di aspettarla, così un client
andato via non tiene il posto. Un client che chiude solo la propria scrittura dopo la richiesta
(come `nc -N`) riceve comunque la risposta: finché aspetta, la connessione gli manda uno spazio
ogni 200 ms (JSON ammette spazi prima di un valore, quindi la riga resta un messaggio), e solo
un client che ha chiuso tutta la connessione lo rifiuta.

**Thread.** Un thread accetta le connessioni e uno per connessione legge le righe, controlla
struttura, token, metodo e parametri (tipizzati, con il nome del campo sbagliato) e mette le
chiamate valide in una coda verso la sessione. I thread di rete **non toccano mai il mondo**;
solo `version` (costanti) risponde dal thread di rete, così dice se il server è vivo anche
quando la sessione non serve. La sessione svuota la coda alla fine di ogni `Session::advance`,
dopo i tick dovuti del frame e prima che il frame si disegni, cioè **fra due tick**: le letture
vedono lo stato al tick N (dopo l'ultimo tick completato, ADR-0072), lo stesso che il frame
disegna, e le scritture valgono dal tick N + 1. Ogni frame serve al massimo 64 chiamate, a righe
intere (una riga non si divide mai: un batch ne contiene al massimo 64), e il resto aspetta il
frame dopo; così un client che inonda la partita con molte richieste non ne ferma i frame. Il
limite conta le chiamate, non il loro costo: uno `step` esegue i suoi tick (fino a 100 000) nel
frame che lo serve, e un passo lungo ferma i frame perché chi lo chiede lo vuole. Una richiesta
aspetta la sua risposta quanto serve (il client ha il suo timeout); alla chiusura della sessione
le richieste in attesa ricevono l'errore `-32004`.

**Metodi.** In ogni risultato `tick` è l'ultimo tick completato (`null` prima del tick 0) e
`next_tick` il prossimo.

| Metodo | Parametri | Risultato |
|--------|-----------|-----------|
| `version` | — | `protocol`, `ferro` (versione) |
| `handshake` | — | `protocol`, `ferro`, `game`, `scene`, `tick`, `next_tick`, `paused`, `recording`, `out_dir`, `methods` |
| `state.inspect` | `entity`? | come `data` di `ferro inspect --json`: `scene`, `tick`, `next_tick`, `hash`, `entities`, `snapshot` oppure `entity` |
| `state.query` | `expression` | come `ferro query --json`: `scene`, `tick`, `expression`, `paths`, `entities`, `count`, `matches` |
| `state.set` | `assignments` (testi di `--set`) | `next_tick`, `applied` (`assignment`, `entities`) |
| `settings.get` | — | `sensitivity`, `fov`, `fov_setting`, `volume`, `frame_cap`, `vsync`, `style` (`file`, `values`, `overrides`) |
| `settings.set` | `sensitivity`, `fov`, `volume`, `frame_cap`, `vsync`, `style.<campo>` | come `settings.get` dopo il cambiamento |
| `screenshot` | `camera`, `view`, `width`, `height`, `ui` | `path` (assoluto), `file`, `sidecar`, `source`, `camera`, `view`, `width`, `height`, `tick` |
| `pause`, `resume` | — | `paused`, `tick`, `next_tick` |
| `step` | `ticks` (default 1) | `ran`, `tick`, `next_tick` |

- **`state.set`**: la sintassi e le regole di `--set` (ADR-0099: `[entità:]Percorso=valore`,
  valore JSON o testo, un componente senza entità su ogni entità che lo ha). La logica passa da
  `ferro_cli` a `ferro_app::assign`, che entrambi usano. Gli assegnamenti di una richiesta si
  applicano **tutti o nessuno**, nell'ordine: se uno fallisce i precedenti tornano ai valori
  letti prima e l'errore dice quale e perché. Ogni assegnamento applicato scrive in
  `events.jsonl` una riga `{"tick": N, "seq": S, "kind": "LiveEdit", "data": {"assignment":
  "...", "entities": [...]}}` con N il tick successivo (il primo che vede il cambiamento: la
  regola degli eventi inviati fra due tick, ADR-0014) e S il numero di eventi del mondo inviati
  prima (come le righe sonore, non consuma numeri di sequenza, ADR-0063), più una riga di log.
  Così un'esecuzione con modifiche non passa mai per un replay puro: dopo la modifica i suoi hash
  sono diversi da quelli del replay della stessa input, e `events.jsonl` dice dove e cosa. In una
  sessione che sta registrando l'input `state.set` è rifiutato (`-32003`): la registrazione non
  conterrebbe la modifica e non riprodurrebbe più la partita. Una ricostruzione del mondo (ricarica
  a caldo della scena) riparte dalla scena e dai `--set` della riga di comando, senza le modifiche
  dal vivo.
- **`settings.*`**: le impostazioni di ADR-0112 con gli stessi controlli del menu
  (`PlayerSettings::apply`) e gli stessi effetti (la sensibilità nelle `LookSettings`, che come
  dal menu ferma una registrazione; il volume sul bus `Master`; il vsync ricrea la superficie;
  FOV e frame cap dai frame successivi); `fov: null` torna al FOV della camera. I **valori di
  stile** `style.<percorso>` (`style.bloom.intensity`, `style.tonemapper`) sono un override della
  sessione sopra il file di stile della scena: lo stile effettivo è quello del file (come lo
  carica e lo ricarica la ricarica a caldo, ADR-0113) con gli override, e ogni override si
  controlla con `Style::parse`, gli stessi controlli di campo e intervallo di un file ricaricato;
  `null` lo toglie. `style.lut` non si cambia dal vivo (la LUT è un file che carica l'estrazione:
  si cambia il file di stile). Gli override non si salvano: un look da tenere si scrive nel file
  di stile, che la ricarica a caldo applica. Le chiavi di una chiamata si applicano tutte o
  nessuna.
- **`screenshot`**: senza `camera`, `view`, `width` e `height` è il **prossimo frame
  presentato**, con HUD e menu (`ui: false` senza), disegnato di nuovo offscreen dal renderer
  della finestra con la stessa scena, le stesse impostazioni e la stessa lista della UI
  (`Renderer::capture_with`, il percorso di `Offscreen::capture_with_ui` di ADR-0112) alla
  dimensione della finestra; un frame che non si presenta (finestra minimizzata) o senza camera
  non conta. Con almeno uno dei quattro è una **cattura offscreen** dello stato corrente come
  `ferro shot` (camera per nome o quella di default, vista, default 960 × 540, ADR-0111) con il
  renderer della finestra e l'estrazione della sessione, servita dopo il frame successivo. I file
  vanno in `<out>/live/` con i nomi di ADR-0111 (`frame_<tick>` per il frame, `<camera>_<tick>`
  o `<camera>_<tick>_<vista>`, `loaded` prima del tick 0), un `-2`, `-3` se il nome è già stato
  usato nella sessione, e la sidecar JSON di ADR-0111; il `run.json` della sessione li elenca in
  `files`, anche quelli scattati prima di una ricostruzione del mondo (che riscrive i file
  dell'esecuzione nella stessa cartella). Uno screenshot il cui client se ne va prima che lo
  scatto avvenga (per esempio quello del frame di una finestra minimizzata) non si scatta.
- **`pause`, `resume`, `step`**: `pause` è Esc (menu di pausa, nessun tick, un `FocusLost` che
  rilascia tasti e pulsanti), `resume` è `Resume` del menu; entrambi sono idempotenti. Servita
  dopo i tick dovuti del frame, la pausa risponde con il tick dove la partita si è fermata, e
  nessun tick la segue. Una pausa che arriva prima del primo frame (dal protocollo o dalla
  finestra, che perde il focus prima di disegnare) fa partire l'orologio della partita fermo.
  `step` funziona solo in pausa (altrimenti `-32003`): esegue subito N tick (al massimo 100 000)
  come `advance` (pose dell'estrazione, file dell'esecuzione, limite di `--ticks`; la riga del
  frame che lo serve in `metrics.jsonl` conta i suoi tick e il loro tempo) con l'input
  accumulato, compreso il `FocusLost` di una pausa dello stesso frame (un batch `[pause, step]`
  rilascia i tasti prima del primo tick), e l'orologio della partita non si muove: alla ripresa
  si continua da lì. Un tick di `step` che ferma la simulazione (un sistema in panic, un file
  dell'esecuzione non scrivibile) chiude la sessione come in `advance`: la chiamata riceve
  `-32603` con il motivo e i tick eseguiti, e il `Session::advance` che la serve restituisce
  l'errore (`SessionError::Stopped`), quindi la finestra si chiude e `ferro run` fallisce.

**Errori.** Codici JSON-RPC (`-32700` JSON non valido, `-32600` richiesta non valida, `-32601`
metodo sconosciuto con il "forse intendevi" e l'elenco, `-32602` parametri non validi, `-32603`
interno) e quelli di Ferro (`-32001` token, `-32002` entità o camera inesistente, anche l'entità
di un assegnamento di `state.set`, `-32003` rifiutato nello stato della sessione, `-32004`
sessione finita, `-32000` troppe connessioni). Gli errori di `settings.set` nominano la chiave
come la scrive il client (`volume`, non la chiave del menu `settings.volume`).
`error.data.kind` è il tipo di errore della CLI (`usage`, `not_found`, `validation`, `io`,
`internal`, `gpu_unavailable`, ADR-0002), con `diagnostics` per `validation`.

**Dove vive.** `ferro_app::live` è il trasporto, senza mondo (server, client, `live.json`,
protocollo, token); `ferro_app::session` esegue le chiamate. `state.query` valuta le
espressioni di `ferro_testkit` (ADR-0071, strato 6), che `ferro_app` non può usare: la sessione
riceve il valutatore da chi la crea (`LiveOptions::query`); `ferro_cli` le dà quello di `ferro
query`, e senza valutatore il metodo risponde che non è disponibile. La finestra (adattatore non
testato, ADR-0112) chiama solo `Session::capture_live` dopo ogni frame.

**`ferro live <metodo> [PARAM...] [--out DIR] [--timeout S]`**: legge `<out>/live.json`
(default `out`), manda una richiesta con il token e stampa il risultato (JSON indentato), o con
`--json` l'envelope `{"ok": true, "command": "live", "data": {"method", "result"}}`. Un PARAM è
un oggetto JSON (unito ai parametri) o `nome=valore` (valore JSON, altrimenti testo, come `--set`);
per `state.set` ogni PARAM è un assegnamento di `--set`, per `state.query` è l'espressione. Un
`live.json` mancante, illeggibile, di un altro protocollo o di una partita in cui nessuno ascolta
è `not_found` (codice 1); gli errori della partita diventano il loro `data.kind`; nessuna
risposta entro il timeout (default 30 s) è `io`. Il client della libreria (`LiveClient`) salta le
risposte tardive delle sue chiamate scadute, anche quella che il timeout ha interrotto a metà
riga: una connessione risponde nell'ordine.

## Alternative considerate

- **HTTP o WebSocket**: dipendenze nuove (server HTTP, handshake) per lo stesso scopo; JSON-RPC su
  TCP con una riga per messaggio si usa da ogni linguaggio (un socket di Python, PowerShell) e
  la CLI resta il client principale.
- **Socket Unix o named pipe**: diversi su ogni sistema, e `std` non ha le named pipe di Windows.
- **Token in un membro della richiesta fuori da `params`, o una connessione autenticata una
  volta da `handshake`**: fuori da JSON-RPC 2.0 il primo, con stato il secondo; nei parametri
  funziona con ogni libreria ed è richiesto a ogni richiesta.
- **Richieste applicate dal thread di rete con un lock sul mondo**: la simulazione è single-thread
  (ADR-0013), un lock fermerebbe il frame e mostrerebbe stati a metà tick. **Richieste applicate
  fra ogni tick di un frame**: stessa semantica, più complessa; un punto per frame basta.
- **Modifiche come evento registrato del mondo**: il tipo `LiveEdit` sarebbe in ogni gioco (schema,
  elenchi dei tipi) e la sessione invierebbe eventi nel mondo; la riga del file basta a non
  scambiare l'esecuzione per un replay.
- **Modifiche ammesse durante una registrazione, o che la fermano**: la prima darebbe una
  registrazione che non riproduce la partita senza nessun avviso; la seconda richiede di fermare
  il registratore con un motivo nuovo, che `ferro_input` non ha.
- **Valori di stile scritti nel file**: il formato RON non ha un editor che conservi commenti e
  impaginazione, e la partita modificherebbe i contenuti; gli override sono esperimenti come
  `--set`, il file lo cambia l'agente e la ricarica a caldo lo applica.
- **Screenshot letto dalla superficie**: serve `COPY_SRC` sulla superficie (`ferro_render`,
  ADR-0026) e una conversione di formato; ridisegnare offscreen la stessa scena è il percorso già
  provato.
- **Porta fissa di default**: due partite si scontrerebbero; con `live.json` una porta libera
  basta, e `--port` la fissa per uno strumento esterno.
- **`state.query` nel client** (il client legge `state.inspect` e valuta lui): un client JSON-RPC
  qualsiasi non avrebbe il metodo.

## Conseguenze

- `ferro_app` ha i moduli `live` e `assign` e `SessionOptions::live`; `Session` serve il protocollo
  in `advance` e cattura in `capture_live`; `SessionReport::live` riassume le richieste servite.
  `RunRecorder::log_line` scrive le righe `LiveEdit`. La finestra chiama `capture_live` dopo il
  present.
- `ferro_cli` ha `ferro live`, `--live` e `--port` in `ferro run` e `ferro record`; `--set` usa
  `ferro_app::assign` con gli stessi messaggi. Il `CLAUDE.md` di `ferro new` descrive la modalità
  live.
- Test senza finestra (`crates/ferro_app/tests/live.rs`, unitari di `live` e `assign`): ogni
  metodo contro una sessione con orologio finto e un mondo vero, token mancante o sbagliato, JSON
  non valido, metodo sconosciuto, parametri sbagliati, batch e notifiche, un `state.set` applicato
  al confine di un tick e visibile in `events.jsonl`, rifiuto durante una registrazione, due
  client, chiusura; la pausa prima del primo frame e quella servita nel frame in cui l'orologio
  si muove, `[pause, step]` in un batch, uno `step` che ferma la simulazione, gli screenshot il
  cui client se ne va e i posti che liberano, il limite di chiamate per frame, la connessione
  senza token chiusa dopo la scadenza, il client che chiude solo la scrittura, il client dopo un
  timeout (anche a metà di una risposta), un server in un'altra cartella; gli screenshot con un
  adapter (saltati senza, ADR-0023), anche dopo una ricostruzione del mondo. `ferro live` contro
  una sessione nel processo del test (`crates/ferro_cli/tests/live.rs`).
- Precisa ADR-0112 (la sessione serve il protocollo; override di stile in `render_settings`),
  ADR-0099 (`--set` in `ferro_app`) e ADR-0014 (righe `LiveEdit` in `events.jsonl`).
