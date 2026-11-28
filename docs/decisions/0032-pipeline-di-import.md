# ADR-0032: Pipeline di import dei modelli — profili, passi, Blender, output

- Stato: Accettata
- Data: 2026-11-28
- Milestone: M7 (fase 2: pipeline)
- Precisata da: [ADR-0131](0131-comandi-della-cli-per-gli-asset.md) (`ferro import`: opzioni, sorgenti fuori da `content/`, licenza alla reimportazione, errori, import fuori budget)
- Precisata da: [ADR-0133](0133-anteprima-dell-import.md) (contenuto del contact sheet, `PreviewRenderer` nella CLI, fallimenti come avvisi)

## Contesto

Il design (§7) elenca gli otto passi di `ferro import model.glb --profile prop` e la tabella dei
budget per profilo, vuole Blender headless per pulizia, decimazione e bake e una pipeline
ripetibile (stesso sorgente e stesse impostazioni → stessi byte). Non dice come si
configurano i budget, quali passi fa Blender e quali Rust, come si chiamano gli script, come
sono fatti gli output (LOD, texture, collisioni), dove finiscono i file intermedi né cosa vuol
dire "deterministico" per un programma esterno come Blender.

## Decisione

**Profili e budget come dati.** `ImportConfig` (RON, `deny_unknown_fields`, JSON Schema) ha i
default della tabella del design e si sovrascrive solo dove serve (`content/import.ron`, campo
per campo: `profiles: (prop: (texture_size: 512))`):

| Profilo | Triangoli LOD0 | Texture max | Collisione | Altezza di default | Densità di texel | Decimazione e bake |
|---|---|---|---|---|---|---|
| `hero_weapon` | 15.000–25.000 | 2048 | nessuna | sorgente | no (dimensione massima) | sì |
| `character` | 15.000–30.000 | 2048 | hitbox del prefab (ADR-0007) | 1,8 m | no | sì |
| `prop` | 500–5.000 | 1024 | convex hull | sorgente | 512 px/m | sì |
| `prop_large` | 5.000–15.000 | 2048 | convex decomposition (VHACD) | sorgente | 512 px/m | sì |
| `architecture` | libero | 2048 | trimesh | sorgente | 512 px/m | no |

LOD di default: 50%, 25% e 10% dei triangoli del LOD0; nessuno per `architecture` (i moduli
devono combaciare ai bordi). Il massimo dei triangoli è l'obiettivo della decimazione; sotto il
minimo si ha solo un avviso. Il file di configurazione usato entra negli `inputs` del manifest.

**Passi e chi li fa.**
1. *Normalizzazione* (Rust): tutte le istanze della scena di default si fondono in **una sola
   mesh** con le trasformazioni dei nodi applicate, una primitiva per materiale; pivot al
   centro della base (x e z al centro del box, y al minimo); scala uniforme all'altezza di
   `--height` o del profilo, altrimenti invariata. glTF è già in metri con +Y in alto.
2. *Pulizia e decimazione* (Blender, `tools/blender/clean.py`): fusione dei vertici
   coincidenti, rimozione delle isole con area sotto lo 0,1% del totale (pezzi fluttuanti) e
   delle facce degeneri, triangolazione, decimazione Collapse fino al massimo del budget,
   normali lisce con spigoli vivi oltre 60°. La mesh alta resta intatta per il bake. Il
   Collapse di Blender non distingue le cuciture UV e può spostarne i vertici di un triangolo:
   la texture del sorgente si stira appena vicino alle cuciture (le mappe bakeate seguono le UV
   ridotte e restano coerenti). `cleanup.lock_seams` esclude dalla decimazione i vertici di
   cuciture e bordi (gruppo di vertici invertito): cuciture esatte, ma con atlanti a molte isole
   il budget può diventare irraggiungibile, quindi è spento di default.
