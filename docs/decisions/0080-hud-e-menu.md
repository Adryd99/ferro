# ADR-0080: HUD e menu (`ferro_ui`) — formato RON, layout, binding, mirino, rendering

- Stato: Accettata
- Data: 2026-11-28
- Milestone: M8
- Precisata da: [ADR-0132](0132-strumenti-dei-contenuti-condivisi.md) (posizioni e percorsi dei campi con `RonSlice` e `SourceMap` di `ferro_core`)

## Contesto

Il design (§8) chiede un'interfaccia minima in modalità retained, definita in RON: testo,
rettangoli, immagini, barre e mirino; ancoraggi (angoli, centro) e scala per risoluzione;
binding a valori di gioco (`text: bind("stats.accuracy", format: "{:.0}%")`); mirino
configurabile come in Valorant/CS2; menu avvio, pausa e impostazioni, "niente framework di UI
complesso". La UI è la passata 9 (§6): sopra tutto, senza post-processing. ADR-0005 mette
`ferro_ui` allo strato 4, fratello di `ferro_render`: disegna con wgpu su una texture del
chiamante e non conosce il renderer.

Il design non dice: la sintassi RON valida dei nodi (`bind(...)` non è RON), la regola di
scala, come si allinea al pixel, l'ordine di disegno tra testo e quad, come si trattano i
colori sRGB, quale font usare senza file di font nel repository, come si naviga un menu.

## Decisione

