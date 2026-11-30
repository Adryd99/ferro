# ADR-0110: Camera e luci nei contenuti, estrazione del mondo per il renderer

- Stato: Accettata
- Data: 2026-11-28
- Milestone: M3
- Precisata da: [ADR-0113](0113-m4-nell-estrazione-e-camera-del-giocatore.md) (luci, cielo, HDRI, probe, stile, modelli di
  materiale ed evidenziazione del renderer di M4 nell'estrazione)
- Precisata da: [ADR-0154](0154-emettitori-e-decals-nelle-scene.md) (tempo della scena, emettitori, decals, atlas ed effetti nella cache e nella ricarica)
- Precisata da: [ADR-0193](0193-precaricamento-degli-effetti-e-pipeline-pronte.md) (il primo frame di ogni mondo precarica gli effetti e prepara le loro pipeline)

## Contesto

Il renderer riceve a ogni frame una `RenderScene` fatta di dati semplici e risorse per handle
(ADR-0020): qualcuno deve trasformare il mondo dell'ECS in quella scena. Il design (§4) mette
l'estrazione dopo la fase `Commands` e vuole il rendering interpolato fra due tick; ADR-0007 dice
che l'interpolazione è solo visiva; ADR-0096 ha definito `MeshRenderer`, i file di materiale e la
risorsa `Environment`, ma nessuna camera e nessuna luce locale; ADR-0098 decide cosa ricaricare a
caldo senza dire come lo fa il renderer. Le luci locali di M4 (ADR-0100, branch `w2/lighting`)
hanno già unità e limiti. Restano da fissare: la forma di camera e luci nei file, quale camera si
usa, come si caricano mesh, materiali e texture una volta sola, cosa succede con un asset rotto,
come si interpola e come si invalida la cache.

## Decisione

**Componenti** (`ferro_scene`, registrati da `ferro_scene::register` come gli altri contenuti
dell'engine, ADR-0096: sono nello snapshot e nell'hash come `MeshRenderer`):

- `Camera { fov_y_degrees: 70, near: 0.05, far: 1000, primary: false }`: i default della camera
  di `ferro_render`. Guarda lungo −Z del `Transform` dell'entità (la scala è ignorata). Limiti di
  `ferro_render::Camera::validate`: `fov_y_degrees` finito fra 0 e 180 esclusi, `near` finito
  > 0, `far` finito > `near`. `primary: true` marca la camera da usare quando non se ne nomina
  una.
- `PointLight { color: (1, 1, 1), intensity: 10, range: 10 }` e
  `SpotLight { color, intensity: 10, range: 10, inner_angle_degrees: 25, outer_angle_degrees: 35 }`
  con unità, default e limiti di ADR-0100 (`color × intensity` è l'irradianza a 1 m; colori e
  intensità finiti ≥ 0, `range` finito > 0, `0 ≤ inner ≤ outer`, `0 < outer < 90`). Posizione:
  la traslazione del `Transform`; direzione della spot: il suo −Z (`Transform::forward`), come la
  camera (una spot che illumina in basso ha `pitch_deg: -90`).
- Il caricatore controlla questi limiti dove il valore è scritto o sovrascritto, con file, riga,
  colonna e campo, come per i materiali; l'estrazione li ricontrolla a runtime (`--set`, sistemi).
  Un limite fra due campi (`far > near`, `inner ≤ outer`) si rompe anche scrivendo solo l'altro
  campo: un override di un prefab che scrive solo `near` (o solo `outer_angle_degrees`) e lo
  rompe è un errore nel punto del campo scritto, che nomina il campo del limite con i due valori
  (`` `Camera` field `near` puts `far` out of range ``).

**Scelta della camera** (`CameraChoice`): con un nome (`--camera cam_overview`) l'entità con quel
nome completo, che deve avere `Camera`; altrimenti la prima entità, in ordine di entità, con
`primary: true`; altrimenti la prima con `Camera`. Nessuna camera, nome sconosciuto o entità senza
`Camera` sono errori che elencano le camere della scena.

**Estrazione** (`ferro_app::render::RenderExtract`): un oggetto del renderer, non un sistema
dell'ECS. Legge il mondo fra due tick (lo stato al tick T è il mondo dopo il tick T, ADR-0072) e
costruisce a ogni frame una `RenderScene` nuova; non scrive mai il mondo (ADR-0007). Il GPU
dietro è un trait (`RenderBackend`, implementato da `Renderer`), così cache, ordine e
invalidazione si provano senza GPU.

- **Istanze**: le entità con `MeshRenderer` e `Transform`, in ordine di entità. Le primitive sono
  le mesh procedurali di `ferro_render` a misura unitaria (`Cube` di lato 1 m, `Plane` 1 × 1 m,
  `Sphere` di diametro 1 m con 48 × 24 segmenti), scalate dal `Transform`. Le mesh glTF passano
  da `AssetDb` con i selettori di ADR-0030 e ADR-0032 (`#mesh<N>`, `#lod<k>` o il nome della
  mesh): un'istanza per primitiva glTF, tutte con il materiale del `MeshRenderer` (in v1 un
  materiale per `MeshRenderer`). La matrice è `Transform::matrix()` della posa interpolata.
- **Materiali**: ogni file si legge con `ferro_scene::load_material` (gli stessi controlli del
  caricatore) e diventa un `MaterialDesc` campo per campo; le texture passano da `AssetDb` nello
  spazio colore del ruolo (albedo sRGB, normal e ORM lineari). I modelli che il renderer non ha
  ancora (`Foliage`, `Transparent`, `Emissive` prima di M4) sono un errore del materiale.
