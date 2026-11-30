# ADR-0154: Emettitori e decals nelle scene — componenti, tempo della scena, estrazione, atlas e validazione delle particelle

- Stato: Accettata
- Data: 2026-11-29
- Milestone: M8 (parte ECS)
- Precisata da: [ADR-0193](0193-precaricamento-degli-effetti-e-pipeline-pronte.md) (effetti e atlas caricati al primo frame del mondo, non al primo uso)

## Contesto

ADR-0150..0153 hanno dato al renderer effetti di particelle, istanze e decals come dati semplici
della `RenderScene` (`time`, `particles`, `decal_atlas`, `decals`, `bullet_holes`) e
`MaterialDesc::receive_decals`; l'estrazione di `ferro_app` (ADR-0110, ADR-0113) riempie quei
campi con i default, quindi nulla arriva al renderer dal mondo. Il design (§5, §6) vuole
emettitori e decals statici di scena (sporco, crepe, segnaletica) scritti nei file, `particles/*.ron`
validati come ogni formato e ricaricati a caldo. Restano da decidere: la forma dei componenti nei
file e i loro limiti, la base dei tempi della scena (quella degli spari, ADR-0155), come
l'estrazione carica effetti, texture e mesh e da dove viene l'atlas dei decals, cosa succede con
un file rotto o cambiato, e come `ferro validate` e `ferro schema` conoscono le particelle.

## Decisione

**Componenti** (`ferro_scene`, registrati da `ferro_scene::register` come gli altri contenuti
dell'engine: stato simulato come `MeshRenderer`, mai scritti dall'estrazione, ADR-0007).

- `ParticleEmitter { effect, autoplay: true, looping: false, seed: 0, start_delay: 0 }`: l'effetto
  `effect` (`particles/smoke.ron`) alla `Transform` dell'entità, con gli assi del suo file
  (ADR-0150). `start_delay` è il tempo della scena in cui parte, in secondi dall'inizio della
  scena: un valore negativo lo fa partire prima (una colonna di fumo che sale già al primo frame),
  un gioco che lo accende più tardi scrive lì il tempo voluto (`SimTime::elapsed_secs`, la stessa
  base, vedi sotto). `autoplay: false` è un emettitore spento: non si disegna. `looping: true`
  ricomincia l'effetto quando la sua corsa finisce (`ParticleEffect::end_time`), con il seed
  aumentato di uno a ogni corsa (`seed + k`, così le corse non si ripetono uguali); un effetto i cui
  emettitori sono in ciclo non finisce mai e lo ignora. Limite: `start_delay` finito.
- `Decal { image, size: (1, 1, 1), color: (1, 1, 1), opacity: 1, roughness: None,
  normal_strength: 1, fade }`, un decal statico: il box è il cubo unitario della `Transform`
  dell'entità scalato da `size` (larghezza lungo X, profondità lungo Y, altezza lungo Z, in metri;
  la scala dell'entità moltiplica), con le convenzioni di ADR-0153 (+Y è il lato verso cui guarda,
  `u` lungo +X, `v` lungo +Z): sul pavimento basta la posizione, su un muro che guarda +Z
  `pitch_deg: 90`. `image` (obbligatorio) è `Cell(BulletHole | Scorch | Dirt | Arrow)`, una cella
  dell'atlas 2 × 2 dell'engine (`DecalCell`, specchio di `ferro_render::decals::AtlasDecal`),
  oppure `Rect(u_min, v_min, u_max, v_max)`. `fade` (`DecalFade`, specchio di quello del renderer
  con gli stessi default) ha `lifetime` e `fade_out` contati dall'inizio della scena e la
  sfumatura d'angolo. Limiti di ADR-0153: rettangolo con `0 <= min < max <= 1`, `size` finita e
  positiva su ogni asse, colore finito non negativo, `opacity` e `roughness` 0–1,
  `normal_strength` 0–4, `lifetime > 0`, `fade_out` tra 0 e `lifetime`,
  `0 <= angle_start < angle_end <= 180`.
- `Material::receive_decals` (default `true`), lo stesso campo di `MaterialDesc`, copiato
  dall'estrazione: i materiali dei personaggi lo spengono (`receive_decals: false`).
