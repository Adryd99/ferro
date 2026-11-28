# ADR-0030: Caricamento degli asset a runtime — radice dei contenuti, AssetDb, glTF, texture, KTX2

- Stato: Accettata
- Data: 2026-11-28
- Milestone: M7 (fase 1: runtime)
- Precisata da: [ADR-0132](0132-strumenti-dei-contenuti-condivisi.md) (la `ContentRoot` di `ferro_core` al posto di quella propria, `AssetError::Content`, `write_content`)

## Contesto

Il design assegna a `ferro_assets` il database degli asset e il caricamento di glTF e texture
(§3), vuole riferimenti relativi alla cartella `content/` con errori di validazione al posto dei
crash (§5) e una pipeline ripetibile che produce glTF e KTX2 (§7). Non dice come si risolvono
i percorsi, come funzionano cache e invalidazione, cosa fare delle trasformazioni dei nodi
glTF e degli attributi mancanti, quale convenzione hanno i tangenti, come si selezionano le
mesh di un file, in che spazio colore si calcolano le mip né come si scrive un KTX2. Sono
contratti con il renderer (`ferro_render`, strato 4) e con la pipeline di import (fase 2 di
M7), quindi vanno fissati.

## Decisione

**Radice dei contenuti.** `ContentRoot` risolve un `AssetPath` sotto `content/`. Dopo una
lettura riuscita confronta il percorso canonico del file con l'`AssetPath`: se differiscono
solo per maiuscole/minuscole è un errore (`CaseMismatch`) anche su Windows, così un contenuto
che funziona sul PC dell'utente funziona anche su Linux. Un file mancante dà `NotFound` con il
suggerimento del nome giusto quando esiste con altre maiuscole.

**AssetDb.** Cache per percorso in `BTreeMap`, risultati condivisi in `Arc`, metodi `&mut self`
(caricamento single-thread). Le texture sono indicizzate da percorso e spazio colore.
`invalidate(path)` toglie le voci di quel file e quelle che ne dipendono (buffer e immagini
esterni di un `.gltf`) e restituisce l'elenco ordinato; il watcher dei file sta fuori (hot
reload guidato da `ferro_app`).

**glTF.**
- Tutte le mesh e tutte le primitive. Triangoli; strip e fan convertiti in liste; punti e
  linee sono un errore. Indici u8/u16/u32 → u32; senza indici, sequenziali.
- Attributi letti: `POSITION`, `NORMAL`, `TEXCOORD_0`, `TANGENT`. Colori dei vertici, skin,
  animazioni e morph target sono ignorati in v1, come `KHR_texture_transform`, ma non in
  silenzio: `Model::ignored` (`IgnoredFeatures`) li conta, così chi carica può dire cosa si
  perde (la pipeline lo scrive nel report). Un tipo di accessor diverso da quello della
  specifica (per esempio `KHR_mesh_quantization`) è un errore esplicito, come ogni estensione
  in `extensionsRequired` che non supportiamo (Draco, meshopt, BasisU).
- **Normali mancanti → normali lisce**: somma delle normali delle facce pesate per area, con i
  vertici nella stessa posizione saldati. Scostamento voluto dalla specifica glTF, che chiede
  normali piatte.
- **Tangenti mancanti → MikkTSpace** con la crate `bevy_mikktspace` 1.0.0 (Rust sicuro, senza
  dipendenze) con le feature `corrected-edge-sorting` e `corrected-vertex-welding` (correggono
  due bug del codice C di riferimento, sull'ultimo triangolo e sui vertici NaN, e sono più
  veloci) e `acos` di `libm`, perché la funzione della libreria standard usa la libm della
  piattaforma e cambierebbe i bit tra Windows e Linux. I triangoli con posizioni coincidenti
  non entrano nel calcolo (MikkTSpace li esclude comunque, ma poi cerca un vicino per ogni loro
  vertice in tempo quadratico): prendono il tangente del loro vertice. Un vertice si divide
  solo dove MikkTSpace assegna tangenti diverse allo stesso indice. Senza UV si usa un
  tangente ortogonale qualsiasi alla normale.
- **Convenzione del tangente** (contratto con lo shader): `w = ±1` e
  `bitangente = cross(normale, tangente.xyz) * w`, rivolta verso l'alto dell'immagine
  (v decrescente). È la convenzione glTF e quella delle normal map OpenGL che Blender produce.
- Dopo il caricamento ogni primitiva ha normali, UV e tangenti: il renderer usa un solo
  layout dei vertici.
- **Trasformazioni dei nodi: esposte, non applicate.** `MeshData` resta nello spazio della
  mesh; `Model::instances()` dà ogni istanza della scena di default con la sua matrice mondo.
  La pipeline (fase 2) applica le trasformazioni all'import, così i file processati hanno nodi
  identità e `#mesh0` è già nello spazio dell'oggetto.
