# ADR-0100: Luci locali Forward+ a cluster

- Stato: Accettata
- Data: 2026-11-28
- Milestone: M4
- Precisata da: [ADR-0153](0153-decals-proiettati-nei-cluster.md) (decals assegnati ai cluster dalla
  stessa invocazione, con un loro record di 64 parole e i più recenti tenuti)

## Contesto

Il design (§6) vuole un Forward+ clustered: un compute shader assegna luci (e in M8 decals) a una
griglia di 16×9×24 cluster, la passata opaque illumina ogni pixel con le luci del suo cluster.
Servono il formato delle luci in `RenderScene` con unità coerenti con il sole di ADR-0025, la
divisione in profondità, un budget fisso con un errore chiaro oltre il limite e un algoritmo di
culling deterministico (le golden confrontano byte, ADR-0008).

## Decisione

- **Formato** (`RenderScene::lights: Vec<Light>`):
  `Light::Point(PointLight { position, color, intensity, range })` e
  `Light::Spot(SpotLight { position, direction, color, intensity, range, inner_angle_degrees,
  outer_angle_degrees })`, dati semplici serde con JSON Schema. Gli angoli sono semiaperture del
  cono (`0 <= inner <= outer < 90`).
- **Unità** (come il sole, ADR-0025): `color × intensity` è l'irradianza a 1 m su una superficie
  rivolta verso la luce. A distanza `d` l'irradianza è `color × intensity / max(d², 1 cm²)` per la
  finestra di Karis `saturate(1 - (d / range)^4)^2`, che arriva a zero esattamente a `range`. Le
  spot moltiplicano per `t²` con `t = saturate((cos θ - cos outer) / (cos inner - cos outer))`;
  l'intensità non dipende dall'apertura del cono. Lo shading è quello del sole: diffuso con
  `wrap`, speculare GGX limitato da `specular_clamp` rispetto all'irradianza della luce; il rim e
  le ombre restano del solo sole.
- **Budget**: al massimo **1024** luci per scena; oltre, `RenderError::InvalidScene` sul campo
  `lights` con il limite e il numero trovato. Sulla CPU le luci si scartano contro il frustum
  della camera (sfera di ingombro: centro e `range` per le point, sfera minima del cono per le
  spot); quelle rimaste vanno alla GPU e sono `visible_lights` nelle metriche.
- **Griglia**: 16 colonne × 9 righe sullo schermo (qualsiasi aspetto) × 24 fette in profondità
  esponenziali tra `near` e `far` della camera: la fetta `k` copre
  `near·(far/near)^(k/24) .. near·(far/near)^((k+1)/24)`; il fragment trova la sua con
  `floor(log2(d)·scale + bias)`.
- **Culling sulla GPU** (passata `light_culling`, ADR-0028): un'invocazione per cluster (gruppi
  da 16×9×1, 24 gruppi) calcola il box del cluster in view space e testa, **in ordine di indice**,
  la sfera di ogni luce visibile (in view space, calcolata dalla CPU). Ogni cluster ha un record
  fisso di 128 parole: il numero di luci e fino a **127** indici. Niente atomiche: l'ordine delle
  luci in un cluster è sempre crescente, quindi la somma nello shader e l'immagine sono
  ripetibili. Le luci oltre la 127ª di un cluster si scartano (si tengono gli indici più bassi);
  la debug view le mostra in bianco.
- **Debug view** `light_clusters`: per ogni pixel con geometria il numero di luci del suo
  cluster, su una rampa di colore (0 nero, poi blu, verde, giallo, rosso; 127 bianco), come
  valore grezzo.
- **Ombre delle luci locali**: non in M4 (ADR-0029).

## Alternative considerate

- Liste a lunghezza variabile con un contatore atomico globale: meno memoria, ma l'ordine degli
  indici dipende dallo scheduling della GPU e la somma in virgola mobile cambia tra un frame e
  l'altro.
- Tile 2D senza fette di profondità (Forward+ classico): più semplice, ma le luci davanti e dietro
  un oggetto finiscono nella stessa lista lungo i corridoi del trainer.
- Culling delle luci solo sulla CPU: con il budget di 1024 luci e 3456 cluster il ciclo per frame
  costerebbe millisecondi alla CPU.
- Intensità in lumen o candele: conversioni in più senza vantaggi finché il sole usa irradianze
  normalizzate (ADR-0025).

## Conseguenze

- Il buffer dei cluster occupa 3456 × 128 × 4 byte (1,8 MB), indipendente dalla risoluzione.
- I decals di M8 useranno la stessa griglia con un loro record per cluster.
- I test GPU verificano che una point illumini solo entro il suo raggio, che i cluster attorno a
  lei la contengano e che una spot illumini solo il suo cono; un test CPU confronta
  l'attenuazione con il valore atteso.