- Il caricatore controlla i limiti dove il valore è scritto (`component_issues`, ADR-0110) e i
  percorsi (`effect`, che deve esistere, ADR-0094); l'estrazione li ricontrolla a runtime.

**Tempo della scena** (`RenderScene::time`, la base di ADR-0150): il tick `T` del mondo dura
l'intervallo `[T / rate, (T + 1) / rate)` secondi, quindi un evento del tick `T` alla frazione `at`
avviene a `(T + at) / rate` (lo sparo, ADR-0155) e lo stato dopo il tick `T` è il tempo
`(T + 1) / rate`. Un frame che mescola con `alpha` gli stati dopo i tick `N − 1` e `N` (ADR-0110)
mostra il tempo `(N + alpha) / rate` (`render::scene_time`: `N = SimTime.tick − 1`, `alpha`
limitato a [0, 1], NaN vale 1); prima del tick 0 il tempo è 0, come le pose, che prima del primo
tick sono quelle caricate. Le catture offscreen (`alpha = 1`) dello stato al tick `T` mostrano
quindi `(T + 1) / rate`: la fiammata di uno sparo del tick `T` con `at = 0` ha 1/128 s, come
l'immagine `shot_1` di ADR-0152. Decals statici ed emettitori contano da 0, l'inizio del tick 0.

**Estrazione** (precisa ADR-0110 e ADR-0113):

- **Emettitori**: le entità con `ParticleEmitter` e `Transform`, in ordine di entità, alla posa
  interpolata; nel frame solo le corse cominciate e non finite (`start <= time <= start +
  end_time`). Un effetto che non si carica è un errore `entità:ParticleEmitter.effect` con le
  diagnostiche del file, e l'emettitore non si disegna.
- **Effetti nella cache**: ogni file si legge una volta con `ParticleEffect::parse` (le diagnostiche
  di file, riga e campo di ADR-0150); le texture che nomina passano dall'`AssetDb` in sRGB (PNG e
  JPEG come `Rgba8UnormSrgb`, HDR ed EXR come `Rgba16Float`, KTX2 come sono salvate: i formati che
  ADR-0151 accetta), le mesh dall'`AssetDb` (una sola primitiva); poi
  `RenderBackend::add_particle_effect`. Anche i fallimenti restano in cache fino a una ricarica.
