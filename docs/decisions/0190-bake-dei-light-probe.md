# ADR-0190: Bake dei light probe — path tracer CPU deterministico

- Stato: Accettata
- Data: 2026-11-29
- Milestone: M10
- Precisata da: [ADR-0192](0192-ferro-bake-e-probe-nelle-scene.md) (`ferro bake <scena>`: ingresso
  dall'estrazione, entità che si muovono, file scritto passando da uno temporaneo)

## Contesto

Il design (§2, §6) vuole una griglia di light probe SH L2 per scena, calcolata offline da
`ferro bake` (§9) con un path tracer CPU deterministico: luce rimbalzata colorata a costo quasi
zero, niente GI in tempo reale. ADR-0102 fissa il formato `ProbeGrid { min, max, counts,
coefficients }` (radianza incidente in world space, ordine e costanti della base, x più veloce),
la convoluzione con il coseno in `Renderer::add_probe_grid` e il fatto che i probe sostituiscono
il diffuso dell'ambiente senza essere scalati da `Environment::intensity`. Restano da decidere:
l'ingresso del bake (indipendente dall'ECS: lo riempirà l'estrazione della scena), l'algoritmo
(BVH, intersezione, campionamento, rimbalzi, luci dirette), cosa contiene esattamente un probe,
il determinismo con più thread e tra Windows e Linux, i probe che finiscono dentro la geometria.
Il comando `ferro bake <scena>`, che costruisce l'ingresso dall'estrazione ECS → `RenderScene`
della traccia runtime, è una fase successiva: qui c'è la libreria.

## Decisione

- **Modulo** `ferro_render::bake`, solo CPU (nessun codice GPU, nessuno shader):
  `bake(&BakeScene, &BakeSettings) -> Result<ProbeGrid, BakeError>` e
  `bake_with_progress(scene, settings, &progress) -> Result<BakeOutput { grid, report }, _>`.
  La callback `Fn(BakeProgress { done, total }) + Sync` è chiamata dai thread dopo ogni probe.
  `BakeReport` riporta probe, indici dei probe dentro la geometria, triangoli e nodi della BVH,
  raggi tracciati, thread e tempi di costruzione e di tracciamento (questi ultimi non
  deterministici: non entrano mai nel file dei probe, ADR-0191).
- **Ingresso** `BakeScene`, dati semplici serde in world space:
  - `triangles: Vec<BakeTriangle { positions, normals, material }>`: antiorari visti dal fronte
    come nel renderer, normali per vertice usate come normali di shading.
    `BakeScene::add_mesh(&MeshData, Mat4, material)` trasforma una mesh come il renderer (normali
    con la matrice dei cofattori, avvolgimento invertito con determinante negativo).
  - `materials: Vec<BakeMaterial { albedo, emissive, double_sided }>`: riflettanza diffusa
    lineare in 0..1, radianza emessa lineare (HDR), `double_sided` per il `Foliage`.
  - `sun: Sun` e `lights: Vec<Light>` del renderer, con le unità di ADR-0025 e ADR-0100.
  - `environment`: `BakeEnvironment::Sky(Sky)`, il gradiente di `shaders/procedural_sky.wgsl`
    con la sua intensità, oppure `BakeEnvironment::Map { image, intensity, rotation_degrees }`:
    un'immagine equirettangolare HDR (`EquirectImage::from_texture` accetta le stesse
    `TextureData` di `add_environment`) con la mappatura di ADR-0102, ruotata attorno a +Y come
    `environment_direction` e moltiplicata per l'intensità. Il bake legge una copia della mappa:
    ogni texel limitato a 0..65 504 come nella cubemap sorgente; una mappa più alta di 32 texel
    diventa poi esattamente 64 × 32 texel (circa 5,6° per texel) qualunque sia la sua dimensione,
    potenza di due o no, con un box filter separabile sull'area di ogni texel della copia e pesi
    frazionari ai bordi (come `box_taps` di `ferro_assets`): lungo una riga per la lunghezza
    coperta (i texel di una riga sottendono lo stesso angolo solido), tra le righe per l'angolo
    solido coperto (`cos θ0 − cos θ1`), con somme in `f64`. La copia porta così esattamente la
    luce della mappa, anche con un punto luminoso vicino a un polo; le mappe alte al più 32 texel
    restano come sono. La copia è letta in bilineare con wrap in u e clamp ai poli come
    `equirect_bilinear`. Un punto piccolo e molto luminoso (il disco del sole) si spalma così su
    qualche strato di ogni probe invece di essere un campione raro e fortissimo: letto a piena
    risoluzione, uno dei 1024 raggi di un probe che colpisce un disco come quello del cielo di
    riferimento lo rende più luminoso del 6,5% e il pavimento mostra i probe come macchie; con la
    copia i probe di uno stesso spazio aperto differiscono dell'1,9% (mappe larghe 1024, 1536,
    2000 e 3000 texel). La banda 2 delle SH perde lo 0,6% per la sfocatura, con ogni dimensione.
  - Corrispondenza con i modelli di materiale (per l'estrazione di `ferro bake`,
    `BakeMaterial::from_material(&MaterialDesc, media dell'albedo, media del metallic)`):
    `StandardPbr` albedo medio lineare (texture × tint, limitato a 0..1) × (1 − metallic) ed
    `emissive`; `Foliage` lo stesso con `double_sided` (il test alfa è ignorato: la foglia è
    opaca); `Emissive` albedo 0 ed emissione albedo × `emissive`; `Unlit` albedo 0 ed emissione
    albedo + `emissive`; `Transparent` escluso (come nel renderer non fa ombra).
  - Le medie vengono dai dati CPU delle texture: `mean_linear(&TextureData)` legge il livello 0
    di una texture 2D (RGBA8, BC7 decodificato blocco per blocco con `block_compression` senza i
    texel di riempimento dei blocchi, float; lo sRGB con le tabelle esatte di
    `ferro_assets::color`, quindi gli stessi bit su ogni piattaforma) e pesa il colore con l'alfa
    (il colore delle parti coperte: la foglia di un `Foliage`; per una texture opaca la media
    semplice); il metallic è il canale blu dell'ORM. `BakeMaterial::from_textures(&MaterialDesc,
    albedo, orm)` calcola le medie e chiama `from_material`, con il bianco del renderer dove il
    materiale non ha texture, e rifiuta (campo `albedo` o `orm`) dati che non corrispondono agli
    slot del materiale o che non sa leggere (BC5). La fase `ferro bake` gli passa le stesse
    `TextureData` di albedo e ORM che carica per il renderer (ADR-0030).
- **Cosa contiene un probe**: gli SH L2 della radianza che arriva nel suo centro da ogni
  direzione: la radianza dell'ambiente dove il raggio esce dalla scena, altrimenti quella uscente
  dalla superficie colpita (emissione più luce diffusa riflessa). Sole e luci locali sono luci
  puntiformi: arrivano al probe solo dopo almeno un rimbalzo, perché il renderer le calcola già
  come luce diretta. La riflessione è lambertiana, senza speculare e senza parametri di stile
  (wrap, rim, clamp e saturazione sono il look della luce diretta, non della luce rimbalzata).
  Un HDRI con il disco solare conta il sole due volte anche nel bake (come in ADR-0102).
- **Ray tracing**:
  - BVH binaria costruita su un solo thread con SAH a 16 bin per asse sui centroidi dei box dei
    triangoli (costo di attraversamento 1, di intersezione 1); il piano di costo minimo vince,
    a parità quello di indice più basso (asse x, y, z, poi piano); partizione stabile, quindi
    l'ordine dei triangoli segue sempre l'indice d'ingresso. Foglia quando dividere non conviene
    e restano al massimo 8 triangoli, con centroidi tutti uguali divisione a metà dell'intervallo
    di indici, sempre foglia a profondità 60 (la pila di attraversamento ha 64 posti). I
    triangoli senza area sono esclusi.
  - Intersezione raggio-triangolo watertight di Woop, Benthin e Wald (2013), con il ricalcolo
    in f64 delle funzioni di bordo nulle; test dei box con il margine `1 + 2γ₃` di PBRT e con
    l'inverso della direzione calcolato dopo aver reso positivi gli zeri (`d + 0`): un raggio
    che giace nel piano di una faccia del box, anche con una componente −0 (per esempio la
    direzione negata di un sole con una componente nulla), non è tagliato da quella faccia. Un
    raggio secondario parte dal punto colpito spostato lungo la normale geometrica di 256 ulp
    (1/65 536 m vicino all'origine; Wächter e Binder 2019) ed esclude il triangolo di partenza.
- **Path tracing**: ogni probe traccia `samples_per_probe` = N direzioni stratificate sulla
  sfera: bande di uguale area in y (righe = √(N/π) arrotondato, almeno 1), ciascuna divisa in
  settori di φ (N ripartito sulle righe il più uniformemente possibile), un punto casuale per
  strato; ogni campione pesa l'angolo solido del suo strato (somma 4π). Da ogni direzione un
  cammino: a ogni impatto con una faccia anteriore (o di un materiale `double_sided`) si somma
  l'emissione; se il cammino ha fatto meno di `bounces` riflessioni si somma la luce diretta
  riflessa (albedo/π per l'irradianza di sole e luci locali, ciascuna con il suo raggio d'ombra)
  e si prosegue in una direzione con distribuzione coseno attorno alla normale di shading (peso
  albedo); un miss somma l'ambiente. `bounces` conta le riflessioni: 0 dà solo ambiente ed
  emissioni viste dal probe, 1 la luce che ha rimbalzato una volta. Una faccia posteriore di un
  materiale a faccia singola è nera e chiude il cammino: l'interno dei solidi non riflette e non
  lascia passare luce. Chiudono il cammino anche una superficie nera (albedo 0: niente raggi
  d'ombra) e una direzione di rimbalzo sotto la superficie geometrica (possibile con le normali
  di shading). Roulette russa dalla terza riflessione: si continua con probabilità
  `min(1, max componente del throughput)` e si divide per essa, con l'RNG del probe.
- **Luce diretta**: sole con irradianza `color × intensity × max(n·l, 0)` se il raggio d'ombra
  (illimitato) verso il sole non colpisce niente; luci locali con l'attenuazione di ADR-0100
  come `local_lights` di `lighting.wgsl` (`max(d, 1 cm)`, finestra di Karis, cono `t²` con
  `1 / max(cos inner − cos outer, 1e-4)`) e il raggio d'ombra fino alla luce. Qualsiasi faccia
  blocca un raggio d'ombra. Una luce conta solo se sta sopra la superficie sia per la normale di
  shading sia per quella geometrica.
- **Proiezione**: `c_k = Σ w_s L_s Y_k(ω_s)` con la base di `crate::sh` (ordine e costanti di
  ADR-0102), sommata in f64 nell'ordine dei campioni e scritta in f32. La convoluzione resta in
  `add_probe_grid`.
- **Determinismo**: solo glam (`libm`, `scalar-math`) e `libm` per seno, coseno, arcocoseno e
  arcotangente, nessuna funzione trascendente di `std`, nessuna FMA. Un RNG per probe,
  `Rng::derive(seed, "ferro.bake.probe.<indice>")` di `ferro_core` (ADR-0012), e un numero fisso
  di campioni. I thread (`std::thread::scope`; `threads = 0` usa i core disponibili) prendono i
  probe da un contatore atomico e ogni risultato finisce nel posto del suo probe: nessuna somma
  attraversa i thread. Il risultato è identico byte per byte con 1 o N thread e su Windows e
  Linux: un test fissa l'hash del file di un piccolo bake ed è verificato su entrambi.
- **Probe dentro la geometria**: un probe è invalido se **più del 25%** dei suoi raggi primari
  colpisce la faccia posteriore di un materiale a faccia singola (la soglia di DDGI: un probe
  libero accanto a un muro resta vicino allo 0%, uno sotto un pavimento a faccia singola arriva
  al 50%, uno dentro un solido al 100%). Dopo il bake, su un solo thread, ogni probe invalido
  prende la media dei suoi vicini validi lungo i 6 assi; passate successive (si leggono solo i
  probe noti all'inizio della passata, quindi l'ordine di visita non conta) raggiungono i probe
  che hanno solo vicini invalidi. Se nessun probe è valido il bake fallisce
  (`BakeError::AllProbesInside`). Il report elenca gli indici dei probe riempiti. Un probe
  esattamente su una superficie sta sul confine del test (l'arrotondamento decide quali raggi
  vedono la faccia anteriore): una griglia mette i probe nel vuoto o chiaramente dentro i solidi,
  come l'esempio `bake` della scena di riferimento con lo strato più basso 25 cm sotto il
  pavimento e le file esterne 5 cm dentro i muri, che prendono la luce dei vicini nel cortile.
- **Impostazioni** `BakeSettings { min, max, counts, samples_per_probe, bounces, seed, threads }`:
  la griglia segue le regole di `ProbeGrid::validate` (al massimo 65 536 probe), campioni da 1 a
  65 536 (predefiniti 1024), rimbalzi da 0 a 16 (predefiniti 3), seed predefinito 0, thread da
  0 a 256 (predefinito 0). Un asse con un solo probe lo mette in `min`, come la griglia del
  renderer.
- **Errori**: `BakeError::InvalidScene` e `InvalidSettings { field, expected, found }` con il
  campo (`triangles[12].material`, `environment.image`, `lights[2].range`, `counts`).

## Alternative considerate

- Spostare un probe dentro la geometria oltre la faccia posteriore più vicina e cuocerlo lì:
  meno luce che trapela quando la faccia più vicina è quella giusta, ma la posizione nuova può
  finire in un altro solido o in un'altra cella e va ricuocere; il riempimento dai vicini è
  più semplice e sempre definito. Da riconsiderare se gli screenshot del trainer mostrano perdite
  di luce attraverso i muri.
- Sequenze a bassa discrepanza (Sobol, punti di Fibonacci) al posto degli strati con jitter:
  errore simile per le funzioni lisce che gli SH L2 proiettano e più codice da fissare.
- Costruzione parallela della BVH o SAH completo: il bake di una scena del trainer è dominato
  dal tracciamento; la costruzione binned su un thread è semplice da rendere ripetibile.
- Crate di ray tracing esterne (bvh, Embree): dipendenze in più con SIMD e determinismo da
  verificare tra piattaforme.
- Somme dei probe tra thread (per esempio un thread per direzione): l'ordine delle somme in
  virgola mobile dipenderebbe dallo scheduling.
- Probe con la luce diretta di sole e luci: il renderer la conterebbe due volte.
- Roulette russa fin dal primo rimbalzo: più rumore nella luce che conta di più; con i 3
  rimbalzi predefiniti tocca solo l'ultimo tratto.
- Campionamento per importanza dell'ambiente (con MIS) al posto della copia filtrata della
  mappa: senza sfocatura e adatto anche a un sole molto luminoso, ma una tabella di
  distribuzione, una seconda strategia per ogni raggio e molto più codice da rendere ripetibile.
  Vale l'indicazione di ADR-0102: HDRI senza il disco del sole, o con un disco moderato.
- Copia della mappa a 128 × 64 (la risoluzione angolare del mip da cui il renderer proietta le
  sue SH): nel test del disco i probe differiscono del 2,5% invece dell'1,9%; 32 × 16 toglierebbe
  il 3% alla banda 2.
- Dimezzare la mappa con un box 2 × 2 finché resta pari (come i mip della cubemap): arriva a
  64 × 32 solo con altezze di 32 · 2ᵏ (2000 × 1000 si ferma a 250 × 125 e i probe tornano a
  differire del 4,8%, 1536 × 768 scende a 48 × 24). Pesi uguali per tutte le righe (come
  `LinearImage::resized` di `ferro_assets`): più semplice, ma un sole vicino a un polo cambia
  energia nella copia, circa il 17% in meno a 80° di elevazione e fino a 16 volte tanto nella
  prima riga di una mappa da 512 righe.

## Conseguenze

- Precisa ADR-0102: i coefficienti della griglia sono quelli di questo bake; `ferro bake` scrive
  il file di ADR-0191.
- La fase successiva (`ferro bake <scena>`) costruisce `BakeScene` dall'estrazione della traccia
  runtime con la corrispondenza dei materiali qui sopra, sceglie la griglia e scrive
  `content/baked/<scena>.probes`.
- Test CPU: forno bianco senza geometria (Y00 esatto, bande alte entro il 2% di Y00), un solido
  convesso bianco nel forno (ancora la radianza del cielo), pavimento sotto un cielo uniforme
  (risposta analitica dei due emisferi), rimbalzo del sole su un pavimento bianco, rimbalzo di
  una luce puntiforme e di uno spot su un pavimento uguale entro l'1% alla quadratura
  `0,282095 ∫ (ρ/π) E(p) h / r³ dA` (un tetto nero sopra la luce fa fallire il test se i raggi
  d'ombra non si fermano alla luce), colore che sanguina da un muro rosso, scatola chiusa nera
  (zero esatto: nessuna perdita dai bordi), una scatola emissiva chiusa che conta i rimbalzi
  (`E·Σρᵏ`), probe dentro un muro riempiti dai vicini, un disco solare nella mappa che non rende
  diversi i probe vicini con mappe larghe da 1024 a 3000 texel, la copia della mappa sempre
  64 × 32 con la stessa energia (anche con il sole accanto a un polo), raggi nel piano di una
  faccia con componenti −0, le medie delle texture (RGBA8, BC7 senza il riempimento dei
  blocchi, float, pesi dell'alfa) e `from_textures`, determinismo con 1, 2 e 3 thread e due
  hash fissati, uno con una mappa HDR di 200 × 100 texel (gli stessi su Windows e su Linux).
  Test GPU: una griglia cotta caricata con `add_probe_grid` e vista con la debug view `probes`,
  confrontata pixel per pixel con la valutazione CPU della stessa griglia e, per griglie cotte
  dal solo cielo, con la luce dell'ambiente del renderer.
- Costo misurato (esempio `bake`, scena di riferimento: 1105 probe, 2078 triangoli, 1024
  campioni, 3 rimbalzi; profilo dev; macchina condivisa con altre build): su Windows 0,03 s di
  tracciamento su 16 thread e 0,30-0,32 s su un thread (7,6-8 milioni di raggi al secondo), su
  Linux (WSL) 0,04-0,06 s e 0,35-0,45 s (5,4-7 milioni di raggi al secondo); con 8192 campioni e
  8 rimbalzi 0,26 s e 2,7 s (Windows). La costruzione della BVH richiede pochi millisecondi. Su
  Windows e su Linux il bake dà gli stessi 326 probe dentro la geometria e, nei test fissati,
  gli stessi byte del file. Il file `.probes` dell'esempio invece cambia tra le piattaforme
  perché cambia il suo ingresso: il cielo di riferimento viene da `procedural::equirect`, che
  usa seno e coseno di `std`.
