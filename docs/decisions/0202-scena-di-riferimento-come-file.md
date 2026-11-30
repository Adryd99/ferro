# ADR-0202: La scena di riferimento dello stile come file di contenuti

- Stato: Accettata
- Data: 2026-11-29
- Milestone: test visivi (onda 5; precisa ADR-0106)

## Contesto

Il design (§2) vuole `scenes/style_reference.ron`, la scena che fissa il look: ogni modifica al
renderer si confronta con le sue immagini golden. ADR-0106 l'ha scritta in codice
(`ferro_render::reference::build`) perché formato delle scene ed estrazione non esistevano, e
chiede che la versione file dia le stesse immagini dei golden del renderer a parità di
impostazioni. Il formato delle scene però conosce solo le primitive `Cube`, `Plane` e `Sphere` di
misura unitaria e le mesh glTF (ADR-0096, ADR-0110), mentre la scena in codice usa anche `block`
(scatola con UV in metri), `cylinder` e `capsule`; le sue texture e il suo cielo HDR sono generati
in codice; due istanze si chiamano come due camere (`enemy`, `sign`). Vanno decisi i file, la
forma di mesh, texture e cielo, come restano uguali al codice e come si verifica che le immagini
coincidano.

## Decisione

- **File** nei contenuti del trainer: `scenes/style_reference.ron` (scena, entità, luci, camere,
  ambiente), `materials/style_reference/*.ron` (gli undici materiali di `reference::build`, campo
  per campo), e in `processed/style_reference/` i file generati: le sei texture
  (`floor_albedo`, `floor_normal`, `wall_albedo`, `letter_albedo`, `crate_albedo`,
  `sign_albedo`) e il cielo (`sky`) in KTX2, le mesh in `meshes.glb`. I binari vanno in Git LFS.
- **Mesh**: dove il codice usa una mesh unitaria si usa la primitiva (`cube(1)` è `Cube`,
  `plane(1, 1)` è `Plane`; il pavimento `plane(24, 24)` è `Plane` con scala `(24, 1, 24)`: stesse
  posizioni, 0,5 · 24 = 12 esatto, e stesse UV). Le altre (i quattro muri e la copertura come
  `block`, barile e tubo come `cylinder`, il nemico come `capsule`) stanno in `meshes.glb` come
  mesh con nome (`meshes.glb#wall_long`), scritte da `write_glb` con le tangenti di
  `ferro_render::generate_tangents`, quelle che il renderer genererebbe al caricamento: il
  lettore glTF tiene le tangenti del file e non le ricalcola con MikkTSpace.
- **Texture**: KTX2 non compresso con la catena di mip del codice (`Rgba8UnormSrgb` per gli
  albedo, `Rgba8Unorm` per la normal map), che l'`AssetDb` carica così come è salvata: gli stessi
  byte che `reference::textures()` carica. Un PNG rifarebbe le mip con un filtro diverso.
- **Cielo** (il "cielo come dati"): `sky_hdri: "processed/style_reference/sky.ktx2"`
  (`Rgba32Float` 1024 × 512, gli stessi float di `reference::sky_image(1024)`: un `.hdr` o un
  `.exr` si caricano come `Rgba16Float`), più `sky: Sky(...)` con i colori di `sky_colors()`
  (il ripiego del renderer) e il sole di `reference::sun()`.
- **Nomi**: le istanze hanno i nomi del codice (`floor`, `wall_north`, ..., `enemy`); le camere
  si chiamano `cam_overview` (primaria), `cam_corner`, `cam_enemy`, `cam_sign`, come le camere
  delle altre scene del trainer (`cam_overview` di `range_a`); le luci `lamp_warm_light` e
  `spot_light` stanno accanto agli apparecchi `lamp_warm` e `lamp_spot`. Orientamenti in gradi
  (`yaw_deg`, `pitch_deg`, `roll_deg`) calcolati dalle direzioni del codice con la precisione di
  un `f32`, con un commento che riporta occhio e bersaglio di ogni camera.
- **Stile**: `style: "style/default.ron"`, come le altre scene del trainer: la scena mostra il
  look del gioco. Oggi lo stile del trainer coincide con `Style::default()`, il look dei golden
  del renderer.
- **Golden**: due voci nel manifest di ADR-0201: le quattro camere in `lit` e `cam_overview` con
  le viste `lighting`, `ao`, `shadow_cascades`, `light_clusters`, a 960 × 540 al tick 0 (la scena
  non ha sistemi che la muovono). Riferimenti in `golden/style_reference/`, generati con
  `ferro golden --update` su lavapipe in WSL (ADR-0008) dopo aver aperto le immagini.
