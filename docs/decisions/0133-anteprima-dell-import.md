# ADR-0133: Anteprima dell'import — contact sheet di `ferro_render` nella CLI

- Stato: Accettata
- Data: 2026-11-28
- Milestone: M7

## Contesto

Il passo 8 della pipeline (design §7) è un "contact sheet automatico (fronte, lato, retro, 3/4,
wireframe, albedo) in `content/processed/previews/`, così l'agente controlla il risultato".
ADR-0032 ne ha fatto un hook, `PreviewRenderer`, che il chiamante implementa con il renderer (uno
strato sopra `ferro_assets`); il PNG va in `processed/previews/<nome>.png` e non entra nel
manifest, perché dipende da GPU e driver. ADR-0131 lo ha lasciato a questa fase con l'opzione
`--no-preview`. La milestone M7 chiede in più di vedere i LOD affiancati sotto una luce e un cielo
neutri e le mappe albedo, normal e ORM, con le etichette, attraverso `ferro_testkit::contact_sheet`;
senza un adapter GPU l'anteprima è un avviso e non un errore. Restano da fissare: dove sta
l'implementazione (gli strati di ADR-0005), cosa contiene il foglio e in che ordine, camere e
luce, come si disegna il wireframe con il renderer di M3 (che non ha una vista wireframe), come si
mostrano texture BC7 e BC5, cosa succede quando qualcosa fallisce e cosa fa l'opzione.

## Decisione

**Dove.** `GpuPreview` (`ferro_cli`, `commands/import/preview/`) implementa `PreviewRenderer` con
la cattura offscreen di `ferro_render` (nessuna finestra) e compone il foglio con
`ferro_testkit::contact_sheet`. Non sta in `ferro_app` (strato 5), che non può dipendere da
`ferro_testkit` (strato 6, ammesso solo come dev-dependency); l'anteprima serve solo a
`ferro import`. `ferro_cli` (strato 8) dipende quindi da `ferro_render`.

**Contenuto** — un solo PNG a 6 colonne, celle da 256 px, una riga di titolo (output, profilo,
triangoli del LOD0 e verdetto del budget) e tre sezioni, ognuna su righe proprie (celle vuote
completano la riga precedente):

1. *Viste* (design §7, `PreviewView::ALL` nell'ordine): `front`, `side`, `back`,
   `three_quarter`, `wireframe`, `albedo`, tutte del LOD0.
2. *LOD*: ogni mesh del GLB (`lod0`, `lod1`, ...) dalla camera di tre quarti, con l'inquadratura
   del LOD0 (stessa scala), con il numero di triangoli nell'etichetta (`lod2 552 tris`): i LOD
   affiancati chiesti da M7. Manca se il GLB ha solo il LOD0 (`architecture`).
3. *Mappe*: per ogni materiale le texture KTX2 nell'ordine dei ruoli (albedo, normal, orm,
   emissive), con ruolo e lato nell'etichetta (`orm 512 px`; con più materiali `m1 orm 512 px`,
   e `none` per le primitive senza materiale).

**Camere e luce.** Il box del LOD0 decide l'inquadratura: campo visivo verticale di 30°, distanza
minima perché gli 8 vertici del box stiano nel 90% dell'immagine. `front` guarda lungo -Z (il
fronte glTF è +Z), `side` lungo -X dal lato destro, `back` lungo +Z, `three_quarter` dal davanti
a destra, 30° più in alto. Il sole è bianco e segue la camera (dall'alto a sinistra, alle spalle
di chi guarda), così ogni vista è illuminata allo stesso modo; il cielo è un grigio uniforme e
neutro, tonemapper AgX ed esposizione di default. Con il renderer di M3 la luce ambiente è quella
di default di `RenderScene` (una tinta di cielo tenue); con M4 il cielo procedurale è la luce
indiretta (ADR-0102), e il grigio uniforme diventa una luce ambiente neutra. La scena si
costruisce con `..RenderScene::default()` e le impostazioni con `..RenderSettings::default()`,
così il codice compila con entrambe le API.

**Wireframe.** M3 non ha una vista wireframe: gli spigoli del LOD0 si proiettano con la matrice
della camera di tre quarti e si disegnano sulla CPU sopra quella immagine, solo quelli dei
triangoli rivolti verso la camera (back-face culling: nelle parti concave qualche spigolo nascosto
traspare). La vista `wireframe` di M4 lo può sostituire.

**Albedo.** La debug view `albedo` della camera di tre quarti (texture per tinta, senza luce): è
la vista con cui il design chiede di controllare il delighting.

**Mappe.** Le KTX2 si decodificano sulla CPU (`ferro_assets::pipeline::decompress_level`, con i
decoder di `block_compression`): il livello di mip più grande che sta nella cella (le mip della
pipeline sono filtrate in luce lineare, ADR-0030), BC5 con la Z ricostruita nel blu come nello
shader, ORM come RGB (R occlusion, G roughness, B metallic). Su un adapter senza
`TEXTURE_COMPRESSION_BC` le texture del render si caricano decodificate in RGBA8, con tutte le mip.

**Errori.** L'anteprima non è un output del manifest (ADR-0032): ogni fallimento (nessun adapter,
un errore del renderer, una texture illeggibile) diventa l'avviso "the contact sheet could not be
rendered: <motivo>" del report, e l'import riesce (codice 0). `--no-preview` (solo modelli; per
materiali e HDRI è un errore `usage`, come `--no-blender`) la salta senza avvisi: il report ha
`preview: null`. La pipeline non avvisa più quando il chiamante non passa un renderer: è una
scelta del chiamante, non un problema dell'asset.

**Determinismo.** Il foglio dipende da GPU e driver, come le catture: non è un golden. I test
controllano la struttura (dimensioni, celle disegnate, PNG valido) e, con un adapter, che l'import
lo scriva; senza adapter controllano l'avviso.

## Alternative considerate

- **`PreviewRenderer` in `ferro_app`**: viola gli strati con `ferro_testkit`; comporre il foglio
  senza `ferro_testkit` duplicherebbe `contact_sheet` e il suo font.
- **Solo le sei viste del design**: dopo una decimazione e un bake servono proprio i LOD e le
  mappe; un secondo PNG per loro è un file in più da aprire.
- **Un PNG per vista**: il design chiede un contact sheet, cioè una sola lettura.
- **Sole fisso nel mondo**: la vista `back` sarebbe in ombra.
- **Wireframe con uno z-buffer sulla CPU**: esatto, ma è un rasterizzatore da scrivere; per i
  prop del trainer basta il back-face culling, e M4 porta la vista wireframe.
- **Mappe disegnate dalla GPU su un quad**: lo slot albedo accetta solo texture sRGB e l'ORM non ha
  una debug view propria.
- **Anteprima obbligatoria (errore senza GPU)**: gli output dell'import sono validi anche senza; su
  una CI senza GPU l'import non deve fallire.

## Conseguenze

- `ferro import` produce l'anteprima di ogni modello: un device GPU per import, circa un secondo
  su una GPU e qualche secondo con lavapipe. I test che non la guardano passano `--no-preview`.
- `PreviewRequest` riceve `title`; la pipeline calcola i controlli del budget prima
  dell'anteprima, per scriverne il verdetto nel titolo.
- `ferro_assets::pipeline::decompress_level` decodifica un livello di una texture in RGBA8
  (anteprime e test).
- ADR-0032 e ADR-0131 ricevono la riga "Precisata da: ADR-0133"; il paragrafo "Anteprima" di
  ADR-0131 rimanda a questo ADR.
