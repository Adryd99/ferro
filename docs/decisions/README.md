# Decisioni di architettura (ADR)

Una decisione per file, numerata (`NNNN-titolo.md`). Il design originale è in
[../design.md](../design.md) e non si modifica: ciò che lo cambia o lo precisa è scritto qui
**prima** di implementarlo (design §12, istruzione 6). In caso di conflitto tra semplicità e
generalità si sceglie la semplicità e si annota l'alternativa (istruzione 7).

Stati: **Proposta** (da decidere), **Accettata**, **Sostituita da ADR-NNNN**.

## Modello

```markdown
# ADR-NNNN: Titolo

- Stato: Accettata
- Data: AAAA-MM-GG
- Milestone: Mx

## Contesto
Perché serve decidere; cosa dice il design.

## Decisione
Cosa si fa, in modo verificabile.

## Alternative considerate
Cosa si è scartato e perché.

## Conseguenze
Cosa cambia per il codice, i test, la CI e il lavoro dell'agente.
```

## Indice

| ADR | Titolo | Stato |
|-----|--------|-------|
| [0001](0001-feature-additive.md) | Feature additive al posto di `headless` | Accettata |
| [0002](0002-contratto-cli.md) | Contratto della CLI: `--json`, errori, codici di uscita | Accettata |
| [0003](0003-toolchain-e-linker.md) | Toolchain bloccata e linker | Accettata |
| [0004](0004-lingua.md) | Lingua di codice e documentazione | Accettata |
| [0005](0005-strati-delle-crate.md) | Strati delle crate e test di architettura | Accettata |
| [0006](0006-sviluppo-parallelo.md) | Sviluppo in parallelo, ordine delle milestone, autonomia | Accettata |
| [0007](0007-stato-simulato.md) | Cosa entra nello stato simulato: hitbox, animazione, particelle | Accettata |
| [0008](0008-golden-lavapipe.md) | Golden image canoniche su lavapipe con Mesa bloccata | Accettata |
| [0009](0009-sparo-subtick.md) | Sparo sub-tick | Accettata |
| [0010](0010-ecs-storage-query-eventi-comandi.md) | ECS: entità, storage, query, nomi, eventi e command buffer | Accettata |
| [0011](0011-reflection-snapshot-hash.md) | Registro di reflection, snapshot e hash dello stato | Accettata |
| [0012](0012-rng-deterministico.md) | RNG deterministico e sotto-stream per sistema | Accettata |
| [0013](0013-game-loop-fasi-passo-fisso.md) | Game loop: app, fasi, ordine del tick, passo fisso e runner headless | Accettata |
| [0014](0014-output-esecuzione-ferro-sim.md) | Output di un'esecuzione e comando `ferro sim` | Accettata |
| [0020](0020-api-del-renderer.md) | API del renderer: scena come dati, risorse per handle | Accettata |
| [0021](0021-convenzioni-gpu.md) | Convenzioni GPU del renderer | Accettata |
| [0022](0022-shader-wgsl.md) | Shader WGSL: include, embedding, validazione | Accettata |
| [0023](0023-scelta-adapter.md) | Scelta dell'adapter GPU e capacità richieste | Accettata |
| [0024](0024-pipeline-hdr.md) | Pipeline HDR del frame: passate, MSAA, cielo, tonemapping | Accettata |
| [0025](0025-shading-stilizzato.md) | Shading stilizzato: GGX e parametri di stile | Accettata |
| [0026](0026-superfici-finestra.md) | Presentazione su una superficie creata dal chiamante | Accettata |
| [0027](0027-overlay-del-frame.md) | Overlay del chiamante sul frame finito (passata HUD) | Accettata |
| [0028](0028-passate-del-frame.md) | Elenco delle passate del frame, depth prepass e MSAA | Accettata |
| [0029](0029-ombre-del-sole.md) | Ombre del sole — cascaded shadow maps stabili, PCF, bias e stile | Accettata |
| [0030](0030-caricamento-asset.md) | Caricamento degli asset a runtime: radice dei contenuti, AssetDb, glTF, texture, KTX2 | Accettata |
| [0031](0031-manifest-asset.md) | Manifest `.meta.ron`, hash dei contenuti e licenze | Accettata |
| [0032](0032-pipeline-di-import.md) | Pipeline di import dei modelli: profili, passi, Blender, output | Accettata |
| [0033](0033-texture-della-pipeline.md) | Texture della pipeline: dimensioni, BC7/BC5, ORM, delighting, stilizzazione | Accettata |
| [0034](0034-collisioni-dell-import.md) | Forme di collisione generate dall'import | Accettata |
| [0040](0040-fisica-api.md) | API di `ferro_physics`: corpi per id, query deterministiche, hitbox fuori da rapier | Accettata |
| [0041](0041-modello-di-movimento.md) | Modello di movimento del giocatore e valori di default | Accettata |
| [0042](0042-fisica-ecs.md) | Fisica nell'ECS: componenti, risorsa `PhysicsWorld`, sistemi e ripristino | Accettata |
| [0050](0050-input-binding-e-frame.md) | Input: binding, eventi grezzi, frame di input e visuale | Accettata |
| [0051](0051-registrazioni-input.md) | Registrazioni di input (`*.input.ron`), replay e input scriptato | Accettata |
| [0052](0052-input-nell-ecs.md) | Input nell'ECS: frame del tick, sorgente, registratore, visuale e helper di gioco | Accettata |
| [0060](0060-eventi-sonori-ron.md) | Eventi sonori in RON: formato, unità di volume e validazione | Accettata |
| [0061](0061-audio-deterministico.md) | Audio deterministico: variazioni con xxh3 e log degli eventi per tick | Accettata |
| [0062](0062-spazializzazione-e-backend-audio.md) | Spazializzazione calcolata da Ferro, backend kira e nullo | Accettata |
| [0063](0063-audio-nell-ecs.md) | Audio nell'ECS: risorsa, richieste, ascoltatore, emettitori e righe del log | Accettata |
| [0070](0070-confronto-golden.md) | Confronto delle golden, ambiente canonico e file di output | Accettata |
| [0071](0071-espressioni-di-asserzione.md) | Espressioni di asserzione degli scenari | Accettata |
| [0072](0072-formato-scenari.md) | Formato degli scenari, semantica dei tick e report | Accettata |
| [0080](0080-hud-e-menu.md) | HUD e menu (`ferro_ui`): formato RON, layout, binding, mirino, rendering | Accettata |
| [0090](0090-nomi-gerarchici-entita.md) | Nomi gerarchici delle entità | Accettata |
| [0091](0091-override-tipizzati-dei-prefab.md) | Override tipizzati dei prefab e lettura dei componenti da RON | Accettata |
| [0092](0092-ripristino-e-differenze-snapshot.md) | Ripristino di un mondo da snapshot e differenze tra snapshot | Accettata |
| [0093](0093-cartella-contenuti-e-posizioni-ron.md) | Cartella dei contenuti, percorsi dei campi e posizioni nei file RON | Accettata |
| [0094](0094-formato-e-caricamento-di-scene-e-prefab.md) | Formato e caricamento di scene e prefab | Accettata |
| [0095](0095-figli-e-propagazione-delle-trasformazioni.md) | Figli, aggancio e propagazione delle trasformazioni | Accettata |
| [0096](0096-contenuti-dell-engine-mesh-materiali-ambiente.md) | Contenuti dell'engine — MeshRenderer, primitive, materiali, ambiente e stile | Accettata |
| [0097](0097-giochi-e-app-da-file-di-scena.md) | Giochi e app costruite da file di scena | Accettata |
| [0098](0098-ricarica-a-caldo-dei-contenuti.md) | Ricarica a caldo dei contenuti | Accettata |
| [0099](0099-comandi-della-cli-per-i-contenuti.md) | Comandi della CLI per scene e contenuti (M2) | Accettata |
| [0100](0100-luci-locali-cluster.md) | Luci locali Forward+ a cluster | Accettata |
| [0101](0101-modelli-materiale-evidenziazione-culling.md) | Modelli Foliage, Transparent ed Emissive, evidenziazione dei nemici, frustum culling e debug view | Accettata |
| [0102](0102-illuminazione-indiretta.md) | Illuminazione indiretta — ambiente HDRI, cielo procedurale e light probe | Accettata |
| [0103](0103-ssao-gtao.md) | SSAO — GTAO semplificato a mezza risoluzione con blur bilaterale | Accettata |
| [0104](0104-post-processing.md) | Post-processing — bloom dual filter, LUT 3D, vignetta e sharpening | Accettata |
| [0105](0105-file-di-stile.md) | File di stile — formato `Style(...)` e conversione in `RenderSettings` | Accettata |
| [0106](0106-scena-di-riferimento-e-golden.md) | Scena di riferimento dello stile, golden del renderer e validazione del look | Accettata |
| [0110](0110-camera-luci-ed-estrazione.md) | Camera e luci nei contenuti, estrazione del mondo per il renderer | Accettata |
| [0111](0111-comandi-di-render-offscreen.md) | Comandi di render offscreen — `ferro render`, `ferro shot`, `ferro sheet` | Accettata |
| [0112](0112-runner-con-finestra.md) | Runner con finestra — sessione di gioco, `ferro run` e `ferro record` | Accettata |
| [0113](0113-m4-nell-estrazione-e-camera-del-giocatore.md) | Il renderer di M4 nell'estrazione — ambiente dei contenuti, luci, stile, evidenziazione e camera del giocatore | Accettata |
| [0120](0120-sparo-hitscan-sub-tick.md) | Sparo hitscan sub-tick — storia delle pose, valutazione del colpo, evento `Shot` | Accettata |
| [0121](0121-controller-fps-da-file-di-scena.md) | Controller FPS da file di scena — gameplay in ogni app di gioco, occhio con il pitch, giocatore e percorso del trainer | Accettata |
| [0122](0122-ferro-replay.md) | `ferro replay` — replay headless di una registrazione e confronto degli hash tick per tick | Accettata |
| [0130](0130-file-di-collisione-nella-fisica.md) | File di collisione nella fisica — formato in `ferro_core`, componente `CollisionFile` | Accettata |
| [0131](0131-comandi-della-cli-per-gli-asset.md) | Comandi della CLI per gli asset — `ferro import`, `ferro assets licenses`, validazione | Accettata |
| [0132](0132-strumenti-dei-contenuti-condivisi.md) | Strumenti dei contenuti di `ferro_core` in asset, audio, UI e input | Accettata |
| [0133](0133-anteprima-dell-import.md) | Anteprima dell'import — contact sheet di `ferro_render` nella CLI | Accettata |
| [0140](0140-sottosistemi-nelle-app-dei-giochi.md) | Fisica, input e audio nelle app dei giochi — ordine dei sistemi, ponte input-fisica, `ferro sim --input` | Accettata |
| [0150](0150-particelle-formato-e-simulazione.md) | Effetti di particelle — formato `ParticleEffect`, pool ad anello e simulazione senza stato | Accettata |
| [0151](0151-particelle-nel-frame.md) | Particelle nel frame — passata `particles`, disegno nel `transparent`, soft particles, luce e metriche | Accettata |
| [0152](0152-effetti-di-riferimento-e-golden.md) | Effetti di riferimento, scena degli effetti e golden delle particelle e dei decals | Accettata |
| [0153](0153-decals-proiettati-nei-cluster.md) | Decals proiettati nei cluster — formato, anello dei fori, atlas e applicazione nella opaque | Accettata |
| [0154](0154-emettitori-e-decals-nelle-scene.md) | Emettitori e decals nelle scene — componenti, tempo della scena, estrazione, atlas e validazione delle particelle | Accettata |
| [0155](0155-effetti-e-suono-dello-sparo.md) | Effetti e suono dello sparo — `ShotEffects`, stato di presentazione degli spari, fori e richiesta del suono | Accettata |
| [0156](0156-effetti-del-trainer-e-dod-di-m8.md) | Effetti dello sparo nel trainer e verifica della DoD di M8 | Accettata |
| [0160](0160-runner-degli-scenari.md) | Runner degli scenari e comando `ferro scenario` | Accettata |
| [0161](0161-comando-ferro-new.md) | `ferro new <gioco>` — crate del gioco e registrazione nella CLI | Accettata |
| [0162](0162-input-degli-scenari.md) | Input degli scenari — registrazioni, script, `look_at` e sessione registrata | Accettata |
| [0170](0170-arma-danni-e-uccisioni-del-trainer.md) | Arma, danni e uccisioni del trainer — dati di gioco come prefab, grilletto, ordine dei sistemi | Accettata |
| [0171](0171-bot-angoli-e-peek.md) | Bot del trainer — angoli, programmi di peek, vista, reazione e precisione | Accettata |
| [0172](0172-sessioni-round-difficolta-e-mappa.md) | Sessioni, round e difficoltà del trainer; la mappa blockout | Accettata |
| [0173](0173-statistiche-del-trainer.md) | Statistiche del trainer — visibilità, reazione, precisione, storico e valori dell'HUD | Accettata |
| [0174](0174-impostazioni-del-giocatore.md) | Impostazioni del giocatore — sensibilità importata, FOV, mirino, fuori dallo stato simulato | Accettata |
| [0175](0175-drill-e-scenari-del-trainer.md) | Drill e scenari del trainer — un angolo per scena, tick noti per costruzione | Accettata |
| [0176](0176-agganci-dei-giochi-per-il-gioco-in-finestra.md) | Agganci dei giochi per il gioco in finestra — impostazioni dal vivo, valori dell'HUD, file di fine sessione, avvio e risultati | Accettata |
| [0177](0177-file-delle-impostazioni-del-giocatore.md) | File delle impostazioni del giocatore, fuori dalla cartella dei contenuti | Accettata |
| [0178](0178-hud-menu-e-risultati-del-trainer.md) | HUD, menu e risultati del trainer — chiavi da mostrare, feedback dei colpi, preset dal menu di avvio | Accettata |
| [0179](0179-suoni-del-trainer.md) | Suoni del trainer — generati dal codice, chiesti nella simulazione | Accettata |
| [0180](0180-bot-e-giocatore-morti.md) | Bot e giocatore morti — il bot cade e perde hitbox ed evidenziazione, il giocatore resta fermo fino al round dopo | Accettata |
| [0190](0190-bake-dei-light-probe.md) | Bake dei light probe — path tracer CPU deterministico | Accettata |
| [0191](0191-file-dei-probe-cotti.md) | File dei light probe cotti (`.probes`) | Accettata |
| [0192](0192-ferro-bake-e-probe-nelle-scene.md) | `ferro bake <scena>`, volume dei probe e probe cotti nel renderer e in `ferro validate` | Accettata |
| [0193](0193-precaricamento-degli-effetti-e-pipeline-pronte.md) | Precaricamento degli effetti e pipeline pronte prima del primo sparo | Accettata |
| [0194](0194-divergenza-tipizzata-arresto-degli-scenari-e-file-del-gioco-headless.md) | Divergenza tipizzata, arresto degli scenari con motivo e file del gioco nelle esecuzioni headless | Accettata |
| [0200](0200-screenshot-degli-scenari.md) | Screenshot degli scenari e loro golden | Accettata |
| [0201](0201-comando-ferro-golden.md) | `ferro golden` — manifest, scoperta dei riferimenti, esecuzione e uscita | Accettata |
| [0202](0202-scena-di-riferimento-come-file.md) | La scena di riferimento dello stile come file di contenuti | Accettata |
| [0203](0203-comando-ferro-bench.md) | `ferro bench` — misura, `bench.json` e baseline per adapter | Accettata |
| [0204](0204-validazione-dei-file-di-stile.md) | File di stile in `ferro validate` e `ferro schema` | Accettata |
| [0210](0210-modalita-live.md) | Modalità live — socket JSON-RPC locale nella partita con finestra | Accettata |
| [0211](0211-arresto-con-motivo-e-file-di-collisione.md) | Arresto con motivo di `HeadlessRun` e file di collisione nelle app dei giochi | Accettata |
| [0235](0235-repository-pubblico-e-ci.md) | Repository pubblico su GitHub, pubblicazione di `main` con l'email nascosta e CI | Accettata |