- **Ambiente**: `Environment.sun` e `ambient` diventano `Sun` e `Ambient` del renderer campo per
  campo, con il cielo procedurale predefinito (ADR-0024). `sky_hdri`, `probes`, le luci locali
  (`RenderFrame::lights`, nella forma di ADR-0100) e il file di stile restano fuori dall'immagine
  con un avviso finché il renderer non li ha (M4: `add_environment`, `add_probe_grid`,
  `RenderScene::lights`, `Style::apply`); la loro estrazione è già nel frame.
- **Interpolazione**: `begin_tick(world)` prima di ogni tick conserva il `Transform` di ogni
  entità (lo stato prima del tick); `extract` con `alpha` disegna
  `prima.interpolate(adesso, alpha)` (lerp di posizione e scala, slerp della rotazione:
  `Transform::interpolate`, glam con `libm`). `alpha = 1` è lo stato corrente esatto (le catture
  offscreen usano 1), `alpha = 0` quello prima del tick; un'entità senza posa precedente usa
  quella corrente. Le pose stanno nell'estrazione: presentazione, mai stato simulato.
- **Vista della finestra** (`FrameRequest::rotation`, `FrameRequest::fov_y_degrees`, entrambi
  opzionali): sostituiscono la rotazione della posa interpolata della camera e il suo campo
  visivo, senza scrivere il mondo. Il runner con finestra ci passa la visuale in prima persona
  fra un tick e l'altro (`ferro_input::shown_view`, che segue il mouse senza aspettare il tick
  dopo) e il FOV delle impostazioni del giocatore: la posizione resta quella interpolata
  (l'occhio del giocatore), e `Camera` resta nello stato simulato senza cambiare l'hash quando il
  giocatore cambia il FOV. I limiti sono quelli della camera (`Camera.fov_y_degrees` nell'errore).
  Le catture offscreen non sostituiscono nulla.
- **Cache GPU**: handle per chiave, caricati una volta: mesh per primitiva o per `AssetPath` (con
  l'etichetta), texture per (`AssetPath`, spazio colore), materiali per `AssetPath`. Anche i
  fallimenti restano in cache fino a una ricarica, così un file rotto non si rilegge a ogni frame.
- **Invalidazione** (ADR-0098, `ReloadPlan::renderer`): `reload(cambiati)` rilegge un materiale e,
  se è valido, lo aggiorna sul posto (`update_material`, stesso handle); una texture si toglie
  dall'`AssetDb`, si ricarica (handle nuovo) e i materiali che la usano si aggiornano sul posto;
  un modello glTF (o un suo buffer o immagine esterni) si toglie dall'`AssetDb` e le sue mesh si
  ricaricano subito (handle nuovi). Un file che non si carica più lascia la voce buona precedente
  e restituisce le sue diagnostiche (`ReloadReport::failed`); i file che l'estrazione non usa o non
  sa ancora ricaricare (stile, HDRI prima di M4) finiscono in `ReloadReport::skipped`, quindi il
  chiamante può passarle anche i file `unused` del piano (i materiali delle entità create a
  runtime non sono fra le dipendenze della scena). Dopo una ricostruzione del mondo (`ReloadPlan::world`) `world_rebuilt(mondo)`
  azzera le pose e toglie dalla cache le voci che il nuovo mondo non usa. Il renderer v1 non
  libera risorse GPU (ADR-0020): la memoria delle voci tolte resta occupata fino alla chiusura
  del renderer, accettabile per una sessione di ricarica a caldo.
- **Errori**: un frame senza camera valida è un `ExtractError`. Un problema di una sola entità
  (materiale, mesh o texture mancanti o non validi, `MeshRenderer` senza sorgente, luce fuori dai
  limiti) è un `ExtractIssue` che nomina entità e campo nella sintassi di `--set`
  (`bot_1/head:MeshRenderer.material`) con le diagnostiche del file colpevole: l'istanza si
  salta e il resto si disegna. I comandi offscreen falliscono con ogni problema (ADR-0111); la
  finestra lo mostra e continua.

## Alternative considerate

- Estrazione come sistema della fase `Extract` che scrive una risorsa: il mondo conterrebbe
  handle del renderer e pose precedenti, e l'estrazione dovrebbe vivere nell'app anche dove non
  si disegna; `ferro_app` dovrebbe comunque tenere renderer e cache fuori dal mondo.
- Camera di default scelta dal nome (`main_camera`): un nome riservato in più; il flag è esplicito
  e il nome resta libero.
- Camera come risorsa della scena: più camere per scena (overview, giocatore, golden) e una
  camera figlia del giocatore sono più naturali come entità.
- Errore al primo asset rotto per tutto il frame: in finestra un materiale salvato a metà
  spegnerebbe l'intera scena.
- Interpolazione con estrapolazione oltre lo stato corrente: niente latenza aggiunta, ma salti
  visibili quando il tick dopo smentisce la previsione.
- FOV delle impostazioni scritto nel componente `Camera` del giocatore: una preferenza di
  presentazione cambierebbe l'hash dello stato, e un replay della sessione darebbe hash diversi
  da quelli registrati dal vivo.
- Un materiale per primitiva glTF (dai materiali del file): il contenuto dei giochi usa i
  materiali RON; si aggiunge quando un modello con più materiali lo chiederà.

## Conseguenze

- `ferro render`, `ferro shot` e `ferro sheet` (ADR-0111) e il runner con finestra usano la stessa
  estrazione; il test kit può usarla per gli screenshot degli scenari.
- All'integrazione di M4 cambiano solo le conversioni: modelli di materiale (con `alpha_cutoff` e
  `opacity` da aggiungere a `Material`), luci in `RenderScene::lights`, HDRI e probe, stile.
- `games/angle_trainer/content/scenes/range_a.ron` ha due camere (`cam_player_start`, primaria,
  e `cam_overview`): cambiano l'elenco delle entità e l'hash della scena nei test.
