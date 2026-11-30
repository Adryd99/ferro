# ADR-0106: Scena di riferimento dello stile, golden del renderer e validazione del look

- Stato: Accettata
- Data: 2026-11-28
- Milestone: M4
- Precisata da: [ADR-0202](0202-scena-di-riferimento-come-file.md) (la scena come file dei contenuti del trainer, con le sue golden)

## Contesto

Il design (§2) vuole una scena di riferimento, `scenes/style_reference.ron`, che fissa il look:
ogni modifica al renderer si confronta con le sue immagini golden (design §9: lavapipe, 960×540,
camere fisse). La DoD di M4 (§11) chiede che la scena abbia il look del §2, validato dall'utente
sugli screenshot, e che i golden siano attivi; la scelta del tonemapper predefinito (§12, ADR-0024)
si fa sugli stessi screenshot. In questo ramo il formato delle scene (`ferro_scene`, traccia M2),
l'estrazione ECS → `RenderScene` e i comandi `ferro shot`/`ferro golden` non ci sono ancora, e
`ferro_render` non legge la cartella `content/` (ADR-0005, ADR-0020). Vanno fissati: dove vive la
scena finché il file non esiste, cosa contiene, le camere, nomi, posizione e tolleranza dei
golden, come si producono screenshot, contact sheet e tempi, e cosa diventa il test
`golden_demo_scene_960x540`, che finora scriveva soltanto i PNG.

## Decisione

- **Scena in codice**: `ferro_render::reference::build(&mut Renderer) -> ReferenceScene` carica
  mesh, texture, materiali e ambiente e restituisce `ReferenceScene { scene, cameras, names }`:
  la `RenderScene` (con la prima camera), le camere con nome e il nome stabile di ogni istanza
  (`names[i]` è `scene.instances[i]`). Usa solo API pubbliche (mesh di `procedural`, texture
  generate dal modulo con hash interi, `MaterialDesc`, luci, `Environment`), così l'onda di
  integrazione la trascrive in `scenes/style_reference.ron` con materiali e prefab senza
  indovinare nulla. `sun()`, `lights()`, `cameras()`, `sky_colors()`, `sky_image(width)` e
  `textures()` (le texture generate, da scrivere come file dei contenuti) sono funzioni pure,
  testate senza GPU. Nuove mesh procedurali pubbliche: `block` (scatola con UV in metri, per muri
  e blockout di qualsiasi misura con la stessa densità di texture), `capsule` e `cylinder`.
- **Contenuto** (design §2): un cortile di 24 × 24 m con pavimento a piastrelle pulite da 1 m
  (sabbia calda), muri alti 3,6 m dipinti in due toni (crema sopra, fascia blu-grigia in basso)
  che formano angoli interni (ombre e AO), un muro interno perpendicolare da 4 m che fa da angolo
  da pulire, una copertura bassa, casse e barili in dielettrici ruvidi (roughness 0,55–0,95), la
  lettera «A» di sito dipinta come decal `Transparent` sul muro nord in blu-grigio scuro (il
  colore del battiscopa: contrasto di luminanza di circa 4:1 sul crema, senza competere in
  saturazione con il nemico), metallo solo dove serve (un tubo e la cornice dell'insegna),
  un'insegna `Emissive` (freccia e «A») sulla faccia in ombra del muro interno, una lampada
  (point) calda sul muro ovest sopra le casse, nell'ombra del muro stesso (la sua faccia interna
  non vede mai il sole), una spot bianca nell'ombra del muro interno, e un «nemico» (capsula alta
  1,8 m) rosso saturo con rim che sbuca
  dal muro interno, contro muri calmi e desaturati (contrasto figura/sfondo). Nessuna
  evidenziazione di default (design §6); la contact sheet la mostra accesa.
- **Cielo**: `sky_image(1024)` è un'immagine equirettangolare HDR generata in codice: il gradiente
  di ADR-0024 con colori propri (zenit `(0.20, 0.36, 0.72)`, orizzonte `(0.60, 0.70, 0.86)`, terra
  `(0.36, 0.32, 0.27)`, più chiara e calda del `Sky` predefinito perché fa le veci della luce
  rimbalzata da un pavimento al sole), con un disco solare di 1,2° di raggio e un alone morbido
  nella direzione del sole di `sun()`. Si carica con `add_environment` (cubo sorgente 256) come
  sfondo e luce indiretta, intensità 1; `RenderScene::sky` ha gli stessi colori come ripiego. Il
  disco ha radianza moderata (40), quindi il doppio conteggio con il sole analitico (ADR-0102)
  resta sotto l'1% dell'irradianza.
- **Sole**: colore e intensità del design §5 (`(1, 0.96, 0.9)`, 6), elevazione circa 48° da
  sud-ovest, perché i muri proiettino ombre visibili sul pavimento e l'angolo resti in parte in
  ombra.
