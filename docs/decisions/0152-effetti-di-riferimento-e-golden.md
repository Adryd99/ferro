# ADR-0152: Effetti di riferimento, scena degli effetti e golden delle particelle e dei decals

- Stato: Accettata
- Data: 2026-11-29
- Milestone: M8 (parte render)
- Precisata da: [ADR-0155](0155-effetti-e-suono-dello-sparo.md) (le convenzioni dello sparo nel mondo: un'istanza per sparo con `with_seed(numero dello sparo)` tolta dopo `end_time`, tracciante dalla bocca fino all'arrivo del proiettile, impatti, sangue e foro da quel momento)

## Contesto

Il design (§6) fissa il set iniziale di particelle: muzzle flash, scintille di impatto, polvere,
fumo, sangue stilizzato e tracer; i decals (ADR-0153) aggiungono fori di proiettile, decals statici
di scena e un atlas. Particelle e decals devono essere riproducibili nelle golden (§6, §9): una
scena di effetti a tempo fermo resa su lavapipe. `ferro_render` non legge la cartella `content/`
dei giochi (ADR-0005). I test dei contenuti del trainer accettano solo scene, prefab, materiali,
input, registrazioni e file di stile (`every_content_file_is_valid`) e vogliono che ogni file della
cartella sia usato da una scena (`range_a_is_the_design_scene_built_from_primitives`, sul ramo del
trainer `every_content_file_is_used`): un file `particles/*.ron` o `textures/*.png` nel trainer li
farebbe fallire finché non conoscono quei formati, e quei test non sono di questa traccia. Il lato
ECS (effetti e fori generati dallo sparo) arriva in una fase successiva della traccia. Come per la
scena di riferimento dello stile (ADR-0106) servono effetti e scena che il renderer possa caricare
da solo.

## Decisione

- **Effetti di riferimento** in `crates/ferro_render/content/particles/`, accanto a
  `content/style/default.ron`: `muzzle_flash` (nucleo HDR additivo, petali stirati, sbuffo di fumo
  illuminato), `tracer` (una scia stirata di 2 m a 250 m/s), `impact_sparks` (lampo e scintille
  stirate che rimbalzano sul depth buffer e si raffreddano), `dust` (nuvola illuminata con soft fade
  e schegge che rimbalzano), `smoke` (colonna in ciclo, illuminata, soft fade) e `blood` (nebbia e
  gocce rosse non illuminate, senza gore). Convenzioni degli assi di ADR-0150: -Z verso il bersaglio
  per bocca dell'arma e tracciante, +Y normale della superficie per impatti, sangue e decals, +Y in
  alto per il fumo. `ferro_render::effects::EFFECTS` li incorpora (`include_str!`),
  `effects::effect(name)` li legge; un test senza GPU li valida e verifica i percorsi di disegno che
  usano.
- **Atlas dei decals**: quello dell'engine (`decals::engine_atlas`, ADR-0153) con celle di 256
  texel; i suoi PNG (`content/textures/decal_atlas.png` e `decal_atlas_normal.png`, Git LFS) sono il
  contenuto da copiare nei giochi e un test li confronta byte per byte con il generatore.
