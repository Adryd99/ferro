# Ferro — Engine AI-native in Rust: Documento di design

Nov 28, 2026 · @Adrian

> Trascrizione fedele del documento di design originale (PDF del 28 nov 2026). Il design non si cambia modificando questo file: ogni decisione successiva è un ADR in [docs/decisions/](decisions/).

## 1. Scopo e principi

Ferro (nome provvisorio) è un motore 3D in Rust per giochi PC, pensato perché l'unico sviluppatore sia un agente AI (Claude Code). Non ha editor grafico: tutto si crea, si modifica e si verifica da file di testo e da riga di comando. Il gioco finito invece gira in una normale finestra per chi lo gioca.

### Principi (in ordine di priorità, guidano ogni decisione):

1. **Tutto è testo.** Scene, prefab, materiali, particelle, input e configurazioni sono file RON leggibili e modificabili. Nessun formato binario sorgente; i binari esistono solo come output della pipeline asset.
2. **Deterministico.** Stesso seed, stessi input, stessa build → stesso stato a ogni tick. Ogni bug si riproduce, ogni comportamento diventa un test.
3. **Headless prima di tutto.** Ogni funzione deve poter girare senza finestra. Il rendering funziona anche offscreen e senza GPU (Vulkan software via Mesa lavapipe), così l'agente produce screenshot nel cloud.
4. **Osservabile.** Stato del mondo, eventi, metriche e immagini sono sempre ispezionabili in JSON o PNG. Se l'agente non lo vede, non esiste.
5. **Interrogabile.** Una CLI unica (`ferro`) con output strutturato è l'interfaccia principale, non un'aggiunta.
6. **Errori azionabili.** Ogni errore indica file, riga, campo e cosa ci si aspettava.
7. **Moduli piccoli con interfacce stabili.** Un agente lavora meglio su crate piccole con confini chiari e test propri.

### Obiettivi v1

- Giochi FPS su PC Windows e Linux, a partire dal trainer angoli (sezione 12).
- Qualità visiva stilizzata e pulita, alla Valorant / Fortnite / CS2 (sezione 2).
- 240+ fps a 1440p su GPU di fascia alta per scene della complessità del trainer.
- Ciclo completo per l'agente: modifica file → esegui → ispeziona stato e screenshot → test.

### Non-obiettivi v1 (esclusi esplicitamente, da non implementare senza una decisione)