- **Decals statici**: le entità con `Decal` e `Transform`, in ordine di entità, alla posa
  interpolata; `start_time` 0. Un valore fuori dai limiti, o un box senza volume, è un errore
  `entità:Decal.campo` e il decal si salta (il renderer rifiuterebbe l'intero frame). Oltre
  `MAX_DECALS` (1024) si tengono i primi, con un errore per il primo escluso, come per le luci.
- **Atlas**: uno per mondo, caricato al primo frame con un decal (statico o foro, ADR-0155) o con
  un tiratore i cui spari lasciano fori (così il primo foro non aspetta l'atlas): se la
  cartella dei contenuti ha `textures/decal_atlas.png` è quello (sRGB) con
  `textures/decal_atlas_normal.png` se c'è (lineare), passando dalla cache delle texture;
  altrimenti l'atlas dell'engine generato con `decals::engine_atlas(ATLAS_CELL)`, gli stessi byte
  dei PNG di `crates/ferro_render/content/textures/`. Un atlas dei contenuti deve tenere la
  disposizione 2 × 2 delle celle di `DecalCell`. Un atlas che non si carica è un errore
  `textures/decal_atlas.png` con le diagnostiche, e i decals si disegnano senza atlas.
- **Ricarica a caldo** (ADR-0098): un file di effetto cambiato si rilegge e, se è valido, si
  aggiorna sul posto (`update_particle_effect`, stesso handle: le istanze continuano); una texture o
  una mesh cambiate si ricaricano (handle nuovi) e gli effetti che le usano si aggiornano sul posto;
  un file che non si carica più lascia l'ultima versione buona e torna in `ReloadReport::failed`.
  I PNG dell'atlas cambiati, aggiunti o tolti fanno ridecidere e ricaricare l'atlas al frame dopo.
  I file degli effetti nominati da `ParticleEmitter.effect` e da `ShotEffects` sono dipendenze
  della scena (`Dependency::Asset`, come ogni percorso di un componente) e si ricaricano nel
  renderer (`ReloadPlan::renderer`); le texture e le mesh di un effetto e le immagini dell'atlas
  non lo sono (il caricatore non legge i file degli effetti, e l'atlas ha un percorso fisso),
  quindi arrivano fra gli `unused` del piano, che la sessione passa anch'essi all'estrazione.
  `world_rebuilt` tiene gli effetti che il mondo nuovo usa (emettitori ed effetti degli spari),
  le loro texture e mesh e l'atlas.
- `RenderBackend` ha `add_particle_effect` e `update_particle_effect` (le firme di `Renderer`).

**Validazione e schema**: `ferro validate` riconosce il formato `particles` (ogni `.ron` sotto
`particles/`): `ParticleEffect::parse` (sintassi, campi e varianti con il "did you mean", tutti i
limiti con file, riga, colonna e percorso del campo) e poi ogni texture e mesh nominate devono
esistere nella cartella dei contenuti con le maiuscole esatte, con la diagnostica nel campo
(`emitters[1].texture`, `emitters[0].render`). `ferro schema particles` stampa lo schema di
`ParticleEffect`.

## Alternative considerate

- Tempo della scena `(SimTime.tick + alpha) / rate`: lo stato dopo il tick `T` starebbe a
  `(T + 2) / rate` e ogni effetto apparirebbe un tick più vecchio di ciò che le pose mostrano.
- Tempo dato dal chiamante (sessione, CLI, test kit): tre posti che devono fare lo stesso conto; dal
  mondo e da `alpha` lo fa l'estrazione per tutti.
- Inizio di un emettitore deciso dall'estrazione al primo frame in cui lo vede: l'immagine
  dipenderebbe dalla storia dei frame (una cattura al tick 500 senza frame prima lo farebbe
  partire lì), contro ADR-0150.
- `size` scalare o solo la scala della `Transform`: un decal di pavimento ha larghezza, altezza e
  profondità diverse; con la scala soltanto un figlio di un'entità scalata erediterebbe una
  deformazione. Il campo lo dice nel componente, la scala resta disponibile.
- `cell` e `rect` come due campi facoltativi (come `mesh` e `primitive`): due modi di dire "tutto
  l'atlas" quando mancano entrambi, e un errore in più da segnalare; l'enum obbliga a sceglierne uno.
- Nessuna `lifetime` nei decals statici: il renderer la ha e lo specchio dei campi (ADR-0096) la
  porta gratis, contata dall'inizio della scena.
- Atlas nominato da un campo della scena o dello stile: un riferimento in più da scrivere in ogni
  scena per un file che un gioco ha uno solo; il percorso fisso basta finché un gioco non ne vuole
  due.
- Atlas sempre generato: i PNG dei contenuti (Git LFS) non servirebbero a nulla, e un gioco non
  potrebbe disegnare il suo.
- Texture delle particelle in uno spazio colore scelto dal file: il renderer accetta solo colori
  sRGB o HDR lineare (ADR-0151); l'estensione lo decide già.

## Conseguenze

- `ferro_scene::register` registra anche `ParticleEmitter`, `Decal` e `ShotEffects` (ADR-0155):
  cambia l'elenco dei tipi, non gli hash delle scene che non li usano.
- Un `MaterialDesc` dei contenuti ha ora `receive_decals` dal file (prima sempre `true`).
- Il backend della traccia del bake (CPU, `ferro_app::render::bake`) e i finti backend dei test
  implementano i due metodi nuovi del `RenderBackend`.
- Test: limiti e default dei componenti e del materiale, scene che li leggono con le diagnostiche
  nel punto del file; l'estrazione con il backend che registra (tempo, emettitori con corse e
  ripartenze, decals e loro errori, atlas dell'engine e dei contenuti, cache, ricarica di effetti,
  texture e atlas, mondo ricostruito); `ferro validate` e `ferro schema particles`.
