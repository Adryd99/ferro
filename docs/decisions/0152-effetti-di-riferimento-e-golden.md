# ADR-0152: Effetti di riferimento, scena degli effetti e golden delle particelle

- Stato: Accettata
- Data: 2026-11-29
- Milestone: M8 (parte render)

## Contesto

Il design (§6) fissa il set iniziale di particelle: muzzle flash, scintille di impatto, polvere,
fumo, sangue stilizzato e tracer. Le particelle devono essere riproducibili nelle golden (§6, §9):
una scena di effetti a tempo fermo resa su lavapipe. `ferro_render` non legge la cartella
`content/` dei giochi (ADR-0005); il test dei contenuti del trainer
(`every_content_file_is_valid`) accetta solo scene, prefab, materiali e file di stile, quindi un
file `particles/*.ron` nel trainer lo farebbe fallire finché quel test non conosce il formato; il
lato ECS (effetti generati dallo sparo) arriva in una fase successiva della traccia. Come per la
scena di riferimento dello stile (ADR-0106) servono effetti e scena che il renderer possa caricare
da solo.

## Decisione

- **Effetti di riferimento** in `crates/ferro_render/content/particles/`, accanto a
  `content/style/default.ron`: `muzzle_flash` (nucleo HDR additivo, petali stirati, sbuffo di fumo
  illuminato), `tracer` (una scia stirata di 2 m a 250 m/s), `impact_sparks` (lampo e scintille
  stirate che rimbalzano sul depth buffer e si raffreddano), `dust` (nuvola illuminata con soft fade
  e schegge che rimbalzano), `smoke` (colonna in ciclo, illuminata, soft fade) e `blood` (nebbia e
  gocce rosse non illuminate, senza gore). Convenzioni degli assi di ADR-0150: -Z verso il bersaglio
  per bocca dell'arma e tracciante, +Y normale della superficie per impatti e sangue, +Y in alto per
  il fumo. `ferro_render::effects::EFFECTS` li incorpora (`include_str!`), `effects::effect(name)`
  li legge; un test senza GPU li valida e verifica i percorsi di disegno che usano.
- **Scena degli effetti** (`effects::build(&mut Renderer) -> EffectsScene`, solo API pubbliche): un
  pavimento, un muro, un manichino scuro e la canna di un fucile, il sole da sinistra e il cielo
  procedurale. Al tempo 0 parte un colpo: fiammata e tracciante dalla bocca, il proiettile colpisce
  il muro dopo `distanza / 250` s (`hit_time`), dove partono scintille e polvere; un secondo colpo
  fa uscire il sangue dal manichino al tempo 0; il fumo sale da 3 s. `EffectsScene::at(t)` dà la
  scena al tempo `t` e toglie il tracciante quando il proiettile arriva, come farà il gioco
  (distruggere un effetto = togliere l'istanza, ADR-0150).
- **Golden**: scena `particles`, immagini `shot` ai tick 1, 5 e 40 a 128 Hz (`tick_time(tick) =
  tick / 128` s): fiammata con il tracciante in volo, l'impatto pochi frame dopo, scintille che
  cadono e rimbalzano con polvere, sangue e fumo. 960×540, `RenderSettings::default()`, tolleranza
  di ADR-0070, riferimenti in `crates/ferro_render/content/golden/particles/` (Git LFS), aggiornati
  solo in WSL con lavapipe dopo aver aperto le immagini (ADR-0008).
- **Esempio `effects`**: scrive le tre immagini con il loro JSON e, con `--sheet`, una contact sheet
  del colpo in 15 istanti fino a 2 s e la vista overdraw dell'impatto.
- **Contenuti del trainer** (fase successiva): gli stessi file vanno copiati in
  `games/angle_trainer/content/particles/` quando il test dei contenuti del trainer accetterà il
  formato (validandolo con `ParticleEffect::parse`); finché non c'è `ferro validate` per le
  particelle, il test di questo ADR è la loro validazione.

## Alternative considerate

- Effetti solo nei contenuti del trainer: il test dei contenuti del trainer fallirebbe (non è di
  questa traccia) e le golden del renderer dipenderebbero dai file di un gioco.
- Effetti scritti dentro il test: non sarebbero file riusabili come contenuto né leggibili come
  esempi del formato.
- Golden a molti tick o con le debug view: più peso in LFS e tempo su lavapipe; tre istanti coprono
  fiammata e tracciante, impatto, caduta con rimbalzi e particelle illuminate.

## Conseguenze

- `cargo test -p ferro_render -- --ignored golden` in WSL confronta dodici immagini.
- Cambiare un effetto di riferimento o la simulazione sposta i pixel delle golden `particles`:
  serve un bless motivato dopo aver guardato le immagini.
- La fase ECS genera gli stessi effetti dallo sparo (`Shot` con punto e normale) e la scena dello
  scenario di M8 può riusare posizioni e convenzioni di questa.
- Verifica del 2026-11-29: le tre immagini, aperte prima del bless, mostrano ciò che descrivono;
  le sonde sui pixel danno fiammata (244, 244, 244) e tracciante (255, 255, 247) al tick 1,
  impatto (235, 225, 208) e nebbia rossa (197, 84, 90) al tick 5. Tra la RX 9070 XT (Vulkan) e
  lavapipe la differenza media è 0,17 livelli per canale e al più 56 pixel su 518 400 differiscono
  di più di 8. Il test `gpu_effects` ripete le sonde su ogni adapter.
