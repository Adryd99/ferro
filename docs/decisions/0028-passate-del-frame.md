# ADR-0028: Elenco delle passate del frame, depth prepass e MSAA

- Stato: Accettata
- Data: 2026-11-28
- Milestone: M4
- Precisata da: [ADR-0103](0103-ssao-gtao.md) (passata `ssao`),
  [ADR-0104](0104-post-processing.md) (passata `bloom` e resto del post in `tonemap`)
- Precisata da: [ADR-0151](0151-particelle-nel-frame.md) (passata `particles` prima di
  `transparent`, prepass anche per soft particles e collisioni)
- Precisata da: [ADR-0153](0153-decals-proiettati-nei-cluster.md) (decals nello slot della opaque
  senza leggere il prepass, risorsa `DecalClusters` scritta da `light_culling`)
- Precisata da: [ADR-0203](0203-comando-ferro-bench.md) (`ferro bench`: statistiche dei tempi GPU
  per passata e dei contatori del frame, baseline per adapter)

## Contesto

Il design (§6) elenca nove passate (shadow, depth prepass, light culling, SSAO, opaque, sky,
transparent, post, UI) e chiede un render graph minimale: ogni passata è un modulo con input e
output dichiarati e l'ordine è una lista esplicita, senza scheduler. ADR-0024 fissa tre passate
(opaque, sky, tonemap) con MSAA 4x e lascia a M4 le altre. Va deciso come si dichiarano le
passate, come il depth prepass (profondità e normali per SSAO e decals) convive con l'MSAA della
passata opaque, dove si risolve l'MSAA e cosa riportano le metriche.

## Decisione

- **Una passata, un modulo** in `crates/ferro_render/src/passes/`, con una dichiarazione
  statica `PassInfo { name, reads, writes }` sulle risorse del frame (`FrameResource`:
  `ShadowMap`, `PrepassDepth`, `PrepassNormals`, `LightClusters`, `SceneColor`, `SceneDepth`,
  `HdrImage`, `Output`) e una funzione che registra i comandi. L'ordine è la costante
  `FRAME_PASSES`; un test senza GPU verifica che ogni risorsa letta sia scritta da una passata
  precedente, che ogni passata scriva qualcosa e che i nomi siano unici. La posizione nella
  lista è anche lo slot dei timestamp.
- **Ordine** (M4): `shadow` → `depth_prepass` → `light_culling` → `ssao` → `opaque` → `sky` →
  `transparent` → `bloom` → `tonemap` → overlay del chiamante (ADR-0027). `ssao` e `bloom`
  arrivano nella seconda parte di M4 nella posizione indicata; fino ad allora la lista ha sette
  passate. `tonemap` resta il nome della passata finale del post (esposizione, curva e, con M4,
  LUT, vignetta, sharpening).
- **Depth prepass a un campione**: `Depth32Float` reverse-Z (ADR-0021) e normali geometriche in
  world space in `Rgba16Float` (`xyz` normale interpolata dei vertici, senza normal map; `w = 1`
  dove c'è geometria, 0 altrove), alla risoluzione piena del frame. Disegna i modelli opachi
  (`StandardPbr`, `Unlit`, `Emissive` e `Foliage` con alpha test, ADR-0101), non i trasparenti.
  Lo leggono SSAO (a mezza risoluzione) e i decals di M8, e disegna solo quando qualcuno lo
  legge: in M4 se l'SSAO del frame calcola l'occlusione (ADR-0103). Altrimenti la passata resta
  vuota (azzera i target e tiene i timestamp, 0 draw call nelle metriche) e le sue pipeline non
  si creano.
- **La passata opaque non riusa il prepass**: ha la sua profondità `Depth32Float` MSAA 4x
  (azzerata, confronto `Greater`), come in ADR-0024. Motivo: WebGPU non risolve la profondità
  multicampionata e SSAO lavora a un campione; un prepass MSAA richiederebbe una passata in più
  per estrarre il campione 0 e le normali risolte. Costo accettato: la geometria opaca della
  camera si rasterizza una volta in più (trascurabile per scene da trainer).
- **Risoluzione MSAA** nell'ultima passata multicampionata, `transparent` (ADR-0024 lo
  prevedeva): `sky` conserva colore e profondità MSAA, `transparent` li carica, disegna e risolve
  il colore nella texture HDR a un campione; colore e profondità MSAA si scartano. La passata
  gira anche senza trasparenti.
- **Slot dei decals proiettati (M8)**: nella passata opaque, nel fragment shader, tra la lettura
  del materiale (`sample_surface`) e lo shading. I decals modificano la `Surface` (albedo,
  normale, roughness); si assegnano ai cluster di `light_culling` con la stessa griglia
  (ADR-0100). Il punto è marcato da un commento in `shaders/forward.wgsl`, all'inizio di
  `lit_output`: una copia modificabile della `Surface` da cui poi si costruiscono l'ingresso
  dello shading, il colore finale e le debug view.
- **Pipeline create al primo uso** e conservate per chiave (passata, modello di materiale,
  istanza specchiata): su lavapipe ogni pipeline costa una compilazione LLVM, e un frame che usa
  solo materiali `Unlit` non deve compilare le varianti PBR.
- **Metriche** (`FrameMetrics`): per passata nome, draw call, triangoli e tempo GPU (la passata
  compute riporta 0 draw call e 0 triangoli; `shadow` somma le sue cascade, con un timestamp
  all'inizio della prima e uno alla fine dell'ultima). Il frame riporta inoltre
  `culled_instances` (istanze scartate dal frustum culling della camera, ADR-0101),
  `visible_lights` (luci locali nel frustum, ADR-0100), `texture_bytes` (texture caricate) e
  `target_bytes` (target del frame e shadow map). `instances` conta le istanze disegnate dalla
  camera (opache e trasparenti).

## Alternative considerate

- Prepass MSAA riusato dalla opaque con test `Equal` (niente overdraw di shading): più veloce
  con molti materiali costosi, ma serve un'estrazione a un campione per SSAO e decals; si può
  aggiungere senza cambiare l'API se il benchmark lo chiederà.
- Render graph con scheduler e allocazione automatica delle risorse: troppo per nove passate
  fisse (design §6: niente scheduler in v1).
- Tutte le pipeline create in `Renderer::new`: decine di compilazioni su lavapipe per ogni
  renderer, anche nei test che disegnano un cubo unlit.

## Conseguenze

- Precisa ADR-0024: il JSON delle catture elenca le passate di `FRAME_PASSES`, non più tre; i
  test che contavano i totali del frame controllano le singole passate.
- Una passata nuova si aggiunge con il suo modulo, la sua `PassInfo` in `FRAME_PASSES` e i test
  di proprietà; il test dell'ordine la verifica da subito.
- SSAO (M4, seconda parte) legge `PrepassDepth` e `PrepassNormals` e scrive la sua texture AO,
  letta dalla opaque.

## Revisione di M4 (2026-11-28)

Dopo la revisione del ramo `w2/lighting`: il prepass disegnava sempre, anche senza SSAO (circa
0,06 ms a 1440p sulla RX 9070 XT per niente); ora disegna solo se l'SSAO lo legge. Il commento
dello slot dei decals stava dopo la costruzione dell'ingresso dello shading, dove una modifica
della `Surface` non arrivava più allo shading né alle debug view; ora sta prima. Le liste della
CPU del frame (istanze, batch, cascade e loro caster, luci) si riempiono di nuovo a ogni frame
invece di riallocarle.
