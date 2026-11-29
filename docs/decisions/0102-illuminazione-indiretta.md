# ADR-0102: Illuminazione indiretta — ambiente HDRI, cielo procedurale e light probe

- Stato: Accettata
- Data: 2026-11-28
- Milestone: M4
- Precisata da: [ADR-0190](0190-bake-dei-light-probe.md) (bake della griglia con un path tracer
  CPU deterministico, probe dentro la geometria), [ADR-0191](0191-file-dei-probe-cotti.md) (file
  `.probes` binario con intestazione RON, percorso `baked/<scena>.probes`)

## Contesto

Il design (§2, §6) vuole la luce ambiente da IBL (un HDRI: irradianza in SH e mappa speculare
prefiltrata, calcolate al caricamento) più una griglia di light probe SH L2 precalcolata da
`ferro bake` (M10), niente GI in tempo reale. ADR-0025 usava un ambiente uniforme come
segnaposto fino all'IBL. Vanno fissati: il formato dell'ambiente in `RenderScene` (handle,
intensità, rotazione), cosa succede senza HDRI (il cielo procedurale di ADR-0024 resta lo
sfondo e deve illuminare), come e dove si calcolano cubemap, SH, speculare e BRDF LUT, il formato
dei probe e il loro campionamento.

## Decisione