- **Uguaglianza con i golden del renderer**: un test senza GPU confronta ogni riferimento del
  trainer con il golden del renderer corrispondente (`cam_overview_0.png` con
  `overview_0.png`, ...) con la tolleranza di ADR-0070; prima verifica che lo stile del trainer
  sia ancora `Style::default()`. Così un cambio del renderer che muove i pixel si benedice in
  entrambe le cartelle nello stesso commit, e un cambio del look del trainer richiede una
  decisione esplicita (aggiornare il test e questo ADR).
- **Aggiornamento (2026-11-30, integrazione del trainer giocabile di M9)**: il passaggio di look
  del trainer porta `exposure_ev` di `style/default.ron` a −0,8 EV, e il resto dello stile resta
  `Style::default()`. Decisione: la scena tiene il look del gioco, come vuole la regola dello
  stile qui sopra. I riferimenti che l'esposizione cambia (l'immagine finale delle quattro
  camere e la vista `lighting`: il tonemap applica l'esposizione alla vista finale e alle viste
  della luce, non alle altre viste diagnostiche, ADR-0024) sono benedetti di nuovo con `ferro
  golden --update` su lavapipe in WSL, dopo aver aperto le immagini, e non sono più quelli del
  renderer; `ao`, `shadow_cascades` e `light_clusters` restano uguali ai golden del renderer.
  Il test di uguaglianza ora verifica che lo stile del trainer differisca da `Style::default()`
  solo nell'esposizione e confronta con i golden del renderer queste tre viste; le altre cinque
  le confronta `ferro golden` con i loro riferimenti. Un cambio del renderer che muove i pixel
  si benedice ancora in entrambe le cartelle; un altro campo dello stile del trainer che cambia
  richiede di nuovo una decisione (il test lo segnala).
- **File generati**: li scrive il test ignorato `write_style_reference_files` di
  `crates/ferro_cli/tests/style_reference.rs`, eseguito in WSL: il codice generatore usa
  funzioni trascendenti della libreria standard (`sin`, `powf`, `acos`), che possono differire
  nell'ultimo bit fra piattaforme, e i golden del renderer sono resi su Linux (generati su
  Windows, texture e mesh sono identiche byte per byte, il cielo no). Un test normale ricontrolla
  i file contro il codice con una tolleranza piccola: ±1 sui canali a 8 bit, 1e-5 sulle mesh e 1
  % relativo sul cielo HDR, perché il bordo ripido del disco solare trasforma l'ultimo bit di
  `acos` in qualche millesimo (3e-3 fra Windows e Linux, invisibile dopo la cottura
  dell'ambiente). Legge anche luci, camere, sole e cielo della scena e li confronta con
  `reference::cameras()`, `lights()`, `sun()` e `sky_colors()`. I file non hanno un manifest
  `.meta.ron` (ADR-0031): non sono importati, sono generati dal codice dell'engine.

## Alternative considerate

- Primitive nuove nel formato delle scene (`Block`, `Cylinder`, `Capsule`): sarebbe più leggibile,
  ma cambia `ferro_scene` e l'estrazione per una sola scena; le mesh generate in un glTF usano
  il percorso dei modelli che i contenuti veri useranno.
- Cubi scalati per i muri: le UV andrebbero da 0 a 1 su ogni faccia, non in metri, e la texture
  dei pannelli si stirerebbe.
- Texture PNG: si possono aprire, ma le mip rifatte dall'`AssetDb` non sono quelle del codice.
- Cielo procedurale senza immagine: niente disco solare né alone, un altro ambiente cotto.
- Quaternioni esatti nel file al posto degli angoli: illeggibili, per una differenza molto sotto
  il millesimo di pixel.
- Scena senza `style`: resterebbe uguale ai golden del renderer anche cambiando il look del
  gioco, ma non mostrerebbe più il look del gioco, che è ciò che il design le chiede.

## Conseguenze

- ADR-0106 riceve la riga "Precisata da: ADR-0202"; la scena in codice resta, e resta la fonte
  dei file generati.
- Chi cambia `reference::build` (geometria, materiali, texture, cielo, camere, luci) aggiorna la
  scena file, rigenera i file in WSL e benedice entrambe le serie di golden.
