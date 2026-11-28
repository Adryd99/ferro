# ADR-0051: Registrazioni di input (`*.input.ron`), replay e input scriptato

- Stato: Accettata
- Data: 2026-11-28
- Milestone: M6

## Contesto

Il design (§8) prevede che ogni sessione possa salvare `recordings/*.input.ron` (azioni e delta
mouse per tick) e che lo stesso formato serva per gli input scriptati dei test e per i bot;
ADR-0009 vuole nella registrazione il delta mouse totale del tick e i campioni sub-tick delle
pressioni. La definition of done di M6 chiede che un replay registrato sul PC dell'utente si
riproduca identico in headless. Il design non fissa header, densità dei frame né cosa succede se i
binding cambiano.

## Decisione

- Una registrazione è un file RON con header e frame (estratto di
  `crates/ferro_input/tests/data/sample.input.ron`):

  ```ron
  InputRecording(
      version: 1,
      tick_rate: 128,
      bindings_hash: "298292069b0d64e1",
      ticks: 64,
      frames: [
          (tick: 0, presses: [(action: "Walk")], held: ["Walk"], axes: {"MoveForward": 1.0}),
          (tick: 12, presses: [(action: "Fire", at: 0.375, mouse: (8.0, -2.0), alpha: 0.4)], released: ["Fire"], held: ["Walk"], axes: {"MoveForward": 1.0}, axes2: {"Look": (12.0, -3.0)}, mouse: (12.0, -3.0)),
          (tick: 24, released: ["Walk"]),
      ],
  )
  ```

  `ticks` è la durata della sessione (ogni frame ha `tick < ticks`); i frame sono `InputFrame`
  (ADR-0050) con tick strettamente crescenti, uno per riga, campi vuoti o di default omessi (una
  pressione a inizio tick con `alpha` 1 è solo `(action: "Walk")`). Righe terminate da `\n` su
  ogni piattaforma.
- **Frame sparsi**: il frame del tick T si scrive solo se è diverso dal *seguito inerte* del frame
  T-1, cioè lo stesso frame con `held`, `axes` e `axes2` invariati e senza pressioni, rilasci né
  movimento del mouse (prima del tick 0: il frame vuoto). In lettura un tick assente è il seguito
  inerte dell'ultimo frame presente. Scrittura e lettura usano la stessa funzione, quindi la
  ricostruzione è esatta; gli `f32` sono scritti con la rappresentazione più corta che fa
  round-trip e riletti con `f32::from_str`. Ogni riga scritta è completa e si legge da sola.
- La registrazione parte dal tick 0 e i frame passati al registratore devono essere consecutivi.
- **Lettura con `Diagnostic`** (file, riga, campo): versione non supportata, tick non crescenti o
  oltre `ticks`, `at` o `alpha` fuori da [0, 1], pressioni non in ordine cronologico, numeri non
  finiti, nomi di azione vuoti; i valori d'asse pari a zero si scartano.
- Il **confronto con i binding correnti** è separato dalla lettura: tick rate diverso, azione
  sconosciuta o di tipo sbagliato sono errori; un hash dei binding diverso è solo un avviso, perché
  la registrazione contiene azioni e non tasti (un remap non la invalida).
- `ReplaySource` restituisce il frame di un tick qualsiasi (ricerca binaria, nessuno stato
  nascosto); dopo la fine della sessione non cambia più nulla (l'ultimo frame prosegue inerte, come
  per i tick non scritti). Il tratto `InputSource` (frame del tick) è implementato
  dall'accumulatore dal vivo, dal replay e da qualsiasi bot.
- **`ScriptedInput`**: un builder (`press`, `press_at`, `release`, `click`, `fire`, `mouse`,
  `mouse_at`, `axis`, `length`) che produce la stessa `InputRecording`, convalidata sui binding;
  senza `length` la sessione finisce un tick dopo l'ultima operazione. Le operazioni di un
  tick si applicano in ordine di (`at`, ordine di chiamata) con la semantica dell'accumulatore: il
  delta mouse del campione di una pressione è la somma dei movimenti precedenti nello stesso tick e
  le azioni `Axis2` legate a `MouseMotion` ricevono il delta del tick. `fire(tick, at, alpha)` è un
  clic (pressione e rilascio nello stesso tick) dell'azione `Fire`. Sono errori: azione sconosciuta
  o del tipo sbagliato, pressione di un'azione già premuta, rilascio di un'azione non premuta.

## Alternative considerate

- Registrare gli eventi grezzi (tasti e tempi del sistema operativo): il replay dipenderebbe dai
  binding e non sarebbe direttamente l'input della simulazione; scartata.
- Un frame per ogni tick: file 10-100 volte più grandi per sessioni con pochi eventi.
- Frame sparsi con i soli campi cambiati: file più piccoli ma righe non leggibili da sole.
- Hash dei binding che invalida la registrazione: costringerebbe a registrare di nuovo dopo ogni
  remap.
- Campione sub-tick passato per intero a `fire` (con il delta mouse): permetterebbe dati
  incoerenti con i movimenti del tick; il delta si calcola invece dalle operazioni `mouse_at`.

## Conseguenze

- `ferro record` / `ferro replay` (CLI) e gli scenari di `ferro_testkit` usano `InputRecorder`,
  `InputRecording`, `ReplaySource` e `ScriptedInput` di `ferro_input`.
- Il test di M6 (replay identico) confronta i frame ricostruiti con quelli registrati, e poi gli
  hash di stato quando il controller FPS esiste.