3. *Bake* (Blender, `tools/blender/bake.py`, Cycles su CPU): normal map in spazio tangente
   (convenzione OpenGL, ADR-0030) e AO dalla mesh alta sulla ridotta (selected to active, cage
   e distanze relative alla diagonale del modello, la ridotta invisibile ai raggi d'ombra
   durante l'AO), una coppia di immagini per materiale. Blender esporta poi la mesh ridotta con
   i **suoi** tangenti: sono quelli usati dal bake, così normal map e shader coincidono.
4. *Delighting*, 7. *texture* e la scelta delle dimensioni: ADR-0033.
5. *LOD* (Rust, meshoptimizer): ogni LOD semplifica il LOD0 con le cuciture UV preservate;
   i vertici restano quelli del LOD0 (stessi tangenti, stessa normal map). Cuciture UV e bordi
   aperti possono fermare il semplificatore: il report avvisa quando un LOD resta oltre 1,2
   volte il suo obiettivo o non ha meno triangoli del precedente (un avviso, non un controllo
   di budget: il budget del design riguarda il LOD0).
6. *Collisione* (Rust, parry3d): ADR-0034.
8. *Anteprima*: un hook (`PreviewRenderer`) che il chiamante implementa con il renderer
   (strato superiore); scrive `processed/previews/<nome>.png`. Non entra negli output del
   manifest, perché dipende da GPU e driver.

**Script di Blender.** Stanno in `tools/blender/` e sono incorporati nel binario
(`include_str!`), poi scritti nella cartella di lavoro: la versione dello script è sempre
quella del codice che lo chiama. Si eseguono con
`blender -b --factory-startup -noaudio --python-exit-code 1 [file.blend] -P <script> -- <job.json> <result.json>`:
niente preferenze o add-on dell'utente, errore Python → codice di uscita non nullo. Parametri
e risultati viaggiano in JSON; le immagini bakeate tornano come float RGBA grezzi
(little-endian, righe dall'alto), senza formati di file né gestione del colore di mezzo.
Ricerca di Blender: `FERRO_BLENDER` (se è impostata il file deve esistere, altrimenti è un
errore), poi `blender` nel `PATH`, poi
`C:\Program Files\Blender Foundation\Blender 5.2\blender.exe` (o `/usr/bin/blender`); serve
una versione 5.x o successiva. Gli script usano l'API Python di Blender 5.x.

**Strumenti integrati.** Senza Blender, e solo se chiesto esplicitamente
(`MeshTools::Builtin`, per test e CI), la pulizia e la decimazione si fanno in Rust
(saldatura, isole, meshoptimizer) e il bake si salta: si riusano normal map e occlusion del
sorgente. Il risultato è dichiarato nel manifest (`tools`) e nel report.

**Output** (per `processed/props/crate.glb`):
- `crate.glb`: le mesh `lod0`, `lod1`, ... (indice della mesh = livello, quindi `#mesh0` e
  `#lod0` sono il LOD0); un solo nodo `crate` con il LOD0 nella scena; i materiali del
  sorgente con i loro fattori, senza texture.
- `crate_albedo.ktx2`, `crate_normal.ktx2`, `crate_orm.ktx2`, `crate_emissive.ktx2` (solo i
  ruoli presenti) se il GLB ha un solo materiale; con più materiali `crate_m<i>_<ruolo>.ktx2`
  per ogni materiale, e `crate_mnone_<ruolo>.ktx2` per le primitive senza materiale (che hanno
  texture solo dal bake). Il nome dipende solo dall'indice del materiale e dal numero di
  materiali del GLB: dare texture a un altro materiale non rinomina mai i file esistenti, a
  cui i prefab possono già puntare.
- `crate.collision.ron` (ADR-0034), `crate.glb.meta.ron` (ADR-0031).
- Il prefisso dei file accanto al GLB è l'output senza la sua estensione, maiuscola o no
  (`Crate.GLB` → `Crate_albedo.ktx2`, `Crate.collision.ron`).
- Il sorgente deve stare sotto `raw/`; un file da fuori `content/` viene prima copiato in
  `raw/<weapons|characters|props|architecture>/` (con i file esterni di un `.gltf`). Un
  sorgente grezzo non si sovrascrive mai: un file con lo stesso nome e gli stessi byte si
  riusa, uno con byte diversi è un errore che chiede di rinominarlo, e allora non si copia
  nulla. Un file già sotto `raw/` si riconosce dal percorso canonico (relativo, con `..` o
  `\\?\`) e non si copia di nuovo. L'output di default rispecchia il percorso:
  `raw/props/crate.glb` → `processed/props/crate.glb`.
- I file intermedi (GLB normalizzato, `.blend`, mappe grezze, JSON) restano nella cartella di
  lavoro scelta dal chiamante (`out/import/<nome>/` per la CLI), per poterli ispezionare.
- Import di HDRI (`.hdr`, `.exr` → KTX2 `Rgba16Float` con mip) e di materiali tileable
  (ADR-0033) seguono le stesse regole di manifest e cartelle.

**Manifest** (estensione compatibile di ADR-0031): `inputs` (altri file grezzi letti, con
hash: buffer e immagini esterni, mappe di un materiale, configurazione), `tools` (strumenti
esterni e versione, es. `Blender 5.2.1 LTS`) e `textures` (`MaterialTexture`: materiale,
ruolo e percorso di ogni texture tra gli output; materiale assente per le primitive senza
materiale e per i materiali tileable), tutti con default vuoto. Con `textures` il renderer e
un generatore di materiali RON trovano le mappe di un materiale senza il report, che non si
salva. `validate` controlla che ogni texture sia un output e che materiale e ruolo non si
ripetano. `verify` tratta un input cambiato come il sorgente cambiato (avviso, rifare
l'import).

**Un import fallito non scrive nulla.** La richiesta (sorgente, impostazioni, licenza,
file di configurazione) si controlla con `validate_request` prima di qualsiasi lavoro, quindi
prima di un bake di minuti; poi tutti gli output restano in memoria finché il manifest
completo non è valido; solo allora si scrivono gli output, per ultimo il manifest, e si
cancellano gli output superati dell'import precedente. Un import che fallisce lascia intatti
gli output e il manifest di un import precedente, che resta verificabile (fa eccezione solo un
errore di I/O durante la scrittura).

**Rig e animazioni non ancora.** Skin, animazioni e morph target del sorgente (e colori dei
vertici, `KHR_texture_transform`) non si importano in v1: il modello processato è statico e
il report lo avvisa elencando cosa ha perso (`Model::ignored`, ADR-0030). I bot del trainer
hanno testa e busto rigidi (ADR-0007); lo scheletro da glTF che il design prevede per
personaggi e armi animati arriverà con il sistema di animazione, con un ADR nuovo.

**Determinismo.**
- I passi in Rust danno gli stessi byte su ogni piattaforma: `libm` per le funzioni
  trascendenti, niente iterazione di `HashMap`, compressione BC per blocchi indipendenti (i
  thread non cambiano il risultato). Un test confronta gli hash con costanti registrate su
  Windows e verificate su Linux.
- I passi in Blender sono deterministici a parità di versione di Blender e di macchina (seed
  fisso, campionamento non adattivo, niente denoiser): un test esegue due volte pulizia e bake
  e confronta i byte. Il bake gira con **un solo thread**: con più thread Cycles somma i
  campioni di un texel in ordine variabile (misurato: centinaia di valori diversi di 1 ulp tra
  due bake identici a 8 thread, nessuno a 1 thread). Per contenere il costo l'AO, che è a
  bassa frequenza, si bakea a metà risoluzione e Rust lo ingrandisce con filtro lineare. Tra
  macchine diverse Cycles può scegliere kernel CPU diversi: per questo il manifest registra la
  versione di Blender e gli hash vanno rigenerati su un'altra macchina.

## Alternative considerate

- Decimazione e bake tutti in Rust: contro il design (Blender headless), e un bake di qualità
  (cage, AO con Cycles) è molto lavoro da rifare.
- Un solo script Blender per pulizia e bake: meno avvii, ma il design nomina `clean.py` e i
  passi separati si testano e si ispezionano meglio; il `.blend` tra i due evita di
  reimportare la mesh alta in glTF.
- LOD in file separati: più file da gestire; LOD come mesh dello stesso GLB si selezionano già
  con `#mesh<N>`.
- Bake anche dell'albedo (emission bake): serve solo per sorgenti senza UV o con UV
  sovrapposte; la decimazione Collapse conserva le UV, quindi si riusa la texture del
  sorgente.
- Mesh separate per ogni nodo del sorgente: budget, bake e collisione riguardano l'oggetto
  intero; i modelli Tripo hanno una sola mesh.

## Conseguenze

- `ferro import` (CLI) chiama `import_model`, `import_material` o `import_hdri` con la
  configurazione caricata e gli strumenti trovati; senza Blender fallisce con un messaggio che
  spiega come installarlo o impostare `FERRO_BLENDER`, salvo `--no-blender`.
- Il renderer carica `#mesh0` (o `#lod<k>`) e le texture KTX2 accanto al GLB; il materiale RON
  si scrive a mano o con un comando successivo, con i `textures` del manifest.
- I test che usano Blender girano solo se Blender c'è; altrimenti stampano `skipped` e
  passano.