1. **Formato.** Un file `ui/*.ron` è uno `Screen(nodes: [...], menu: (...))`. I nodi sono
   varianti con campi nominati: `Text`, `Rect`, `Image`, `Bar`, `Crosshair`. Campi comuni:
   `id`, `anchor`, `offset`, `size`, `visible`. Colori come stringhe `"#RRGGBB"` o
   `"#RRGGBBAA"`, sRGB, alpha non premoltiplicata. Il testo è `Literal("...")` oppure
   `Bind(key: "stats.accuracy", format: "{:.0}%")`, la forma RON della notazione del design.
   Una barra legge `value: "player.health"` tra `min` e `max`. `Rect` e `Image` senza `size`
   coprono tutto lo schermo (sfondi e overlay a qualsiasi rapporto d'aspetto).
2. **Layout e scala.** Nove ancore (`TopLeft`, `Top`, `TopRight`, `Left`, `Center`, `Right`,
   `BottomLeft`, `Bottom`, `BottomRight`). Misure in pixel di riferimento su 1920×1080, con
   `s = min(W / 1920, H / 1080)`. Fattori dell'ancora `ax, ay ∈ {0, ½, 1}`; il nodo usa la
   stessa ancora come proprio punto di aggancio: `x = ax·W + offset.x·s − ax·size.x·s` (e
   così `y`); `offset` positivo va a destra e in basso. I bordi si arrotondano al pixel uno per
   uno (`round`, metà lontano da zero): `x0 = round(x)`, `x1 = round(x + size.x·s)`, così
   elementi adiacenti non lasciano buchi. Oltre 16:9 la scala segue l'altezza e le ancore
   seguono i bordi reali; sotto 16:9 segue la larghezza e l'HUD resta dentro lo schermo.
   La validazione accetta offset e dimensioni fino a ±10000 pixel di riferimento
   (`MAX_EXTENT`, circa cinque schermi); il layout non va mai in panic: le coordinate in pixel
   sono limitate a ±2^24 (`MAX_PIXEL`) e l'aritmetica dei pixel satura, qualunque sia l'input.
3. **Ordine di disegno.** Ordine del file (algoritmo del pittore). Quad e testi si alternano
   in lotti: un quad dopo un testo apre un nuovo lotto, così un rettangolo può coprire un
   testo precedente. Il menu si disegna dopo i nodi: prima i quad delle righe, poi i testi.
4. **Binding.** Il gioco espone i valori con il trait `ValueSource` (chiave →
   `Number(f64)`, `Text`, `Bool`). Formatter: `{}`, `{:.N}` con N da 0 a 9, `{{` e `}}`;
   esattamente un segnaposto per formato. Numeri formattati come in Rust (decimale esatto,
   metà al pari), `-0` scritto `0`; la precisione su testo e booleani tronca. Valore mancante
   → `--` e chiave elencata in `DrawList::missing_values`; una barra legata a un testo o a un
   booleano resta vuota e la chiave va in `DrawList::wrong_type_values`. `DrawList::append`
   rifiuta (errore `SizeMismatch`) una lista impaginata per un'altra risoluzione.
   `visible: "chiave"` mostra il nodo solo se il valore è vero (`Bool(true)`, numero diverso
   da zero, testo non vuoto). La UI legge i valori a ogni frame e non scrive mai nello stato
   simulato (ADR-0007).
5. **Mirino.** Al centro dello schermo più `offset`. Spessore `t`, lunghezza e contorno in
   pixel di riferimento convertiti con `max(1, round(v·s))` (lunghezza 0 resta 0), gap con
   `round(gap·s)` e può essere negativo come in CS2. Box centrale `t×t` con origine
   `floor((W − t)/2)`, `floor((H − t)/2)`; i quattro bracci partono a `gap` pixel dal box; il
   punto centrale è il box. Il contorno nero (spessore, opacità) è l'unione dei rettangoli
   espansi meno il riempimento, scomposta in rettangoli disgiunti: ogni pixel è coperto da un
   solo quad, quindi l'alpha è esatta anche con colori semitrasparenti. La scomposizione usa
   una griglia compressa (celle tra i bordi distinti degli al più dieci rettangoli), quindi il
   costo non dipende dalla dimensione del mirino in pixel. `CrosshairStyle::validate` controlla
   un mirino caricato dalle impostazioni del giocatore prima di `Screen::set_crosshair_style`.
6. **Colori e target.** Lo shader lavora in lineare. Con un target sRGB codifica l'hardware;
   con un target non sRGB lo shader scrive valori già codificati e il blending avviene in
   gamma (lo stesso comportamento di `glyphon::ColorMode::Web`). Il colore di pulizia segue
   la stessa regola.
7. **Testo.** glyphon 0.12, nessun a capo automatico, allineamento orizzontale dato
   dall'ancora, posizione arrotondata al pixel. Font: file o byte passati dal chiamante,
   altrimenti un font di sistema scelto dalla prima famiglia presente di una lista fissa
   (Inter, Segoe UI, Arial, Helvetica, Roboto, Noto Sans, DejaVu Sans, Liberation Sans,
   Ubuntu, Cantarell, Open Sans, Verdana), locale fissa `en-US`. Senza font i testi non si
   disegnano, il rendering lo conta e i test sui pixel di testo risultano saltati.
8. **Immagini.** Il chiamante registra `TextureData` per `AssetPath` (formati `Rgba8Unorm`,
   `Rgba8UnormSrgb`, `Rgba16Float`, BC7 se il device ha `TEXTURE_COMPRESSION_BC`); la UI non
   legge file. Un'immagine non registrata diventa un quad magenta e un avviso nel report.
   `set_image` controlla prima ciò che wgpu rifiuterebbe (BC7 con lati non multipli di 4, lati
   oltre `max_texture_dimension_2d`) e crea la texture dentro uno scope d'errore wgpu: un
   errore diventa `UiError`, mai un panic.
9. **Menu.** `menu: (items: [...])` con `Button(action)`, `Slider(key, min, max, step,
   format)`, `Choice(key, options)`. La logica è pura: `MenuState` (focus) e `MenuInput`
   (`Up`, `Down`, `Left`, `Right`, `Confirm`, `Back`, `PointerMove`, `PointerPress`) danno al
   più un `MenuEvent` (`Changed`, `Action`, `Back`). Focus ciclico; slider con valore
   agganciato alla griglia del passo e limitato a `[min, max]`; opzioni cicliche; un clic sul
   cursore imposta il valore dalla posizione. `MenuStack` apre e chiude le schermate
   (`Open`, `Back`, `Resume`); `Back` sull'unica schermata aperta (la radice: avvio o pausa)
   non la chiude ma torna al gioco come `MenuEvent::Back`, che decide (dalla pausa riprende,
   sull'avvio non fa nulla). Le impostazioni (sensibilità, FOV, volume, risoluzione, frame
   cap) restano del gioco: il menu le legge da `ValueSource` e propone i cambi con
   `MenuEvent::Changed`. Le righe del menu si disegnano con gli stessi nodi (`Rect`, `Text`,
   `Bar`) posizionati dentro la riga.
10. **Contenuti di base.** `ferro_ui::builtin` contiene un HUD d'esempio e i menu `start`,
    `pause` e `settings` in RON (`crates/ferro_ui/content/ui/`), validati dai test. Sono
    esempi del motore con etichette in inglese, per test, strumenti e come modello: il trainer
    ne tiene le proprie copie in italiano in `games/angle_trainer/content/ui/` (ADR-0004).
11. **Frame di rendering.** wgpu applica `Queue::write_buffer` al `Queue::submit` successivo,
    prima di tutti i command buffer di quel submit. Perciò ogni chiamata a
    `UiRenderer::render` di un frame scrive in buffer propri (istanze e uniform dei quad,
    vertici e viewport di glyphon) e l'atlante dei glifi non scarta nulla fino a
    `UiRenderer::end_frame`, che il chiamante invoca una volta per frame dopo il submit: più
    liste (HUD e menu, schermo e cattura) si registrano prima di un solo submit. I buffer di un
    frame servono le chiamate del frame dopo, nello stesso ordine. Oltre 16 chiamate senza
    `end_frame` (`MAX_RENDERS_PER_FRAME`) `render` restituisce `UiError::FrameNotEnded`, così
    un `end_frame` dimenticato emerge subito invece di far crescere i buffer.
12. **Errori con posizione.** Ogni diagnostica di `parse_screen` ha file, riga, colonna e
    campo: per gli errori semantici la posizione si ricava dal percorso del campo
    (`nodes[2].max`) con una scansione tollerante del testo RON (un campo lasciato al default
    indica il valore scritto più vicino che lo contiene); per gli errori di sintassi si ricava il
    campo dalla posizione e, per i campi enum scritti come stringa (`text: "ACCURACY"`), si
    aggiunge la forma attesa (`Literal("...")` o `Bind(key: "...", format: "{}")`).

## Alternative considerate

- Un framework di UI (egui, iced): più grande del bisogno, contro "niente framework di UI
  complesso".
- Template con la chiave nel testo (`"{stats.accuracy:.0}%"`): più compatto, ma lontano dalla
  notazione del design.
- Varianti newtype (`Text((...))`): richiedono l'estensione RON `unwrap_variant_newtypes`, che
  `ferro_core::from_ron` non attiva.
- Scala solo sull'altezza: su schermi 4:3 l'HUD uscirebbe dai bordi.
- Arrotondare posizione e dimensione separatamente: dimensioni costanti, ma buchi o
  sovrapposizioni di un pixel tra elementi adiacenti.
- Contorno del mirino come rettangoli espansi disegnati sotto le linee: dove si sovrappongono
  o sotto linee semitrasparenti l'alpha si somma e compaiono quadrati più scuri.
- Mirino in pixel fisici non scalati: possibile in futuro con un'opzione, se il trainer deve
  replicare esattamente un gioco che non scala.
- Una sola chiamata a `render` per submit, documentata: più semplice, ma vieta HUD e menu in
  due chiamate o schermo e cattura nello stesso frame, e l'errore è silenzioso.
- Copie dei dati tramite l'encoder (staging buffer copiato prima della passata): ordinato senza
  `end_frame` per i quad, ma i vertici di glyphon passano comunque da `Queue::write_buffer` e
  l'atlante ha bisogno di un confine di frame per scartare glifi.
- Accettare una stringa semplice come `Literal`: serde e RON non distinguono bene una stringa
  da una variante enum senza un deserializzatore scritto a mano; la diagnostica con la forma
  attesa basta.

## Conseguenze

- `ferro_ui` dipende da `wgpu`, `glyphon`, `bytemuck`, `pollster`, `ferro_core` e
  `ferro_assets`; non da `ferro_render`. Lo shader è `shaders/ui/quad.wgsl`.
- Uso tipico: `let draw = ferro_ui::layout(&screen, size, &values, menu_state);` poi, dopo il
  post, `UiRenderer::render(device, queue, encoder, view, &draw, None)`, il submit
  dell'encoder e `UiRenderer::end_frame()`. `DrawList` è serializzabile in JSON
  (osservabilità, futura CLI).
- La scansione delle posizioni nel RON (`ferro_ui::source`) è utile a ogni formato di
  contenuto: è candidata a spostarsi in `ferro_core` accanto a `from_ron`.
- Test: layout su più risoluzioni e con valori estremi, formatter, binding, geometria del
  mirino al pixel, navigazione dei menu, validazione dei RON con posizioni, shader validato con
  naga senza GPU, rendering offscreen confrontato al pixel anche con più liste prima di un solo
  submit (saltato solo senza alcun adapter).
