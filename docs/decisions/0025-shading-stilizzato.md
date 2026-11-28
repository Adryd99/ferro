# ADR-0025: Shading stilizzato — GGX e parametri di stile

- Stato: Accettata
- Data: 2026-11-28
- Milestone: M3 (base per M4)
- Precisata da: [ADR-0029](0029-ombre-del-sole.md) (ombre e stile delle ombre sul termine del
  sole), [ADR-0100](0100-luci-locali-cluster.md) (luci locali con lo stesso shading)
- Precisata da: [ADR-0102](0102-illuminazione-indiretta.md) (IBL e light probe al posto
  dell'ambiente uniforme), [ADR-0103](0103-ssao-gtao.md) (occlusione dello schermo sulla sola
  luce indiretta)
- Precisata da: [ADR-0106](0106-scena-di-riferimento-e-golden.md) (parametri di stile dei
  materiali della scena di riferimento: muri e calcestruzzo con i valori dell'esempio del design
  §5, oggetti con più wrap e rim, nemico saturo con rim 0,35)

## Contesto

Il design (§2, §6) vuole un PBR metallic/roughness Cook-Torrance GGX a energia conservata, con
parametri di stile per materiale: `wrap`, `rim`, `specular_clamp`, `saturation` (esempio del
§5: `rim: 0.15, wrap: 0.2, specular_clamp: 0.6, saturation: 0.9`). Non fissa le unità delle
luci né le formule dei parametri di stile, che vanno decise una volta perché materiali,
golden e taratura del look dipendono da esse.

## Decisione

- **Unità**: `sun.color × sun.intensity` è l'irradianza su una superficie rivolta verso il sole
  (diffuso di Lambert `albedo / π`); `ambient.color × ambient.intensity` è una radianza uniforme
  da tutte le direzioni (diffuso ambiente `albedo × ambient`), segnaposto fino all'IBL di M4.
- **Speculare del sole**: distribuzione GGX, visibilità di Smith correlata in altezza, Fresnel di
  Schlick con `F0 = mix(0.04, albedo, metallic)`, `α = roughness²` con roughness percettiva
  limitata in basso a 0,045 (niente singolarità con una luce puntiforme).
- **Energia**: diffuso del sole pesato da `(1 - F)(1 - metallic)`. Ambiente: speculare
  `ambient × (F0·A + B)` con l'approssimazione analitica di Karis del termine DFG dello
  split-sum (i metalli non diventano neri sotto la sola luce ambiente), diffuso
  `(1 - (F0·A + B))(1 - metallic) × albedo × ambient`. L'occlusione (canale R dell'ORM)
  moltiplica solo l'ambiente.
- **Parametri di stile** (i valori predefiniti lasciano il PBR invariato, salvo il clamp):
  - `saturation` (≥ 0): sull'albedo prima della luce, interpolazione con la sua luminanza
    Rec. 709 (1 invariato, 0 grigio, > 1 più saturo, mai negativo).
  - `wrap` (0..1): il diffuso del sole usa `max((n·l + wrap) / (1 + wrap), 0)` al posto di
    `max(n·l, 0)`; lo speculare resta su `n·l`.
  - `specular_clamp` (≥ 0): lo speculare del sole `D·V·F·(n·l)` è limitato a `specular_clamp`
    per canale, quindi un riflesso non supera mai `specular_clamp ×` l'irradianza del sole. Con
    il valore predefinito 1 i dielettrici ruvidi e medi restano invariati e si attenuano solo i
    riflessi molto lucidi (metalli lisci).
  - `rim` (≥ 0): si aggiunge `rim × (1 - n·v)^4 × (ambient + irradianza del sole × max(n·l, 0)
    / π)`, senza moltiplicare per l'albedo: un bordo chiaro che stacca la silhouette dallo
    sfondo sia sul lato in luce sia su quello in ombra.
- **Emissione** sommata dopo la luce. `Unlit` = albedo + emissione, senza luci.
- **Vista `lighting`** (sola luce): lo shading `StandardPbr` del materiale con albedo bianco e
  senza emissione; i materiali `Unlit` appaiono bianchi.

## Alternative considerate

- Luci "alla Unity" con il π assorbito nell'intensità: l'intensità 6 dell'esempio del design
  darebbe un diffuso tre volte troppo luminoso.
- `specular_clamp` come semplice fattore di scala: non toglie i riflessi abbaglianti senza
  spegnere anche quelli deboli.
- Rim moltiplicato per l'albedo: più discreto, ma su oggetti scuri non stacca la silhouette,
  che è lo scopo del parametro (design §2, leggibilità).
- Diffuso di Burley o compensazione multiscattering: più costo e nessuna differenza visibile
  nello stile del trainer.

## Conseguenze

- `forward.wgsl` ha un fragment per modello (`fs_standard`, `fs_unlit`); le formule stanno in
  `shaders/lighting.wgsl` con i riferimenti a questo ADR.
- I test GPU verificano le proprietà (lato in luce più chiaro, effetto di ogni parametro di
  stile); la taratura dei valori del look è lavoro di M4 sulla scena di riferimento.