- **Camere** (altezza degli occhi 1,65 m, campo verticale 70°, circa 103° orizzontali a 16:9
  come Valorant): `overview` (il cortile intero), `corner` (angolo interno con le casse: AO,
  bordi d'ombra e la lampada), `enemy` (il nemico che sbuca dal muro interno a circa 8 m:
  leggibilità), `sign` (insegna, spot e bloom nell'ombra del muro interno).
- **Golden**: scena `style_reference`, una golden per camera con `RenderSettings::default()` (il
  look di `content/style/default.ron`) e, per la camera `overview`, le debug view `lighting`,
  `ao`, `shadow_cascades` e `light_clusters` (nome `overview-<vista>`), tutte al tick 0 e a
  960×540. La scena `demo` (`demo::build`) ha la sua golden `main_0`, che sostituisce il test che
  scriveva solo i file. Riferimenti in `crates/ferro_render/content/golden/<scena>/` (Git LFS),
  uscite in `target/golden-output/<scena>/`; tolleranza di default di ADR-0070 (ΔE 2,3, 0,01%).
  Il gate è quello di `ferro_testkit` sull'identità dell'adapter del renderer; senza adapter il
  gate vale `skip` con il motivo, quindi `FERRO_GOLDEN_REQUIRE=1` e `FERRO_GOLDEN_BLESS=1` fanno
  fallire il test invece di farlo passare. Si aggiornano solo in WSL con lavapipe (ADR-0008) dopo
  aver aperto le immagini.
- **Screenshot, contact sheet e tempi**: l'esempio `reference` rende ogni camera (PNG e JSON),
  la contact sheet per la validazione del look (AgX, ACES fitted, senza ombre, senza SSAO, senza
  bloom, senza IBL, evidenziazione accesa) e i tempi GPU per passata (mediana di N frame dopo un
  riscaldamento, il primo frame paga la compilazione degli shader) in una tabella e in JSON.
  Gli screenshot del report stanno in `docs/milestones/img/m4-*.png`.
- **Taratura del look**: i valori provvisori di ADR-0103, ADR-0104 e ADR-0105 (esposizione 0,
  AgX, bloom 0,2 con soglia 1 e ginocchio 0,5, vignetta 0,2, SSAO 0,5 m con esponente 1, ombre
  fisiche con bordo di 1 texel) sono stati provati su questa scena contro varianti di esposizione
  (−0,6…0 EV), SSAO più forte (0,8 m, 1,3) e bloom e vignetta diversi; le differenze erano minime
  o peggioravano la leggibilità, quindi restano invariati. Il carattere viene dalla scena
  (palette, materiali, cielo), non dal post, come chiede il design (§2: tonemapping neutro, il
  grading è della mappa).
- **Validazione del look**: resta dell'utente sugli screenshot (DoD di M4). Fino ad allora AgX
  resta il predefinito provvisorio (ADR-0024).

## Alternative considerate

- Scena come file RON già ora: il formato delle scene non è in questo ramo e il renderer non
  legge i contenuti; la versione file arriva con l'estrazione, dallo stesso codice.
- Golden di ogni debug view per ogni camera: molto più peso in LFS e tempo su lavapipe per poca
  protezione in più; le viste diagnostiche di una camera coprono ombre, AO, luci e cluster.
- Sole senza disco nell'HDRI (nessun doppio conteggio): il cielo del design ha un sole visibile
  e i riflessi dei metalli lo mostrano; con un disco moderato l'errore è trascurabile.
- Tolleranza larga per assorbire differenze tra GPU: ADR-0008 la esclude; le golden valgono solo
  nell'ambiente canonico, altrove risultano `skipped`.

## Conseguenze

- `cargo test -p ferro_render -- --ignored golden` in WSL (variabili di ADR-0008) confronta
  nove immagini; su Windows e sulle GPU reali risultano `skipped`.
- Un cambiamento del renderer che muove i pixel nell'ambiente canonico richiede un bless motivato
  (immagini aperte, differenza voluta) nello stesso commit.
- L'onda di integrazione scrive `scenes/style_reference.ron` dal codice di `reference::build`; le
  golden della versione file devono coincidere con queste a parità di impostazioni.

## Revisione di M4 (2026-11-28)

Dopo la revisione del ramo `w2/lighting`: la prima versione aveva la lampada sul muro nord, in
pieno sole e sopra la lettera (che si leggeva come «Ā»), e la lettera in bianco sporco, quasi
invisibile sul crema. La lampada è passata sul muro ovest sopra le casse, la lettera in
blu-grigio scuro; le golden e gli screenshot sono stati rigenerati dopo averli guardati. Il test
della saturazione confronta il nemico con ogni texel delle texture dipinte, non più con le sole
tinte, e quello del cielo campiona il disco solare.
