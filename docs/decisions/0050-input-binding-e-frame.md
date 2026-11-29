# ADR-0050: Input — binding, eventi grezzi, frame di input e visuale

- Stato: Accettata
- Data: 2026-11-28
- Milestone: M6
- Precisata da: [ADR-0052](0052-input-nell-ecs.md) (frame, visuale e mira nell'ECS: `TickStartView`, azioni lette dagli helper)
- Precisata da: [ADR-0120](0120-sparo-hitscan-sub-tick.md) (la storia delle pose dei bersagli e lo sparo alle pose mostrate)
- Precisata da: [ADR-0132](0132-strumenti-dei-contenuti-condivisi.md) (errori di sintassi con il percorso del campo nella loro posizione, problemi posizionati sul proprio percorso)

## Contesto

Il design (§8) dice che il gioco vede solo **azioni** (`Fire`, `MoveForward`, `Look`) mappate in
`input/bindings.ron`, che il mouse è raw (nessuna accelerazione, nessuno smoothing), che la
sensibilità si esprime in gradi per count e cm/360 con i preset di Valorant e CS2, e che l'input
si applica al tick mentre la visuale ruota anche tra un tick e l'altro. ADR-0009 chiede, per ogni
pressione di `Fire`, un campione sub-tick (frazione del tick, delta mouse fino al clic, `alpha`
mostrato). Restano da decidere: il formato del file dei binding e le sue regole di validazione,
quali ingressi possono pilotare quale tipo di azione, come si datano gli eventi dentro il tick,
cosa contiene il frame letto dalla simulazione e le convenzioni di yaw e pitch.

## Decisione

### `input/bindings.ron`

```ron
Bindings(
    actions: [
        (name: "Fire", kind: Button),
        (name: "MoveForward", kind: Axis1),
        (name: "Look", kind: Axis2),
    ],
    bindings: [
        (action: "Fire", input: MouseButton(Left)),
        (action: "MoveForward", input: Key("KeyW")),
        (action: "MoveForward", input: Key("KeyS"), scale: -1.0),
        (action: "Look", input: MouseMotion),
    ],
)
```

- Due liste: `actions` (`name`, `kind: Button | Axis1 | Axis2`) e `bindings` (`action`, `input`,
  `scale` opzionale). Ingressi: `Key("KeyW")` con i nomi delle varianti di
  `winit::keyboard::KeyCode` 0.30 (posizione fisica, indipendente dal layout), convalidati su una
  tabella interna così anche la build headless li controlla; `MouseButton(Left | Right | Middle |
  Back | Forward)`; `MouseMotion`; `Wheel(Up | Down)`; `GamepadButton(South, ...)`,
  `GamepadAxis(LeftStickX, ...)` e `GamepadStick(Left | Right)` con i nomi di gilrs.
- Compatibilità tra ingresso e tipo di azione:
  - `Button` ← tasti, pulsanti del mouse, rotella, pulsanti del gamepad;
  - `Axis1` ← tasti e pulsanti (valgono `scale`, default 1, finché sono premuti) e assi del
    gamepad (`valore × scale`); la somma è limitata a [-1, 1];
  - `Axis2` ← `MouseMotion` (delta del tick in count, senza scala: un **evento** del tick come
    `mouse`, non uno stato) oppure `GamepadStick` (posizione a fine tick, uno **stato**; la
    somma di più stick è limitata a [-1, 1] componente per componente), mai mescolati nella
    stessa azione perché unità e semantica sono diverse.
  - `scale` vale solo per `Axis1` e deve essere finito e diverso da zero.
- La validazione restituisce **tutti** gli errori come `ferro_core::Diagnostic` (file, riga,
  colonna, campo, atteso, trovato, con un suggerimento quando c'è un nome vicino): tasto
  sconosciuto, azione sconosciuta o dichiarata due volte, nome di azione non valido
  (`[A-Za-z_][A-Za-z0-9_]*`), binding duplicato, ingresso incompatibile con il tipo, `scale` non
  valido (indicato sulla riga del suo binding, anche dopo un `scale: None` esplicito). **Ogni
  ingresso pilota al massimo un'azione**: lo stesso ingresso in due binding è un "binding
  duplicato" anche se le azioni sono diverse, e uno `GamepadStick` conta come i suoi due
  `GamepadAxis` (`GamepadStick(Left)` e `GamepadAxis(LeftStickX)` sono un duplicato). Quindi
  `MouseMotion` pilota al più un'azione (`Bindings::mouse_motion_action`).
- Errori di sintassi: vengono da `ron` con riga e colonna; il campo (`bindings[3].input`) si
  ricava dall'ultimo campo scritto prima dell'errore. Un nome di tasto senza virgolette
  (`Key(KeyW)`) dà "atteso un nome di tasto tra virgolette, es. `Key("KeyW")`". Un BOM UTF-8
  iniziale (PowerShell 5.1) si ignora.
- Forma canonica: azioni ordinate per nome, binding ordinati per (azione, ingresso). L'ordine nel
  file non cambia né il comportamento (somme in ordine canonico) né l'**hash dei binding**:
  xxh3-64 di un testo canonico scritto a mano (un'azione o un binding per riga), indipendente dalla
  formattazione di `ron`, stampato con 16 cifre esadecimali.

### Eventi grezzi e accumulatore

- Un evento grezzo è `RawEvent { at, input }`: pressione o rilascio di un tasto, di un pulsante
  del mouse o del gamepad, movimento raw del mouse in count (`f32`, così come arriva), rotella in
  scatti (positivo = in avanti), asse del gamepad, perdita del focus, gamepad scollegato.
- `at` è la **frazione del tick aperto** trascorsa all'evento (0 = inizio del tick, 1 = fine), che
  il chiamante calcola con il proprio orologio: `ferro_input` non legge mai l'ora. Gli eventi si
  passano in ordine cronologico e l'ordine di arrivo fa fede: `at` viene limitato a [0, 1] e reso
  non decrescente; valori non finiti valgono come l'evento precedente.
- `finish_tick(tick)` chiude il tick e restituisce il suo `InputFrame`; con più tick per frame il
  chiamante passa a ogni tick solo gli eventi che gli appartengono.
- Una pressione dello stesso ingresso già premuto (ripetizione) e il rilascio di un ingresso non
  premuto si ignorano. Uno scatto intero di rotella è una pressione seguita da un rilascio
  immediato (gli scatti frazionari si sommano finché non fanno uno scatto, un cambio di direzione
  azzera la parte frazionaria, al massimo 16 scatti per evento). La perdita del focus rilascia
  tutti gli ingressi digitali e azzera gli assi; lo scollegamento di un gamepad fa lo stesso per i
  soli ingressi del gamepad (tutti i gamepad contano come uno solo).
- Le azioni `Axis1` valgono lo stato a fine tick (somma in ordine canonico dei binding attivi,
  limitata a [-1, 1]): un tocco più breve di un tick non muove.
- Traduzione winit (feature `window`): `DeviceEvent::MouseMotion` per il mouse raw;
  `WindowEvent::KeyboardInput` per tasto fisico, senza ripetizioni (gli eventi sintetici di winit
  al cambio di focus si tengono: allineano lo stato alla tastiera); `WindowEvent::MouseInput`
  (pulsanti oltre i cinque nominati ignorati); `WindowEvent::MouseWheel` verticale, con 100 pixel
  di touchpad per scatto (`DeviceEvent::MouseWheel` ignorato per non contare due volte);
  `WindowEvent::Focused(false)`. Traduzione gilrs (feature `gamepad`): `ButtonPressed`,
  `ButtonReleased`, `AxisChanged` (dopo i filtri di default di gilrs) e `Disconnected`; i valori
  analogici dei pulsanti (`ButtonChanged`) si ignorano.

### Frame di input

- `InputFrame` (uno per tick) contiene:
  - `presses`: ogni pressione di un'azione `Button`, in ordine cronologico, con il **campione
    sub-tick** di ADR-0009: `at`, `mouse` (delta raw accumulato nel tick fino alla pressione) e
    il **frame mostrato** in quel momento, `ticks_behind` e `alpha`: per una pressione nel tick
    T lo schermo mostrava il mondo interpolato con `alpha` dallo stato dopo il tick
    T − `ticks_behind` − 1 a quello dopo il tick T − `ticks_behind` (`Press::shown_tick`).
    Di solito `ticks_behind` vale 1; vale 2 o più quando il clic arriva dopo la fine del tick
    aperto ma prima del frame successivo, cosa normale con più tick per frame (ADR-0013): a
    128 Hz e 240 fps circa un clic su quattro. Default 1 e 1 (il tick precedente mostrato per
    intero), omessi nel file;
  - `released` e `held`: insiemi ordinati di azioni `Button` rilasciate nel tick e premute a fine
    tick. Pressione e rilascio nello stesso tick compaiono entrambi (`held` non la contiene);
  - `axes` (`Axis1`) e `axes2` (`Axis2`): mappe ordinate con i soli valori diversi da zero; in
    `axes2` l'azione legata a `MouseMotion` (`Look`) vale il delta del tick, uguale a `mouse`;
  - `mouse`: delta raw totale del tick in count.
- Il loop dichiara il frame mostrato con `set_shown(next_tick, alpha)` subito dopo averlo
  presentato: `next_tick` è il prossimo tick da simulare quando il frame è stato disegnato (il
  numero di tick fatti, `SimTime.tick` di ADR-0013), così il frame interpolava tra gli stati
  dopo i tick `next_tick − 2` e `next_tick − 1`. A fine tick l'accumulatore calcola
  `ticks_behind = T + 1 − next_tick` (almeno 1); `alpha` è limitato a [0, 1], NaN vale 1.
- Il campione sub-tick c'è per **ogni** pressione di un'azione `Button`, non solo per `Fire`:
  l'engine non ha nomi speciali e il gioco legge le pressioni di `Fire`. `pressed` è l'insieme
  ordinato delle azioni in `presses`.

### Sensibilità e visuale

- La sensibilità è in gradi per count (`f32`); preset Valorant (0,07 × sens) e CS2 (0,022 × sens);
  conversione con cm/360 a un DPI dato: `cm = 360 × 2,54 / (gradi_per_count × dpi)`. I calcoli di
  conversione sono in `f64`. In RON, come impostazione importata: `Valorant(0.4)`, `Cs2(1.2)`,
  `DegreesPerCount(0.028)`, `CmPer360(cm: 40.8, dpi: 800)`.
- `LookSettings` (sensibilità, `invert_y`, `max_pitch`) è configurazione della simulazione:
  serializzabile con schema JSON (`(sensitivity: 0.028, invert_y: false, max_pitch: 89.0)`, la
  sensibilità come numero di gradi per count in `f64`, controllato in lettura), quindi
  registrabile come risorsa nello stato hashato (ADR-0011) e scritta nelle registrazioni
  (ADR-0051). Due impostazioni sono equivalenti (`rotates_like`) se hanno gli stessi gradi per
  count in `f32`, la stessa inversione e lo stesso limite di pitch applicato.
- `ViewAngles { yaw, pitch }` in gradi: yaw positivo = rotazione a sinistra (come
  `Transform::from_yaw_degrees`), pitch positivo = in alto. Mouse a destra fa diminuire lo yaw,
  mouse in giù fa diminuire il pitch (salvo `invert_y`); pitch limitato a ±89° di default; yaw
  riportato in [0, 360).
- La visuale a render è `visuale_ultimo_tick.rotated(delta_pendente)`, con la stessa funzione che
  il tick usa per il delta totale: tra due tick la visuale ruota senza latenza aggiunta, e il raggio
  dello sparo (`visuale_ultimo_tick.rotated(press.mouse)`) parte esattamente dove si vedeva il
  mirino al clic.

## Alternative considerate

- Binding annidati nelle azioni: un errore in meno ("azione sconosciuta") ma remap meno leggibili e
  nessuna lista unica degli ingressi usati; scartata.
- Tasti come enum RON (`Key(KeyW)`): il primo errore ferma il parsing e l'elenco "atteso"
  conterrebbe 194 nomi; scartata a favore di stringhe convalidate dopo il parsing. Accettare
  entrambe le forme non si può con `ron` 0.12 (un identificatore nudo arriva come valore unit,
  senza il nome): `Key(KeyW)` dà un errore che chiede le virgolette.
- Stesso ingresso su più azioni (con un avviso): utile per i menu, ma in un FPS è quasi sempre un
  conflitto; si potrà riaprire con un nuovo ADR.
- Campione sub-tick solo per `Fire` (nome cablato o flag nei binding): più casi speciali senza
  vantaggi; il costo di un campione per ogni pressione è trascurabile.
- Tasti verso `Axis2` (con una direzione per binding): non serve al trainer, bastano due `Axis1`
  (`MoveForward`, `MoveRight`).
- Timestamp assoluti (µs) nell'accumulatore: `ferro_input` dovrebbe conoscere l'orologio del loop.
- Solo `alpha` nel campione (prima versione): ambiguo con più tick per frame, lo stesso alpha
  indica coppie di tick diverse e le hitbox risulterebbero sfasate di un tick (7,8 ms di moto
  del bersaglio); scartato in revisione.
- Tick mostrato assoluto nella pressione: sempre scritto nel file, senza un default omettibile, e
  senza un valore per il mondo prima del tick 0; `ticks_behind` relativo è 1 quasi sempre.
- Stick sommati senza limite: due stick sulla stessa azione uscirebbero da [-1, 1]²; vietarli
  sarebbe più restrittivo della regola di `Axis1`, che somma e limita.

## Conseguenze

- `ferro_app` calcola `at` per ogni evento, chiama `set_shown(SimTime.tick, alpha)` dopo aver
  presentato un frame e `finish_tick` a ogni tick; passa mouse e tastiera solo con la finestra a
  fuoco e il cursore catturato.
- Il controller FPS (fase successiva di M6) legge `presses` di `Fire`, `mouse` e `axes`, usa
  `ViewAngles::rotated` sia nel tick sia a render, e prova le hitbox nelle posizioni interpolate
  con `alpha` tra gli stati dopo i tick T − `ticks_behind` − 1 e T − `ticks_behind`: tiene una
  breve storia delle posizioni dei bersagli. Questo precisa il "fattore alpha mostrato" di
  ADR-0009.
