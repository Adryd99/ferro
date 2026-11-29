# ADR-0104: Post-processing — bloom dual filter, LUT 3D, vignetta e sharpening

- Stato: Accettata
- Data: 2026-11-28
- Milestone: M4
- Precisata da: [ADR-0106](0106-scena-di-riferimento-e-golden.md) (valori predefiniti di bloom e
  vignetta provati e confermati sulla scena di riferimento)

## Contesto

Il design (§6, passata 8) elenca il post: bloom dual filter, esposizione, tonemapping AgX o ACES
fitted, color grading con LUT 3D, vignetta leggera, sharpening opzionale; il §2 lo vuole sobrio
("bloom leggero, tonemapping neutro, color grading per dare carattere alla mappa") e nitido.
ADR-0024 fissa esposizione e tonemapper; ADR-0028 riserva la passata `bloom` dopo `transparent`
e lascia il resto del post alla passata `tonemap`. Vanno fissati soglia e diffusione del bloom,
il formato della LUT e dove si applica, la forma della vignetta, l'algoritmo di sharpening e
l'ordine delle operazioni.

## Decisione

- **Bloom** (`RenderSettings::bloom`, `BloomSettings { intensity, threshold, knee }`, default
  0,2 / 1 / 0,5): la passata `bloom` costruisce una catena dual filter (Bjørge, 2015) in una
  texture `Rgba16Float` a mezza risoluzione con fino a 6 mip:
  1. il primo downsample legge l'immagine HDR risolta, la moltiplica per l'esposizione, applica
     la soglia con ginocchio morbido (curva quadratica tra `threshold · (1 - knee)` e
     `threshold · (1 + knee)`, lineare sopra) e la media di Karis (pesi `1 / (1 + luma)`) contro
     i firefly, e limita la radianza a 256 (niente infiniti in `Rgba16Float`);
  2. downsample a 5 tap (centro × 4, diagonali a ±1 texel) fino all'ultimo mip;
  3. upsample a 8 tap a tenda, sommato a ogni mip con blending additivo, dal più piccolo al
     primo.
  Nel tonemap il bloom (stesso upsample sul mip 0, diviso per il numero di livelli) per
  `intensity` si somma alla radianza esposta, prima della curva. Solo nella vista finale; con
  `intensity: 0` la passata svuota il mip 0 senza disegnare e il tonemap non lo legge.
- **Esposizione e tonemapper**: come ADR-0024; AgX resta il predefinito provvisorio fino alla
  scelta sugli screenshot della scena di riferimento.
- **LUT 3D** (`Lut3d`): `Lut3d::parse_cube(text, file)` legge il formato `.cube` (Adobe, Resolve):
  `TITLE`, `LUT_3D_SIZE` da 2 a 128, `DOMAIN_MIN`/`DOMAIN_MAX`, commenti `#` e N³ righe di tre
  valori con il rosso più veloce; `LUT_1D_SIZE`, righe malformate, dati mancanti o in più sono
  `Diagnostic` con file, riga e cosa ci si aspettava. `Lut3d::identity(size)` è generata in
  codice. `Renderer::add_lut(label, &lut) -> LutHandle` la carica come texture 3D
  `Rgba16Float` filtrata trilinearmente. `RenderSettings::lut: Option<LutHandle>` (nessuna di
  default: il grading si salta, con un'identità 2×2×2 legata ma mai letta) e `lut_strength`
  (0–1, default 1). Si applica ai valori codificati sRGB dopo la curva, come i `.cube` esportati
  dagli strumenti di grading: `mix(c, lut(c), strength)`.
- **Vignetta** `vignette` (0–1, default 0,2): `c · (1 - vignette · smoothstep(0,25, 1, r))`, con
  `r` la distanza dal centro divisa per mezza diagonale (0 al centro, 1 negli angoli).
- **Sharpening** `sharpening` (0–1, default 0, spento): contrast adaptive sharpening (AMD
  FidelityFX CAS, forma semplificata) sui valori tonemappati della croce di 5 pixel; i vicini
  usano il bloom del pixel centrale, che varia lentamente.
- **Ordine** nella vista finale: esposizione → + bloom → tonemapper → sharpening → LUT →
  vignetta → uscita sRGB. Le viste `lighting` e `probes` hanno solo esposizione e curva; le altre
  debug view nessun post (ADR-0021).

## Alternative considerate

- Bloom "fisico" senza soglia (la catena mescolata a pochi punti percentuali su tutta
  l'immagine): alone ovunque, meno controllabile; il design vuole un bloom leggero sulle sole luci
  forti (insegne, lampi di sparo).
- Gaussiane separabili per livello: più passate e più banda per lo stesso risultato.
- LUT applicata in lineare o in spazio log: non corrisponde ai `.cube` degli strumenti di grading.
- Sharpening in una passata separata: un target intermedio in più per una funzione spenta di
  default.

## Conseguenze

- Precisa ADR-0024 (catena del post nella passata `tonemap`) e ADR-0028 (`bloom` nella lista,
  nove passate).
- Test GPU: un pixel molto luminoso diffonde energia attorno a sé, uno sotto la soglia no; la LUT
  identità non cambia l'immagine di più di un livello; una LUT che inverte i colori li inverte con
  `lut_strength: 1` e non tocca nulla con 0; la vignetta scurisce gli angoli e non il centro; lo
  sharpening aumenta il contrasto di un bordo.
