# ADR-0024: Pipeline HDR del frame — passate, MSAA, cielo, tonemapping

- Stato: Accettata
- Data: 2026-11-28
- Milestone: M3 (base per M4)
- Precisata da: [ADR-0028](0028-passate-del-frame.md) (elenco delle passate di M4, depth
  prepass, risoluzione MSAA nella passata `transparent`)
- Precisata da: [ADR-0102](0102-illuminazione-indiretta.md) (cielo HDRI, cielo procedurale che
  illumina la scena), [ADR-0104](0104-post-processing.md) (bloom, LUT 3D, vignetta e sharpening
  nella catena del post)
- Precisata da: [ADR-0106](0106-scena-di-riferimento-e-golden.md) (scena di riferimento e
  contact sheet AgX/ACES fitted su cui l'utente sceglie il tonemapper; AgX resta il predefinito
  provvisorio, esposizione 0 confermata)

## Contesto

Il design (§6) elenca le passate di un frame (opaque con MSAA 4x, sky, post con esposizione e
tonemapping AgX o ACES fitted configurabile) e vuole un render graph minimale: ogni passata è un
modulo con input e output dichiarati, in una lista esplicita. ADR-0021 annuncia il target HDR
`Rgba16Float` con MSAA 4x e tonemapping prima dell'uscita, ma non dice dove sta il cielo, come si
risolve l'MSAA, cosa succede alle debug view né quale tonemapper è predefinito (decisione aperta
del design §12).

## Decisione

- **Passate** (lista esplicita, ognuna una render pass con la sua coppia di timestamp):
  1. `opaque`: colore `Rgba16Float` (radianza lineare HDR) e profondità `Depth32Float`
     reverse-Z, entrambi MSAA 4x; colore azzerato a nero, profondità a 0; entrambi conservati
     per la passata successiva.
  2. `sky`: triangolo a schermo intero a profondità 0 con confronto `Equal`, quindi disegnato
     solo dove non c'è geometria (test di profondità per campione: bordi MSAA corretti, cielo
     calcolato solo dove si vede). Alla fine il colore MSAA si risolve in una texture
     `Rgba16Float` a un campione; colore MSAA e profondità si scartano. Le passate di M4
     (trasparenti, particelle) vanno tra `sky` e la risoluzione, che si sposta sull'ultima
     passata multicampionata.
  3. `tonemap`: triangolo a schermo intero che legge la texture HDR risolta (1:1,
     `textureLoad`), moltiplica per l'esposizione `2^exposure_ev` e applica il tonemapper verso
     un formato sRGB: `Rgba8UnormSrgb` per le catture, il formato della superficie (o la sua
     vista sRGB) per le finestre (ADR-0026). Una pipeline per formato di uscita, creata al primo
     uso.
- **MSAA fisso a 4x**: niente impostazione; WebGPU garantisce 4 campioni e la risoluzione per
  `Rgba16Float` e `Depth32Float`, quindi funziona uguale su GPU reali e lavapipe.
- **Cielo procedurale** in `RenderScene::sky` (fa parte dell'ambiente della scena, design §5):
  `Sky { zenith, horizon, ground, intensity }`, radianze lineari; sopra l'orizzonte si sfuma da
  `horizon` a `zenith` con l'elevazione, sotto si passa a `ground` entro pochi gradi. Sostituisce
  `RenderSettings::clear_color`; un cielo con tre colori uguali dà uno sfondo uniforme.
- **Tonemapper** (`RenderSettings::tonemapper`): `agx` (predefinito), `aces_fitted`, `none`.
  - AgX: curva base di Troy Sobotka nella forma "minimal AgX" (matrice di inset, codifica log2
    tra -12,47 e +4,03 EV, sigmoide approssimata da un polinomio, matrice di outset, esponente
    2,2 verso il lineare dell'uscita sRGB).
  - ACES fitted: approssimazione di Stephen Hill (sRGB → AP1 con RRT_SAT, fit razionale di RRT
    e ODT, ritorno a sRGB).
  - `none`: solo esposizione e clamp a [0, 1]; serve ai test che verificano valori esatti.
  - Il predefinito è AgX perché il design chiede un tonemapping neutro (§2); resta provvisorio
    finché non si sceglie sugli screenshot della scena di riferimento in M4.
- **Esposizione** in EV (`exposure_ev`, da -16 a 16, predefinita 0).
- **Debug view**: la passata opaque scrive nel target HDR il valore grezzo della vista; la
  passata tonemap non applica esposizione né curva e memorizza albedo come colore (codificato
  sRGB) e normali, roughness e metallic come valori grezzi (ADR-0021). La nuova vista
  `lighting` (sola luce, design §6) è HDR e passa da esposizione e tonemapper come l'immagine
  finale. In tutte le debug view il cielo è nero.
- **Metriche**: ogni passata riporta draw call, triangoli e tempo GPU (`null` senza timestamp
  query); i totali del frame sono le somme. I triangoli a schermo intero contano come un
  triangolo per draw call.

## Alternative considerate

- Cielo disegnato prima della geometria: più semplice, ma calcolato su tutti i pixel.
- Cielo composto nella passata tonemap usando l'alpha di copertura: un pixel in meno da
  calcolare, ma le trasparenti di M4 non avrebbero il cielo dietro di sé.
- Opaque e sky nella stessa render pass: si risparmia un load/store dei target MSAA (gratuito
  sulle GPU desktop), ma si perde il tempo GPU separato per passata.
- MSAA configurabile (1 o 4 campioni): il doppio delle pipeline senza un bisogno del trainer.
- ACES fitted predefinito: più contrasto e saturazione, meno neutro di quanto chiede il design.

## Conseguenze

- I test che verificano colori esatti usano `tonemapper: none`; le debug view restano esatte a
  meno della precisione di `Rgba16Float` e della media MSAA sui bordi.
- Il JSON delle catture riporta tonemapper ed esposizione (in `settings`) e tre passate
  (`opaque`, `sky`, `tonemap`).
- `RenderScene` e `RenderSettings` hanno `serde(default)`: i file senza i campi nuovi restano
  validi; `clear_color` non esiste più.
