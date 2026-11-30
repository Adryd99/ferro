# ADR-0151: Particelle nel frame — passata `particles`, disegno nel `transparent`, soft particles, luce e metriche

- Stato: Accettata
- Data: 2026-11-29
- Milestone: M8 (parte render)
- Precisata da: [ADR-0193](0193-precaricamento-degli-effetti-e-pipeline-pronte.md) (pipeline delle particelle create prima del primo frame che le disegna, `Renderer::warm_up`)

## Contesto

Il design (§6) mette "Transparent e particelle" nella passata 7, ordinati per distanza, con soft
particles che leggono la profondità; ADR-0028 fissa l'elenco delle passate e la risoluzione MSAA
nella passata `transparent`, ADR-0101 l'ordine dal più lontano dei materiali `Transparent`. La
simulazione di ADR-0150 gira in compute e deve precedere il disegno; le particelle `Alpha` vanno
ordinate, quelle additive no; fiammate e scintille sono emissive HDR (il bloom le deve vedere),
fumo e polvere prendono la luce dell'ambiente. Il design chiede tra i contatori le particelle vive.

## Decisione

- **Passata `particles`** (compute) tra `sky` e `transparent`: legge `PrepassDepth`,
  `PrepassNormals` e `ShadowMap`, scrive `Particles`. Due dispatch nella stessa compute pass:
  1. `simulate` (64 invocazioni per gruppo, una per particella viva): stato iniziale dall'hash,
     moto (ADR-0150), curve, fotogramma dell'atlas, luce, profondità di vista; scrive il record di
     disegno della particella e l'ordine identità;
  2. `sort` (un workgroup per emettitore `Alpha`): bitonic sort in memoria di workgroup per
     profondità di vista decrescente, a parità per indice, deterministico; la rete ha la potenza
     di due successiva alle particelle vive (al massimo 1024, completate da sentinelle in fondo),
     uguale per tutto il workgroup che legge lo stesso emettitore.
  Senza particelle, o in una debug view che non le mostra, la passata resta vuota con i suoi
  timestamp (0 draw call, 0 triangoli).