- **Risorsa ambiente**: `Renderer::add_environment(label, &TextureData) -> EnvironmentHandle`.
  L'ingresso è un'immagine equirettangolare HDR come la carica `ferro_assets` (`Rgba16Float` o
  `Rgba32Float`, un layer, non cube, larghezza = 2 × altezza, altezza ≥ 8); si usa il livello 0.
  Mappatura: direzione `d` → `u = 0,5 + atan2(d.x, -d.z) / 2π`, `v = acos(d.y) / π` (il centro
  dell'immagine guarda verso -Z, la sua destra verso +X, la riga 0 è lo zenit).
- **Calcolo sulla GPU al caricamento** (compute shader, un solo submit):
  1. cubemap sorgente `Rgba16Float` di lato `S` = la potenza di due ≤ larghezza / 4, tra 32 e
     1024, con 2×2 campioni bilineari per texel letti con `textureLoad` (quindi anche
     `Rgba32Float`, che non è filtrabile), limitati all'intervallo dei half float (0–65 504), e
     una catena di mip a box filter: è lo sfondo e l'ingresso dei filtri;
  2. **irradianza SH L2**: proiezione della radianza (pesi di angolo solido normalizzati a 4π) dal
     mip della sorgente di lato ≤ 32, riduzione in un solo workgroup in ordine fisso (niente
     atomiche, risultato ripetibile), convoluzione con il coseno (A0 = π, A1 = 2π/3, A2 = π/4) e
     divisione per π: valutata nella normale `n` dà la radianza diffusa di una superficie bianca;
  3. **speculare prefiltrata GGX**: cubemap di lato `P = min(S, 128)` con 6 livelli, roughness
     percettiva `livello / 5`, 64 campioni di Hammersley per texel con filtered importance
     sampling (il mip letto dalla sorgente segue la pdf del campione); il livello 0 è la
     sorgente al lato `P`;
  4. **BRDF LUT** 64×64 (n·v, roughness) dello split-sum, con la visibilità di Smith correlata
     della luce diretta (ADR-0025) e 128 campioni sulle normali visibili (Heitz 2018: ogni
     campione pesa G2(v, l)/G1(v)), entro 0,01 dall'integrale anche a incidenza radente,
     calcolata una volta alla creazione del renderer. Il texel (i, j) vale
     n·v = (i + 0,5)/64 e roughness (j + 0,5)/64: lo shading la legge in uv = (n·v, roughness).
- **Ingresso valido**: ogni texel del livello 0 deve avere radianza finita; un infinito o un NaN
  (che renderebbe NaN tutte le SH e buona parte della speculare) è un errore
  `InvalidEnvironment` che nomina il texel.
- **Scena**: `RenderScene::environment: Option<Environment { map, intensity, rotation_degrees }>`.
  `intensity` (≥ 0) moltiplica sfondo e luce dell'ambiente; `rotation_degrees` lo ruota attorno
  a +Y (antiorario visto dall'alto). Con un ambiente la passata `sky` disegna la cubemap sorgente.
  Senza, il `Sky` procedurale resta lo sfondo analitico e viene cotto con lo stesso calcolo in
  una cubemap di lato 64 (speculare 32) ogni volta che cambia (confronto esatto dei valori), così
  il ripiego illumina la scena come un HDRI. `RenderScene::ambient`, il segnaposto uniforme di
  ADR-0025, è rimosso.
- **Shading** (precisa ADR-0025): diffuso indiretto `(1 - (F0·A + B)) · (1 - metallic) · albedo
  · E(n)/π`, speculare `(F0·A + B) · prefiltrata(R, lod = roughness · 5)`, con (A, B) dalla LUT;
  entrambi moltiplicati per l'occlusione (ORM.r per l'SSAO di ADR-0103) e per
  `RenderSettings::indirect_intensity` (≥ 0, default 1; 0 spegne la luce indiretta, uno degli
  interruttori della contact sheet del look). Il rim usa l'irradianza diffusa in `n` al posto
  dell'ambiente uniforme. Forno bianco: un ambiente uniforme di radianza L dà esattamente L su un
  dielettrico bianco.
- **Sole e HDRI**: il sole analitico resta la luce diretta (con le ombre); un HDRI con il disco
  solare lo conta una seconda volta, nel diffuso e nello speculare. Vanno usati HDRI con il sole
  tolto o attenuato, o un'intensità più bassa; il cielo della scena di riferimento ha un disco
  moderato.
- **Light probe**: formato `ProbeGrid { min, max, counts, coefficients }` (serde, JSON Schema,
  `deny_unknown_fields`; lo scriverà `ferro bake` in M10). I probe stanno ai vertici di una
  griglia regolare da `min` a `max`, `counts` probe per asse (≥ 1; un asse con un probe solo non
  ha limiti); i coefficienti sono gli SH L2 della radianza incidente in world space, nell'ordine
  Y00, Y1-1 (y), Y10 (z), Y11 (x), Y2-2 (xy), Y2-1 (yz), Y20 (3z² - 1), Y21 (xz), Y22 (x² - y²)
  con le costanti reali standard, x più veloce, poi y, poi z; al massimo 65 536 probe.
  `Renderer::add_probe_grid(label, &ProbeGrid) -> ProbeGridHandle` convolve i coefficienti sulla
  CPU e li carica in uno storage buffer; `RenderScene::probes: Option<ProbeGridHandle>`, nessuna
  griglia di default. Il conteggio dei probe è esatto (nessun overflow con conteggi enormi letti
  da un file): oltre il limite `validate` restituisce l'errore sul campo `counts`.
- **Campionamento dei probe** nel fragment: dentro il box interpolazione trilineare degli SH
  degli 8 probe vicini, valutata in `n` (la base si calcola una volta e si sommano i valori dei
  probe, pesati: equivale a valutare i coefficienti interpolati); fuori dal box si torna
  all'irradianza dell'ambiente entro
  metà del passo più piccolo della griglia. I probe sostituiscono solo il diffuso dell'ambiente
  (lo speculare resta l'ambiente) e non sono scalati da `Environment::intensity`: sono già il
  risultato del bake.
- **Debug view** `probes`: la luce diffusa indiretta (probe o ambiente) di una superficie bianca,
  esposta e tonemappata come `lighting`, senza occlusione.
- **Bind group 3** delle passate forward: AO (ADR-0103), speculare, BRDF LUT, sampler, SH
  dell'ambiente, griglia e coefficienti dei probe. Vive nei target del frame e si ricrea solo
  quando cambiano ambiente o probe; il ripiego procedurale si ricuoce nelle stesse texture.

## Alternative considerate

- Ambiente uniforme come ripiego senza HDRI: due percorsi nello shader e uno sfondo che non
  illumina la scena.
- SH calcolate sulla CPU con un readback: un'attesa della GPU a ogni caricamento, e i numeri
  della CPU non sarebbero quelli dello shader.
- Approssimazione analitica di Karis del termine DFG (M3): tolta. Usa un'altra G
  (Schlick-Smith) e si discosta dalla LUT fino a 0,35; il riferimento dei test è l'integrale
  dello split-sum calcolato sulla CPU per quadratura sul vettore medio.
- LUT con 1024 o più campioni della sola distribuzione GGX: a incidenza radente converge
  lentamente (128 campioni sbagliavano A fino a 0,13, 1024 ancora di 0,045); il campionamento
  delle normali visibili arriva a 0,006 con gli stessi 128.
- Probe in texture 3D (7 texture RGBA per i 27 coefficienti): filtro trilineare in hardware (9
  letture invece di 72), ma 7 slot di texture e un formato in più da mantenere; da valutare con il
  benchmark quando ci saranno probe veri (M10).
- Reflection probe locali: nessun bisogno del trainer in M4.

## Conseguenze

- Precisa ADR-0025 (l'ambiente uniforme diventa IBL) e ADR-0024 (il cielo può essere un HDRI).
- Il primo frame di ogni renderer cuoce il cielo procedurale (una manciata di compute pass
  piccoli); un frame con un cielo diverso dal precedente lo ricuoce.
- Test GPU: forno bianco con HDRI e cielo uniformi, orientamento della mappatura e rotazione,
  irradianza SH di un emisfero (`L · (1 + cos θ) / 2`, esatta in L2), probe interpolati e ritorno
  all'ambiente fuori dalla griglia, la LUT letta dalla GPU contro l'integrale, la sua lettura in
  uv = (n·v, roughness) su un dielettrico liscio a incidenza radente, `indirect_intensity`.

## Revisione di M4 (2026-11-28)

Dopo la revisione del ramo `w2/lighting`: la LUT campiona le normali visibili (prima la sola
GGX, con errori fino a 0,13 a incidenza radente) ed è letta senza il rimappaggio di mezzo texel
(che spostava gli ingressi fino a 0,008, pensato per texel in i/63); un texel non finito
dell'immagine è un errore e la cubemap sorgente resta nei half float finiti; il conteggio dei
probe non va più in overflow; il campionamento dei probe valuta la base una volta (circa metà
del costo misurato, stessa immagine); la frase sul riferimento di Karis nei test è corretta.
Restano da valutare con il benchmark di M10 le texture 3D dei probe.
