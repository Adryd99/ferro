# ADR-0051: Registrazioni di input (`*.input.ron`), replay e input scriptato

- Stato: Accettata
- Data: 2026-11-28
- Milestone: M6
- Precisata da: [ADR-0052](0052-input-nell-ecs.md) (sorgente e registratore come risorse, registrazione dal tick 0, `LookSettings` dall'header)
- Precisata da: [ADR-0140](0140-sottosistemi-nelle-app-dei-giochi.md) (`App::restore` rifiuta in un replay uno snapshot le cui `LookSettings` ruotano diversamente da quelle dell'header)
- Precisata da: [ADR-0122](0122-ferro-replay.md) (`ferro replay` con il confronto degli hash di ogni tick, `--check`)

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
      mouse_motion_action: "Look",
      look: (
          sensitivity: 0.028,
          invert_y: false,
          max_pitch: 89.0,
      ),
      ticks: 64,
      frames: [
          (tick: 0, presses: [(action: "Walk")], held: ["Walk"], axes: {"MoveForward": 1.0}),
          (tick: 12, presses: [(action: "Fire", at: 0.375, mouse: (8.0, -2.0), alpha: 0.4)], released: ["Fire"], held: ["Walk"], axes: {"MoveForward": 1.0}, axes2: {"Look": (12.0, -3.0)}, mouse: (12.0, -3.0)),
          (tick: 13, presses: [(action: "Fire", at: 0.05, ticks_behind: 2, alpha: 0.4)], released: ["Fire"], held: ["Walk"], axes: {"MoveForward": 1.0}),
          (tick: 24, released: ["Walk"]),
      ],
  )
  ```

  L'header contiene tutto ciò che, oltre ai frame, decide la simulazione del replay: `tick_rate`,
  `mouse_motion_action` (l'azione `Axis2` che i binding legavano a `MouseMotion`, omessa se
  nessuna) e `look` (`LookSettings` di ADR-0050: sensibilità in gradi per count, `invert_y`,
  `max_pitch`; i mouse count diventano angoli solo con queste impostazioni). `ticks` è la durata
  della sessione (ogni frame ha `tick < ticks`); i frame sono `InputFrame` (ADR-0050) con tick
  strettamente crescenti, uno per riga, campi vuoti o di default omessi (una pressione a inizio
  tick con il tick precedente mostrato per intero è solo `(action: "Walk")`). Righe terminate da
  `\n` su ogni piattaforma; un BOM UTF-8 iniziale si ignora in lettura.
- **Frame sparsi**: il frame del tick T si scrive solo se è diverso dal *seguito inerte* del frame
  T-1, cioè lo stesso frame con `held`, `axes` e le posizioni degli stick in `axes2` invariati, e
  senza pressioni, rilasci né movimento del mouse, quindi senza valore per `mouse_motion_action`
  (il suo valore è il delta del mouse del tick, un evento: un tick senza movimento non lo
  ripete). Prima del tick 0 il seguito inerte è il frame vuoto. In lettura un tick assente è il
  seguito inerte dell'ultimo frame presente. Scrittura e lettura usano la stessa funzione
  (`InputRecording::carry`), quindi la ricostruzione è esatta; gli `f32` (e gli `f64` della
  sensibilità) sono scritti con la rappresentazione più corta che fa round-trip e riletti con
  `from_str`. Ogni riga scritta è completa e si legge da sola.
- La registrazione parte dal tick 0 e i frame passati al registratore devono essere consecutivi.
- **Lettura con `Diagnostic`** (file, riga, campo): versione non supportata, tick non crescenti o
  oltre `ticks`, `at` o `alpha` fuori da [0, 1], `ticks_behind` fuori da [1, tick + 1] (lo schermo
  non può mostrare il tick della pressione né un tick prima del mondo iniziale), pressioni non in
  ordine cronologico, valori `Axis1` fuori da [-1, 1], posizioni di stick fuori da [-1, 1]²,
  valore di `mouse_motion_action` diverso da `mouse` (assente se `mouse` è zero), numeri non
  finiti, nomi di azione vuoti, sensibilità non positiva; i valori d'asse pari a zero si scartano.
  Sono i valori che l'input dal vivo non può produrre.
- Il **confronto con la simulazione** è separato dalla lettura:
  `check(bindings, tick_rate, look, file)`. Sono errori: tick rate diverso, impostazioni di
  visuale che ruotano diversamente (`LookSettings::rotates_like`), un'altra azione legata a
  `MouseMotion`, azione sconosciuta (con il nome vicino e l'elenco delle azioni dichiarate di quel
  tipo) o di tipo sbagliato. Un hash dei binding diverso è solo un avviso, perché la registrazione
  contiene azioni e non tasti (un remap non la invalida). Le diagnostiche portano il file; la riga
  no, perché il confronto avviene sulla registrazione già letta.
- `ReplaySource` restituisce il frame di un tick qualsiasi (ricerca binaria, nessuno stato
  nascosto); dopo la fine della sessione non cambia più nulla (l'ultimo frame prosegue inerte, come
  per i tick non scritti): tasti tenuti, assi e stick restano, pressioni e movimento del mouse
  (con `Look`) si fermano. Il tratto `InputSource` (frame del tick) è implementato
  dall'accumulatore dal vivo, dal replay e da qualsiasi bot.
- **`ScriptedInput`**: un builder (`new(tick_rate, look)`, `press`, `press_at`, `release`,
  `click`, `fire`, `mouse`, `mouse_at`, `axis`, `length`) che produce la stessa `InputRecording`,
  convalidata sui binding; senza `length` la sessione finisce un tick dopo l'ultima operazione.
  Le operazioni di un tick si applicano in ordine di (`at`, ordine di chiamata) con la semantica
  dell'accumulatore: il delta mouse del campione di una pressione è la somma dei movimenti
  precedenti nello stesso tick e l'azione `Axis2` legata a `MouseMotion` riceve il delta del
  tick. Le pressioni ricevono il frame mostrato come `Shown { ticks_behind, alpha }` o come alpha
  nudo (`ticks_behind` 1): `fire(12, 0.375, 0.4)` è un clic (pressione e rilascio nello stesso
  tick) dell'azione `Fire`, `fire(13, 0.05, Shown::new(2, 0.4))` lo stesso frame ancora a schermo
  un tick dopo. Sono errori: azione sconosciuta o del tipo sbagliato, pressione di un'azione già
  premuta, rilascio di un'azione non premuta, `alpha` o `ticks_behind` fuori intervallo.

## Alternative considerate

- Registrare gli eventi grezzi (tasti e tempi del sistema operativo): il replay dipenderebbe dai
  binding e non sarebbe direttamente l'input della simulazione; scartata.
- Un frame per ogni tick: file 10-100 volte più grandi per sessioni con pochi eventi.
- Frame sparsi con i soli campi cambiati: file più piccoli ma righe non leggibili da sole.
- Hash dei binding che invalida la registrazione: costringerebbe a registrare di nuovo dopo ogni
  remap.
- Campione sub-tick passato per intero a `fire` (con il delta mouse): permetterebbe dati
  incoerenti con i movimenti del tick; il delta si calcola invece dalle operazioni `mouse_at`.
- `Look` come stato nel seguito inerte (prima versione): nei tick non scritti e dopo la fine il
  replay ripeteva l'ultimo delta e la visuale continuava a ruotare; scartato in revisione.
- Togliere da `axes2` l'azione del mouse (il gioco legge `mouse`): il binding `Look ←
  MouseMotion` non avrebbe più effetto e il gioco leggerebbe un ingresso invece di un'azione.
- Non scrivere `Look` nei frame e ricavarlo da `mouse` in lettura: righe più corte, ma non più
  leggibili da sole e con due forme (file e memoria) dello stesso frame.
- Sensibilità fuori dalla registrazione (presa dalle impostazioni della macchina): il replay nel
  cloud dipenderebbe da una configurazione che nessuno registra né controlla.

## Conseguenze

- `ferro record` / `ferro replay` (CLI) e gli scenari di `ferro_testkit` usano `InputRecorder`,
  `InputRecording`, `ReplaySource` e `ScriptedInput` di `ferro_input`. Il replay configura la
  simulazione con `tick_rate` e `look` dell'header (`LookSettings` come risorsa) e poi chiama
  `check`, che in quel caso segnala al più l'hash dei binding.
- Il test di M6 (replay identico) confronta i frame ricostruiti con quelli registrati, e poi gli
  hash di stato quando il controller FPS esiste.
- Il formato resta alla versione 1: le modifiche di revisione (header `mouse_motion_action` e
  `look`, `ticks_behind`) arrivano prima di qualsiasi registrazione pubblicata.
