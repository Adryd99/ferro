# ADR-0050: Input — binding, eventi grezzi, frame di input e visuale

- Stato: Accettata
- Data: 2026-11-28
- Milestone: M6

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
  - `Axis2` ← `MouseMotion` (delta del tick in count, senza scala) oppure `GamepadStick`
    (posizione in [-1, 1]²), mai mescolati nella stessa azione perché le unità sono diverse.
  - `scale` vale solo per `Axis1` e deve essere finito e diverso da zero.
- La validazione restituisce **tutti** gli errori come `ferro_core::Diagnostic` (file, riga,
  colonna, campo, atteso, trovato, con un suggerimento quando c'è un nome vicino): tasto
  sconosciuto, azione sconosciuta o dichiarata due volte, nome di azione non valido
  (`[A-Za-z_][A-Za-z0-9_]*`), binding duplicato, ingresso incompatibile con il tipo, `scale` non
  valido. **Ogni ingresso pilota al massimo un'azione**: lo stesso ingresso in due binding è un
  "binding duplicato" anche se le azioni sono diverse.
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
    `alpha` (fattore di interpolazione del frame mostrato in quel momento, impostato dal loop con
    `set_render_alpha`; default 1, cioè l'ultimo tick mostrato per intero);
  - `released` e `held`: insiemi ordinati di azioni `Button` rilasciate nel tick e premute a fine
    tick. Pressione e rilascio nello stesso tick compaiono entrambi (`held` non la contiene);
  - `axes` (`Axis1`) e `axes2` (`Axis2`): mappe ordinate con i soli valori diversi da zero;
  - `mouse`: delta raw totale del tick in count.
- Il campione sub-tick c'è per **ogni** pressione di un'azione `Button`, non solo per `Fire`:
  l'engine non ha nomi speciali e il gioco legge le pressioni di `Fire`. `pressed` è l'insieme
  ordinato delle azioni in `presses`.

### Sensibilità e visuale

- La sensibilità è in gradi per count (`f32`); preset Valorant (0,07 × sens) e CS2 (0,022 × sens);
  conversione con cm/360 a un DPI dato: `cm = 360 × 2,54 / (gradi_per_count × dpi)`. I calcoli di
  conversione sono in `f64`. In RON: `Valorant(0.4)`, `Cs2(1.2)`, `DegreesPerCount(0.028)`,
  `CmPer360(cm: 40.8, dpi: 800)`.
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
  conterrebbe 194 nomi; scartata a favore di stringhe convalidate dopo il parsing.
- Stesso ingresso su più azioni (con un avviso): utile per i menu, ma in un FPS è quasi sempre un
  conflitto; si potrà riaprire con un nuovo ADR.
- Campione sub-tick solo per `Fire` (nome cablato o flag nei binding): più casi speciali senza
  vantaggi; il costo di un campione per ogni pressione è trascurabile.
- Tasti verso `Axis2` (con una direzione per binding): non serve al trainer, bastano due `Axis1`
  (`MoveForward`, `MoveRight`).
- Timestamp assoluti (µs) nell'accumulatore: `ferro_input` dovrebbe conoscere l'orologio del loop.

## Conseguenze

- `ferro_app` calcola `at` per ogni evento, chiama `set_render_alpha` dopo aver presentato un frame
  e `finish_tick` a ogni tick; passa mouse e tastiera solo con la finestra a fuoco e il cursore
  catturato.
- Il controller FPS (fase successiva di M6) legge `presses` di `Fire`, `mouse` e `axes`, e usa
  `ViewAngles::rotated` sia nel tick sia a render.