- **Selezione**: `file.glb#mesh<N>` sceglie la mesh di indice N (questa forma vince sempre),
  ogni altra etichetta il nome esatto della mesh; senza etichetta si prende l'unica mesh del
  file. Un nome ambiguo o assente è un errore che elenca le mesh disponibili.
- Materiali come dati semplici: base color (fattore e texture), metallic/roughness (fattori e
  texture), normal + scale, occlusion + strength, emissive (fattore, texture,
  `KHR_materials_emissive_strength`), alpha mode e cutoff, double sided, unlit.
  `KHR_texture_transform` è ignorata.
- Immagini incorporate (bufferView o data URI base64) ed esterne (URI relativi con
  percent-decoding), decodificate in RGBA8. Nella `AssetDb` un URI esterno deve restare dentro
  `content/`; il caricamento da un file qualsiasi (import) risolve gli URI rispetto al file.
- Un writer GLB minimale e deterministico (mesh, materiali, immagini PNG incorporate, nodi)
  serve agli output della pipeline e ai test, che generano i propri input.

**Texture.**
- PNG e JPEG → RGBA8; lo spazio colore lo dichiara chi carica: `Srgb` per i colori (albedo,
  emissive), `Linear` per i dati (normali, ORM, maschere).
- Mip su CPU in spazio lineare (sRGB decodificato, alpha sempre lineare), filtro box con pesi
  frazionari: dimensioni dispari e non potenze di due restano corrette. Il livello 0 è identico
  alla sorgente. Le tabelle sRGB sono calcolate in `f64` con `libm`: stessi byte su ogni
  piattaforma.
- Radiance HDR e OpenEXR → `Rgba16Float` nella `AssetDb` (filtrabile su ogni GPU, metà
  memoria); `Rgba32Float` è disponibile dall'API per bake e pipeline. I valori non finiti si
  correggono alla decodifica, prima di qualsiasi filtro (NaN → 0, ±infinito → ±65504, il
  massimo di `f16`): un solo texel NaN altrimenti finirebbe in tutte le mip, fino alla 1×1.
- Una `TextureData` valida ha lati da 1 a 16384 pixel e da 1 a 2048 strati (i limiti delle
  GPU desktop) e le dimensioni dei livelli si calcolano con aritmetica controllata: un KTX2
  con un header corrotto è un errore di validazione, mai un overflow o un panic.
- KTX2 in lettura con la crate `ktx2`: BC7 (sRGB e lineare), BC5, RGBA8 (sRGB e lineare),
  RGBA16F, RGBA32F; 2D, array e cube map. Niente supercompressione, texture 3D o cube array.
- KTX2 in scrittura con un writer nostro: header, indice dei livelli, DFD generato da
  `ktx2::dfd::Basic::from_format` (validato dalla crate contro `ktx validate`), chiave
  `KTXwriter` fissa (`ferro_assets`, senza versione, perché gli hash degli output non cambino a
  ogni rilascio), livelli memorizzati dal più piccolo al più grande, ognuno allineato a
  `lcm(dimensione del blocco, 4)` con padding a zero, nessuna supercompressione.

## Alternative considerate

- Applicare le trasformazioni dei nodi al caricamento: perde le istanze e mescola il lavoro
  della pipeline con quello del runtime.
- `gltf::import`: decodifica le immagini nei formati suoi, va in panic su un URI con
  percent-encoding non valido e non sa restare dentro `content/`.
- Crate `mikktspace` 0.3: codice `unsafe` e nalgebra tra le dipendenze di default. Scrivere i
  tangenti per indice ("l'ultimo vince", come Bevy): sbagliato proprio dove MikkTSpace divide.
- Filtro 2×2 semplice per le mip: perde righe e colonne con dimensioni dispari.
- `powf`/`acos` della libreria standard: risultati diversi tra MSVC e glibc nell'ultimo bit.
- Cache con interior mutability e caricamento parallelo: nessun bisogno del trainer in v1.

## Conseguenze

- Il renderer riceve sempre normali, UV e tangenti con la convenzione sopra; lo shader
  ricostruisce la bitangente con `cross(n, t.xyz) * t.w`.
- La pipeline (fase 2) deve: applicare le trasformazioni dei nodi, copiare in `raw/` i
  sorgenti che arrivano da fuori `content/`, scrivere GLB con il writer di questa crate e KTX2
  con `write_ktx2`.
- I test generano tutti gli input (GLB, PNG, HDR, EXR, KTX2) nel codice: nessun binario nel
  repository.