- **Depth prepass**: disegna anche quando un emettitore del frame ha `soft_fade > 0` o `collision`
  (precisa ADR-0028: prima solo con l'SSAO).
- **Ordine nel `transparent`**: una sola lista dal più lontano con le istanze `Transparent`
  (distanza del centro della sfera di ingombro, ADR-0101) e gli emettitori (distanza dell'origine
  dell'istanza). A parità di distanza prima le mesh, poi gli emettitori in ordine di scena e, nella
  stessa istanza, nell'ordine del file dell'effetto: l'autore decide cosa sta sopra (fumo prima,
  scintille dopo). Un batch di mesh si spezza dove un emettitore cade tra le sue istanze. Dentro un
  emettitore le particelle `Alpha` seguono l'ordinamento della GPU, quelle `Additive` l'ordine di
  nascita (la somma non dipende dall'ordine).
- **Disegno**: un draw call per emettitore con particelle vive, con il numero esatto di istanze (la
  CPU sa quante sono, ADR-0150: nessuna particella morta disegnata). Colore MSAA con test di
  profondità `Greater` sulla profondità MSAA, senza scrittura.
  - `Billboard`: quadrato verso la camera di lato `size`, ruotato attorno all'asse di vista.
  - `Stretched(scale)`: rettangolo largo `size` lungo la velocità: la testa è la particella, la coda
    sta indietro di `|v|·scale`, mai oltre il punto di nascita (le scintille crescono
    dall'impatto, il tracciante non esce dietro l'arma); senza velocità diventa un billboard.
  - `Mesh(path)`: la mesh scalata di `size`, ruotata attorno a un asse casuale per particella.
  - Una sola pipeline per modo con blending premoltiplicato (`One`, `OneMinusSrcAlpha`):
    `Alpha` scrive `(rgb·a, a)`, `Additive` `(rgb·a, 0)`, cioè una somma pura.
- **Soft particles**: `a *= saturate((d_scena - d_particella) / soft_fade)` con le distanze di vista
  in metri, `d_scena` dal depth prepass a un campione (reverse-Z linearizzata, ADR-0021).
- **Luce**, calcolata per particella nella simulazione: `Unlit` dà `colore × emissive`; `Lit`
  aggiunge `colore × (E + sole)`, con `E` l'irradianza indiretta (ambiente o probe, ADR-0102) nella
  direzione della camera e il sole con l'ombra delle cascade (ADR-0029, stesso stile) e un
  avvolgimento completo `(n·l + 1) / 2` attorno alla normale verso la camera; niente luci locali.
  Le radianze restano HDR, quindi il bloom prende fiammate e scintille.
- **Texture**: senza `texture` un disco morbido 64×64 generato dal renderer (bianco, alpha
  `(1 - r²)²`); con l'atlas il campionatore lineare clampato (i fotogrammi vanno separati da un
  bordo trasparente). Le texture devono essere 2D a un layer, in un formato di colore che ogni
  adapter filtra: `Rgba8UnormSrgb` o `Bc7RgbaUnormSrgb` (colore sRGB, come l'albedo dei
  materiali, ADR-0021) oppure `Rgba16Float` (HDR lineare). `Rgba32Float` (un `.hdr` o `.exr`
  caricato così com'è) non si filtra senza una feature del device che il renderer non chiede, e i
  formati di dati (`Rgba8Unorm`, `Bc5RgUnorm`, `Bc7RgbaUnorm`) non sono colori: sono errori di
  `add_particle_effect` sul campo `emitters[i].texture`, con il formato trovato, invece di frame
  che falliscono. Ogni bind group di texture si crea nel suo error scope ed entra nella cache
  solo se è valido.
- **Debug view**: le particelle compaiono in `final` e, contate come le mesh, in `overdraw`; nelle
  altre viste non si simulano né si disegnano.
- **Culling**: una sfera conservativa per emettitore (forma di emissione, percorso massimo con
  velocità e gravità nella vita, dimensione e scia) contro il frustum della camera.
- **Budget**: al massimo 262144 particelle vive per frame, oltre `RenderError::InvalidScene` sul
  campo `particles`.
- **Metriche**: `FrameMetrics::live_particles` e `particle_draw_calls`; draw call e triangoli delle
  particelle (2 per sprite, quelli della mesh per le mesh) entrano nella passata `transparent`; il
  JSON delle catture riporta anche `time`, il tempo della scena.

## Alternative considerate

- Particelle dopo tutte le trasparenti (due liste): un fumo dietro un vetro verrebbe disegnato
  sopra il vetro.
- Ordine documentato senza ordinamento sulla GPU (per età): il fumo che si allontana dalla parete
  verso la camera si disegnerebbe nell'ordine sbagliato a metà della vita.
- Luce per frammento: nove letture d'ombra per pixel sotto il fumo sovrapposto, per una differenza
  invisibile su sprite morbidi.
- Pipeline separate per `Alpha` e `Additive`: il doppio delle compilazioni su lavapipe senza
  differenze nell'immagine.
- Draw indiretto con il conteggio sulla GPU: inutile quando la CPU conosce già le particelle vive.

## Conseguenze

- Precisa ADR-0028: le passate sono dieci (`shadow`, `depth_prepass`, `light_culling`, `ssao`,
  `opaque`, `sky`, `particles`, `transparent`, `bloom`, `tonemap`) e il prepass ha un secondo
  lettore. Precisa ADR-0101: le trasparenti si ordinano insieme agli emettitori.
- I gruppi `lighting` (shadow map e campionatore) e `indirect` (SH e probe) sono visibili anche al
  compute della simulazione.
- Le golden esistenti non cambiano: senza particelle il frame registra gli stessi comandi.
- Test GPU: conteggi e burst letti dalla GPU, soft fade vicino a un muro, rimbalzo delle scintille,
  determinismo, ordinamento, overdraw; golden di una scena di effetti a tempo fermo su lavapipe
  (ADR-0152).
- Misure sulla scena degli effetti di ADR-0152 a 960×540 (50–85 particelle in 6–10 emettitori):
  passata `particles` 0,02–0,07 ms e `transparent` circa 0,04 ms sulla RX 9070 XT, 1,7–2,0 ms e
  4,5–5,6 ms su lavapipe (dopo il primo frame, che compila le pipeline). Con la rete di
  ordinamento sempre di 1024 elementi la passata costava 0,06–0,10 ms sulla RX 9070 XT.