- **Scena degli effetti** (`effects::build(&mut Renderer) -> EffectsScene`, solo API pubbliche): un
  pavimento, un muro, un manichino scuro e la canna di un fucile, il sole da sinistra e il cielo
  procedurale. Al tempo 0 parte un colpo: fiammata e tracciante dalla bocca, il proiettile colpisce
  il muro dopo `distanza / 250` s (`hit_time`), dove partono scintille e polvere e compare il suo
  foro tra quelli di dieci colpi precedenti (fino a 40 s prima: vivono 45 s, gli ultimi 15 in
  dissolvenza, quindi i due più vecchi sfumano); un secondo colpo fa uscire il sangue dal manichino
  al tempo 0, e il suo foro non si vede perché il manichino è un personaggio
  (`receive_decals: false`); il fumo sale da 3 s da una bruciatura sul pavimento. Una freccia
  dipinta sul pavimento indica il muro (segnaletica) e lo sporco segue la base del muro senza
  salirci (sfumatura d'angolo). `EffectsScene::at(t)` dà la scena al tempo `t` e toglie il
  tracciante quando il proiettile arriva, come farà il gioco (distruggere un effetto = togliere
  l'istanza, ADR-0150); `EffectsScene::frame(camera, t)` sceglie tra le due camere: `shot` vede il
  poligono, `decals` i fori da 1,1 m.
- **Golden**: scena `effects`, immagini `shot` ai tick 1, 5 e 40 a 128 Hz (`tick_time(tick) =
  tick / 128` s) e `decals` al tick 640: fiammata con il tracciante in volo, l'impatto pochi frame
  dopo con il suo foro, scintille che cadono e rimbalzano con polvere, sangue e fumo, e i fori cinque
  secondi dopo (il più vecchio sparito, il secondo a un terzo). 960×540,
  `RenderSettings::default()`, tolleranza di ADR-0070, riferimenti in
  `crates/ferro_render/content/golden/effects/` (Git LFS), aggiornati solo in WSL con lavapipe dopo
  aver aperto le immagini (ADR-0008).
- **Esempio `effects`**: scrive le quattro immagini con il loro JSON e, con `--sheet`, una contact
  sheet del colpo in 15 istanti fino a 2 s, la vista overdraw dell'impatto e i fori da vicino nelle
  viste finale, albedo e normali.
- **Contenuti del trainer** (quando i suoi test li accetteranno): gli stessi file vanno copiati in
  `games/angle_trainer/content/particles/` e `content/textures/`, con i test dei contenuti del
  trainer che validano le particelle con `ParticleEffect::parse` e contano come usati gli effetti e
  l'atlas; finché non c'è `ferro validate` per le particelle, i test di questo ADR sono la loro
  validazione.

## Alternative considerate

- Effetti solo nei contenuti del trainer: i test dei contenuti del trainer fallirebbero (non sono
  di questa traccia) e le golden del renderer dipenderebbero dai file di un gioco.
- Effetti scritti dentro il test: non sarebbero file riusabili come contenuto né leggibili come
  esempi del formato.
- Golden a molti tick o con le debug view: più peso in LFS e tempo su lavapipe; quattro istanti
  coprono fiammata e tracciante, impatto, caduta con rimbalzi, particelle illuminate e decals.
- Un'altra scena per i decals: due scene da tenere allineate; nella stessa scena i fori stanno dove
  colpiscono i proiettili delle particelle e la camera ravvicinata basta per vederli.

## Conseguenze

- `cargo test -p ferro_render -- --ignored golden` in WSL confronta tredici immagini.
- Cambiare un effetto di riferimento, la simulazione delle particelle, l'atlas o i decals sposta i
  pixel delle golden `effects`: serve un bless motivato dopo aver guardato le immagini.
- La fase ECS genera gli stessi effetti e fori dallo sparo (`Shot` con punto e normale) e la scena
  dello scenario di M8 può riusare posizioni e convenzioni di questa.
- Verifica del 2026-11-29 (particelle, prima dei decals): le tre immagini di allora, aperte prima del
  bless, mostravano ciò che descrivono; le sonde sui pixel davano fiammata (244, 244, 244) e
  tracciante (255, 255, 247) al tick 1, impatto (235, 225, 208) e nebbia rossa (197, 84, 90) al tick
  5. Tra la RX 9070 XT (Vulkan) e lavapipe la differenza media era 0,17 livelli per canale e al più
  56 pixel su 518 400 differivano di più di 8. Il test `gpu_effects` ripete le sonde su ogni adapter.
- Verifica dei decals (2026-11-29): le quattro immagini `effects`, aperte su lavapipe prima del bless
  e confrontate con quelle della RX 9070 XT, mostrano fori, freccia, sporco e bruciatura dove
  descritti; le vecchie golden `particles` sono state tolte. Sonde sulle golden: nucleo del foro
  appena fatto (42, 42, 44) sull'intonaco (130, 129, 130), il foro a un terzo della dissolvenza al più
  (116, 115, 115), freccia (214, 196, 122) sul pavimento (142, 144, 149). Con `FERRO_GOLDEN_FORCE=1`
  la RX 9070 XT supera la tolleranza di ADR-0070 in `decals_640` (12 pixel oltre ΔE 2,3) e la manca
  di poco nelle immagini `shot` (85–186 pixel oltre ΔE 2,3, ai bordi delle particelle e della freccia
  vista di taglio, dove il filtro anisotropo dipende dall'adapter): le golden restano canoniche solo
  su lavapipe (ADR-0008). Le nove golden dello stile e della demo restano identiche bit per bit.
