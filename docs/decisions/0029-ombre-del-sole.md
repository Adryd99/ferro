# ADR-0029: Ombre del sole — cascaded shadow maps stabili, PCF, bias e stile

- Stato: Accettata
- Data: 2026-11-28
- Milestone: M4

## Contesto

Il design (§2, §6) chiede ombre del sole "nette ma con bordo morbido": Cascaded Shadow Maps con
3–4 cascade e PCF morbido, colore e intensità delle ombre come parametri di stile, ombre di luci
locali solo per spot selezionati. In un FPS la camera si muove e ruota di continuo: un bordo
d'ombra che sfarfalla (shimmering) si nota subito. Vanno fissati divisione delle cascade,
stabilizzazione, bias, filtro e il modo in cui colore e intensità entrano nello shading di
ADR-0025.

## Decisione

- **Impostazioni** `RenderSettings::shadows` (`ShadowSettings`, tutte con default): `enabled`
  (sì), `cascades` (1–4, default 4), `resolution` (lato della mappa di ogni cascade, potenza di
  due tra 256 e 4096, default 2048), `distance` (metri coperti dalla camera, default 60),
  `split_lambda` (0–1, default 0,8), `softness` (raggio del PCF in texel, 0–4, default 1),
  `normal_bias` e `depth_bias` (in texel, 0–8, default 1,5 e 1), `color` e `intensity`
  (stile, sotto).
- **Divisione**: schema "practical split" tra `near` della camera e `min(distance, far)`:
  `d_i = λ·n·(f/n)^(i/N) + (1-λ)·(n + (f-n)·i/N)`.
- **Cascade stabili**: ogni cascade è la **sfera minima** che contiene la sua fetta di frustum
  (forma chiusa: dipende solo da near, far, fov e aspetto della fetta, non dall'orientamento
  della camera), con il raggio arrotondato per eccesso a 1/16 di metro; la mappa copre la sfera
  più un margine di 8 texel per lato (spazio per l'aggancio e per il kernel del PCF, così ogni
  fetta si campiona sempre dalla sua cascade). Lo spazio luce ha
  orientamento fisso (guarda lungo `sun.direction`, alto +Y, o +Z con un sole quasi verticale) e
  origine nell'origine del mondo; il centro della sfera, espresso in quello spazio, si aggancia a
  multipli interi di un texel (`2R / resolution`). Rotazioni e spostamenti della camera spostano
  la mappa a passi di texel interi: niente shimmering.
- **Proiezione** ortografica reverse-Z (ADR-0021: vicino al sole → 1, lontano → 0): `x, y` in
  `[-R, R]` attorno al centro agganciato; in profondità dal retro della sfera fino al caster più
  vicino al sole tra quelli che toccano la cascade (sfere di ingombro sulla CPU), così nessun
  caster viene tagliato senza la feature di depth clamp, che WebGPU non garantisce.
- **Rendering**: una `Depth32Float` 2D array con un layer per cascade, una render pass per
  cascade (confronto `Greater`, bias di pendenza del rasterizzatore). I caster si scartano per
  cascade sulla CPU (la loro sfera contro il quadrato della cascade). Proiettano ombra tutti i
  modelli tranne `Transparent`; `Foliage` con alpha test e senza back-face culling (ADR-0101).
- **Campionamento**: si usa la prima cascade la cui mappa contiene il punto spostato lungo la
  normale geometrica di `normal_bias` texel (in metri della cascade), con un margine pari al
  kernel del PCF. Confronto `GreaterEqual` con `depth_bias` texel convertiti in profondità della
  cascade. **PCF**: griglia 3×3 di campioni di confronto bilineari (2×2 in hardware) a distanza
  `softness` texel, pesi a tenda (1-2-1): bordo morbido largo circa `2·softness + 1` texel.
  Oltre `distance` niente ombra, con una dissolvenza nell'ultimo 10%.
- **Ombra e `wrap`** (ADR-0025): nella fascia attorno al terminatore in cui il wrap porta luce
  (`n·l` tra `-wrap` e `+wrap`) la mappa non distingue l'ombra propria della superficie da una
  proiettata, e la spegnerebbe sempre. Lì la visibilità sfuma verso 1:
  `v' = mix(1, v, saturate((n·l + wrap) / (2·wrap)))`; oltre `+wrap` vale l'ombra piena, sotto
  `-wrap` il wrap è già zero. Con `wrap = 0` l'ombra è quella fisica.
- **Stile** (design §2): il termine del sole (diffuso, speculare e la parte di sole del rim di
  ADR-0025) si moltiplica per `mix(1, color, intensity · (1 - v))`, dove `v` è la visibilità
  del PCF (1 = in luce). Default `color: (0, 0, 0), intensity: 1`: ombra fisica, l'ambiente
  resta. Con `intensity < 1` l'ombra lascia passare una parte del sole, con `color` colorato la
  tinge (ombre bluastre), senza zone nere. Ambiente e luci locali non cambiano.
- **Debug view** `shadow_cascades`: colore per cascade (0 rosso, 1 verde, 2 blu, 3 giallo, fuori
  grigio) scurito dove il punto è in ombra, scritto come valore grezzo (ADR-0021).
- **Ombre delle spot**: rimandate (nessun bisogno del trainer in M4: atlante, matrici per luce
  e passate in più); la struttura per cascade si estende a un atlante quando serviranno.

## Alternative considerate

- Cascade adattate ai vertici della fetta (box minimo): mappe più strette ma dimensione e
  orientamento cambiano con la camera, quindi shimmering.
- Shadow map di varianza (VSM/EVSM): bordi morbidi a basso costo ma light bleeding e più
  memoria; il PCF a 9 campioni basta per lo stile.
- Selezione della cascade per profondità di vista: più semplice, ma vicino ai bordi della sfera
  il kernel del PCF esce dalla mappa; la selezione per contenimento usa sempre la cascade più fine
  valida.
- Fusione tra cascade: costo doppio nella fascia di transizione; con le sfere stabili il salto di
  risoluzione è poco visibile.

## Conseguenze

- Precisa ADR-0025 (il termine del sole ora è ombreggiato) e ADR-0021 (anche le shadow map sono
  reverse-Z).
- Le matrici delle cascade stanno nell'uniform `Frame`; la loro costruzione è una funzione pura
  testata senza GPU (copertura del frustum, aggancio ai texel, stabilità al movimento).
- I test GPU verificano che un'area coperta sia più scura di una in luce e che la debug view
  mostri le cascade in ordine di distanza.
