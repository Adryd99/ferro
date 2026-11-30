# ADR-0153: Decals proiettati nei cluster — formato, anello dei fori, atlas e applicazione nella opaque

- Stato: Accettata
- Data: 2026-11-29
- Milestone: M8 (parte render)
- Precisata da: [ADR-0155](0155-effetti-e-suono-dello-sparo.md) (l'anello dei fori nella risorsa non registrata `ShotEffectsState`, riempita dagli spari)

## Contesto

Il design (§6) vuole decals a box proiettati, assegnati ai cluster come le luci, un pool ad anello
per i fori di proiettile (per esempio 256, poi si sovrascrivono i più vecchi) e decals statici di
scena per sporco, crepe e segnaletica. ADR-0028 ha marcato lo slot nel fragment della passata
opaque (i decals modificano la `Surface`: albedo, normale, roughness) e ADR-0100 la griglia
16×9×24 riempita dal compute `light_culling` senza atomiche. Restano da decidere i dati nella
`RenderScene` (dati semplici, ADR-0020), chi tiene l'anello dei fori, l'ordine di disegno, come si
proietta e si sfuma un decal, da dove vengono le texture, chi non riceve decals (personaggi e
nemici evidenziati, ADR-0101), i budget e le metriche. Come le particelle (ADR-0007, ADR-0150) i
decals sono solo visivi e l'immagine al tempo t deve dipendere solo dalla scena al tempo t.

## Decisione

**Dati nella scena** (`ferro_render::decals`, serde con `deny_unknown_fields`, JSON Schema):

```rust
RenderScene {
    decal_atlas: Option<DecalAtlas>, // DecalAtlas { albedo: TextureHandle, normal: Option<TextureHandle> }
    decals: Vec<DecalDesc>,          // decals statici di scena, al più MAX_DECALS = 1024
    bullet_holes: DecalRing,         // l'anello dei fori, capacità 256 di default, al più 1024
    ..
}
DecalDesc {
    transform: Mat4,            // box → mondo
    rect: [f32; 4],             // [u_min, v_min, u_max, v_max] nell'atlas
    color: [f32; 3],            // tinta lineare del colore dell'atlas
    opacity: f32,               // 0–1
    roughness: Option<f32>,     // la roughness che il decal dà dove copre; None tiene quella della superficie
    normal_strength: f32,       // 0 = la normale della superficie resta
    start_time: f64,            // tempo di scena in cui compare (la base dei tempi di ADR-0150)
    fade: DecalFade { lifetime: Option<f32>, fade_out: f32,
                      angle_start_degrees: f32, angle_end_degrees: f32 },
}
```

- **Il box** è il cubo unitario `[-0.5, 0.5]³` di `transform`. Il `+Y` locale è il lato verso cui il
  decal guarda (la normale della superficie che lo riceve) e la proiezione va lungo `-Y`; la
  texture giace sul piano XZ con `u` lungo `+X` e `v` lungo `+Z` (verso il basso), come
  `procedural::plane` visto dall'alto. La scala dà larghezza (X), profondità del box (Y) e altezza
  (Z). È la convenzione degli emettitori di impatto (ADR-0150: `+Y` normale della superficie):
  la stessa matrice, scalata, posa scintille e foro. `DecalDesc::on_surface(point, normal, size,
  spin_degrees)` costruisce il box su una superficie: `v` segue la discesa lungo la superficie
  (dritto sui muri), sui pavimenti `v` va lungo `+Z`; `spin_degrees` lo ruota attorno alla normale.
- **Default**: box di 1 m, tutto l'atlas, bianco opaco, roughness e normale della superficie
  (`normal_strength: 1` aggiunge il rilievo dell'atlas, se ha una normal map; dove l'atlas è
  piatto la normale della superficie resta), `start_time: 0`, nessuna fine, `fade_out` 1 s,
  sfumatura d'angolo da 60° a 80°.
- **Limiti** (`RenderError::InvalidScene` con il campo, come `decals[3].rect`): matrice finita e
  invertibile; `rect` con `0 <= min < max <= 1`; colore finito non negativo; `opacity`,
  `roughness` 0–1; `normal_strength` 0–4; `start_time` finito; `lifetime > 0` e `fade_out` tra 0
  e `lifetime`; `0 <= angle_start < angle_end <= 180`; al più 1024 decals statici; anello con
  capacità 1–1024 e non più decals della capacità.

**L'anello dei fori** (`DecalRing`): una coda di al più `capacity` decals nell'ordine in cui sono
entrati; `push` su un anello pieno toglie il più vecchio e lo restituisce. Lo tiene il chiamante
(nel gioco una risorsa non registrata, riempita dagli eventi `Shot`: stato di presentazione, non
simulato, ADR-0007) e lo mette nella scena di ogni frame; il renderer non conserva decals tra un
frame e l'altro. `DEFAULT_BULLET_HOLES = 256` (design §6). Un anello vuoto non alloca nulla fino
al primo decal: `RenderScene::default()`, che un'estrazione può usare a ogni frame
(`..RenderScene::default()`), resta senza allocazioni.

**Ordine di disegno**: i decals statici nell'ordine della scena, poi i fori dal più vecchio al più
recente; un decal copre quelli prima di lui (il foro sopra la segnaletica, il foro nuovo sopra il
vecchio).

**Sulla CPU, a ogni frame**: l'età `time - start_time` dà l'opacità: zero prima di `start_time`,
piena fino a `lifetime - fade_out`, poi lineare fino a zero a `lifetime`. I decals con opacità
positiva la cui sfera di ingombro (quella del cubo, trasformata come le istanze, ADR-0101) tocca il
frustum della camera vanno alla GPU in ordine di disegno: sono `visible_decals` nelle metriche.
Per ognuno la CPU manda le righe della matrice mondo → box, il rettangolo, colore e opacità già
sfumata, roughness, forza della normale e i coseni degli angoli (96 byte), e il box in view space
(centro e tre semiassi, 64 byte) per il culling.

**Culling nei cluster** (passata `light_culling`, stessa invocazione per cluster delle luci,
ADR-0100): dopo le luci la stessa invocazione testa i decals del frame **dal più recente al più
vecchio** con gli assi separatori delle facce (i tre del box del cluster e i tre del decal: un test
conservativo, esatto per box allineati, senza i nove assi degli spigoli) e scrive un record fisso
di 64 parole per cluster: il numero, poi fino a **63** indici decrescenti. Niente atomiche: le liste
sono ripetibili. Se un cluster ne tocca più di 63 si tengono i più recenti (una raffica sullo
stesso punto mostra gli ultimi fori). Risorsa nuova del frame `DecalClusters`, scritta da
`light_culling` e letta da `opaque`.

**Applicazione** nella passata opaque, nello slot di ADR-0028 in `lit_output`: solo i materiali che
ricevono decals, cioè `MaterialDesc::receive_decals` (default `true`) con un modello opaco
illuminato (`StandardPbr`, `Foliage`). `Transparent`, `Unlit` ed `Emissive` non li ricevono (le
trasparenti non sono nel prepass e si mescolano sopra la scena; le superfici senza luce non hanno
gli ingressi che un decal cambia). Per ogni decal del cluster del frammento, dal più vecchio:

- posizione nel box `p_box`; fuori dal cubo si salta;
- `uv = rect.min + (p_box.xz + 0,5) · rect.size`, campionato con `textureSampleGrad`: le derivate
  della posizione nel mondo si prendono all'inizio del fragment, in controllo di flusso uniforme
  (prima del `discard` del fogliame), e si portano nel box; così il mip e il filtro anisotropo sono
  quelli giusti anche nel ciclo;
- copertura = alpha dell'atlas × opacità × sfumatura d'angolo × sfumatura di profondità. L'angolo è
  quello tra la normale geometrica del frammento e la normale del piano XZ del box (la seconda riga
  dell'inversa, giusta anche con lo shear): piena fino a `angle_start`, zero da `angle_end`, quindi
  niente strisciate sulle superfici quasi parallele alla proiezione né sul retro di un muro sottile.
  La profondità sfuma sull'ultimo ottavo del box da ogni lato (superfici curve, spigoli);
- albedo = `mix(albedo, colore_atlas × color, copertura)`; con `roughness` la roughness va verso
  quella del decal; con `normal_strength > 0` e una normal map nell'atlas il rilievo dell'atlas si
  posa sulla normale di shading della superficie (quella della normal map del materiale e dei
  decals precedenti), come una seconda normal map: tangente = `+X` del box e bitangente = `-Z`
  proiettate sul piano di quella normale, la normale dell'atlas portata in quel riferimento e
  mescolata per la copertura. Un texel piatto lascia la normale com'è, quindi sporco, segnaletica
  e bruciature tengono il rilievo del materiale sotto di loro e il cratere di un foro si somma a
  quello del cemento; su una superficie senza normal map il risultato è la normale dell'atlas nel
  riferimento della superficie, come prima.

Tutto ciò che segue lo slot legge la `Surface` modificata: shading, colore finale e debug view (la
vista `albedo` mostra i decals). I decals non leggono il depth prepass: il fragment conosce la sua
posizione e la sua normale (precisa ADR-0028, che lo prevedeva tra i lettori del prepass), quindi
il prepass non disegna per loro. I decals sono nello spazio del mondo: una superficie che si muove
dentro un box li riceve.

**Atlas** (`DecalAtlas`): uno per frame, `albedo` sRGB con alpha diretta = copertura, `normal`
opzionale lineare con la stessa disposizione (verde in alto, ADR-0021); senza atlas i decals usano
un bianco pieno e la normale piatta (sono del loro colore). Campionatore lineare, anisotropo 16×,
clampato, fino al mip 4: le celle dell'atlas tengono un bordo trasparente. Le texture si caricano
con `add_texture` come tutte le altre. Atlas dell'engine: `decals::engine_atlas(cell)` genera
(hash interi, forme analitiche sovracampionate, colori in byte sRGB, nessuna funzione
trascendente: gli stessi byte su ogni macchina) un atlas 2×2 con foro di proiettile (con il suo
cratere nella normal map), bruciatura, sporco e una freccia dipinta (segnaletica);
`AtlasDecal::rect()` dà il rettangolo di ogni cella. I PNG a celle di 256 texel stanno in
`crates/ferro_render/content/textures/` (Git LFS) e un test li confronta con il generatore.

**Budget e risorse**: 1024 decals statici più 1024 fori al massimo: buffer fissi per 2048 decals
(192 KiB di record e 128 KiB di box) e 3456 × 64 × 4 byte (864 KiB) di record dei cluster,
indipendenti dalla risoluzione. Il numero di decals del frame va nel frame uniform (`decals.x`):
con zero decals la opaque non legge nemmeno i record.

**Metriche**: `FrameMetrics::visible_decals`.

## Alternative considerate

- Decals in screen space (box disegnati dopo la opaque che leggono il depth prepass): senza un
  G-buffer si mescolerebbero sopra il colore già illuminato (niente normale né roughness, luce
  contata due volte) e richiederebbero una passata e target in più accanto all'MSAA.
- Liste per cluster con un contatore atomico: l'ordine dei decals cambierebbe tra due esecuzioni,
  e con lui il risultato della miscela.
- Solo la sfera di ingombro nel culling (come le luci): una striscia di segnaletica lunga 10 m
  finirebbe in decine di cluster che non tocca; gli assi delle facce costano poco di più.
- Tenere l'anello nel renderer (`push_bullet_hole`): l'immagine dipenderebbe da chiamate fuori dalla
  scena e `ferro render --shot` o un ripristino dovrebbero rigiocarle; con l'anello nella scena il
  renderer resta senza stato come per le particelle.
- Una texture per decal: servirebbero binding indicizzati o array di texture; un atlas per frame
  basta al trainer.
- `textureSampleLevel` al mip 0: sfarfallio dei fori lontani.
- Tenere i più vecchi quando un cluster è pieno (come le luci): una raffica sullo stesso punto
  farebbe sparire proprio i fori appena fatti.
- Il flag "non riceve decals" sull'istanza invece che sul materiale: un attributo in più per ogni
  istanza; personaggi e nemici hanno già materiali propri (ADR-0101: il bot del trainer).
- La normale dell'atlas costruita sulla normale geometrica e mescolata al posto di quella della
  superficie (la prima versione): sotto ogni decal con una normal map nell'atlas spariva la normal
  map del materiale, anche dove l'atlas è piatto (sporco e segnaletica su un cemento in rilievo).
  `normal_strength: 0` di default avrebbe nascosto il problema ai decals senza rilievo, non
  all'alone piatto attorno al cratere dei fori.

## Conseguenze

- `RenderScene` ha tre campi in più (`decal_atlas`, `decals`, `bullet_holes`; con `time` e
  `particles` di ADR-0150 sono cinque) e `MaterialDesc` il campo `receive_decals`: chi costruisce
  questi tipi con un letterale completo (l'estrazione di `ferro_app`, l'anteprima di
  `ferro import`) li aggiunge o usa `..Default::default()`; `ferro_scene::Material`, che rispecchia
  `MaterialDesc` (ADR-0096), segue con lo stesso nome e default.
- Il frame uniform cresce di un `vec4` (768 byte); il gruppo 2 delle passate forward ha in più i
  record e i cluster dei decals, l'atlas e il suo campionatore, il gruppo della `light_culling` i box
  e i cluster dei decals.
- Le golden esistenti non cambiano: senza decals la opaque salta lo slot e la `light_culling`
  scrive solo i contatori a zero (verificato su lavapipe: le nove golden dello stile e della demo
  sono identiche bit per bit, ΔE massimo 0).
- Test: sonde sui pixel di un decal su un piano e non su un materiale che non lo riceve, sfumature
  per età e angolo, il rilievo dell'atlas sopra la normal map di un pavimento (un texel piatto la
  lascia com'è, uno inclinato la inclina), ordine di sovrascrittura dell'anello e di disegno,
  liste dei cluster lette dalla GPU contro un riferimento CPU del culling (tutti i 3456 cluster di
  una scena con 18 decals coincidono; la striscia di 9 m sta in 26 cluster, la sua sfera di
  ingombro ne toccherebbe 1175), cluster pieno che tiene i più recenti, determinismo, metriche;
  golden della scena degli effetti con i decals (ADR-0152).
- Verifica del rilievo posato sulla normale di shading (2026-11-29): le quattro golden `effects`
  restano identiche su lavapipe (0 pixel cambiati, ΔE massimo 0), perché i loro materiali non
  hanno normal map e i fori non si sovrappongono; nella vista `normals` del test sul pavimento a
  piastrelle un decal piatto lascia intatti gli smussi e uno inclinato vi si somma.
- Misure sulla scena degli effetti di ADR-0152 a 960×540 con 11–15 decals visibili: sulla RX 9070
  XT la `light_culling` passa da 0,001–0,003 ms a 0,005–0,011 ms e la opaque resta nel rumore del
  frame (0,07–0,17 ms con e senza decals); su lavapipe la `light_culling` passa da 0,62–0,71 ms a
  0,69–0,90 ms e la opaque da 8–12 ms a 11–14 ms (dopo il primo frame, che compila le pipeline).
  L'esempio `effects` misura i due casi (`--no-decals`).