- Editor grafico o tool con GUI.
- Multiplayer online e netcode (l'architettura deterministica lo predispone, ma non si scrive ora).
- Console, mobile, web.
- Global illumination in tempo reale e fotorealismo.
- Linguaggio di scripting esterno: il gameplay si scrive in Rust.
- Determinismo cross-platform garantito (vale per stessa build e stessa piattaforma).

## 2. Direzione visiva

Lo stile è "da gioco": stilizzato e pulito, né cartone né realistico, nella famiglia di Valorant, Fortnite e CS2. Conta più la leggibilità che il dettaglio: in un FPS il giocatore deve distinguere in un istante un nemico dallo sfondo.

### Caratteristiche da ottenere

- Forme semplici e silhouette leggibili; pochi dettagli ad alta frequenza.
- Palette controllata, saturazione moderata, ambienti più calmi dei personaggi (contrasto figura/sfondo).
- Superfici con gradienti morbidi e texture pulite o leggermente dipinte, non fotografiche.
- Materiali PBR semplificati: roughness medio-alta, specular contenuto, metallo solo dove serve.
- Luce chiara e direzionale: un sole, ombre nette ma con bordo morbido, ambiente luminoso (niente zone nere).
- Post-processing sobrio: bloom leggero, tonemapping neutro, color grading per dare carattere alla mappa.
- Nitidezza prima di tutto: antialiasing MSAA, niente TAA di default (sfoca il movimento, male per la mira).

### Implicazioni tecniche

- Lo shader standard è PBR metallic/roughness con parametri di stile esposti: rim light, wrap lighting, clamp dello specular, saturazione per materiale.
- La luce ambientale viene da IBL (HDRI) più light probe precalcolati, non da GI in tempo reale.
- Una scena di riferimento (`scenes/style_reference.ron`) fissa il look: ogni modifica al renderer si confronta con le sue immagini golden.
- Un file `style/default.ron` raccoglie i parametri globali (esposizione, LUT, intensità bloom, colore ombre), così il look si cambia senza toccare codice.

### Implicazioni per gli asset Tripo

- Albedo senza luce dipinta (delighting nella pipeline, sezione 7).
- Texture 1024–2048, palette ridotta verso quella della mappa.
- Topologia pulita e budget di poligoni rispettati (tabella in sezione 7).

## 3. Architettura

L'engine è un workspace Cargo di crate piccole a strati: ogni crate dipende solo da quelle sotto di lei. Il nucleo (ECS, loop, scene, CLI) è scritto da noi; per le parti mature si usano librerie consolidate.

![architettura a strati · 13 crate](img/architettura.png)

*architettura a strati · 13 crate*

Trascrizione testuale del diagramma (sei livelli impilati dall'alto in basso; nessuna freccia disegnata):

```text
Ogni livello usa solo quelli sotto; la CLI è l'editor dell'agente
Crate del workspace Ferro, dai giochi in alto alle fondamenta in basso

Giochi e CLI          games/angle_trainer   Sistemi e contenuti del gioco
                      ferro_cli             Il binario ferro: l'editor dell'agente   (riquadro evidenziato)
Orchestrazione        ferro_app             Game loop, fasi, finestra o headless
                      ferro_testkit         Scenari, golden, test di determinismo
Sottosistemi          ferro_render          wgpu, PBR stilizzato
su librerie mature    ferro_physics         rapier3d, hitbox, raycast
                      ferro_assets          glTF, KTX2, manifest
                      ferro_input           azioni, mouse raw, replay
                      ferro_audio           kira, backend nullo
                      ferro_ui              HUD e menu da RON
Contenuti             ferro_scene           Scene, prefab e materiali in RON, validazione, JSON Schema, hot reload
ECS                   ferro_ecs             Sparse set, query, eventi, command buffer, registro di reflection
Fondamenta            ferro_core            glam, RNG deterministico, tempo, id, errori comuni

Nucleo, scene, loop e CLI sono scritti da noi; render, fisica, audio e input poggiano su librerie mature.
```

La CLI sta in cima perché è da lì che l'agente crea, esegue e controlla tutto; il gioco e l'engine non si conoscono se non tramite componenti ed eventi.

| Crate | Responsabilità | Librerie esterne |
|---|---|---|
| `ferro_core` | Matematica, tempo, id, RNG deterministico, errori comuni | glam, rand_pcg, thiserror |
| `ferro_ecs` | Entità, componenti, risorse, eventi, query, command buffer, registro di reflection | serde |
| `ferro_scene` | Formato RON di scene e prefab, caricamento, validazione, hot reload, JSON Schema | ron, serde, schemars, notify |
| `ferro_assets` | Database asset, caricamento glTF e texture, manifest con hash e licenze | gltf, image, ktx2 |
| `ferro_physics` | Wrapper di rapier: corpi, collider, character controller, raycast, layer | rapier3d (enhanced-determinism) |
| `ferro_render` | Renderer wgpu: PBR stilizzato, ombre, IBL, post, particelle, decals, offscreen, debug view | wgpu, naga, bytemuck |
| `ferro_audio` | Audio 3D, bus, backend nullo per headless, log degli eventi sonori | kira |
| `ferro_input` | Mappatura azioni, mouse raw, registrazione e replay degli input | winit, gilrs (opzionale) |
| `ferro_ui` | HUD e menu minimi: testo, rettangoli, immagini, layout da RON | glyphon |
| `ferro_app` | Game loop, scheduling dei sistemi, finestra o headless | winit |
| `ferro_testkit` | Scenari, asserzioni, golden image, check di determinismo | image, serde_json |
| `ferro_cli` | Binario `ferro`: tutti i comandi della sezione 9 | clap, tracing-subscriber |
| `games/*` | Giochi costruiti sull'engine (primo: `angle_trainer`) | — |

### Regole

- Le versioni delle crate esterne vanno verificate al momento (wgpu in particolare cambia API spesso): usare l'ultima stabile e leggere la sua documentazione, non andare a memoria.
- Nessuna crate di basso livello conosce quelle sopra (es. `ferro_physics` non sa che esiste il renderer). I collegamenti passano da componenti ed eventi.
- Un gioco è una crate che registra componenti e sistemi propri e punta a una cartella di contenuti; l'engine non contiene logica di gioco.

## 4. Runtime: loop, determinismo, ECS

La simulazione avanza a tick fissi e non legge mai l'orologio reale; il rendering interpola tra due tick. Questo separa il "cosa succede" (deterministico, testabile) dal "come si vede" (dipende dalla macchina).

### Game loop

- Tick rate configurabile per gioco, default 128 Hz (come i server di Valorant; utile per un trainer di mira).
- Accumulatore a passo fisso; massimo N tick di recupero per frame per evitare la spirale di rallentamento.
- Il render riceve un fattore `alpha` per interpolare le trasformazioni tra tick precedente e corrente.
- In headless non c'è frame: si eseguono esattamente `--ticks N` tick, alla massima velocità.

### Fasi di un tick (ordine fisso)

1. `Input` — si legge l'input del tick (reale, registrato o da bot) come lista di azioni.
2. `PreUpdate` — spawn programmati, timer.
3. `Gameplay` — sistemi del gioco, in ordine dichiarato.
4. `Physics` — step di rapier, poi copia delle trasformazioni nell'ECS.
5. `PostUpdate` — eventi di collisione, danni, morti.
6. `Commands` — applicazione dei command buffer (spawn/despawn) in ordine deterministico.
7. `Extract` — copia dei dati visivi per il renderer (solo in modalità con render).

L'ordine dei sistemi è esplicito (lista in codice o in `schedule.ron`), mai dedotto. In v1 tutto è single-thread nella simulazione; il parallelismo si valuta dopo, solo se non rompe il determinismo.

### Regole di determinismo

- RNG unico per mondo (`rand_pcg`), seminato dalla scena o da `--seed`; sotto-stream per sistema derivati dal seed.
- Vietato iterare `HashMap`/`HashSet` nella simulazione: usare `BTreeMap`, `IndexMap` o vettori ordinati per id.
- Vietato leggere l'ora, variabili d'ambiente o thread timing dentro i sistemi.
- Matematica in `f32` con la stessa build: niente intrinseche che cambiano risultato tra CPU (niente `fast-math`).
- Rapier con la feature `enhanced-determinism`.
- Ogni tick si può calcolare un hash dello stato (componenti serializzati in ordine di entità). Il test di determinismo esegue lo stesso scenario due volte e confronta gli hash tick per tick.

### ECS

- **Entità**: `(index: u32, generation: u32)`. Le entità di scena hanno anche un nome stabile (`Name("bot_1")`) per riferirle da file e CLI.
- **Componenti**: struct semplici con `#[derive(Component, Serialize, Deserialize, JsonSchema)]`. Niente logica nei componenti.
- **Storage**: sparse set per tipo (vettore denso + indice sparso), iterazione ordinata per entità. Semplice, prevedibile, sufficiente per migliaia di entità.
- **Query**: `world.query::<(&Transform, &mut Health)>()` con filtri `With`/`Without`.
- **Risorse**: singleton tipizzati (tempo, RNG, configurazione).
- **Eventi**: code tipizzate svuotate a ogni tick, registrate nel log eventi.
- **Command buffer**: spawn/despawn/aggiunta componenti differiti alla fase `Commands`.
- **Registro di reflection**: ogni componente si registra con nome, serializzatore e schema. Permette di caricare scene per nome di componente, di fare dump dello stato in JSON e di modificare un campo dalla CLI. È il pezzo che rende l'ECS leggibile dall'agente.

## 5. Formati dati

Tutto il contenuto è in RON (Rusty Object Notation): leggibile, con commenti, mappato 1:1 sulle struct Rust. Ogni formato ha uno JSON Schema generato dal codice (`ferro schema`), e `ferro validate` controlla tutti i file del progetto prima di eseguirli.

### Scena

```ron
// scenes/range_a.ron
Scene(
    seed: 42,
    style: "style/default.ron",
    environment: Environment(
        sky_hdri: "hdri/clear_noon.ktx2",
        sun: Sun(direction: (-0.4, -1.0, -0.3), color: (1.0, 0.96, 0.9), intensity: 6.0),
        probes: "baked/range_a.probes",
    ),
    entities: [
        (name: "floor", prefab: "prefabs/floor_tile.ron",
         transform: (pos: (0, 0, 0), scale: (20, 1, 20))),
        (name: "bot_1", prefab: "prefabs/bot.ron",
         transform: (pos: (8, 0, 4), yaw_deg: 180),
         overrides: { "BotBrain": (reaction_ms: 220, peek: Wide) }),
        (name: "player_spawn", components: { "SpawnPoint": () },
         transform: (pos: (0, 0, -6))),
    ],
)
```

### Prefab

```ron
// prefabs/bot.ron
Prefab(
    components: {
        "MeshRenderer": (mesh: "models/bot.glb#mesh0", material: "materials/bot_red.ron"),
        "Hitboxes": (head: (radius: 0.14, offset: (0, 1.62, 0)), body: (half: (0.22, 0.4, 0.15), offset: (0, 1.15, 0))),
        "Health": (max: 150),
        "BotBrain": (reaction_ms: 250, peek: Jiggle),
    },
    children: [ (name: "weapon", prefab: "prefabs/rifle.ron") ],
)
```

### Materiale

```ron
// materials/concrete_wall.ron
Material(
    model: StandardPbr,
    albedo: "textures/concrete_a_albedo.ktx2", albedo_tint: (0.92, 0.9, 0.86),
    normal: "textures/concrete_a_normal.ktx2", normal_strength: 0.6,
    orm: "textures/concrete_a_orm.ktx2",   // occlusion, roughness, metallic
    roughness_scale: 1.0, metallic_scale: 0.0,
    style: StyleParams(rim: 0.15, wrap: 0.2, specular_clamp: 0.6, saturation: 0.9),
    uv_scale: (2.0, 2.0),
)
```

Modelli di shader disponibili in v1: `StandardPbr`, `Unlit`, `Foliage` (alpha test, doppia faccia), `Transparent`, `Emissive`.

### Altri formati

- `particles/*.ron` — emettitori (sezione 6).
- `input/bindings.ron` — mappatura tasti → azioni.
- `scenarios/*.ron` — test di gameplay (sezione 9).
- `style/*.ron` — parametri globali del look.
- `*.meta.ron` accanto a ogni asset importato: sorgente, hash, impostazioni di import, licenza.

### Regole

- Ogni riferimento è un percorso relativo alla cartella `content/` del gioco; i riferimenti rotti sono errori di validazione, non crash.
- Gli `overrides` di un prefab sovrascrivono solo i campi indicati.
- In modalità finestra i file RON si ricaricano a caldo (scene, materiali, stile, particelle) così il giocatore vede subito le modifiche dell'agente.

## 6. Rendering

Il renderer è un Forward+ (clustered forward) su wgpu con shader WGSL. Forward+ permette MSAA, gestisce molte luci e semplifica materiali trasparenti e stilizzati. Backend: Vulkan e DX12 su PC; in headless Vulkan software (Mesa lavapipe), lento ma identico nelle funzioni.

### Passate di un frame (ordine)

1. **Shadow** — Cascaded Shadow Maps del sole, 3–4 cascade, PCF morbido; ombre di luci locali solo per spot selezionati.
2. **Depth prepass** — profondità e normali (servono a SSAO e decals).
3. **Light culling** — compute shader che assegna luci e decals ai cluster (griglia 16×9×24).
4. **SSAO** — GTAO semplificato a mezza risoluzione, con blur bilaterale.
5. **Opaque** — PBR stilizzato, MSAA 4x, IBL + light probe + luci dei cluster + decals proiettati.
6. **Sky** — HDRI o cielo procedurale.
7. **Transparent e particelle** — ordinati per distanza, soft particles con la profondità.
8. **Post** — bloom (dual filter), esposizione, tonemapping (AgX o ACES fitted, configurabile), color grading con LUT 3D, vignette leggera, sharpening opzionale.
9. **UI/HUD** — sopra tutto, senza post.

Ogni passata è un modulo con input e output dichiarati; l'ordine è una lista esplicita (render graph minimale, niente scheduler automatico in v1).

### Shading stilizzato

- Base: Cook-Torrance GGX metallic/roughness, energia conservata.
- Parametri di stile per materiale e globali: `wrap` (luce che "avvolge" la superficie, ombre meno dure), `rim` (bordo luminoso per la silhouette), `specular_clamp`, `saturation`, colore e intensità delle ombre.
- Modalità "highlight nemici": contorno o tinta opzionale per personaggi, attivabile dal gioco.
- Nessun outline cartoon di default.

### Illuminazione indiretta

- **IBL**: irradiance (SH) e mappa speculare prefiltrata calcolate dall'HDRI al caricamento o in bake.
- **Light probe**: griglia di probe SH L2 per scena, calcolata offline da `ferro bake` con un path tracer CPU deterministico. Danno luce rimbalzata colorata a costo quasi zero.
- **Lightmap**: fuori dalla v1, valutare dopo il trainer.

### Particelle

- Simulazione su GPU (compute), pool fissi per emettitore.
- Definizione in RON: rate o burst, durata, velocità iniziale e cono, gravità, drag, curve di dimensione e opacità, gradiente di colore, rotazione, atlas animato, billboard o mesh.
- Collisione opzionale con il depth buffer (scintille che rimbalzano).
- Seed per emettitore: anche le particelle sono riproducibili per i test golden.
- Set iniziale: muzzle flash, scintille di impatto, polvere, fumo, sangue stilizzato, tracer.

### Decals

- Decals a box proiettati, assegnati ai cluster come le luci.
- Pool ad anello per i fori di proiettile (es. 256), poi sovrascrittura dei più vecchi.
- Decals statici di scena per sporco, crepe, segnaletica.

### Offscreen, cattura e debug view

- Qualsiasi camera può rendere su texture e salvare PNG (anche più camere per frame).
- Debug view selezionabili da CLI: albedo, normali, roughness, metallic, AO, sola luce, cascade delle ombre, cluster di luci, overdraw, wireframe, LOD, probe.
- Contact sheet: più screenshot in un'unica immagine con etichette, per far vedere all'agente più cose in una lettura.
- Ogni cattura salva accanto un JSON con camera, tick, impostazioni e metriche del frame.

### Prestazioni e metriche

- Timer GPU per passata (timestamp query) e CPU per sistema, esportati in JSON.
- Contatori: draw call, triangoli, luci visibili, particelle vive, memoria texture.
- Obiettivi: 240+ fps a 1440p sulla GPU dell'utente per scene come il trainer; 144 fps a 1080p su GPU di fascia media.
- Instancing automatico per mesh e materiale uguali; frustum culling per entità; LOD per distanza.

## 7. Pipeline asset

Gli asset entrano grezzi in `content/raw/` e ne escono pronti per l'engine in `content/processed/`, sempre tramite `ferro import`. Nessun asset grezzo viene caricato direttamente dal gioco. La pipeline è ripetibile: stesso file sorgente e stesse impostazioni → stesso output (hash nel `.meta.ron`).

### Da Tripo all'engine (`ferro import model.glb --profile prop`)

1. **Normalizzazione** — unità in metri, asse Y in alto, pivot alla base, scala dal profilo o da `--height`.
2. **Pulizia mesh** — Blender headless (`blender -b -P tools/blender/clean.py`): rimozione doppioni e pezzi fluttuanti, decimazione al budget del profilo.
3. **Bake** — normal map dalla mesh originale ad alta densità sulla mesh ridotta; AO bakeata.
4. **Delighting** — rimozione approssimata della luce dipinta nell'albedo (divisione per AO e luminanza a bassa frequenza, poi correzione verso la palette). È un'euristica: il risultato va controllato a vista con la debug view albedo.
5. **LOD** — 2–3 livelli (50%, 25%, 10%).
6. **Collisione** — convex decomposition (VHACD di parry) o primitive semplici dal profilo; per gli statici grandi, trimesh.
7. **Texture** — ridimensionate al budget, mipmap, compressione BC7 (colore) e BC5 (normali) in KTX2; canali ORM impacchettati.
8. **Anteprima** — contact sheet automatico (fronte, lato, retro, 3/4, wireframe, albedo) in `content/processed/previews/`, così l'agente controlla il risultato.

Personaggi e armi animati seguono lo stesso flusso più rig e animazioni (Tripo rig/retarget o Mixamo), con scheletro importato da glTF. Il sistema di animazione v1 è minimo: clip, blend lineare tra due clip, eventi su frame.

### Budget per profilo

| Profilo | Triangoli LOD0 | Texture max | Collisione |
|---|---|---|---|
| `hero_weapon` (vista in prima persona) | 15.000–25.000 | 2048 | nessuna |
| `character` | 15.000–30.000 | 2048 | hitbox da prefab |
| `prop` | 500–5.000 | 1024 | convessa |
| `prop_large` | 5.000–15.000 | 2048 | convex decomposition |
| `architecture` | libero, a moduli | materiali tileable | trimesh |

Densità di texel obiettivo per l'ambiente: 512 px/m, coerente su tutta la mappa.

### Materiali per le superfici

- Per pavimenti, muri, roccia e metallo si usano materiali tileable PBR CC0 da ambientCG e Poly Haven, non modelli Tripo.
- Passaggio di stilizzazione all'import (`--stylize`): riduzione del dettaglio ad alta frequenza nell'albedo, compressione dei valori verso la palette, normal map attenuata.
- HDRI per IBL e cielo da Poly Haven.
- Ogni asset registra nel `.meta.ron` la licenza e la fonte; `ferro assets licenses` produce l'elenco per i crediti.

## 8. Fisica, input, audio, HUD

### Fisica (`ferro_physics`)

- Rapier 3D con `enhanced-determinism`, step solo nella fase `Physics` a tick fisso.
- Componenti: `RigidBody` (static, dynamic, kinematic), `Collider` (box, sphere, capsule, convex, trimesh), `CollisionLayers` (membership + filter).
- Character controller cinematico (quello di rapier) per il giocatore: step, pendenze, snap al suolo. Parametri di movimento (accelerazione, attrito, velocità di corsa e camminata, counter-strafe) in RON.
- Hitscan: raycast con layer dedicato alle hitbox, che sono separate dai collider di movimento (testa, busto, gambe con moltiplicatori di danno).
- API di query per il gameplay: raycast, shapecast, overlap, con risultati ordinati e deterministici.
- Debug: `--debug-view colliders` disegna collider e hitbox negli screenshot.

### Input (`ferro_input`)

- Il gioco vede solo **azioni** (`Fire`, `MoveForward`, `Look`), mai tasti. Mappatura in `input/bindings.ron`.
- Mouse raw (`DeviceEvent::MouseMotion` di winit): nessuna accelerazione, nessun smoothing.
- Sensibilità in unità convertibili: gradi per count e cm/360 a DPI noto. Preset di conversione per Valorant (0,07°/count × sens) e CS2 (0,022°/count × sens), così il trainer usa la stessa sensibilità dei giochi veri.
- Input applicato al tick, ma la visuale ruota anche tra un tick e l'altro per non aggiungere latenza percepita.
- **Registrazione e replay**: ogni sessione può salvare `recordings/*.input.ron` (azioni e delta mouse per tick). Lo stesso formato serve per gli input scriptati dei test e per i bot.

### Audio (`ferro_audio`)

- Kira come backend: bus (master, sfx, musica, voce), suoni 3D con attenuazione e panning.
- In headless c'è un backend nullo che non suona nulla ma registra ogni evento (`sound_played`, posizione, volume) nel log. Così l'agente verifica che "lo sparo è partito al tick 120" senza sentirlo.
- Eventi sonori dichiarati in RON (`sounds/*.ron`): variazioni casuali seminate di pitch e volume.

### HUD e menu (`ferro_ui`)

- Interfaccia minima in modalità retained, definita in RON: testo, rettangoli, immagini, barre, mirino.
- Layout con ancoraggi (angoli, centro) e scala per risoluzione.
- Binding a valori di gioco (`text: bind("stats.accuracy", format: "{:.0}%")`).
- Mirino configurabile come in Valorant/CS2: colore, spessore, gap, lunghezza, punto centrale, contorno.
- Menu v1: avvio, pausa, impostazioni (sensibilità, FOV, volume, risoluzione, frame cap). Niente framework di UI complesso.

## 9. Interfaccia per l'agente

Questa è la parte che rende Ferro diverso da Godot o Unreal: la CLI è l'editor. Ogni comando ha output leggibile per l'umano di default e `--json` per l'agente; i codici di uscita sono significativi (0 ok, 1 errore utente o validazione, 2 test fallito, 3 errore interno).

### Comandi `ferro`

| Comando | Cosa fa |
|---|---|
| `ferro new <gioco>` | Crea una crate gioco con cartelle `content/`, scena vuota, `CLAUDE.md` |
| `ferro validate` | Controlla tutti i RON, riferimenti, schemi e budget degli asset |
| `ferro schema [tipo]` | Stampa lo JSON Schema di scene, prefab, materiali o di un componente |
| `ferro run <scena>` | Avvia il gioco in finestra (sul PC dell'utente), con hot reload |
| `ferro sim <scena> --ticks N` | Simulazione headless senza render, alla massima velocità |
| `ferro render <scena> --shot T1,T2` | Simulazione headless con render offscreen; PNG ai tick indicati |
| `ferro shot <scena> --camera <nome> --view albedo` | Singolo screenshot, anche con debug view |
| `ferro sheet <scena> --cameras a,b,c` | Contact sheet di più camere o viste in un PNG |
| `ferro inspect <scena> --tick N [--entity bot_1]` | Dump dello stato (tutte le entità o una) in JSON |
| `ferro query <scena> --tick N "Health.current < 50"` | Filtra entità per valori dei componenti |
| `ferro diff a.json b.json` | Differenze tra due snapshot di stato |
| `ferro record` / `ferro replay <file>` | Registra o riproduce una sessione di input |
| `ferro scenario <file \| --all>` | Esegue i test di gameplay e riporta le asserzioni |
| `ferro golden [--update]` | Confronta gli screenshot con le immagini golden |
| `ferro bench <scena>` | Misura tempi CPU/GPU per sistema e passata |
| `ferro import <file> --profile <p>` | Pipeline asset (sezione 7) |
| `ferro bake <scena>` | Calcola light probe e altri dati precalcolati |
| `ferro assets licenses` | Elenco delle licenze degli asset |

Opzioni comuni: `--seed`, `--input <recording>`, `--out <cartella>`, `--set Componente.campo=valore` (modifica al volo per esperimenti, senza toccare i file).

### Osservabilità

- **Log strutturato** in JSONL (`tracing` + subscriber JSON): livello, tick, sistema, messaggio, campi.
- **Log eventi di gioco**: ogni evento ECS (danno, morte, sparo, suono, spawn) con tick ed entità, in `out/events.jsonl`.
- **Snapshot**: stato completo serializzato tramite il registro di reflection, con hash.
- **Metriche per frame**: tempi per passata e sistema, contatori, in `out/metrics.jsonl`.
- Ogni esecuzione scrive un `out/run.json` riassuntivo: comando, seed, durata, errori, file prodotti.

### Scenari (test di gameplay)

```ron
// scenarios/bot_dies_to_headshot.ron
Scenario(
    scene: "scenes/range_a.ron",
    seed: 7,
    input: Script([
        (tick: 0,  look_at: "bot_1/head"),
        (tick: 10, action: Fire),
    ]),
    run_ticks: 60,
    expect: [
        At(tick: 12, entity: "bot_1", check: "Health.current == 0"),
        Event(kind: "Kill", by: "player", within_ticks: (10, 14)),
        NoErrors,
    ],
    shots: [12],
)
```

Gli scenari girano in CI e localmente; un fallimento riporta l'asserzione, lo stato reale e il percorso dello screenshot.

### Test visivi

- Immagini golden renderizzate con lavapipe a risoluzione fissa (es. 960×540), seed e camere fissi.
- Confronto con tolleranza percettiva (differenza per pixel con soglia e percentuale massima di pixel diversi), output di un'immagine di differenza.
- `ferro golden --update` solo dopo aver guardato le nuove immagini: l'agente deve aprire il PNG e confermare che il cambiamento è voluto.

### Modalità live (dopo la v1)

Il gioco in finestra sul PC dell'utente apre un socket locale JSON-RPC: l'agente può leggere lo stato, cambiare un parametro e scattare uno screenshot mentre l'utente gioca. Utile per tarare feel e grafica insieme.

## 10. Repository, convenzioni, test e CI

### Struttura

```
ferro/
├─ CLAUDE.md                 # regole per l'agente (sintesi di questo documento)
├─ docs/design.md            # questo documento
├─ docs/decisions/           # ADR: una decisione per file, numerata
├─ Cargo.toml                # workspace
├─ crates/
│  ├─ ferro_core/  ferro_ecs/  ferro_scene/  ferro_assets/
│  ├─ ferro_physics/  ferro_render/  ferro_audio/  ferro_input/
│  ├─ ferro_ui/  ferro_app/  ferro_testkit/  ferro_cli/
├─ shaders/                  # WGSL, con include condivisi
├─ tools/blender/            # script Python per la pipeline asset
├─ games/
│  └─ angle_trainer/
│     ├─ src/                # componenti e sistemi del gioco
│     └─ content/
│        ├─ raw/  processed/  scenes/  prefabs/  materials/
│        ├─ particles/  sounds/  style/  input/  scenarios/
│        └─ golden/          # immagini di riferimento
└─ .github/workflows/
```

Gli asset pesanti (texture, glb, hdri) vanno in Git LFS.

### Convenzioni di codice

- Rust stable, edition 2024, `rustfmt` e `clippy -D warnings` obbligatori.
- Errori con `thiserror` nelle librerie, `anyhow` solo nel binario CLI. Niente `unwrap()` fuori dai test, salvo invarianti documentate con `expect("motivo")`.
- `unsafe` vietato, salvo nello storage dell'ECS se misurato e necessario, con commento `// SAFETY:`.
- Ogni crate ha test unitari propri; ogni funzione pubblica ha una doc comment di una riga.
- Feature `headless` che esclude winit e la finestra; la CI compila entrambe le varianti.
- Profilo dev con `opt-level = 1` per il codice e `opt-level = 3` per le dipendenze (il gioco in debug deve restare giocabile); linker veloce (mold su Linux).

### Test

| Livello | Cosa verifica | Quando |
|---|---|---|
| Unitari | Funzioni e sistemi singoli | Ogni commit |
| Determinismo | Stesso scenario due volte → stessi hash per ogni tick | Ogni commit |
| Scenari | Comportamenti di gameplay (sezione 9) | Ogni commit |
| Golden | Screenshot contro immagini di riferimento | Ogni commit che tocca render, shader o contenuti |
| Benchmark | Tempi per sistema e passata contro la baseline | Su richiesta e prima di ogni milestone |

### CI (GitHub Actions)

- Job Linux: build, clippy, test, scenari, golden con `mesa-vulkan-drivers` (lavapipe).
- Job Windows: build in modalità finestra e test non grafici, per garantire che il gioco giri sul PC dell'utente.
- Artefatti: screenshot, immagini di differenza e report JSON di ogni esecuzione, scaricabili dalla run.

## 11. Roadmap

Undici milestone in sequenza, ciascuna chiusa da una definition of done verificabile da CLI. Non si passa alla successiva finché la precedente non è verde in CI. Ogni milestone termina con un report (cosa fatto, screenshot, metriche, decisioni prese) in `docs/milestones/Mx.md`.

1. **M0 — Fondamenta.** Workspace, crate vuote, CLI con `--help`, logging JSON, CI Linux + Windows, `CLAUDE.md`.
   - DoD: `cargo test` e CI verdi; `ferro --version` funziona su entrambe le piattaforme.
2. **M1 — ECS e loop.** ECS sparse set, risorse, eventi, command buffer, scheduling a fasi, tick fisso, RNG.
   - DoD: `ferro sim` esegue N tick di una scena scritta in codice; test di determinismo verde su 10.000 tick.
3. **M2 — Scene e reflection.** Formato RON, prefab con override, registro di reflection, `validate`, `schema`, `inspect`, `query`, `diff`.
   - DoD: una scena da file si carica, il suo stato si scarica in JSON e si ricarica identico; errori di validazione con file e riga.
4. **M3 — Renderer base.** wgpu headless e finestra, mesh glTF, camera, materiale unlit e poi PBR base, screenshot, debug view albedo/normali.
   - DoD: `ferro shot` produce un PNG corretto con lavapipe in CI; `ferro run` apre la finestra su Windows.
5. **M4 — Luce e stile.** Sole + CSM, IBL da HDRI, SSAO, Forward+ con luci locali, MSAA, bloom, tonemapping, LUT, parametri di stile, scena di riferimento e golden.
   - DoD: la scena di riferimento ha il look della sezione 2 (validato dall'utente su screenshot); golden test attivi.
6. **M5 — Fisica.** Rapier integrato, collider da RON, character controller, raycast con layer, hitbox, debug view collider.
   - DoD: scenario "il giocatore cammina, salta, si ferma contro un muro" e test di determinismo con fisica verdi.
7. **M6 — Input e controller FPS.** Azioni, mouse raw, sensibilità convertibile, registrazione/replay, controller FPS completo.
   - DoD: un replay registrato sul PC dell'utente si riproduce identico in headless nel cloud.
8. **M7 — Pipeline asset.** `ferro import` con Blender headless, LOD, collisioni, KTX2, delighting, contact sheet, profili e budget.
   - DoD: un modello Tripo grezzo entra, esce entro budget, e appare corretto nella scena di riferimento.
9. **M8 — Effetti, audio, HUD.** Particelle GPU, decals, audio con backend nullo, HUD e mirino, menu minimi.
   - DoD: scenario di sparo con muzzle flash, decal, scintille e suono verificati da screenshot e log eventi.
10. **M9 — Trainer angoli (vertical slice).** Il primo gioco completo (sezione 12).
    - DoD: l'utente lo gioca sul suo PC, a 240+ fps, e i suoi feedback di feel sono chiusi.
11. **M10 — Rifinitura.** Bake dei light probe, ottimizzazioni dal benchmark, modalità live via socket.
    - DoD: miglioramento visivo dei probe confermato su screenshot; nessuna regressione di prestazioni.

## 12. Primo gioco, rischi, istruzioni per Claude Code

### Trainer angoli (`games/angle_trainer`)

Un trainer locale per allenarsi a pulire angoli in stile Valorant: piccolo, ma mette alla prova raycast, hitbox, bot, input raw, HUD e stile visivo. Le funzioni dell'engine si sviluppano solo quando il trainer ne ha bisogno.

- **Mappa**: blockout modulare di corridoi e angoli tipici (angolo stretto, angolo largo, doppio angolo, box), materiali tileable stilizzati.
- **Bot**: appaiono dietro un angolo con tipi di peek (wide, jiggle, shoulder, hold), tempo di reazione e precisione regolabili, testa all'altezza reale.
- **Difficoltà**: preset (facile, medio, difficile, pro) e valori liberi in RON.
- **Statistiche**: tempo di reazione, tempo per uccidere, precisione del primo colpo, errore di posizionamento del mirino rispetto alla testa al momento del peek, storico per sessione in JSON.
- **Impostazioni**: sensibilità importata da Valorant o CS2, FOV, mirino personalizzato.
- **Verifica automatica**: scenari con bot scriptati e input registrati per ogni comportamento.

### Rischi

| Rischio | Effetto | Mitigazione |
|---|---|---|
| Il motore diventa il progetto | Il trainer non arriva mai | Regola: nessuna funzione senza un bisogno del trainer; milestone piccole |
| API di wgpu e altre crate cambiano | Codice scritto a memoria non compila | Leggere la documentazione della versione installata; versioni bloccate in `Cargo.lock` |
| Lavapipe lento | Screenshot e golden lenti in CI | Risoluzione ridotta per i golden, scene di test piccole |
| Determinismo rotto da un dettaglio | Replay e test inaffidabili | Test di determinismo su ogni commit, regole della sezione 4 in `CLAUDE.md` |
| Qualità variabile degli asset Tripo | Look incoerente | Pipeline con budget, delighting, contact sheet e materiali CC0 per le superfici |
| Feel non verificabile nel cloud | Mouse e movimento "strani" | Feel tarato dall'utente sul PC; parametri tutti in RON; modalità live |
| Tempi di compilazione Rust | Iterazione lenta | Crate piccole, profilo dev ottimizzato, linker veloce |

### Decisioni aperte

- [ ] Nome definitivo dell'engine (Ferro è provvisorio).
- [ ] Repo GitHub privata o pubblica.
- [ ] Confermare l'approccio: nucleo scritto da noi e librerie mature per rendering e fisica (alternative: tutto da zero, oppure base Bevy).
- [ ] Tonemapper di default (AgX o ACES fitted), da scegliere sugli screenshot della scena di riferimento.

### Istruzioni per Claude Code

1. Leggi questo documento per intero prima di scrivere codice; crea `docs/design.md` con il suo contenuto e un `CLAUDE.md` che ne riassume principi, regole di determinismo e convenzioni.
2. Lavora una milestone alla volta, nell'ordine della sezione 11. A fine milestone fermati, scrivi il report e aspetta conferma.
3. Per ogni dipendenza esterna verifica la versione stabile corrente e la sua documentazione prima di usarla.
4. Ogni funzione nuova arriva con il suo test (unitario, scenario o golden). Niente lavoro dichiarato finito senza CI verde.
5. Per tutto ciò che è visivo, genera screenshot e aprili tu stesso per controllarli prima di dichiarare il lavoro finito; allega le immagini al report.
6. Una decisione di architettura non prevista da questo documento va scritta come ADR in `docs/decisions/` prima di implementarla.
7. In caso di conflitto tra semplicità e generalità, scegli la semplicità e annota l'alternativa nell'ADR.
